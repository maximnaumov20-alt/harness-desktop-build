use rusqlite::Connection;
use std::ffi::{c_char, c_void};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{GetLastError, LocalFree, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};
use zeroize::{Zeroize, Zeroizing};

const KEY_LEN: usize = 32;
const MAX_PROTECTED_KEY_BLOB: usize = 64 * 1024;
const DPAPI_FILE_NAME: &str = "harness-storage-key.dpapi";

/// Opens and validates the final DPAPI file component through one handle.
/// Parent-directory trust is a separate responsibility of application startup.
fn read_protected_key_file(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;

    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "DPAPI key path must be a regular file",
        ));
    }
    if metadata.len() > MAX_PROTECTED_KEY_BLOB as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "DPAPI key file exceeds the maximum permitted size",
        ));
    }

    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the output structure is writable and the opened file handle is valid.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut information) }
        == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "DPAPI key path must not be a reparse point or directory",
        ));
    }
    if information.nNumberOfLinks != 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "DPAPI key file must have exactly one hard link",
        ));
    }

    // Read through the validated handle and cap allocation even if the file
    // grows after metadata inspection.
    let mut bounded = file.take((MAX_PROTECTED_KEY_BLOB + 1) as u64);
    let mut contents = Vec::with_capacity(metadata.len() as usize);
    bounded.read_to_end(&mut contents)?;
    if contents.is_empty() || contents.len() > MAX_PROTECTED_KEY_BLOB {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "DPAPI key file has an invalid size",
        ));
    }
    Ok(contents)
}

/// A process-local SQLCipher key. Its bytes are cleared when dropped.
pub struct SecretKey(Zeroizing<[u8; KEY_LEN]>);

impl SecretKey {
    pub(crate) fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

/// Stores only a DPAPI-protected SQLCipher key in the user's app-data directory.
pub struct DpapiKeyStore {
    path: PathBuf,
}

impl DpapiKeyStore {
    pub fn in_directory(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: app_data_dir.as_ref().join(DPAPI_FILE_NAME),
        }
    }

    pub fn load_or_create(&self) -> Result<SecretKey, String> {
        match read_protected_key_file(&self.path) {
            Ok(blob) => return unprotect_key(&blob),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "Не удалось прочитать DPAPI-хранилище ключа: {error}"
                ))
            }
        }

        let mut bytes = [0_u8; KEY_LEN];
        getrandom::fill(&mut bytes)
            .map_err(|error| format!("Не удалось создать ключ хранилища: {error}"))?;
        let key = SecretKey::from_bytes(bytes);
        bytes.zeroize();

        let protected = protect_key(&key)?;
        self.persist_if_absent(&protected)?;
        let stored = read_protected_key_file(&self.path)
            .map_err(|error| format!("Не удалось проверить сохранённый ключ: {error}"))?;
        unprotect_key(&stored)
    }

    fn persist_if_absent(&self, protected: &[u8]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("Не удалось создать каталог ключа: {error}"))?;
        }
        let parent = self
            .path
            .parent()
            .ok_or_else(|| "Для DPAPI-ключа не определён родительский каталог".to_string())?;

        let mut suffix = [0_u8; 16];
        getrandom::fill(&mut suffix)
            .map_err(|error| format!("Не удалось создать имя временного файла: {error}"))?;
        let suffix = suffix
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let temporary = parent.join(format!(".harness-key-{suffix}.tmp"));

        let result = (|| -> Result<(), String> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|error| format!("Не удалось создать временный DPAPI-файл: {error}"))?;
            file.write_all(protected)
                .map_err(|error| format!("Не удалось записать DPAPI-файл: {error}"))?;
            file.sync_all()
                .map_err(|error| format!("Не удалось синхронизировать DPAPI-файл: {error}"))?;
            drop(file);

            match fs::hard_link(&temporary, &self.path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(format!("Не удалось атомарно сохранить DPAPI-файл: {error}")),
            }
        })();

        let _ = fs::remove_file(&temporary);
        result
    }
}

struct LocalDpapiBuffer {
    pointer: *mut u8,
    length: usize,
}

impl Drop for LocalDpapiBuffer {
    fn drop(&mut self) {
        if self.pointer.is_null() {
            return;
        }
        if self.length > 0 {
            // SAFETY: DPAPI returned this allocation and its byte length.
            unsafe { std::slice::from_raw_parts_mut(self.pointer, self.length).zeroize() };
        }
        // SAFETY: DPAPI allocates this buffer using the LocalAlloc family.
        unsafe { LocalFree(self.pointer.cast()) };
    }
}

fn protect_key(key: &SecretKey) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: KEY_LEN as u32,
        pbData: key.0.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    // SAFETY: input borrows the fixed-size key for this call; output is DPAPI-owned.
    let success = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if success == 0 {
        return Err(format!(
            "CryptProtectData завершилась ошибкой: {}",
            unsafe { GetLastError() }
        ));
    }

    let buffer = LocalDpapiBuffer {
        pointer: output.pbData,
        length: output.cbData as usize,
    };
    if buffer.pointer.is_null() || buffer.length == 0 || buffer.length > MAX_PROTECTED_KEY_BLOB {
        return Err("DPAPI вернула некорректный размер защищённого ключа".to_string());
    }
    // SAFETY: DPAPI output is valid for buffer.length bytes.
    Ok(unsafe { std::slice::from_raw_parts(buffer.pointer, buffer.length) }.to_vec())
}

fn unprotect_key(protected: &[u8]) -> Result<SecretKey, String> {
    if protected.is_empty() || protected.len() > MAX_PROTECTED_KEY_BLOB {
        return Err("DPAPI-файл имеет недопустимый размер".to_string());
    }

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(protected.len())
            .map_err(|_| "DPAPI-файл слишком большой".to_string())?,
        pbData: protected.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    // SAFETY: input borrows the supplied blob; output is DPAPI-owned.
    let success = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if success == 0 {
        return Err(format!(
            "CryptUnprotectData завершилась ошибкой: {}",
            unsafe { GetLastError() }
        ));
    }

    let buffer = LocalDpapiBuffer {
        pointer: output.pbData,
        length: output.cbData as usize,
    };
    if buffer.pointer.is_null() || buffer.length != KEY_LEN {
        return Err("DPAPI вернула ключ недопустимой длины".to_string());
    }
    let mut key = [0_u8; KEY_LEN];
    // SAFETY: output was validated to contain exactly KEY_LEN bytes.
    unsafe { key.copy_from_slice(std::slice::from_raw_parts(buffer.pointer, buffer.length)) };
    let secret = SecretKey::from_bytes(key);
    key.zeroize();
    Ok(secret)
}

/// Opens a SQLCipher database and applies the key before the first SQL statement.
/// Kept separate from production startup until legacy migration is implemented.
pub fn open_encrypted_connection(
    path: impl AsRef<Path>,
    key: &SecretKey,
) -> Result<Connection, String> {
    let connection = Connection::open(path)
        .map_err(|error| format!("Не удалось открыть зашифрованное хранилище: {error}"))?;
    let database_name = b"main\0";

    // SAFETY: the connection remains alive and the key is valid for this call.
    let handle = unsafe { connection.handle() };
    // SAFETY: SQLCipher is enabled; the database name and key pointers remain valid.
    let result = unsafe {
        rusqlite::ffi::sqlite3_key_v2(
            handle,
            database_name.as_ptr().cast::<c_char>(),
            key.0.as_ptr().cast::<c_void>(),
            KEY_LEN as i32,
        )
    };
    if result != rusqlite::ffi::SQLITE_OK {
        return Err(format!("SQLCipher не принял ключ (код SQLite {result})"));
    }

    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|error| format!("Не удалось проверить SQLCipher-хранилище: {error}"))?;
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;


    #[test]
    fn oversized_dpapi_file_is_rejected_before_full_read() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join(DPAPI_FILE_NAME);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create oversized file");
        file.set_len((MAX_PROTECTED_KEY_BLOB + 1) as u64)
            .expect("extend oversized file");

        let error = read_protected_key_file(&path).expect_err("oversized file must be rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn multiply_linked_dpapi_file_is_rejected() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join(DPAPI_FILE_NAME);
        let alias = directory.path().join("key-alias.dpapi");
        fs::write(&path, [0x5a; 32]).expect("write test key blob");
        fs::hard_link(&path, &alias).expect("create hard link");

        let error = read_protected_key_file(&path)
            .expect_err("multiply-linked DPAPI file must be rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn dpapi_key_is_persisted_and_reopened_for_the_same_user() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = DpapiKeyStore::in_directory(directory.path());
        let first = store.load_or_create().expect("create DPAPI key");
        let second = store.load_or_create().expect("reopen DPAPI key");
        assert_eq!(first.0.as_ref(), second.0.as_ref());

        let persisted =
            fs::read(directory.path().join(DPAPI_FILE_NAME)).expect("read protected key file");
        assert!(!persisted.is_empty());
        assert!(!persisted
            .windows(KEY_LEN)
            .any(|window| window == &first.0[..]));
    }

    #[test]
    fn sqlcipher_file_reopens_with_same_key_and_rejects_wrong_key() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("encrypted.sqlite3");
        let key = SecretKey::from_bytes([0x41; KEY_LEN]);

        {
            let connection =
                open_encrypted_connection(&path, &key).expect("create encrypted database");
            connection
                .execute("CREATE TABLE private_data(value TEXT NOT NULL)", [])
                .expect("create table");
            connection
                .execute("INSERT INTO private_data(value) VALUES('local-only')", [])
                .expect("insert data");
        }

        let file = fs::read(&path).expect("read encrypted database");
        assert!(!file.starts_with(b"SQLite format 3\0"));

        let reopened = open_encrypted_connection(&path, &key).expect("reopen with matching key");
        let value: String = reopened
            .query_row("SELECT value FROM private_data", [], |row| row.get(0))
            .expect("read encrypted value");
        assert_eq!(value, "local-only");
        drop(reopened);

        let wrong_key = SecretKey::from_bytes([0x42; KEY_LEN]);
        assert!(open_encrypted_connection(&path, &wrong_key).is_err());
    }
}
