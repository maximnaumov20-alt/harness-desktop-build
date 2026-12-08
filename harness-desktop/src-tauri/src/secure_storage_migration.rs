//! Non-destructive staging migration from plaintext SQLite to SQLCipher.
//!
//! This module deliberately creates and verifies a separate encrypted staging file.
//! It never replaces or deletes the user's source database. Production cutover still
//! requires application-wide connection quiescence and a separately reviewed recovery protocol.

use crate::secure_storage::{open_encrypted_connection, SecretKey};
use rusqlite::Connection;
use std::ffi::{c_char, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
const ENCRYPTED_ALIAS: &[u8] = b"encrypted\0";

#[derive(Debug, Clone, PartialEq, Eq)]
struct DatabaseSnapshot {
    schema: Vec<(String, String, String, Option<String>)>,
    table_rows: Vec<(String, i64)>,
}

struct StagingFile {
    path: PathBuf,
    keep: bool,
}

impl StagingFile {
    fn reserve(path: PathBuf) -> Result<Self, String> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("Не удалось зарезервировать staging-файл: {error}"))?;
        drop(file);
        Ok(Self { path, keep: false })
    }

    fn preserve(mut self) -> PathBuf {
        self.keep = true;
        self.path.clone()
    }
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(sidecar_path(&self.path, "-wal"));
        let _ = fs::remove_file(sidecar_path(&self.path, "-shm"));
        let _ = fs::remove_file(sidecar_path(&self.path, "-journal"));
    }
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn quote_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn database_snapshot(connection: &Connection, schema: &str) -> Result<DatabaseSnapshot, String> {
    let schema_query = format!(
        "SELECT type, name, tbl_name, sql FROM {schema}.sqlite_master \
         WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name"
    );
    let schema_rows = {
        let mut statement = connection
            .prepare(&schema_query)
            .map_err(|error| format!("Не удалось прочитать схему {schema}: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|error| format!("Не удалось перечислить схему {schema}: {error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("Не удалось получить схему {schema}: {error}"))?
    };

    let table_names = schema_rows
        .iter()
        .filter(|(kind, _, _, _)| kind == "table")
        .map(|(_, name, _, _)| name.clone())
        .collect::<Vec<_>>();

    let mut table_rows = Vec::with_capacity(table_names.len());
    for name in table_names {
        let query = format!("SELECT count(*) FROM {schema}.{}", quote_identifier(&name));
        let count = connection
            .query_row(&query, [], |row| row.get::<_, i64>(0))
            .map_err(|error| format!("Не удалось проверить таблицу {schema}.{name}: {error}"))?;
        table_rows.push((name, count));
    }

    Ok(DatabaseSnapshot {
        schema: schema_rows,
        table_rows,
    })
}

fn check_quick_integrity(connection: &Connection, schema: &str) -> Result<(), String> {
    let query = format!("PRAGMA {schema}.quick_check");
    let result = connection
        .query_row(&query, [], |row| row.get::<_, String>(0))
        .map_err(|error| format!("Проверка целостности {schema} не выполнена: {error}"))?;
    if result != "ok" {
        return Err(format!("Проверка целостности {schema} вернула: {result}"));
    }
    Ok(())
}

fn apply_attached_database_key(connection: &Connection, key: &SecretKey) -> Result<(), String> {
    // SAFETY: the connection stays alive and the static database name is NUL-terminated.
    let handle = unsafe { connection.handle() };
    // SAFETY: SQLCipher is enabled; key bytes and database name remain valid for this call.
    let result = unsafe {
        rusqlite::ffi::sqlite3_key_v2(
            handle,
            ENCRYPTED_ALIAS.as_ptr().cast::<c_char>(),
            key.as_bytes().as_ptr().cast::<c_void>(),
            key.as_bytes().len() as i32,
        )
    };
    if result != rusqlite::ffi::SQLITE_OK {
        return Err(format!(
            "SQLCipher не установил ключ для staging-базы (код SQLite {result})"
        ));
    }
    Ok(())
}

/// Exports a plaintext database into a new encrypted staging file and verifies it.
///
/// Preconditions:
/// - The caller has stopped all application writers to the source database.
/// - The staging path is in the same directory/volume as the source.
/// - The staging path does not already exist.
///
/// The source database is never modified, renamed, or deleted. The returned path is
/// the verified staging file; production cutover is intentionally outside this API.
pub fn export_plaintext_to_encrypted_staging(
    source_path: impl AsRef<Path>,
    staging_path: impl AsRef<Path>,
    key: &SecretKey,
) -> Result<PathBuf, String> {
    let source_path = source_path.as_ref();
    let staging_path = staging_path.as_ref();

    let source_metadata = fs::symlink_metadata(source_path)
        .map_err(|error| format!("Не удалось проверить исходную базу: {error}"))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_file() {
        return Err("Исходная база должна быть обычным файлом, не ссылкой".to_string());
    }

    let source_parent = source_path
        .parent()
        .ok_or_else(|| "У исходной базы отсутствует родительский каталог".to_string())?
        .canonicalize()
        .map_err(|error| format!("Не удалось определить каталог исходной базы: {error}"))?;
    let staging_parent = staging_path
        .parent()
        .ok_or_else(|| "У staging-файла отсутствует родительский каталог".to_string())?
        .canonicalize()
        .map_err(|error| format!("Не удалось определить каталог staging-файла: {error}"))?;
    if source_parent != staging_parent {
        return Err("Staging-файл должен находиться рядом с исходной базой".to_string());
    }
    if source_path.file_name().is_none() || staging_path.file_name().is_none() {
        return Err("Недопустимый путь к базе данных".to_string());
    }
    if source_path.canonicalize().ok() == staging_path.canonicalize().ok() {
        return Err("Исходный и staging-файл не должны совпадать".to_string());
    }

    let mut header = [0_u8; 16];
    File::open(source_path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| format!("Не удалось прочитать заголовок исходной базы: {error}"))?;
    if &header != SQLITE_HEADER {
        return Err("Исходный файл не распознан как plaintext SQLite база".to_string());
    }

    let staging_path = staging_parent.join(
        staging_path
            .file_name()
            .ok_or_else(|| "Недопустимое имя staging-файла".to_string())?,
    );
    let staging = StagingFile::reserve(staging_path.clone())?;

    let source = Connection::open(source_path)
        .map_err(|error| format!("Не удалось открыть исходную SQLite базу: {error}"))?;
    source
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("Не удалось настроить ожидание SQLite lock: {error}"))?;
    check_quick_integrity(&source, "main")?;

    let staging_name = staging_path
        .to_str()
        .ok_or_else(|| "Путь staging-файла должен быть корректным UTF-8".to_string())?;

    source
        .execute("ATTACH DATABASE ?1 AS encrypted", [staging_name])
        .map_err(|error| format!("Не удалось подключить staging-базу: {error}"))?;
    apply_attached_database_key(&source, key)?;

    source
        .execute_batch("BEGIN DEFERRED TRANSACTION")
        .map_err(|error| format!("Не удалось зафиксировать snapshot исходной базы: {error}"))?;

    let result = (|| -> Result<(), String> {
        let source_snapshot = database_snapshot(&source, "main")?;
        check_quick_integrity(&source, "main")?;

        source
            .query_row("SELECT count(*) FROM encrypted.sqlite_master", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|error| format!("Не удалось проверить ключ staging-базы: {error}"))?;

        source
            .execute_batch("SELECT sqlcipher_export('encrypted')")
            .map_err(|error| format!("Экспорт SQLCipher завершился ошибкой: {error}"))?;

        source
            .execute_batch("COMMIT")
            .map_err(|error| format!("Не удалось завершить snapshot исходной базы: {error}"))?;
        source
            .execute_batch("DETACH DATABASE encrypted")
            .map_err(|error| format!("Не удалось закрыть staging-базу: {error}"))?;

        let encrypted = open_encrypted_connection(&staging_path, key)?;
        check_quick_integrity(&encrypted, "main")?;
        let encrypted_snapshot = database_snapshot(&encrypted, "main")?;
        if source_snapshot != encrypted_snapshot {
            return Err(
                "Проверка staging-базы не совпала со snapshot исходной схемы и таблиц".to_string(),
            );
        }
        drop(encrypted);

        let mut file = File::open(&staging_path)
            .map_err(|error| format!("Не удалось открыть staging-файл для проверки: {error}"))?;
        let mut encrypted_header = [0_u8; 16];
        file.read_exact(&mut encrypted_header)
            .map_err(|error| format!("Не удалось прочитать staging-заголовок: {error}"))?;
        if &encrypted_header == SQLITE_HEADER {
            return Err("Staging-файл неожиданно содержит plaintext SQLite header".to_string());
        }
        Ok(())
    })();

    if let Err(error) = result {
        let _ = source.execute_batch("ROLLBACK");
        let _ = source.execute_batch("DETACH DATABASE encrypted");
        return Err(error);
    }

    Ok(staging.preserve())
}

/// Result of a guarded migration preparation. The plaintext source is untouched;
/// the verified backup is retained for recovery if a later cutover fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedEncryptedMigration {
    pub backup_path: PathBuf,
    pub staging_path: PathBuf,
}

/// Acquire the application's exclusive database lock, checkpoint WAL, create a
/// verified plaintext backup, and prepare an encrypted staging database.
/// This deliberately does not replace the production database.
pub fn prepare_encrypted_migration(
    source_path: impl AsRef<Path>,
    lock_path: impl AsRef<Path>,
    staging_path: impl AsRef<Path>,
    key: &SecretKey,
    lock_timeout: Duration,
) -> Result<PreparedEncryptedMigration, String> {
    use crate::database_file_lock::{DatabaseFileLock, LockMode};

    let source_path = source_path.as_ref();

    // Close local connection admission and wait for every ManagedConnection
    // to drop before taking the cross-process exclusive lock.
    let _lifecycle_lease = crate::database_lifecycle::global()
        .begin_migration(lock_timeout)
        .map_err(|error| {
            format!("Не удалось остановить подключения к базе перед миграцией: {error}")
        })?;

    let _exclusive_lock =
        DatabaseFileLock::acquire_timeout(lock_path, LockMode::Exclusive, lock_timeout).map_err(
            |error| format!("Не удалось получить эксклюзивную блокировку базы: {error}"),
        )?;

    let backup_path = create_verified_plaintext_backup(source_path)?;
    let staging_path = export_plaintext_to_encrypted_staging(source_path, staging_path, key)
        .map_err(|error| {
            format!(
                "{error}. Проверенная резервная копия сохранена: {}",
                backup_path.display()
            )
        })?;

    Ok(PreparedEncryptedMigration {
        backup_path,
        staging_path,
    })
}

fn create_verified_plaintext_backup(source_path: &Path) -> Result<PathBuf, String> {
    let parent = source_path
        .parent()
        .ok_or_else(|| "У исходной базы отсутствует родительский каталог".to_string())?;
    let mut random = [0_u8; 12];
    getrandom::fill(&mut random)
        .map_err(|error| format!("Не удалось создать имя резервной копии: {error}"))?;
    let suffix = random
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let backup_path = parent.join(format!("harness-memory-{suffix}.backup.sqlite3"));

    let source = Connection::open(source_path)
        .map_err(|error| format!("Не удалось открыть базу для резервирования: {error}"))?;
    source
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("Не удалось настроить SQLite busy timeout: {error}"))?;

    let (busy, log_frames, checkpointed_frames): (i64, i64, i64) = source
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|error| format!("Не удалось выполнить WAL checkpoint: {error}"))?;
    if busy != 0 || (log_frames >= 0 && checkpointed_frames < log_frames) {
        return Err(format!(
            "WAL checkpoint не завершён: busy={busy}, log_frames={log_frames}, checkpointed_frames={checkpointed_frames}"
        ));
    }
    check_quick_integrity(&source, "main")?;
    let source_snapshot = database_snapshot(&source, "main")?;

    let backup_name = backup_path
        .to_str()
        .ok_or_else(|| "Путь резервной копии должен быть корректным UTF-8".to_string())?;
    if let Err(error) = source.execute("VACUUM INTO ?1", [backup_name]) {
        let _ = fs::remove_file(&backup_path);
        return Err(format!(
            "Не удалось создать резервную копию SQLite: {error}"
        ));
    }
    drop(source);

    let verification = (|| -> Result<(), String> {
        let backup = Connection::open(&backup_path)
            .map_err(|error| format!("Не удалось открыть резервную копию: {error}"))?;
        check_quick_integrity(&backup, "main")?;
        if database_snapshot(&backup, "main")? != source_snapshot {
            return Err(
                "Резервная копия не совпадает со схемой и количеством строк источника".to_string(),
            );
        }
        Ok(())
    })();

    if let Err(error) = verification {
        let _ = fs::remove_file(&backup_path);
        return Err(format!("Проверка резервной копии не пройдена: {error}"));
    }
    Ok(backup_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure_storage::SecretKey;

    #[test]
    fn guarded_preparation_creates_verified_backup_and_encrypted_staging() {
        use crate::database_file_lock::{DatabaseFileLock, LockMode};

        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("harness-memory.sqlite3");
        let lock_path = directory.path().join("harness-memory.sqlite3.lock");
        let staging_path = directory.path().join("harness-memory.sqlite3.migrating");
        let source = Connection::open(&source_path).expect("create source");
        source
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE memories(id INTEGER PRIMARY KEY, content TEXT NOT NULL);
                 INSERT INTO memories VALUES(1, 'kept'), (2, 'also kept');",
            )
            .expect("populate source in WAL mode");
        drop(source);

        let shared = DatabaseFileLock::acquire(&lock_path, LockMode::Shared)
            .expect("acquire application shared lock");
        assert!(prepare_encrypted_migration(
            &source_path,
            &lock_path,
            &staging_path,
            &SecretKey::from_bytes([0x71; 32]),
            Duration::from_millis(20),
        )
        .is_err());
        drop(shared);

        let prepared = prepare_encrypted_migration(
            &source_path,
            &lock_path,
            &staging_path,
            &SecretKey::from_bytes([0x71; 32]),
            Duration::from_secs(2),
        )
        .expect("prepare migration under exclusive lock");
        assert!(prepared.backup_path.is_file());
        assert!(prepared.staging_path.is_file());

        let backup = Connection::open(&prepared.backup_path).expect("open verified backup");
        check_quick_integrity(&backup, "main").expect("backup integrity");
        let rows: i64 = backup
            .query_row("SELECT count(*) FROM memories", [], |row| row.get(0))
            .expect("count backup rows");
        assert_eq!(rows, 2);
    }

    #[test]
    fn plaintext_export_creates_verified_encrypted_staging_and_preserves_source() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("harness-memory.sqlite3");
        let staging_path = directory.path().join("harness-memory.sqlite3.migrating");
        let source = Connection::open(&source_path).expect("create plaintext source");
        source
            .execute_batch(
                "CREATE TABLE memories(id INTEGER PRIMARY KEY AUTOINCREMENT, content TEXT NOT NULL);
                 INSERT INTO memories(content) VALUES ('private note'), ('second note');
                 CREATE TABLE app_settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO app_settings(key, value) VALUES ('theme', 'dark');
                 CREATE INDEX memories_content_idx ON memories(content);
                 CREATE TABLE migration_audit(id INTEGER PRIMARY KEY AUTOINCREMENT, memory_id INTEGER NOT NULL);
                 CREATE TRIGGER memories_audit AFTER INSERT ON memories
                   BEGIN INSERT INTO migration_audit(memory_id) VALUES (NEW.id); END;
                 CREATE VIEW memory_count AS SELECT count(*) AS total FROM memories;
                 INSERT INTO memories(content) VALUES ('temporary row');
                 DELETE FROM memories WHERE content='temporary row';
                 INSERT INTO app_settings(key, value) VALUES ('binary', X'00FF10');",
            )
            .expect("populate plaintext source");
        drop(source);

        let original = fs::read(&source_path).expect("read source before export");
        assert!(original.starts_with(SQLITE_HEADER));
        let key = SecretKey::from_bytes([0x61; 32]);

        let staged = export_plaintext_to_encrypted_staging(&source_path, &staging_path, &key)
            .expect("export and verify encrypted staging database");
        assert_eq!(
            staged,
            staging_path.canonicalize().expect("canonical staging path"),
            "returned path must match the filesystem canonical path on Windows"
        );
        assert!(staged.exists());

        let after = fs::read(&source_path).expect("read source after export");
        assert_eq!(
            original, after,
            "source file must remain byte-for-byte unchanged"
        );

        let encrypted =
            open_encrypted_connection(&staged, &key).expect("open encrypted staging database");
        let memories: i64 = encrypted
            .query_row("SELECT count(*) FROM memories", [], |row| row.get(0))
            .expect("count migrated memories");
        assert_eq!(memories, 2);
        let setting: String = encrypted
            .query_row(
                "SELECT value FROM app_settings WHERE key='theme'",
                [],
                |row| row.get(0),
            )
            .expect("read migrated setting");
        assert_eq!(setting, "dark");
        let binary: Vec<u8> = encrypted
            .query_row(
                "SELECT value FROM app_settings WHERE key='binary'",
                [],
                |row| row.get(0),
            )
            .expect("read migrated binary setting");
        assert_eq!(binary, vec![0x00, 0xFF, 0x10]);
        let view_count: i64 = encrypted
            .query_row("SELECT total FROM memory_count", [], |row| row.get(0))
            .expect("read migrated view");
        assert_eq!(view_count, 2);
        encrypted
            .execute(
                "INSERT INTO memories(content) VALUES ('after migration')",
                [],
            )
            .expect("insert after migration");
        let next_id: i64 = encrypted.last_insert_rowid();
        assert_eq!(next_id, 4, "AUTOINCREMENT sequence must be preserved");
        let sequence: i64 = encrypted
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='memories'",
                [],
                |row| row.get(0),
            )
            .expect("read migrated AUTOINCREMENT sequence");
        assert_eq!(
            sequence, 4,
            "sqlite_sequence must advance with the inserted row"
        );

        let trigger_count: i64 = encrypted
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name='memories_audit'",
                [],
                |row| row.get(0),
            )
            .expect("verify migrated trigger definition");
        assert_eq!(trigger_count, 1, "trigger definition must be preserved");

        let audit_count: i64 = encrypted
            .query_row("SELECT count(*) FROM migration_audit", [], |row| row.get(0))
            .expect("read migrated trigger output");
        assert_eq!(audit_count, 2, "trigger must remain functional");
        drop(encrypted);

        let staged_bytes = fs::read(&staged).expect("read encrypted staging file");
        assert!(!staged_bytes.starts_with(SQLITE_HEADER));
    }

    #[test]
    fn plaintext_export_refuses_to_overwrite_existing_staging_file() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("source.sqlite3");
        let staging_path = directory.path().join("existing.migrating");
        let source = Connection::open(&source_path).expect("create source");
        source
            .execute_batch("CREATE TABLE sample(value TEXT); INSERT INTO sample VALUES ('x');")
            .expect("populate source");
        drop(source);
        fs::write(&staging_path, b"do-not-overwrite").expect("create existing staging file");

        let key = SecretKey::from_bytes([0x62; 32]);
        assert!(export_plaintext_to_encrypted_staging(&source_path, &staging_path, &key).is_err());
        assert_eq!(
            fs::read(&staging_path).expect("read existing staging file"),
            b"do-not-overwrite"
        );
    }

    #[test]
    fn plaintext_export_removes_reserved_staging_file_when_integrity_check_fails() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("truncated.sqlite3");
        let staging_path = directory.path().join("truncated.sqlite3.migrating");

        // A valid SQLite magic header is not sufficient: the database body is truncated.
        fs::write(&source_path, SQLITE_HEADER).expect("write truncated SQLite header");
        let key = SecretKey::from_bytes([0x64; 32]);

        assert!(export_plaintext_to_encrypted_staging(&source_path, &staging_path, &key).is_err());
        assert!(
            !staging_path.exists(),
            "failed migration must remove its reserved staging file"
        );
        assert!(!sidecar_path(&staging_path, "-wal").exists());
        assert!(!sidecar_path(&staging_path, "-shm").exists());
        assert!(!sidecar_path(&staging_path, "-journal").exists());
        assert_eq!(
            fs::read(&source_path).expect("source remains readable"),
            SQLITE_HEADER,
            "failed migration must not modify the source"
        );
    }

    #[test]
    fn plaintext_export_rejects_directory_as_source_without_creating_staging() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("source-directory");
        let staging_path = directory.path().join("target.migrating");
        fs::create_dir(&source_path).expect("create source directory");

        let key = SecretKey::from_bytes([0x65; 32]);
        assert!(export_plaintext_to_encrypted_staging(&source_path, &staging_path, &key).is_err());
        assert!(!staging_path.exists());
    }

    #[test]
    fn plaintext_export_rejects_non_sqlite_input() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source_path = directory.path().join("not-a-database.bin");
        let staging_path = directory.path().join("target.migrating");
        fs::write(&source_path, b"not sqlite").expect("write non-database input");

        let key = SecretKey::from_bytes([0x63; 32]);
        assert!(export_plaintext_to_encrypted_staging(&source_path, &staging_path, &key).is_err());
        assert!(!staging_path.exists());
    }
}
