//! Durable append-only journal for database migration state.
//!
//! The journal is intentionally independent from the cutover implementation.
//! It records durable phase transitions; it does not rename, replace, or delete
//! database files. A future cutover coordinator must consult this journal during
//! startup recovery before opening the production database.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const JOURNAL_VERSION: u32 = 1;
const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    Prepared,
    CutoverStarted,
    Switched,
    Verified,
    RollbackStarted,
    RolledBack,
    Aborted,
    RecoveryRequired,
}

impl MigrationPhase {
    fn allows(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Prepared, Self::CutoverStarted)
                | (Self::Prepared, Self::Aborted)
                | (Self::CutoverStarted, Self::Switched)
                | (Self::CutoverStarted, Self::RollbackStarted)
                | (Self::Switched, Self::Verified)
                | (Self::Switched, Self::RollbackStarted)
                | (Self::RollbackStarted, Self::RolledBack)
                | (Self::Prepared, Self::RecoveryRequired)
                | (Self::CutoverStarted, Self::RecoveryRequired)
                | (Self::Switched, Self::RecoveryRequired)
                | (Self::RollbackStarted, Self::RecoveryRequired)
                | (Self::RecoveryRequired, Self::Verified)
                | (Self::RecoveryRequired, Self::RolledBack)
        )
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Verified | Self::RolledBack | Self::Aborted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationJournalRecord {
    pub version: u32,
    pub sequence: u64,
    pub phase: MigrationPhase,
    pub previous_hash: String,
    pub hash: String,
}

#[derive(Debug, Serialize)]
struct RecordBody<'a> {
    version: u32,
    sequence: u64,
    phase: MigrationPhase,
    previous_hash: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    Io(String),
    InvalidPath(String),
    Corrupt(String),
    InvalidTransition {
        from: MigrationPhase,
        to: MigrationPhase,
    },
    Terminal(MigrationPhase),
    SequenceOverflow,
    UncertainDurability,
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "ошибка ввода-вывода журнала миграции: {error}"),
            Self::InvalidPath(error) => write!(formatter, "недопустимый путь журнала: {error}"),
            Self::Corrupt(error) => write!(formatter, "повреждён журнал миграции: {error}"),
            Self::InvalidTransition { from, to } => {
                write!(formatter, "недопустимый переход миграции: {from:?} → {to:?}")
            }
            Self::Terminal(phase) => {
                write!(formatter, "журнал миграции уже завершён в состоянии {phase:?}")
            }
            Self::SequenceOverflow => formatter.write_str("переполнение номера записи журнала"),
            Self::UncertainDurability => formatter.write_str(
                "не удалось подтвердить сохранение записи; экземпляр журнала заблокирован до повторного открытия",
            ),
        }
    }
}

impl std::error::Error for JournalError {}

pub struct MigrationJournal {
    path: PathBuf,
    file: File,
    current: MigrationJournalRecord,
    durability_uncertain: bool,
}

impl MigrationJournal {
    /// Create a new journal and durably record its initial Prepared state.
    /// The path must not already exist.
    pub fn create(path: impl AsRef<Path>) -> Result<Self, JournalError> {
        let path = path.as_ref().to_path_buf();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| JournalError::Io(error.to_string()))?;

        let mut journal = Self {
            path,
            file,
            current: MigrationJournalRecord {
                version: JOURNAL_VERSION,
                sequence: 0,
                phase: MigrationPhase::Prepared,
                previous_hash: GENESIS_HASH.to_string(),
                hash: String::new(),
            },
            durability_uncertain: false,
        };
        if let Err(error) = journal.append_record(MigrationPhase::Prepared, true) {
            drop(journal.file);
            let _ = std::fs::remove_file(&journal.path);
            return Err(error);
        }
        Ok(journal)
    }

    /// Reopen and validate an existing journal. An incomplete final line is
    /// discarded because it cannot represent a fully committed transition.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JournalError> {
        let path = path.as_ref().to_path_buf();
        let mut file = open_journal_file(&path)?;
        let opened_metadata = file
            .metadata()
            .map_err(|error| JournalError::Io(error.to_string()))?;
        if !opened_metadata.is_file() {
            return Err(JournalError::InvalidPath(
                "открытый объект журнала не является обычным файлом".to_string(),
            ));
        }
        validate_single_link(&file)?;

        const MAX_JOURNAL_BYTES: u64 = 16 * 1024 * 1024;
        if opened_metadata.len() > MAX_JOURNAL_BYTES {
            return Err(JournalError::Corrupt(format!(
                "размер журнала превышает лимит {MAX_JOURNAL_BYTES} байт"
            )));
        }

        let mut bytes = Vec::new();
        {
            let mut bounded_reader = (&mut file).take(MAX_JOURNAL_BYTES + 1);
            bounded_reader
                .read_to_end(&mut bytes)
                .map_err(|error| JournalError::Io(error.to_string()))?;
        }
        if bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(JournalError::Corrupt(format!(
                "размер журнала превышает лимит {MAX_JOURNAL_BYTES} байт"
            )));
        }
        let complete_length = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|index| index + 1)
            .ok_or_else(|| JournalError::Corrupt("нет ни одной полной записи".to_string()))?;
        let has_incomplete_tail = complete_length != bytes.len();
        // Validate the entire committed prefix before mutating the file. A
        // corrupt committed record must never cause even a torn tail to be
        // silently truncated as a side effect of opening the journal.
        bytes.truncate(complete_length);

        let mut previous_hash = GENESIS_HASH.to_string();
        let mut expected_sequence = 0_u64;
        let mut previous_phase: Option<MigrationPhase> = None;
        let mut current = None;

        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let record: MigrationJournalRecord = serde_json::from_slice(line)
                .map_err(|error| JournalError::Corrupt(error.to_string()))?;
            if record.version != JOURNAL_VERSION {
                return Err(JournalError::Corrupt(format!(
                    "неподдерживаемая версия журнала {}",
                    record.version
                )));
            }
            if record.sequence != expected_sequence {
                return Err(JournalError::Corrupt(format!(
                    "ожидалась запись {}, получена {}",
                    expected_sequence, record.sequence
                )));
            }
            if record.previous_hash != previous_hash {
                return Err(JournalError::Corrupt(
                    "нарушена цепочка контрольных хешей".to_string(),
                ));
            }
            let expected_hash = hash_record(
                record.version,
                record.sequence,
                record.phase,
                &record.previous_hash,
            )?;
            if record.hash != expected_hash {
                return Err(JournalError::Corrupt(
                    "контрольный хеш записи не совпадает".to_string(),
                ));
            }
            if let Some(previous) = previous_phase {
                if !previous.allows(record.phase) {
                    return Err(JournalError::Corrupt(format!(
                        "недопустимый переход в журнале: {previous:?} → {:?}",
                        record.phase
                    )));
                }
            } else if record.phase != MigrationPhase::Prepared {
                return Err(JournalError::Corrupt(
                    "первая запись должна иметь состояние Prepared".to_string(),
                ));
            }

            previous_hash = record.hash.clone();
            previous_phase = Some(record.phase);
            expected_sequence = expected_sequence
                .checked_add(1)
                .ok_or(JournalError::SequenceOverflow)?;
            current = Some(record);
        }

        let current = current.ok_or_else(|| {
            JournalError::Corrupt("журнал не содержит записей состояния".to_string())
        })?;
        if has_incomplete_tail {
            file.set_len(complete_length as u64)
                .and_then(|()| file.sync_all())
                .map_err(|error| JournalError::Io(error.to_string()))?;
        }
        file.seek(SeekFrom::End(0))
            .map_err(|error| JournalError::Io(error.to_string()))?;

        Ok(Self {
            path,
            file,
            current,
            durability_uncertain: false,
        })
    }

    pub fn current(&self) -> &MigrationJournalRecord {
        &self.current
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append and flush a legal state transition before returning success.
    pub fn transition(&mut self, next: MigrationPhase) -> Result<(), JournalError> {
        if self.durability_uncertain {
            return Err(JournalError::UncertainDurability);
        }
        if self.current.phase.is_terminal() {
            return Err(JournalError::Terminal(self.current.phase));
        }
        if !self.current.phase.allows(next) {
            return Err(JournalError::InvalidTransition {
                from: self.current.phase,
                to: next,
            });
        }
        self.append_record(next, false)
    }

    fn append_record(&mut self, phase: MigrationPhase, initial: bool) -> Result<(), JournalError> {
        let sequence = if initial {
            0
        } else {
            self.current
                .sequence
                .checked_add(1)
                .ok_or(JournalError::SequenceOverflow)?
        };
        let previous_hash = if initial {
            GENESIS_HASH.to_string()
        } else {
            self.current.hash.clone()
        };
        let hash = hash_record(JOURNAL_VERSION, sequence, phase, &previous_hash)?;
        let record = MigrationJournalRecord {
            version: JOURNAL_VERSION,
            sequence,
            phase,
            previous_hash,
            hash,
        };
        let mut encoded = serde_json::to_vec(&record)
            .map_err(|error| JournalError::Corrupt(error.to_string()))?;
        encoded.push(b'\n');

        let start = self
            .file
            .seek(SeekFrom::End(0))
            .map_err(|error| JournalError::Io(error.to_string()))?;
        if let Err(error) = self
            .file
            .write_all(&encoded)
            .and_then(|()| self.file.sync_all())
        {
            // A failed sync has ambiguous durability. Try to remove a partial
            // append, but never continue using this instance after the failure.
            let _ = self.file.set_len(start).and_then(|()| self.file.sync_all());
            self.durability_uncertain = true;
            return Err(JournalError::Io(error.to_string()));
        }

        self.current = record;
        Ok(())
    }
}

/// Windows journal handle that keeps an exclusive cross-process lock for its
/// entire lifetime. The lock file is persistent and must never be deleted.
#[cfg(windows)]
pub struct LockedMigrationJournal {
    journal: MigrationJournal,
    _lock: crate::database_file_lock::DatabaseFileLock,
}

#[cfg(windows)]
impl LockedMigrationJournal {
    fn acquire_lock(
        path: &Path,
    ) -> Result<crate::database_file_lock::DatabaseFileLock, JournalError> {
        use crate::database_file_lock::{DatabaseFileLock, LockMode};
        use std::time::Duration;

        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".lock");
        DatabaseFileLock::acquire_timeout(
            PathBuf::from(lock_path),
            LockMode::Exclusive,
            Duration::from_secs(10),
        )
        .map_err(|error| JournalError::Io(format!("не удалось заблокировать журнал: {error}")))
    }

    /// Create a journal while excluding every cooperating process using this path.
    pub fn create(path: impl AsRef<Path>) -> Result<Self, JournalError> {
        let path = path.as_ref();
        let lock = Self::acquire_lock(path)?;
        let journal = MigrationJournal::create(path)?;
        Ok(Self {
            journal,
            _lock: lock,
        })
    }

    /// Open, validate and if necessary truncate a torn tail under an exclusive lock.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JournalError> {
        let path = path.as_ref();
        let lock = Self::acquire_lock(path)?;
        let journal = MigrationJournal::open(path)?;
        Ok(Self {
            journal,
            _lock: lock,
        })
    }

    pub fn current(&self) -> &MigrationJournalRecord {
        self.journal.current()
    }

    pub fn path(&self) -> &Path {
        self.journal.path()
    }

    pub fn transition(&mut self, next: MigrationPhase) -> Result<(), JournalError> {
        self.journal.transition(next)
    }
}

#[cfg(windows)]
fn open_journal_file(path: &Path) -> Result<File, JournalError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| JournalError::Io(error.to_string()))?;

    let mut information: windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION =
        unsafe { std::mem::zeroed() };
    // SAFETY: the output structure is writable and the opened handle remains valid.
    let succeeded = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle(
            std::os::windows::io::AsRawHandle::as_raw_handle(&file)
                as windows_sys::Win32::Foundation::HANDLE,
            &mut information,
        )
    };
    if succeeded == 0 {
        return Err(JournalError::Io(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    if information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(JournalError::InvalidPath(
            "журнал не должен быть точкой повторной обработки или ссылкой".to_string(),
        ));
    }
    Ok(file)
}

#[cfg(not(windows))]
fn open_journal_file(path: &Path) -> Result<File, JournalError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| JournalError::Io(error.to_string()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(JournalError::InvalidPath(
            "журнал должен быть обычным файлом, не ссылкой".to_string(),
        ));
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| JournalError::Io(error.to_string()))
}

#[cfg(unix)]
fn validate_single_link(file: &File) -> Result<(), JournalError> {
    use std::os::unix::fs::MetadataExt;

    if file
        .metadata()
        .map_err(|error| JournalError::Io(error.to_string()))?
        .nlink()
        != 1
    {
        return Err(JournalError::InvalidPath(
            "журнал не должен иметь дополнительные жёсткие ссылки".to_string(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn validate_single_link(file: &File) -> Result<(), JournalError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the output structure is writable and the handle remains valid
    // because the borrowed File owns it for the duration of this call.
    let succeeded =
        unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut information) };
    if succeeded == 0 {
        return Err(JournalError::Io(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    if information.nNumberOfLinks != 1 {
        return Err(JournalError::InvalidPath(
            "журнал не должен иметь дополнительные жёсткие ссылки".to_string(),
        ));
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn validate_single_link(_file: &File) -> Result<(), JournalError> {
    Ok(())
}

fn hash_record(
    version: u32,
    sequence: u64,
    phase: MigrationPhase,
    previous_hash: &str,
) -> Result<String, JournalError> {
    let body = RecordBody {
        version,
        sequence,
        phase,
        previous_hash,
    };
    let encoded =
        serde_json::to_vec(&body).map_err(|error| JournalError::Corrupt(error.to_string()))?;
    let digest = Sha256::digest(encoded);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::{JournalError, MigrationJournal, MigrationPhase};
    use std::fs;
    use std::io::Write;

    #[cfg(any(unix, windows))]
    #[test]
    fn journal_rejects_files_with_additional_hard_links() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let alias = directory.path().join("journal-alias");

        let journal = MigrationJournal::create(&path).unwrap();
        drop(journal);
        fs::hard_link(&path, &alias).unwrap();

        assert!(matches!(
            MigrationJournal::open(&path),
            Err(JournalError::InvalidPath(_))
        ));
        assert!(path.exists());
        assert!(alias.exists());
    }

    #[test]
    fn journal_persists_and_reopens_valid_transitions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");

        {
            let mut journal = MigrationJournal::create(&path).unwrap();
            journal.transition(MigrationPhase::CutoverStarted).unwrap();
            journal.transition(MigrationPhase::Switched).unwrap();
            journal.transition(MigrationPhase::Verified).unwrap();
            assert!(journal.current().phase.is_terminal());
        }

        let reopened = MigrationJournal::open(&path).unwrap();
        assert_eq!(reopened.current().sequence, 3);
        assert_eq!(reopened.current().phase, MigrationPhase::Verified);
    }

    #[test]
    fn journal_rejects_illegal_transitions_and_terminal_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let mut journal = MigrationJournal::create(&path).unwrap();

        assert!(matches!(
            journal.transition(MigrationPhase::Switched),
            Err(JournalError::InvalidTransition {
                from: MigrationPhase::Prepared,
                to: MigrationPhase::Switched
            })
        ));
        journal.transition(MigrationPhase::Aborted).unwrap();
        assert!(matches!(
            journal.transition(MigrationPhase::CutoverStarted),
            Err(JournalError::Terminal(MigrationPhase::Aborted))
        ));
    }

    #[test]
    fn journal_discards_only_an_incomplete_trailing_record() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        {
            let mut journal = MigrationJournal::create(&path).unwrap();
            journal.transition(MigrationPhase::CutoverStarted).unwrap();
        }
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"version\":1,\"sequence\":2").unwrap();
        file.sync_all().unwrap();

        let reopened = MigrationJournal::open(&path).unwrap();
        assert_eq!(reopened.current().phase, MigrationPhase::CutoverStarted);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.ends_with(b"\n"));
    }

    #[test]
    fn journal_detects_modified_committed_record() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let journal = MigrationJournal::create(&path).unwrap();
        drop(journal);

        let mut bytes = fs::read(&path).unwrap();
        let index = bytes
            .windows(b"prepared".len())
            .position(|window| window == b"prepared")
            .expect("prepared phase in journal");
        bytes[index] = b'x';
        fs::write(&path, bytes).unwrap();

        assert!(matches!(
            MigrationJournal::open(&path),
            Err(JournalError::Corrupt(_))
        ));
    }

    #[test]
    fn journal_does_not_truncate_torn_tail_when_committed_prefix_is_corrupt() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let journal = MigrationJournal::create(&path).unwrap();
        drop(journal);

        let mut bytes = fs::read(&path).unwrap();
        let index = bytes
            .windows(b"prepared".len())
            .position(|window| window == b"prepared")
            .expect("prepared phase in journal");
        bytes[index] = b'x';
        bytes.extend_from_slice(b"{\"sequence\":");
        fs::write(&path, &bytes).unwrap();

        let before = fs::read(&path).unwrap();
        assert!(matches!(
            MigrationJournal::open(&path),
            Err(JournalError::Corrupt(_))
        ));
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "opening a corrupt journal must not mutate its bytes"
        );
    }

    #[test]
    fn recovery_required_cannot_be_marked_aborted_after_cutover_may_have_started() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let mut journal = MigrationJournal::create(&path).unwrap();

        journal.transition(MigrationPhase::CutoverStarted).unwrap();
        journal
            .transition(MigrationPhase::RecoveryRequired)
            .unwrap();

        assert!(matches!(
            journal.transition(MigrationPhase::Aborted),
            Err(JournalError::InvalidTransition {
                from: MigrationPhase::RecoveryRequired,
                to: MigrationPhase::Aborted
            })
        ));
        assert_eq!(journal.current().phase, MigrationPhase::RecoveryRequired);
    }

    #[test]
    fn recovery_required_can_be_resolved_to_a_verified_terminal_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let mut journal = MigrationJournal::create(&path).unwrap();

        journal.transition(MigrationPhase::CutoverStarted).unwrap();
        journal
            .transition(MigrationPhase::RecoveryRequired)
            .unwrap();
        assert!(!journal.current().phase.is_terminal());
        journal.transition(MigrationPhase::Verified).unwrap();
        assert!(journal.current().phase.is_terminal());
    }

    #[cfg(windows)]
    #[test]
    fn locked_journal_holds_exclusive_lock_until_drop() {
        use super::LockedMigrationJournal;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("migration.journal");
        let mut journal = LockedMigrationJournal::create(&path).unwrap();
        journal.transition(MigrationPhase::CutoverStarted).unwrap();

        // Probe the persistent sidecar lock without waiting for the wrapper's
        // bounded timeout. The lock primitive has separate cross-process tests.
        use crate::database_file_lock::{DatabaseFileLock, LockMode};
        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let probe =
            DatabaseFileLock::try_acquire(std::path::PathBuf::from(lock_path), LockMode::Exclusive);
        match probe {
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock),
            Ok(_guard) => panic!("exclusive journal lock was unexpectedly reentrant"),
        }

        drop(journal);
        let reopened = LockedMigrationJournal::open(&path).unwrap();
        assert_eq!(reopened.current().phase, MigrationPhase::CutoverStarted);
    }

    #[test]
    fn journal_refuses_symlink_paths() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.journal");
        let link = directory.path().join("link.journal");
        let journal = MigrationJournal::create(&target).unwrap();
        drop(journal);

        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&target, &link).unwrap();

        assert!(matches!(
            MigrationJournal::open(&link),
            Err(JournalError::InvalidPath(_))
        ));
    }
}
