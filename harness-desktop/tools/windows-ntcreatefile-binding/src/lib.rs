#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

// This isolated Windows integration spike exercises one handle-relative
// NtCreateFile open. It is not production code and does not claim a complete
// filesystem security boundary.

use std::ffi::c_void;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    NtCreateFile, NtQueryDirectoryFile, NTCREATEFILE_CREATE_DISPOSITION,
    NTCREATEFILE_CREATE_OPTIONS,
};
use windows_sys::Win32::Foundation::{HANDLE, NTSTATUS, UNICODE_STRING};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandleEx, FILE_ACCESS_RIGHTS, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_INFO_BY_HANDLE_CLASS, FILE_SHARE_MODE,
};
use windows_sys::Win32::System::IO::{IO_STATUS_BLOCK, PIO_APC_ROUTINE};

type NtCreateFileSignature = unsafe extern "system" fn(
    *mut HANDLE,
    FILE_ACCESS_RIGHTS,
    *const OBJECT_ATTRIBUTES,
    *mut IO_STATUS_BLOCK,
    *const i64,
    FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_MODE,
    NTCREATEFILE_CREATE_DISPOSITION,
    NTCREATEFILE_CREATE_OPTIONS,
    *const c_void,
    u32,
) -> NTSTATUS;

// A const assignment forces the compiler to verify every argument and return
// type against the exact pinned windows-sys API.
const _: NtCreateFileSignature = NtCreateFile;

type NtQueryDirectoryFileSignature = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    PIO_APC_ROUTINE,
    *const c_void,
    *mut IO_STATUS_BLOCK,
    *mut c_void,
    u32,
    i32,
    bool,
    *const UNICODE_STRING,
    bool,
) -> NTSTATUS;

// Compile-time verification against the pinned windows-sys 0.61.2 binding.
const _: NtQueryDirectoryFileSignature = NtQueryDirectoryFile;

type GetFileInformationByHandleExSignature =
    unsafe extern "system" fn(HANDLE, FILE_INFO_BY_HANDLE_CLASS, *mut c_void, u32) -> i32;

const _: GetFileInformationByHandleExSignature = GetFileInformationByHandleEx;

#[cfg(test)]
fn validate_windows_component(component: &str) -> Result<(), &'static str> {
    if component.is_empty() || component == "." || component == ".." {
        return Err("invalid path component");
    }
    if component.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '\0'
            )
    }) {
        return Err("component contains a forbidden Windows character");
    }
    if component.ends_with(' ') || component.ends_with('.') {
        return Err("component has a trailing space or dot");
    }
    if component.encode_utf16().count() > 255 {
        return Err("component exceeds the Windows component length limit");
    }

    let base = component.split('.').next().unwrap_or(component);
    let upper = base.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
        });
    if reserved {
        return Err("component uses a reserved Windows device name");
    }
    Ok(())
}

/// Owns the UTF-16 storage referenced by the native UNICODE_STRING descriptor.
/// The descriptor is created only while borrowing this owner, preventing the
/// backing allocation from being moved or dropped during the native call.
#[cfg(test)]
struct UnicodeName {
    buffer: Vec<u16>,
    byte_len: u16,
    maximum_len: u16,
}

#[cfg(test)]
impl UnicodeName {
    fn new(component: &str) -> Result<Self, &'static str> {
        validate_windows_component(component)?;

        let mut buffer: Vec<u16> = component.encode_utf16().collect();
        let byte_len = buffer.len().checked_mul(2).ok_or("component too long")?;
        let maximum_len = byte_len.checked_add(2).ok_or("component too long")?;
        let byte_len = u16::try_from(byte_len).map_err(|_| "component too long")?;
        let maximum_len = u16::try_from(maximum_len).map_err(|_| "component too long")?;
        buffer.push(0);
        Ok(Self {
            buffer,
            byte_len,
            maximum_len,
        })
    }

    fn with_native<R>(&self, call: impl FnOnce(&UNICODE_STRING) -> R) -> R {
        let descriptor = UNICODE_STRING {
            Length: self.byte_len,
            MaximumLength: self.maximum_len,
            Buffer: self.buffer.as_ptr() as *mut u16,
        };
        call(&descriptor)
    }
}

/// OBJ_CASE_INSENSITIVE: resolve this single component without case sensitivity.
/// No other OBJECT_ATTRIBUTES flags are enabled by this probe.
#[cfg(test)]
pub const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;

/// Builds OBJECT_ATTRIBUTES only for a validated single component and a caller-
/// supplied retained parent directory handle. The name storage and descriptor
/// remain alive for the entire callback; this helper does not perform I/O.
#[cfg(test)]
fn with_object_attributes<R>(
    parent: HANDLE,
    name: &UnicodeName,
    call: impl FnOnce(&OBJECT_ATTRIBUTES) -> R,
) -> Result<R, &'static str> {
    if parent.is_null() || parent == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err("parent directory handle is invalid");
    }

    name.with_native(|native_name| {
        let attributes = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent,
            ObjectName: native_name as *const UNICODE_STRING as *mut UNICODE_STRING,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: std::ptr::null_mut(),
            SecurityQualityOfService: std::ptr::null_mut(),
        };
        Ok(call(&attributes))
    })
}

/// Owns one valid Win32 HANDLE returned by a successful native open.
///
/// This wrapper is intentionally small: it does not decide whether an NTSTATUS
/// or IO_STATUS_BLOCK result is acceptable. Callers must validate both before
/// transferring ownership with `from_raw`.
pub struct OwnedHandle(std::ptr::NonNull<std::ffi::c_void>);

impl OwnedHandle {
    /// Takes ownership of a non-null handle. The caller must guarantee that
    /// the handle is valid, uniquely owned, and must be released with CloseHandle.
    ///
    /// # Safety
    /// Passing a borrowed, already-owned, pseudo, or otherwise invalid handle
    /// can cause resource corruption or undefined application behavior.
    pub unsafe fn from_raw(handle: HANDLE) -> Result<Self, &'static str> {
        if handle.is_null() || handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err("native API returned an invalid handle");
        }
        let handle = std::ptr::NonNull::new(handle).ok_or("native API returned a null handle")?;
        Ok(Self(handle))
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0.as_ptr()
    }

    /// Closes the owned handle and reports the Win32 close result.
    /// Consuming self prevents Drop from attempting a second close.
    pub fn close(self) -> Result<(), std::io::Error> {
        let this = std::mem::ManuallyDrop::new(self);
        // SAFETY: this owns the unique HANDLE and ManuallyDrop prevents a
        // second CloseHandle call after this explicit close attempt.
        let result = unsafe { windows_sys::Win32::Foundation::CloseHandle(this.0.as_ptr()) };
        if result == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Transfers the owned handle to the caller without closing it.
    pub fn into_raw(self) -> HANDLE {
        let this = std::mem::ManuallyDrop::new(self);
        this.0.as_ptr()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // CloseHandle failure cannot be recovered from in Drop. The owner
        // still makes exactly one release attempt and never retries a handle.
        unsafe {
            let _ = windows_sys::Win32::Foundation::CloseHandle(self.0.as_ptr());
        }
    }
}

/// Exact NTSTATUS policy for the future synchronous workspace open adapter.
///
/// NT_SUCCESS(status) accepts informational statuses as well as STATUS_SUCCESS.
/// This adapter deliberately accepts only STATUS_SUCCESS (0); callers must apply
/// this check independently to NtCreateFile's return value and IO_STATUS_BLOCK.Status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NtStatusRejected {
    pub actual: NTSTATUS,
}

pub fn validate_ntstatus(status: NTSTATUS) -> Result<(), NtStatusRejected> {
    if status == 0 {
        Ok(())
    } else {
        Err(NtStatusRejected { actual: status })
    }
}

/// Validates the synchronous native open result before a handle can be adopted.
/// Both the syscall status and IO_STATUS_BLOCK.Status must be exact STATUS_SUCCESS,
/// and Information must match the requested non-overwriting disposition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenResultRejected {
    CallStatus(NtStatusRejected),
    IoStatus(NtStatusRejected),
    Information(IoInformationMismatch),
}

pub fn validate_open_result(
    call_status: NTSTATUS,
    io_status: NTSTATUS,
    information: usize,
    disposition: WorkspaceDisposition,
) -> Result<(), OpenResultRejected> {
    validate_ntstatus(call_status).map_err(OpenResultRejected::CallStatus)?;
    validate_ntstatus(io_status).map_err(OpenResultRejected::IoStatus)?;
    validate_io_information(disposition, information).map_err(OpenResultRejected::Information)?;
    Ok(())
}

/// Reads the Status arm of IO_STATUS_BLOCK after a completed synchronous call.
/// The caller must guarantee the structure was initialized by the native API.
/// This helper does not make an uninitialized IO_STATUS_BLOCK safe to inspect.
///
/// # Safety
/// The block must point to a fully initialized IO_STATUS_BLOCK returned by a
/// completed native open call, with the Status union arm written by the API.
pub unsafe fn completed_io_status(block: &IO_STATUS_BLOCK) -> NTSTATUS {
    // SAFETY: upheld by the caller contract above.
    unsafe { block.Anonymous.Status }
}

/// The only native create dispositions permitted by the workspace adapter.
/// Keep this policy separate from the syscall until status/handle ownership is reviewed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceDisposition {
    OpenExisting,
    CreateNew,
}

pub const FILE_SUPERSEDED_INFORMATION: usize = 0;
pub const FILE_OPENED_INFORMATION: usize = 1;
pub const FILE_CREATED_INFORMATION: usize = 2;
pub const FILE_OVERWRITTEN_INFORMATION: usize = 3;
pub const FILE_EXISTS_INFORMATION: usize = 4;
pub const FILE_DOES_NOT_EXIST_INFORMATION: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IoInformationMismatch {
    pub expected: usize,
    pub actual: usize,
}

pub fn validate_io_information(
    disposition: WorkspaceDisposition,
    actual: usize,
) -> Result<(), IoInformationMismatch> {
    let expected = match disposition {
        WorkspaceDisposition::OpenExisting => FILE_OPENED_INFORMATION,
        WorkspaceDisposition::CreateNew => FILE_CREATED_INFORMATION,
    };

    if actual == expected {
        Ok(())
    } else {
        Err(IoInformationMismatch { expected, actual })
    }
}

#[cfg(test)]
const FILE_ID_BOTH_DIR_INFORMATION_CLASS: u32 = 37;
#[cfg(test)]
const FILE_ID_BOTH_FIXED_SIZE: usize = 104;
#[cfg(test)]
const MAX_DIRECTORY_BUFFER_BYTES: usize = 1024 * 1024;
#[cfg(test)]
const MAX_DIRECTORY_ENTRIES: usize = 10_000;
#[cfg(test)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
#[cfg(test)]
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;

#[cfg(test)]
#[derive(Debug, Clone, Eq, PartialEq)]
struct DirectoryRecord {
    file_id: i64,
    attributes: u32,
    name_utf16: Vec<u16>,
}

#[cfg(test)]
fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, &'static str> {
    let end = offset.checked_add(4).ok_or("field offset overflow")?;
    let field: [u8; 4] = bytes
        .get(offset..end)
        .ok_or("truncated directory record field")?
        .try_into()
        .map_err(|_| "invalid directory record field")?;
    Ok(u32::from_le_bytes(field))
}

#[cfg(test)]
fn read_i64_le(bytes: &[u8], offset: usize) -> Result<i64, &'static str> {
    let end = offset.checked_add(8).ok_or("field offset overflow")?;
    let field: [u8; 8] = bytes
        .get(offset..end)
        .ok_or("truncated directory record field")?
        .try_into()
        .map_err(|_| "invalid directory record field")?;
    Ok(i64::from_le_bytes(field))
}

/// Parses only the documented FILE_ID_BOTH_DIR_INFORMATION byte layout.
/// The input must be the exact initialized byte count returned in
/// IO_STATUS_BLOCK.Information. No native pointer casts or alignment assumptions
/// are made. Names remain UTF-16 so malformed surrogate sequences are not lost.
#[cfg(test)]
fn parse_file_id_both_directory_buffer(bytes: &[u8]) -> Result<Vec<DirectoryRecord>, &'static str> {
    if bytes.is_empty() || bytes.len() > MAX_DIRECTORY_BUFFER_BYTES {
        return Err("directory buffer has an invalid length");
    }

    let mut records = Vec::new();
    let mut cursor = 0usize;

    loop {
        if records.len() >= MAX_DIRECTORY_ENTRIES {
            return Err("directory entry count exceeds the configured limit");
        }
        let remaining = bytes
            .get(cursor..)
            .ok_or("directory record offset is outside the buffer")?;
        if remaining.len() < FILE_ID_BOTH_FIXED_SIZE {
            return Err("truncated fixed directory record");
        }

        let next_offset = read_u32_le(remaining, 0)? as usize;
        let attributes = read_u32_le(remaining, 56)?;
        let name_length = read_u32_le(remaining, 60)? as usize;
        let file_id = read_i64_le(remaining, 96)?;

        if name_length == 0 || !name_length.is_multiple_of(2) {
            return Err("directory entry name has an invalid UTF-16 byte length");
        }

        let record_length = if next_offset == 0 {
            remaining.len()
        } else {
            if next_offset < FILE_ID_BOTH_FIXED_SIZE
                || !next_offset.is_multiple_of(8)
                || next_offset > remaining.len()
            {
                return Err("directory entry has an invalid next-entry offset");
            }
            next_offset
        };

        let name_end = FILE_ID_BOTH_FIXED_SIZE
            .checked_add(name_length)
            .ok_or("directory name length overflow")?;
        if name_end > record_length {
            return Err("directory entry name extends beyond its record");
        }

        let name_bytes = &remaining[FILE_ID_BOTH_FIXED_SIZE..name_end];
        let (name_pairs, remainder) = name_bytes.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("directory entry name has an incomplete UTF-16 code unit");
        }
        let name_utf16 = name_pairs
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        if name_utf16.contains(&0) {
            return Err("directory entry name contains a NUL code unit");
        }

        let is_dot_entry = name_utf16 == [b'.' as u16] || name_utf16 == [b'.' as u16, b'.' as u16];
        if !is_dot_entry {
            records.push(DirectoryRecord {
                file_id,
                attributes,
                name_utf16,
            });
        }

        if next_offset == 0 {
            break;
        }
        cursor = cursor
            .checked_add(next_offset)
            .ok_or("directory record offset overflow")?;
    }

    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TAG_INFO;

    const STATUS_NO_MORE_FILES: NTSTATUS = 0x8000_0006u32 as i32;
    const STATUS_BUFFER_OVERFLOW: NTSTATUS = 0x8000_0005u32 as i32;
    const INITIAL_DIRECTORY_BUFFER_BYTES: usize = 4 * 1024;

    fn enumerate_directory_native(handle: HANDLE) -> Result<Vec<DirectoryRecord>, String> {
        let mut capacity = INITIAL_DIRECTORY_BUFFER_BYTES;
        let mut records = Vec::new();
        let mut restart_scan = true;

        loop {
            if capacity > MAX_DIRECTORY_BUFFER_BYTES {
                return Err("directory enumeration exceeded the buffer limit".to_owned());
            }
            // Vec<u64> guarantees the 8-byte alignment required by the native
            // FILE_ID_BOTH_DIR_INFORMATION record layout.
            let words = capacity.div_ceil(size_of::<u64>());
            let mut storage = vec![0u64; words];
            let buffer_bytes = words * size_of::<u64>();
            let mut io_status = IO_STATUS_BLOCK {
                Anonymous: windows_sys::Win32::System::IO::IO_STATUS_BLOCK_0 { Status: 0 },
                Information: 0,
            };

            // SAFETY: handle is an open directory handle; storage is writable,
            // 8-byte aligned, and remains alive for the synchronous call.
            // IO_STATUS_BLOCK is initialized and no event/APC is requested.
            let status = unsafe {
                NtQueryDirectoryFile(
                    handle,
                    std::ptr::null_mut(),
                    None,
                    std::ptr::null(),
                    &mut io_status,
                    storage.as_mut_ptr().cast::<c_void>(),
                    u32::try_from(buffer_bytes)
                        .map_err(|_| "directory buffer exceeds ULONG".to_owned())?,
                    FILE_ID_BOTH_DIR_INFORMATION_CLASS as i32,
                    false,
                    std::ptr::null(),
                    restart_scan,
                )
            };

            if status == STATUS_NO_MORE_FILES {
                // A terminal status must not smuggle back an unparsed buffer.
                if io_status.Information != 0 {
                    return Err("STATUS_NO_MORE_FILES returned unexpected data".to_owned());
                }
                // SAFETY: NtQueryDirectoryFile completed and wrote the status arm.
                let io_status_code = unsafe { completed_io_status(&io_status) };
                if io_status_code != STATUS_NO_MORE_FILES {
                    return Err(format!(
                        "directory terminal IO status mismatch: {io_status_code:#x}"
                    ));
                }
                return Ok(records);
            }

            if status == STATUS_BUFFER_OVERFLOW {
                // The API may have returned a partial first record. Never parse it.
                return Err("directory query returned a partial record".to_owned());
            }
            if status != 0 {
                return Err(format!("NtQueryDirectoryFile failed: {status:#x}"));
            }

            // SAFETY: the synchronous call completed and initialized IO_STATUS_BLOCK.
            let io_status_code = unsafe { completed_io_status(&io_status) };
            if io_status_code != 0 {
                return Err(format!("directory IO status failed: {io_status_code:#x}"));
            }
            let returned = io_status.Information;
            if returned > buffer_bytes {
                return Err("directory query returned an oversized byte count".to_owned());
            }
            if returned == 0 {
                if capacity == MAX_DIRECTORY_BUFFER_BYTES {
                    return Err(
                        "directory query returned no complete entry at maximum buffer size"
                            .to_owned(),
                    );
                }
                capacity = capacity
                    .checked_mul(2)
                    .ok_or_else(|| "directory buffer size overflow".to_owned())?
                    .min(MAX_DIRECTORY_BUFFER_BYTES);
                // On an initial call Windows treats RestartScan as TRUE. On a
                // subsequent empty successful call, preserve enumeration state.
                restart_scan = false;
                continue;
            }

            let bytes =
                unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), returned) };
            let mut batch = parse_file_id_both_directory_buffer(bytes).map_err(str::to_owned)?;
            if records.len().saturating_add(batch.len()) > MAX_DIRECTORY_ENTRIES {
                return Err("directory entry count exceeds the configured limit".to_owned());
            }
            records.append(&mut batch);
            restart_scan = false;
        }
    }

    #[test]
    fn live_ntquerydirectoryfile_handles_empty_directories_and_multiple_batches() {
        let empty_directory = tempfile::tempdir().unwrap();
        let empty_handle = open_test_directory(empty_directory.path()).unwrap();
        let empty_entries = enumerate_directory_native(empty_handle.as_raw()).unwrap();
        assert!(empty_entries.is_empty());
        empty_handle.close().unwrap();

        let directory = tempfile::tempdir().unwrap();
        for index in 0..300 {
            let name = format!("entry-{index:04}-with-a-longer-name.txt");
            fs::write(directory.path().join(name), b"x").unwrap();
        }

        let root = open_test_directory(directory.path()).unwrap();
        let entries = enumerate_directory_native(root.as_raw()).unwrap();
        assert_eq!(entries.len(), 300);
        let unique_names = entries
            .iter()
            .map(|entry| entry.name_utf16.as_slice())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique_names.len(), 300);
        root.close().unwrap();
    }

    #[test]
    fn live_enumeration_reports_junction_and_reopen_rejects_it() {
        use std::process::Command;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("outside");
        let junction = directory.path().join("junction");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("sentinel.txt"), b"outside").unwrap();

        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("cmd.exe must be available on the Windows runner");
        assert!(
            output.status.success(),
            "failed to create enumeration junction: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let root = open_test_directory(directory.path()).unwrap();
        let entries = enumerate_directory_native(root.as_raw()).unwrap();
        let junction_entry = entries
            .iter()
            .find(|entry| entry.name_utf16 == "junction".encode_utf16().collect::<Vec<_>>())
            .expect("junction must be present in native directory enumeration");

        assert_ne!(
            junction_entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT,
            0,
            "native enumeration must preserve the reparse-point attribute"
        );
        assert!(
            open_directory_component_native(root.as_raw(), "junction").is_err(),
            "reopening an enumerated junction must fail closed"
        );
        root.close().unwrap();
    }

    fn open_test_directory(path: &Path) -> Result<OwnedHandle, String> {
        let mut name: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
        // SAFETY: name is NUL-terminated and remains alive for CreateFileW.
        let raw = unsafe {
            CreateFileW(
                name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        if raw.is_null() || raw == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(format!(
                "CreateFileW directory open failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: CreateFileW returned a fresh, uniquely owned HANDLE.
        unsafe { OwnedHandle::from_raw(raw) }.map_err(str::to_owned)
    }

    #[test]
    fn live_ntquerydirectoryfile_enumerates_and_reopens_entries_by_retained_handle() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("alpha.txt"), b"a").unwrap();
        std::fs::write(directory.path().join("beta.txt"), b"b").unwrap();
        std::fs::create_dir(directory.path().join("nested")).unwrap();

        let root = open_test_directory(directory.path()).unwrap();
        let entries = enumerate_directory_native(root.as_raw())
            .expect("NtQueryDirectoryFile should enumerate the test directory");
        let names = entries
            .iter()
            .map(|entry| String::from_utf16(&entry.name_utf16).unwrap())
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(
            names,
            ["alpha.txt", "beta.txt", "nested"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );

        for entry in &entries {
            let name = String::from_utf16(&entry.name_utf16).unwrap();
            validate_windows_component(&name)
                .expect("enumerated name must be one valid Windows component");
            if entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                let child = open_directory_component_native(root.as_raw(), &name)
                    .expect("enumerated directory must reopen relative to retained root");
                child.close().expect("child directory handle must close");
            } else {
                let child = open_regular_file_native(root.as_raw(), &name)
                    .expect("enumerated file must reopen relative to retained root");
                child.close().expect("child file handle must close");
            }
        }
        root.close().expect("root directory handle must close");
    }
    fn directory_record(name: &str, next_offset: u32, file_id: i64, attributes: u32) -> Vec<u8> {
        let name: Vec<u16> = name.encode_utf16().collect();
        let name_bytes = name.len() * 2;
        let record_len = (FILE_ID_BOTH_FIXED_SIZE + name_bytes + 7) & !7;
        let mut bytes = vec![0u8; record_len];
        bytes[0..4].copy_from_slice(&next_offset.to_le_bytes());
        bytes[56..60].copy_from_slice(&attributes.to_le_bytes());
        bytes[60..64].copy_from_slice(&(name_bytes as u32).to_le_bytes());
        bytes[96..104].copy_from_slice(&file_id.to_le_bytes());
        for (index, unit) in name.iter().enumerate() {
            let offset = FILE_ID_BOTH_FIXED_SIZE + index * 2;
            bytes[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn directory_record_class_matches_file_id_both_information_class() {
        assert_eq!(FILE_ID_BOTH_DIR_INFORMATION_CLASS, 37);
    }

    #[test]
    fn skips_dot_entries_and_rejects_embedded_nul_names() {
        let dot = directory_record(".", 0, 1, FILE_ATTRIBUTE_DIRECTORY);
        assert!(parse_file_id_both_directory_buffer(&dot)
            .unwrap()
            .is_empty());

        let mut nul = directory_record("x", 0, 1, 0);
        nul[FILE_ID_BOTH_FIXED_SIZE..FILE_ID_BOTH_FIXED_SIZE + 2]
            .copy_from_slice(&0u16.to_le_bytes());
        assert!(parse_file_id_both_directory_buffer(&nul).is_err());
    }

    #[test]
    fn parses_file_id_both_directory_record_without_alignment_assumptions() {
        let bytes = directory_record("данные.txt", 0, 0x1234, FILE_ATTRIBUTE_DIRECTORY);
        let parsed = parse_file_id_both_directory_buffer(&bytes).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            parsed[0].name_utf16,
            "данные.txt".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(parsed[0].file_id, 0x1234);
        assert_eq!(parsed[0].attributes, FILE_ATTRIBUTE_DIRECTORY);
    }

    #[test]
    fn parses_multiple_directory_records_using_next_entry_offsets() {
        let mut first = directory_record("one.txt", 0, 1, 0);
        let first_len = first.len() as u32;
        first[0..4].copy_from_slice(&first_len.to_le_bytes());
        let second = directory_record("two.txt", 0, 2, FILE_ATTRIBUTE_REPARSE_POINT);
        first.extend_from_slice(&second);
        let parsed = parse_file_id_both_directory_buffer(&first).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].name_utf16,
            "one.txt".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(
            parsed[1].name_utf16,
            "two.txt".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(
            parsed[1].attributes & FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_REPARSE_POINT
        );
    }

    #[test]
    fn rejects_malformed_directory_record_offsets_and_lengths() {
        let mut bad_offset = directory_record("x", 0, 1, 0);
        bad_offset[0..4].copy_from_slice(&7u32.to_le_bytes());
        assert!(parse_file_id_both_directory_buffer(&bad_offset).is_err());

        let mut odd_name_length = directory_record("x", 0, 1, 0);
        odd_name_length[60..64].copy_from_slice(&3u32.to_le_bytes());
        assert!(parse_file_id_both_directory_buffer(&odd_name_length).is_err());

        let mut oversized_name = directory_record("x", 0, 1, 0);
        oversized_name[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_file_id_both_directory_buffer(&oversized_name).is_err());

        assert!(parse_file_id_both_directory_buffer(&[]).is_err());
    }

    use std::fs;
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
    };

    const FILE_ATTRIBUTE_DIRECTORY_VALUE: u32 = 0x0000_0010;
    const FILE_ATTRIBUTE_REPARSE_POINT_VALUE: u32 = 0x0000_0400;
    const FILE_FLAG_BACKUP_SEMANTICS_VALUE: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT_VALUE: u32 = 0x0020_0000;
    const FILE_OPEN_VALUE: u32 = 0x0000_0001;
    const FILE_CREATE_VALUE: u32 = 0x0000_0002;
    const FILE_NON_DIRECTORY_FILE_VALUE: u32 = 0x0000_0040;
    const FILE_DIRECTORY_FILE_VALUE: u32 = 0x0000_0001;
    const FILE_SYNCHRONOUS_IO_NONALERT_VALUE: u32 = 0x0000_0020;
    const FILE_OPEN_REPARSE_POINT_VALUE_NT: u32 = 0x0020_0000;
    const SYNCHRONIZE_VALUE: u32 = 0x0010_0000;
    const FILE_INFO_BY_HANDLE_CLASS_ATTRIBUTE_TAG: i32 = 9;

    fn is_reparse_point(info: &FILE_ATTRIBUTE_TAG_INFO) -> bool {
        info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0
    }

    fn open_configured_root_from_volume(path: &Path) -> Result<OwnedHandle, String> {
        let mut components = path.components();
        let drive = match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) => letter,
                _ => return Err("workspace root must use a local drive path".to_owned()),
            },
            _ => return Err("workspace root must be an absolute drive path".to_owned()),
        };
        if !matches!(components.next(), Some(Component::RootDir)) {
            return Err("workspace root must include a drive-root separator".to_owned());
        }

        let mut volume_root = vec![drive as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: volume_root is a NUL-terminated drive-root path and remains
        // alive for the synchronous CreateFileW call.
        let raw_root = unsafe {
            CreateFileW(
                volume_root.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        if raw_root.is_null() || raw_root == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(format!(
                "opening volume root failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: CreateFileW returned a fresh, uniquely owned handle.
        let mut current = unsafe { OwnedHandle::from_raw(raw_root) }.map_err(str::to_owned)?;
        let root_info = query_attribute_tag(current.as_raw())?;
        if is_reparse_point(&root_info)
            || root_info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE == 0
        {
            return Err("volume root is not a plain directory".to_owned());
        }

        for component in components {
            let name = match component {
                Component::Normal(name) => name
                    .to_str()
                    .ok_or_else(|| "workspace root contains a non-Unicode component".to_owned())?,
                _ => return Err("workspace root contains an unsupported path component".to_owned()),
            };
            current = open_directory_component_native(current.as_raw(), name)?;
        }
        Ok(current)
    }

    fn query_attribute_tag(handle: HANDLE) -> Result<FILE_ATTRIBUTE_TAG_INFO, String> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: 0,
            ReparseTag: 0,
        };
        // SAFETY: info is writable and its exact ABI layout is asserted above.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_INFO_BY_HANDLE_CLASS_ATTRIBUTE_TAG,
                &mut info as *mut FILE_ATTRIBUTE_TAG_INFO as *mut c_void,
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(format!(
                "GetFileInformationByHandleEx failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(info)
    }

    fn open_regular_file_native(parent: HANDLE, component: &str) -> Result<OwnedHandle, String> {
        let handle = open_one_component_native(
            parent,
            component,
            false,
            WorkspaceDisposition::OpenExisting,
        )?;
        let info = query_attribute_tag(handle.as_raw())?;
        if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
            return Err("workspace entry is a reparse point".to_owned());
        }
        Ok(handle)
    }

    fn open_directory_component_native(
        parent: HANDLE,
        component: &str,
    ) -> Result<OwnedHandle, String> {
        let handle =
            open_one_component_native(parent, component, true, WorkspaceDisposition::OpenExisting)?;
        let info = query_attribute_tag(handle.as_raw())?;
        if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
            return Err("workspace directory is a reparse point".to_owned());
        }
        if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE == 0 {
            return Err("workspace entry is not a directory".to_owned());
        }
        Ok(handle)
    }

    const MAX_TEST_WRITE_BYTES: usize = 100_000;
    const MAX_TEST_READ_BYTES: usize = 100_000;

    fn read_all_bounded_native(handle: HANDLE) -> Result<Vec<u8>, String> {
        let mut output = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            let remaining_with_sentinel = MAX_TEST_READ_BYTES
                .saturating_add(1)
                .saturating_sub(output.len());
            if remaining_with_sentinel == 0 {
                return Err("read exceeds the configured test limit".to_owned());
            }
            let request = u32::try_from(remaining_with_sentinel.min(buffer.len()))
                .map_err(|_| "read request exceeds the Win32 length limit".to_owned())?;
            let mut read = 0u32;

            // SAFETY: buffer is writable for request bytes and the synchronous
            // handle was opened for FILE_READ_DATA; OVERLAPPED is unused.
            let ok = unsafe {
                ReadFile(
                    handle,
                    buffer.as_mut_ptr(),
                    request,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(format!(
                    "ReadFile failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if read > request {
                return Err("ReadFile returned an invalid byte count".to_owned());
            }
            if read == 0 {
                break;
            }
            output.extend_from_slice(&buffer[..read as usize]);
            if output.len() > MAX_TEST_READ_BYTES {
                return Err("read exceeds the configured test limit".to_owned());
            }
        }
        Ok(output)
    }

    fn read_text_bounded_native(handle: HANDLE) -> Result<String, String> {
        String::from_utf8(read_all_bounded_native(handle)?)
            .map_err(|_| "workspace file is not valid UTF-8".to_owned())
    }

    fn write_all_bounded_native(handle: HANDLE, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > MAX_TEST_WRITE_BYTES {
            return Err("write exceeds the configured test limit".to_owned());
        }

        let mut offset = 0usize;
        while offset < bytes.len() {
            let remaining = &bytes[offset..];
            let request = u32::try_from(remaining.len())
                .map_err(|_| "write request exceeds the Win32 length limit".to_owned())?;
            let mut written = 0u32;

            // SAFETY: the input slice remains valid for this synchronous call;
            // the output count points to a writable u32 and no OVERLAPPED is used.
            let ok = unsafe {
                WriteFile(
                    handle,
                    remaining.as_ptr(),
                    request,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(format!(
                    "WriteFile failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if written == 0 || written > request {
                return Err("WriteFile returned an invalid byte count".to_owned());
            }
            offset = offset
                .checked_add(written as usize)
                .ok_or_else(|| "write offset overflow".to_owned())?;
        }
        Ok(())
    }

    fn create_new_file_native(parent: HANDLE, component: &str) -> Result<OwnedHandle, String> {
        let handle =
            open_one_component_native(parent, component, false, WorkspaceDisposition::CreateNew)?;
        let info = query_attribute_tag(handle.as_raw())?;
        if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
            return Err("new workspace file unexpectedly resolved to a reparse point".to_owned());
        }
        if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE != 0 {
            return Err("new workspace file is unexpectedly a directory".to_owned());
        }
        Ok(handle)
    }

    fn open_one_component_native(
        parent: HANDLE,
        component: &str,
        directory: bool,
        disposition: WorkspaceDisposition,
    ) -> Result<OwnedHandle, String> {
        let name = UnicodeName::new(component).map_err(str::to_owned)?;
        with_object_attributes(parent, &name, |attributes| {
            let mut raw_handle: HANDLE = std::ptr::null_mut();
            let mut io_status = IO_STATUS_BLOCK {
                Anonymous: windows_sys::Win32::System::IO::IO_STATUS_BLOCK_0 { Status: 0 },
                Information: 0,
            };
            let data_access = match disposition {
                WorkspaceDisposition::OpenExisting => FILE_READ_DATA,
                WorkspaceDisposition::CreateNew => FILE_WRITE_DATA,
            };
            let desired_access = data_access | FILE_READ_ATTRIBUTES | SYNCHRONIZE_VALUE;
            let share_access = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            let object_kind = if directory {
                FILE_DIRECTORY_FILE_VALUE
            } else {
                FILE_NON_DIRECTORY_FILE_VALUE
            };
            let create_options =
                object_kind | FILE_SYNCHRONOUS_IO_NONALERT_VALUE | FILE_OPEN_REPARSE_POINT_VALUE_NT;

            // SAFETY: all pointers remain valid for the duration of this
            // synchronous call; the object name contains exactly one validated
            // component and RootDirectory is a retained directory handle.
            let call_status = unsafe {
                NtCreateFile(
                    &mut raw_handle,
                    desired_access,
                    attributes,
                    &mut io_status,
                    std::ptr::null(),
                    0,
                    share_access,
                    match disposition {
                        WorkspaceDisposition::OpenExisting => FILE_OPEN_VALUE,
                        WorkspaceDisposition::CreateNew => FILE_CREATE_VALUE,
                    },
                    create_options,
                    std::ptr::null(),
                    0,
                )
            };

            if call_status != 0 {
                if !raw_handle.is_null()
                    && raw_handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
                {
                    // SAFETY: the native API returned this handle to this call.
                    unsafe {
                        let _ = windows_sys::Win32::Foundation::CloseHandle(raw_handle);
                    }
                }
                return Err(format!(
                    "NtCreateFile returned NTSTATUS {call_status:#010x}"
                ));
            }

            // SAFETY: NtCreateFile completed synchronously and initialized the
            // Status arm of IO_STATUS_BLOCK before returning STATUS_SUCCESS.
            let io_status_code = unsafe { completed_io_status(&io_status) };
            if let Err(error) = validate_open_result(
                call_status,
                io_status_code,
                io_status.Information,
                disposition,
            ) {
                if !raw_handle.is_null()
                    && raw_handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
                {
                    // SAFETY: the native API returned this handle to this call.
                    unsafe {
                        let _ = windows_sys::Win32::Foundation::CloseHandle(raw_handle);
                    }
                }
                return Err(format!("NtCreateFile result rejected: {error:?}"));
            }

            // SAFETY: result validation succeeded; the returned handle is
            // uniquely owned by this function and CloseHandle-compatible.
            unsafe { OwnedHandle::from_raw(raw_handle).map_err(str::to_owned) }
        })
        .map_err(str::to_owned)?
    }

    #[test]
    fn native_open_is_relative_to_retained_parent_and_returns_closehandle_owned_handle() {
        let directory = tempfile::tempdir().unwrap();
        let file_path = directory.path().join("ordinary.txt");
        fs::write(&file_path, b"native-open-probe").unwrap();

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();

        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3, // OPEN_EXISTING
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );

        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();
        let root_info = query_attribute_tag(root.as_raw()).unwrap();
        assert_ne!(
            root_info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE,
            0,
            "workspace root is not a directory"
        );
        assert_eq!(
            root_info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE,
            0,
            "workspace root is a reparse point"
        );

        let opened = open_regular_file_native(root.as_raw(), "ordinary.txt").unwrap();
        opened
            .close()
            .expect("NtCreateFile handle must close through CloseHandle");
        root.close()
            .expect("root directory handle must close through CloseHandle");
    }

    #[test]
    fn native_bounded_read_accepts_limit_and_rejects_one_byte_over() {
        let directory = tempfile::tempdir().unwrap();
        let exact_path = directory.path().join("exact.bin");
        let oversized_path = directory.path().join("oversized.bin");
        let invalid_utf8_path = directory.path().join("invalid-utf8.bin");
        fs::write(&exact_path, vec![b'a'; MAX_TEST_READ_BYTES]).unwrap();
        fs::write(&oversized_path, vec![b'b'; MAX_TEST_READ_BYTES + 1]).unwrap();
        fs::write(&invalid_utf8_path, [0xff, 0xfe]).unwrap();

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .encode_wide()
            .chain(once(0))
            .collect();
        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();

        let exact = open_regular_file_native(root.as_raw(), "exact.bin").unwrap();
        assert_eq!(
            read_all_bounded_native(exact.as_raw()).unwrap().len(),
            MAX_TEST_READ_BYTES
        );
        exact.close().expect("exact-limit file handle must close");

        let oversized = open_regular_file_native(root.as_raw(), "oversized.bin").unwrap();
        assert!(read_all_bounded_native(oversized.as_raw()).is_err());
        oversized.close().expect("oversized file handle must close");

        let invalid_utf8 = open_regular_file_native(root.as_raw(), "invalid-utf8.bin").unwrap();
        assert!(read_text_bounded_native(invalid_utf8.as_raw()).is_err());
        invalid_utf8
            .close()
            .expect("invalid UTF-8 file handle must close");
        root.close().expect("root directory handle must close");
    }

    #[test]
    fn native_open_rejects_a_file_symlink_before_returning_it_to_the_caller() {
        use std::os::windows::fs::symlink_file;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.txt");
        let link = directory.path().join("link.txt");
        fs::write(&target, b"target-data").unwrap();

        if let Err(error) = symlink_file(&target, &link) {
            if error.raw_os_error() == Some(1314) {
                eprintln!("skipping symlink test: symbolic-link privilege is unavailable");
                return;
            }
            panic!("failed to create file symlink: {error}");
        }

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();

        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );

        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();
        let result = open_regular_file_native(root.as_raw(), "link.txt");
        assert!(
            result.is_err(),
            "a file symlink must not be returned as a regular workspace file"
        );
    }

    #[test]
    fn configured_root_bootstrap_rejects_unc_device_and_relative_paths() {
        for value in [
            r"\\server\share\workspace",
            r"\\?\C:\workspace",
            r"\\.\PhysicalDrive0",
            r"relative\workspace",
        ] {
            assert!(
                open_configured_root_from_volume(Path::new(value)).is_err(),
                "accepted unsupported configured root {value:?}"
            );
        }
    }

    #[test]
    fn configured_root_bootstrap_rejects_junction_in_any_ancestor_component() {
        use std::process::Command;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("outside");
        let parent = directory.path().join("parent");
        let junction = parent.join("redirect");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(target.join("sentinel.txt"), b"outside").unwrap();

        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("cmd.exe must be available on the Windows runner");
        assert!(
            output.status.success(),
            "failed to create root-ancestor junction: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let configured_root = junction.join("nested");
        let result = open_configured_root_from_volume(&configured_root);
        assert!(
            result.is_err(),
            "root bootstrap must reject a junction in the configured path"
        );
    }

    #[test]
    fn native_open_rejects_a_directory_junction_without_following_it() {
        use std::process::Command;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target");
        let junction = directory.path().join("junction");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("inside.txt"), b"junction-target").unwrap();

        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("cmd.exe must be available on the Windows runner");
        assert!(
            output.status.success(),
            "failed to create junction: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();

        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );

        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();
        let result = open_directory_component_native(root.as_raw(), "junction");
        assert!(
            result.is_err(),
            "a directory junction must never be returned as a workspace directory"
        );
        root.close()
            .expect("root directory handle must close through CloseHandle");
    }

    #[test]
    fn native_open_rejects_a_junction_as_an_intermediate_directory_component() {
        use std::process::Command;

        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("nested");
        let target = directory.path().join("target");
        let junction = nested.join("redirect");
        fs::create_dir(&nested).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("secret.txt"), b"outside-workspace").unwrap();

        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("cmd.exe must be available on the Windows runner");
        assert!(
            output.status.success(),
            "failed to create nested junction: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();
        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();
        let nested_handle = open_directory_component_native(root.as_raw(), "nested").unwrap();
        let result = open_directory_component_native(nested_handle.as_raw(), "redirect");
        assert!(
            result.is_err(),
            "an intermediate junction must be rejected before traversing its target"
        );
        nested_handle
            .close()
            .expect("nested directory handle must close");
        root.close().expect("root directory handle must close");
    }

    #[test]
    fn reparse_attribute_rejects_unknown_reparse_tags() {
        let info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: FILE_ATTRIBUTE_REPARSE_POINT_VALUE,
            ReparseTag: 0xA000_1234,
        };
        assert!(is_reparse_point(&info));
    }

    #[test]
    fn ordinary_attribute_does_not_mark_entry_as_reparse_point() {
        let info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: FILE_ATTRIBUTE_DIRECTORY_VALUE,
            ReparseTag: 0,
        };
        assert!(!is_reparse_point(&info));
    }

    #[test]
    fn bounded_write_rejects_oversized_input_before_native_io() {
        let oversized = vec![0u8; MAX_TEST_WRITE_BYTES + 1];
        assert!(write_all_bounded_native(std::ptr::null_mut(), &oversized).is_err());
    }

    #[test]
    fn bounded_write_treats_empty_input_as_a_no_op() {
        assert!(write_all_bounded_native(std::ptr::null_mut(), &[]).is_ok());
    }

    #[test]
    fn native_create_new_is_exclusive_and_does_not_overwrite_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let existing = directory.path().join("existing.txt");
        fs::write(&existing, b"preserve-me").unwrap();

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();
        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();

        assert!(
            create_new_file_native(root.as_raw(), "existing.txt").is_err(),
            "FILE_CREATE must reject an existing file"
        );
        assert_eq!(fs::read(&existing).unwrap(), b"preserve-me");

        let created = create_new_file_native(root.as_raw(), "created.txt").unwrap();
        write_all_bounded_native(created.as_raw(), b"bounded-write-check")
            .expect("newly created handle must support bounded writes");
        created.close().expect("new file handle must close");
        assert_eq!(
            fs::read(directory.path().join("created.txt")).unwrap(),
            b"bounded-write-check"
        );
        root.close().expect("root directory handle must close");
    }

    #[test]
    fn retained_directory_handle_is_not_redirected_by_rename_and_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("nested");
        let moved = directory.path().join("moved");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("original.txt"), b"original").unwrap();

        let mut root_name: Vec<u16> = directory
            .path()
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(once(0))
            .collect();
        // SAFETY: root_name is NUL-terminated and remains alive during CreateFileW.
        let root_raw = unsafe {
            CreateFileW(
                root_name.as_mut_ptr(),
                FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                3,
                FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
                std::ptr::null_mut(),
            )
        };
        assert!(
            !root_raw.is_null() && root_raw != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            "CreateFileW root open failed: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: CreateFileW returned a fresh, uniquely owned root handle.
        let root = unsafe { OwnedHandle::from_raw(root_raw) }.unwrap();
        let retained = open_directory_component_native(root.as_raw(), "nested").unwrap();

        fs::rename(&nested, &moved).expect("open directory must be renameable with delete sharing");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("replacement.txt"), b"replacement").unwrap();

        let original = open_regular_file_native(retained.as_raw(), "original.txt")
            .expect("retained HANDLE must continue to reference the renamed original directory");
        original.close().expect("original file handle must close");
        assert!(
            open_regular_file_native(retained.as_raw(), "replacement.txt").is_err(),
            "retained HANDLE must not be redirected to a replacement at the old path"
        );

        retained
            .close()
            .expect("retained directory handle must close");
        root.close().expect("root directory handle must close");
    }

    #[test]
    fn owned_handle_rejects_null_and_invalid_without_claiming_ownership() {
        let null_result = unsafe { OwnedHandle::from_raw(std::ptr::null_mut()) };
        assert!(null_result.is_err());
        let invalid_result =
            unsafe { OwnedHandle::from_raw(windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE) };
        assert!(invalid_result.is_err());
    }

    #[test]
    fn object_attributes_are_rooted_at_retained_parent_and_borrow_name_storage() {
        let name = UnicodeName::new("child.txt").unwrap();
        let parent = 0x1234usize as HANDLE;
        with_object_attributes(parent, &name, |attributes| {
            assert_eq!(attributes.Length as usize, size_of::<OBJECT_ATTRIBUTES>());
            assert_eq!(attributes.RootDirectory, parent);
            assert_eq!(attributes.Attributes, OBJ_CASE_INSENSITIVE);
            assert!(attributes.SecurityDescriptor.is_null());
            assert!(attributes.SecurityQualityOfService.is_null());
            let native_name = unsafe { &*attributes.ObjectName };
            assert_eq!(
                native_name.Length as usize,
                "child.txt".encode_utf16().count() * 2
            );
            assert_eq!(unsafe { *native_name.Buffer.add(0) }, b'c' as u16);
        })
        .unwrap();
    }

    #[test]
    fn object_attributes_reject_null_and_invalid_parent_handles() {
        let name = UnicodeName::new("child.txt").unwrap();
        assert!(with_object_attributes(std::ptr::null_mut(), &name, |_| ()).is_err());
        assert!(with_object_attributes(
            windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            &name,
            |_| (),
        )
        .is_err());
    }

    #[test]
    fn unicode_name_descriptor_uses_utf16_byte_lengths_and_owned_storage() {
        let name = UnicodeName::new("отчёт.txt").unwrap();
        name.with_native(|native| {
            assert_eq!(
                native.Length as usize,
                "отчёт.txt".encode_utf16().count() * 2
            );
            assert_eq!(native.MaximumLength as usize, name.buffer.len() * 2);
            assert_eq!(name.buffer.last(), Some(&0));
            assert_eq!(unsafe { *native.Buffer.add(name.buffer.len() - 1) }, 0);
        });
    }

    #[test]
    fn unicode_name_rejects_empty_traversal_and_separators() {
        for value in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert!(UnicodeName::new(value).is_err(), "accepted {value:?}");
        }
    }

    #[test]
    fn windows_component_policy_rejects_ads_reserved_names_and_invalid_suffixes() {
        for value in [
            "file:stream",
            "CON",
            "con.txt",
            "NUL",
            "COM1.log",
            "LPT9",
            "trailing.",
            "trailing ",
            "bad?",
            "bad*",
            "bad|name",
        ] {
            assert!(UnicodeName::new(value).is_err(), "accepted {value:?}");
        }
        assert!(UnicodeName::new("ordinary-file_01.txt").is_ok());
        assert!(UnicodeName::new("данные.txt").is_ok());
    }

    #[test]
    fn windows_component_policy_rejects_components_over_255_utf16_units() {
        let oversized = "x".repeat(256);
        assert!(UnicodeName::new(&oversized).is_err());
    }

    #[test]
    fn unicode_name_rejects_lengths_that_do_not_fit_native_descriptor() {
        let oversized = "x".repeat(32_768);
        assert!(UnicodeName::new(&oversized).is_err());
    }

    #[test]
    fn accepts_only_status_success_for_native_open_results() {
        assert_eq!(validate_ntstatus(0), Ok(()));
        // Informational success under NT_SUCCESS is intentionally rejected.
        assert_eq!(validate_ntstatus(1), Err(NtStatusRejected { actual: 1 }));
        // Warning and error values are also rejected without reinterpretation.
        for status in [
            i32::from_ne_bytes(0x8000_0005u32.to_ne_bytes()),
            i32::from_ne_bytes(0xC000_000Fu32.to_ne_bytes()),
        ] {
            assert_eq!(
                validate_ntstatus(status),
                Err(NtStatusRejected { actual: status })
            );
        }
    }

    #[test]
    fn accepts_only_the_exact_information_for_each_disposition() {
        assert_eq!(
            validate_io_information(WorkspaceDisposition::OpenExisting, FILE_OPENED_INFORMATION),
            Ok(())
        );
        assert_eq!(
            validate_io_information(WorkspaceDisposition::CreateNew, FILE_CREATED_INFORMATION),
            Ok(())
        );

        for actual in [
            FILE_SUPERSEDED_INFORMATION,
            FILE_OPENED_INFORMATION,
            FILE_CREATED_INFORMATION,
            FILE_OVERWRITTEN_INFORMATION,
            FILE_EXISTS_INFORMATION,
            FILE_DOES_NOT_EXIST_INFORMATION,
        ] {
            if actual != FILE_OPENED_INFORMATION {
                assert_eq!(
                    validate_io_information(WorkspaceDisposition::OpenExisting, actual),
                    Err(IoInformationMismatch {
                        expected: FILE_OPENED_INFORMATION,
                        actual,
                    })
                );
            }
            if actual != FILE_CREATED_INFORMATION {
                assert_eq!(
                    validate_io_information(WorkspaceDisposition::CreateNew, actual),
                    Err(IoInformationMismatch {
                        expected: FILE_CREATED_INFORMATION,
                        actual,
                    })
                );
            }
        }
    }

    #[test]
    fn validates_both_ntstatus_values_and_expected_io_information() {
        assert_eq!(
            validate_open_result(
                0,
                0,
                FILE_OPENED_INFORMATION,
                WorkspaceDisposition::OpenExisting
            ),
            Ok(())
        );
        assert_eq!(
            validate_open_result(
                0,
                0,
                FILE_CREATED_INFORMATION,
                WorkspaceDisposition::CreateNew
            ),
            Ok(())
        );
        assert_eq!(
            validate_open_result(
                1,
                0,
                FILE_OPENED_INFORMATION,
                WorkspaceDisposition::OpenExisting
            ),
            Err(OpenResultRejected::CallStatus(NtStatusRejected {
                actual: 1
            }))
        );
        assert_eq!(
            validate_open_result(
                0,
                -1,
                FILE_OPENED_INFORMATION,
                WorkspaceDisposition::OpenExisting
            ),
            Err(OpenResultRejected::IoStatus(NtStatusRejected {
                actual: -1
            }))
        );
        assert!(matches!(
            validate_open_result(
                0,
                0,
                FILE_CREATED_INFORMATION,
                WorkspaceDisposition::OpenExisting
            ),
            Err(OpenResultRejected::Information(_))
        ));
    }

    #[test]
    fn reads_status_union_only_through_explicit_unsafe_contract() {
        let block = IO_STATUS_BLOCK {
            Anonymous: windows_sys::Win32::System::IO::IO_STATUS_BLOCK_0 { Status: 0 },
            Information: FILE_OPENED_INFORMATION,
        };
        // SAFETY: the test initializes the Status union arm before reading it.
        assert_eq!(unsafe { completed_io_status(&block) }, 0);
    }

    #[test]
    fn x64_ntcreatefile_struct_layout_matches_windows_abi() {
        assert_eq!(size_of::<OBJECT_ATTRIBUTES>(), 48);
        assert_eq!(align_of::<OBJECT_ATTRIBUTES>(), 8);
        assert_eq!(size_of::<IO_STATUS_BLOCK>(), 16);
        assert_eq!(size_of::<UNICODE_STRING>(), 16);
        assert_eq!(size_of::<FILE_ATTRIBUTE_TAG_INFO>(), 8);
        assert_eq!(align_of::<IO_STATUS_BLOCK>(), 8);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, Length), 0);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, RootDirectory), 8);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, ObjectName), 16);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, Attributes), 24);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, SecurityDescriptor), 32);
        assert_eq!(offset_of!(OBJECT_ATTRIBUTES, SecurityQualityOfService), 40);
    }
}
