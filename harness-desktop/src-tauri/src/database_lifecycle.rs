//! In-process lifecycle gate for the SQLite memory database.
//!
//! Connection leases cover the full lifetime of each production connection.
//! A migration lease closes admission to new connections and waits for existing
//! leases to drain before migration code may acquire the cross-process lock.

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleError {
    TimedOut,
    Poisoned,
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TimedOut => {
                formatter.write_str("истекло время ожидания блокировки жизненного цикла БД")
            }
            Self::Poisoned => formatter.write_str("блокировка жизненного цикла БД повреждена"),
        }
    }
}

impl std::error::Error for LifecycleError {}

#[derive(Default)]
struct State {
    active_connections: usize,
    migration_active: bool,
}

struct Inner {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone)]
pub struct LifecycleCoordinator {
    inner: Arc<Inner>,
}

impl Default for LifecycleCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleCoordinator {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Admit a connection and keep its lease until the connection is dropped.
    pub fn acquire_connection(&self, timeout: Duration) -> Result<ConnectionLease, LifecycleError> {
        let started = Instant::now();
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| LifecycleError::Poisoned)?;

        while state.migration_active {
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(LifecycleError::TimedOut);
            }
            let (next_state, wait) = self
                .inner
                .changed
                .wait_timeout(state, remaining)
                .map_err(|_| LifecycleError::Poisoned)?;
            state = next_state;
            if wait.timed_out() && state.migration_active {
                return Err(LifecycleError::TimedOut);
            }
        }

        state.active_connections = state
            .active_connections
            .checked_add(1)
            .ok_or(LifecycleError::Poisoned)?;

        Ok(ConnectionLease {
            inner: Arc::clone(&self.inner),
        })
    }

    /// Stop admitting connections, then wait until all current leases drain.
    pub fn begin_migration(&self, timeout: Duration) -> Result<MigrationLease, LifecycleError> {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| LifecycleError::Poisoned)?;

        while state.migration_active {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(LifecycleError::TimedOut);
            }
            let (next_state, wait) = self
                .inner
                .changed
                .wait_timeout(state, remaining)
                .map_err(|_| LifecycleError::Poisoned)?;
            state = next_state;
            if wait.timed_out() && state.migration_active {
                return Err(LifecycleError::TimedOut);
            }
        }

        // Set the gate while holding the mutex so no connection can slip in.
        state.migration_active = true;

        while state.active_connections != 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                state.migration_active = false;
                self.inner.changed.notify_all();
                return Err(LifecycleError::TimedOut);
            }

            let waited = self.inner.changed.wait_timeout(state, remaining);
            let (next_state, wait) = match waited {
                Ok(value) => value,
                Err(poisoned) => {
                    let (mut poisoned_state, _) = poisoned.into_inner();
                    poisoned_state.migration_active = false;
                    self.inner.changed.notify_all();
                    return Err(LifecycleError::Poisoned);
                }
            };
            state = next_state;

            if wait.timed_out() && state.active_connections != 0 {
                state.migration_active = false;
                self.inner.changed.notify_all();
                return Err(LifecycleError::TimedOut);
            }
        }

        Ok(MigrationLease {
            inner: Arc::clone(&self.inner),
        })
    }

    #[cfg(test)]
    fn active_connections(&self) -> usize {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active_connections
    }
}

pub struct ConnectionLease {
    inner: Arc<Inner>,
}

impl Drop for ConnectionLease {
    fn drop(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active_connections = state.active_connections.saturating_sub(1);
        self.inner.changed.notify_all();
    }
}

pub struct MigrationLease {
    inner: Arc<Inner>,
}

impl Drop for MigrationLease {
    fn drop(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.migration_active = false;
        self.inner.changed.notify_all();
    }
}

static DATABASE_LIFECYCLE: OnceLock<LifecycleCoordinator> = OnceLock::new();

pub fn global() -> &'static LifecycleCoordinator {
    DATABASE_LIFECYCLE.get_or_init(LifecycleCoordinator::new)
}

#[cfg(test)]
mod tests {
    use super::{LifecycleCoordinator, LifecycleError};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(2);

    #[test]
    fn migration_waits_for_connections_and_blocks_new_admission() {
        let coordinator = LifecycleCoordinator::new();
        let connection = coordinator.acquire_connection(WAIT).unwrap();
        let worker_coordinator = coordinator.clone();
        let (migration_tx, migration_rx) = mpsc::channel();

        let worker = thread::spawn(move || {
            let lease = worker_coordinator.begin_migration(WAIT).unwrap();
            migration_tx.send(()).unwrap();
            drop(lease);
        });

        // Wait until the migration gate is observably closed. The worker may
        // not have been scheduled immediately after spawn.
        let deadline = Instant::now() + WAIT;
        loop {
            match coordinator.acquire_connection(Duration::from_millis(5)) {
                Ok(lease) => drop(lease),
                Err(LifecycleError::TimedOut) => break,
                Err(error) => panic!("unexpected lifecycle error: {error}"),
            }
            assert!(Instant::now() < deadline, "migration gate was never closed");
        }
        assert!(migration_rx
            .recv_timeout(Duration::from_millis(30))
            .is_err());

        drop(connection);
        migration_rx.recv_timeout(WAIT).unwrap();
        worker.join().unwrap();
        assert_eq!(coordinator.active_connections(), 0);
    }

    #[test]
    fn migration_timeout_reopens_connection_admission() {
        let coordinator = LifecycleCoordinator::new();
        let connection = coordinator.acquire_connection(WAIT).unwrap();

        assert_eq!(
            coordinator.begin_migration(Duration::from_millis(30)).err(),
            Some(LifecycleError::TimedOut)
        );

        let next = coordinator.acquire_connection(WAIT).unwrap();
        drop(next);
        drop(connection);
    }

    #[test]
    fn migration_leases_are_serialized() {
        let coordinator = LifecycleCoordinator::new();
        let first = coordinator.begin_migration(WAIT).unwrap();
        assert_eq!(
            coordinator.begin_migration(Duration::from_millis(30)).err(),
            Some(LifecycleError::TimedOut)
        );
        drop(first);

        let second = coordinator.begin_migration(WAIT).unwrap();
        drop(second);
    }

    #[test]
    fn very_large_timeout_does_not_overflow_instant_deadline() {
        let coordinator = LifecycleCoordinator::new();
        let connection = coordinator
            .acquire_connection(Duration::MAX)
            .expect("large timeout should not overflow");
        drop(connection);

        let migration = coordinator
            .begin_migration(Duration::MAX)
            .expect("large migration timeout should not overflow");
        drop(migration);
    }

    #[test]
    fn dropping_connection_releases_active_count() {
        let coordinator = LifecycleCoordinator::new();
        let connection = coordinator.acquire_connection(WAIT).unwrap();
        assert_eq!(coordinator.active_connections(), 1);
        drop(connection);
        assert_eq!(coordinator.active_connections(), 0);
    }
}
