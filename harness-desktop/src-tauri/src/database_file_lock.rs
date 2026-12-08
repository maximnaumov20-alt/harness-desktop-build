//! Windows cross-process coordination primitive for the local SQLite database.
//!
//! Production SQLite connections retain this guard for their full connection
//! lifetime. Exclusive migration orchestration still requires WAL checkpoint
//! and crash-recovery coordination.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, LockFileEx, UnlockFileEx, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAG_OPEN_REPARSE_POINT, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
};
use windows_sys::Win32::System::IO::OVERLAPPED;

// One byte is sufficient for a process-wide mutex.
const LOCK_RANGE_LENGTH_LOW: u32 = 1;
const LOCK_RANGE_LENGTH_HIGH: u32 = 0;

/// Access requested for the database coordination file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    /// Allows multiple cooperating application connections.
    Shared,
    /// Excludes every cooperating connection while migration is prepared.
    Exclusive,
}

/// Owns the lock-file handle and releases its byte-range lock on drop.
///
/// The lock file is persistent by design. Never delete or replace it while the
/// application may be running: doing so would allow different processes to lock
/// different file objects under the same path.
pub struct DatabaseFileLock {
    file: File,
    overlapped: OVERLAPPED,
}

impl DatabaseFileLock {
    /// Opens (or creates) a persistent lock file and waits for the requested lock.
    pub fn acquire(path: impl AsRef<Path>, mode: LockMode) -> io::Result<Self> {
        Self::acquire_inner(path.as_ref(), mode, false)
    }

    /// Attempts to acquire the requested lock without waiting.
    pub fn try_acquire(path: impl AsRef<Path>, mode: LockMode) -> io::Result<Self> {
        Self::acquire_inner(path.as_ref(), mode, true)
    }

    /// Attempts acquisition until the timeout expires.
    ///
    /// This bounded polling form avoids an indefinitely blocked Win32 call.
    /// It is synchronous and should not be called directly from an async
    /// executor thread.
    pub fn acquire_timeout(
        path: impl AsRef<Path>,
        mode: LockMode,
        timeout: Duration,
    ) -> io::Result<Self> {
        let not_cancelled = AtomicBool::new(false);
        Self::acquire_timeout_cancellable(path, mode, timeout, &not_cancelled)
    }

    /// Attempts acquisition until the timeout expires or cancellation is requested.
    ///
    /// Cancellation is observed between nonblocking lock attempts. The caller
    /// owns the flag and may set it from another thread with Release ordering.
    pub fn acquire_timeout_cancellable(
        path: impl AsRef<Path>,
        mode: LockMode,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        let started = Instant::now();
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "database lock acquisition cancelled",
                ));
            }
            match Self::acquire_inner(path, mode, true) {
                Ok(guard) => return Ok(guard),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let elapsed = started.elapsed();
                    if elapsed >= timeout {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "timed out waiting for database lock",
                        ));
                    }
                    std::thread::sleep(
                        Duration::from_millis(10).min(timeout.saturating_sub(elapsed)),
                    );
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn validate_lock_file(file: &File) -> io::Result<()> {
        let metadata = file.metadata()?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "database lock path must not be a reparse point",
            ));
        }
        let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the output structure is writable and the file handle is valid.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut information) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        if information.nNumberOfLinks != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "database lock file must have exactly one hard link",
            ));
        }
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "database lock path must be a regular file",
            ));
        }
        Ok(())
    }

    fn acquire_inner(path: &Path, mode: LockMode, nonblocking: bool) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            // Open the reparse point itself instead of following it. Metadata
            // checks below then validate the handle actually being locked.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::validate_lock_file(&file)?;

        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        let mut flags = 0;
        if mode == LockMode::Exclusive {
            flags |= LOCKFILE_EXCLUSIVE_LOCK;
        }
        if nonblocking {
            flags |= LOCKFILE_FAIL_IMMEDIATELY;
        }

        // SAFETY: the file handle remains owned by this guard; OVERLAPPED is
        // initialized and retained until UnlockFileEx. The synchronous file
        // handle makes the blocking form wait for the byte-range lock.
        let acquired = unsafe {
            LockFileEx(
                file.as_raw_handle() as HANDLE,
                flags,
                0,
                LOCK_RANGE_LENGTH_LOW,
                LOCK_RANGE_LENGTH_HIGH,
                &mut overlapped,
            )
        };
        if acquired == 0 {
            let error = io::Error::last_os_error();
            // ERROR_LOCK_VIOLATION is the nonblocking contention result.
            if nonblocking && error.raw_os_error() == Some(33) {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            }
            return Err(error);
        }

        Ok(Self { file, overlapped })
    }
}

impl Drop for DatabaseFileLock {
    fn drop(&mut self) {
        // SAFETY: this guard owns the handle and the exact OVERLAPPED range
        // used by LockFileEx. Closing the handle also releases the lock if this
        // best-effort explicit unlock fails.
        unsafe {
            let _ = UnlockFileEx(
                self.file.as_raw_handle() as HANDLE,
                0,
                LOCK_RANGE_LENGTH_LOW,
                LOCK_RANGE_LENGTH_HIGH,
                &mut self.overlapped,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DatabaseFileLock, LockMode};
    use std::io;
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn multiple_shared_locks_can_coexist() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let first = DatabaseFileLock::acquire(&path, LockMode::Shared).unwrap();
        let second = DatabaseFileLock::try_acquire(&path, LockMode::Shared).unwrap();
        assert!(DatabaseFileLock::try_acquire(&path, LockMode::Exclusive).is_err());
        drop((first, second));
        assert!(DatabaseFileLock::try_acquire(&path, LockMode::Exclusive).is_ok());
    }

    #[test]
    fn exclusive_lock_blocks_shared_and_is_released_on_drop() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let exclusive = DatabaseFileLock::acquire(&path, LockMode::Exclusive).unwrap();
        let blocked = DatabaseFileLock::try_acquire(&path, LockMode::Shared);
        assert!(matches!(blocked, Err(error) if error.kind() == io::ErrorKind::WouldBlock));
        drop(exclusive);
        assert!(DatabaseFileLock::try_acquire(&path, LockMode::Shared).is_ok());
    }

    #[test]
    fn cancelled_acquire_returns_interrupted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let cancelled = AtomicBool::new(true);

        let result = DatabaseFileLock::acquire_timeout_cancellable(
            &path,
            LockMode::Shared,
            Duration::from_secs(5),
            &cancelled,
        );
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::Interrupted));
    }

    #[test]
    fn timed_acquire_returns_after_deadline_when_lock_is_held() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let _exclusive = DatabaseFileLock::acquire(&path, LockMode::Exclusive).unwrap();

        let started = std::time::Instant::now();
        let result =
            DatabaseFileLock::acquire_timeout(&path, LockMode::Shared, Duration::from_millis(60));
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::TimedOut));
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn blocking_acquire_waits_until_exclusive_lock_is_released() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let exclusive = DatabaseFileLock::acquire(&path, LockMode::Exclusive).unwrap();
        let worker_path = path.clone();
        let (acquired_tx, acquired_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let shared = DatabaseFileLock::acquire(worker_path, LockMode::Shared).unwrap();
            acquired_tx.send(()).unwrap();
            drop(shared);
        });

        thread::sleep(Duration::from_millis(100));
        assert!(
            acquired_rx.try_recv().is_err(),
            "shared acquisition must remain blocked while the exclusive lock is held"
        );
        drop(exclusive);
        acquired_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("shared acquisition should complete after exclusive release");
        worker.join().unwrap();
    }

    #[test]
    fn shared_lock_is_visible_across_processes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let _parent_lock = DatabaseFileLock::acquire(&path, LockMode::Shared).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--ignored")
            .arg("--exact")
            .arg("tests::child_process_lock_probe")
            .arg("--nocapture")
            .env("HARNESS_LOCK_PROBE_PATH", &path)
            .env("HARNESS_LOCK_PROBE_MODE", "shared")
            .status()
            .unwrap();
        assert!(
            status.success(),
            "child process must acquire a compatible shared lock"
        );
    }

    #[test]
    fn exclusive_lock_is_visible_across_processes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let _parent_lock = DatabaseFileLock::acquire(&path, LockMode::Exclusive).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--ignored")
            .arg("--exact")
            .arg("tests::child_process_lock_probe")
            .arg("--nocapture")
            .env("HARNESS_LOCK_PROBE_PATH", &path)
            .env("HARNESS_LOCK_PROBE_MODE", "blocked")
            .status()
            .unwrap();
        assert!(
            status.success(),
            "child process must observe the exclusive lock"
        );
    }

    #[test]
    #[ignore = "invoked only by the cross-process lock tests"]
    fn child_process_lock_probe() {
        let path = std::env::var("HARNESS_LOCK_PROBE_PATH")
            .expect("child lock probe path must be provided");
        let mode = std::env::var("HARNESS_LOCK_PROBE_MODE")
            .expect("child lock probe mode must be provided");

        let result = DatabaseFileLock::try_acquire(path, LockMode::Shared);
        match mode.as_str() {
            "shared" => assert!(
                result.is_ok(),
                "shared lock should coexist across processes"
            ),
            "blocked" => assert!(
                matches!(result, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
                "exclusive lock must block another process"
            ),
            _ => panic!("unknown child lock probe mode"),
        }
    }

    #[test]
    fn lock_file_with_multiple_hard_links_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        let alias = directory.path().join("memory-alias.lock");
        std::fs::write(&path, b"lock").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();

        let error = match DatabaseFileLock::try_acquire(&path, LockMode::Shared) {
            Err(error) => error,
            Ok(_guard) => panic!("multiply-linked lock file must be rejected"),
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn lock_file_is_persistent_after_guard_drop() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.lock");
        {
            let _guard = DatabaseFileLock::acquire(&path, LockMode::Shared).unwrap();
        }
        assert!(path.is_file(), "the lock file must not be deleted on drop");
    }
}
