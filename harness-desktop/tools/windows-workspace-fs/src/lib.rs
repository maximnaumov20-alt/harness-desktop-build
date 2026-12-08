#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, NTSTATUS};
use windows_sys::Win32::Storage::FileSystem::CreateFileW;

/// Unique ownership of a Win32 HANDLE released with CloseHandle.
pub struct OwnedHandle(std::ptr::NonNull<c_void>);

impl OwnedHandle {
    /// # Safety
    /// The caller must guarantee a valid, uniquely owned CloseHandle-compatible handle.
    pub unsafe fn from_raw(handle: HANDLE) -> Result<Self, HandleError> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(HandleError::Invalid);
        }
        let handle = std::ptr::NonNull::new(handle).ok_or(HandleError::Invalid)?;
        Ok(Self(handle))
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0.as_ptr()
    }

    pub fn close(self) -> Result<(), io::Error> {
        let this = std::mem::ManuallyDrop::new(self);
        // SAFETY: this owns the unique handle; ManuallyDrop prevents a second close.
        let closed = unsafe { CloseHandle(this.0.as_ptr()) };
        if closed == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn into_raw(self) -> HANDLE {
        let this = std::mem::ManuallyDrop::new(self);
        this.0.as_ptr()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: this object owns the handle and Drop runs once.
        unsafe {
            let _ = CloseHandle(self.0.as_ptr());
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandleError {
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NtStatusError {
    pub status: NTSTATUS,
}

/// Accept only exact STATUS_SUCCESS, not informational NT_SUCCESS statuses.
pub fn validate_ntstatus(status: NTSTATUS) -> Result<(), NtStatusError> {
    if status == 0 {
        Ok(())
    } else {
        Err(NtStatusError { status })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenDisposition {
    Existing,
    CreateNew,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InformationError {
    pub expected: usize,
    pub actual: usize,
}

pub const FILE_OPENED_INFORMATION: usize = 1;
pub const FILE_CREATED_INFORMATION: usize = 2;

pub fn validate_information(
    disposition: OpenDisposition,
    information: usize,
) -> Result<(), InformationError> {
    let expected = match disposition {
        OpenDisposition::Existing => FILE_OPENED_INFORMATION,
        OpenDisposition::CreateNew => FILE_CREATED_INFORMATION,
    };
    if information == expected {
        Ok(())
    } else {
        Err(InformationError {
            expected,
            actual: information,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenResultError {
    CallStatus(NtStatusError),
    IoStatus(NtStatusError),
    Information(InformationError),
}

pub fn validate_open_result(
    call_status: NTSTATUS,
    io_status: NTSTATUS,
    information: usize,
    disposition: OpenDisposition,
) -> Result<(), OpenResultError> {
    validate_ntstatus(call_status).map_err(OpenResultError::CallStatus)?;
    validate_ntstatus(io_status).map_err(OpenResultError::IoStatus)?;
    validate_information(disposition, information).map_err(OpenResultError::Information)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentError {
    Traversal,
    ForbiddenCharacter,
    TrailingSpaceOrDot,
    TooLong,
    ReservedDeviceName,
}

/// Conservative single-component policy; callers must still open relative to
/// a retained directory HANDLE and reject reparse points on the opened handle.
pub fn validate_component(component: &str) -> Result<(), ComponentError> {
    if component.is_empty() || component == "." || component == ".." {
        return Err(ComponentError::Traversal);
    }
    if component.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '\0'
            )
    }) {
        return Err(ComponentError::ForbiddenCharacter);
    }
    if component.ends_with(' ') || component.ends_with('.') {
        return Err(ComponentError::TrailingSpaceOrDot);
    }
    if component.encode_utf16().count() > 255 {
        return Err(ComponentError::TooLong);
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
        return Err(ComponentError::ReservedDeviceName);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_nt_success_is_accepted() {
        assert_eq!(validate_ntstatus(0), Ok(()));
        for status in [1, i32::MIN, -1] {
            assert_eq!(validate_ntstatus(status), Err(NtStatusError { status }));
        }
    }

    #[test]
    fn disposition_requires_exact_information_value() {
        assert_eq!(
            validate_information(OpenDisposition::Existing, FILE_OPENED_INFORMATION),
            Ok(())
        );
        assert_eq!(
            validate_information(OpenDisposition::CreateNew, FILE_CREATED_INFORMATION),
            Ok(())
        );
        assert_eq!(
            validate_information(OpenDisposition::CreateNew, FILE_OPENED_INFORMATION),
            Err(InformationError {
                expected: FILE_CREATED_INFORMATION,
                actual: FILE_OPENED_INFORMATION
            })
        );
    }

    #[test]
    fn validates_all_native_result_channels() {
        assert_eq!(
            validate_open_result(0, 0, FILE_CREATED_INFORMATION, OpenDisposition::CreateNew),
            Ok(())
        );
        assert!(matches!(
            validate_open_result(1, 0, FILE_OPENED_INFORMATION, OpenDisposition::Existing),
            Err(OpenResultError::CallStatus(_))
        ));
        assert!(matches!(
            validate_open_result(0, -1, FILE_OPENED_INFORMATION, OpenDisposition::Existing),
            Err(OpenResultError::IoStatus(_))
        ));
        assert!(matches!(
            validate_open_result(0, 0, FILE_CREATED_INFORMATION, OpenDisposition::Existing),
            Err(OpenResultError::Information(_))
        ));
    }

    #[test]
    fn rejects_traversal_and_namespace_syntax() {
        for value in ["", ".", "..", "a/b", r"a\\b", "file:stream", "bad*", "bad?"] {
            assert!(validate_component(value).is_err(), "accepted {value:?}");
        }
    }

    #[test]
    fn rejects_reserved_names_and_ambiguous_suffixes() {
        for value in [
            "CON", "con.txt", "NUL", "COM1.log", "LPT9", "name.", "name ",
        ] {
            assert!(validate_component(value).is_err(), "accepted {value:?}");
        }
    }

    #[test]
    fn accepts_unicode_and_normal_components() {
        assert_eq!(validate_component("report_01.txt"), Ok(()));
        assert_eq!(validate_component("медицинский-отчёт.txt"), Ok(()));
    }

    #[test]
    fn enforces_utf16_component_limit() {
        assert_eq!(
            validate_component(&"x".repeat(256)),
            Err(ComponentError::TooLong)
        );
        assert_eq!(validate_component(&"x".repeat(255)), Ok(()));
    }

    #[test]
    fn rejects_null_and_invalid_handle_values() {
        // SAFETY: sentinel values are explicitly invalid and are never adopted.
        assert_eq!(
            unsafe { OwnedHandle::from_raw(std::ptr::null_mut()) }.err(),
            Some(HandleError::Invalid)
        );
        // SAFETY: INVALID_HANDLE_VALUE is explicitly invalid and is never adopted.
        assert_eq!(
            unsafe { OwnedHandle::from_raw(INVALID_HANDLE_VALUE) }.err(),
            Some(HandleError::Invalid)
        );
    }
}

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    NtCreateFile, NtQueryDirectoryFile, NTCREATEFILE_CREATE_DISPOSITION,
    NTCREATEFILE_CREATE_OPTIONS,
};
use windows_sys::Win32::Foundation::UNICODE_STRING;
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetFileInformationByHandleEx, ReadFile, SetFileInformationByHandle,
    WriteFile, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_INFO,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
const FILE_OPEN_VALUE: u32 = 0x0000_0001;
const FILE_CREATE_VALUE: u32 = 0x0000_0002;
const FILE_DIRECTORY_FILE_VALUE: u32 = 0x0000_0001;
const FILE_NON_DIRECTORY_FILE_VALUE: u32 = 0x0000_0040;
const FILE_SYNCHRONOUS_IO_NONALERT_VALUE: u32 = 0x0000_0020;
const FILE_OPEN_REPARSE_POINT_VALUE: u32 = 0x0020_0000;
const FILE_READ_DATA_VALUE: u32 = 0x0000_0001;
const FILE_WRITE_DATA_VALUE: u32 = 0x0000_0002;
const DELETE_ACCESS_VALUE: u32 = 0x0001_0000;
const FILE_LIST_DIRECTORY_VALUE: u32 = 0x0000_0001;
const FILE_READ_ATTRIBUTES_VALUE: u32 = 0x0000_0080;
const SYNCHRONIZE_VALUE: u32 = 0x0010_0000;
const FILE_SHARE_READ_VALUE: u32 = 0x0000_0001;
const FILE_SHARE_WRITE_VALUE: u32 = 0x0000_0002;
const FILE_SHARE_DELETE_VALUE: u32 = 0x0000_0004;
const FILE_ATTRIBUTE_DIRECTORY_VALUE: u32 = 0x0000_0010;
const FILE_ATTRIBUTE_REPARSE_POINT_VALUE: u32 = 0x0000_0400;
const FILE_INFO_BY_HANDLE_CLASS_ATTRIBUTE_TAG: i32 = 9;
const FILE_FLAG_BACKUP_SEMANTICS_VALUE: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT_VALUE: u32 = 0x0020_0000;
const OPEN_EXISTING_VALUE: u32 = 3;

/// Errors from a single-component, handle-relative native open.
#[derive(Debug)]
pub enum WorkspaceOpenError {
    InvalidParentHandle,
    InvalidComponent(ComponentError),
    NativeCallStatus(NTSTATUS),
    NativeIoStatus(NTSTATUS),
    UnexpectedInformation { expected: usize, actual: usize },
    InvalidReturnedHandle,
    Metadata(io::Error),
    ReparsePoint,
    WrongObjectType,
    UnsupportedDisposition,
    InvalidRootPath,
    RootOpen(io::Error),
    RootReparsePoint,
    RootNotDirectory,
}

struct NativeName {
    buffer: Vec<u16>,
    byte_len: u16,
    maximum_len: u16,
}

impl NativeName {
    fn new(component: &str) -> Result<Self, WorkspaceOpenError> {
        validate_component(component).map_err(WorkspaceOpenError::InvalidComponent)?;
        let mut buffer: Vec<u16> = component.encode_utf16().collect();
        let byte_len = buffer
            .len()
            .checked_mul(2)
            .ok_or(WorkspaceOpenError::InvalidComponent(
                ComponentError::TooLong,
            ))?;
        let maximum_len = byte_len
            .checked_add(2)
            .ok_or(WorkspaceOpenError::InvalidComponent(
                ComponentError::TooLong,
            ))?;
        let byte_len = u16::try_from(byte_len)
            .map_err(|_| WorkspaceOpenError::InvalidComponent(ComponentError::TooLong))?;
        let maximum_len = u16::try_from(maximum_len)
            .map_err(|_| WorkspaceOpenError::InvalidComponent(ComponentError::TooLong))?;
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

fn close_unadopted_handle(handle: HANDLE) {
    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
        // SAFETY: this helper is called only for a raw handle returned by
        // NtCreateFile in the current operation and not yet adopted.
        unsafe {
            let _ = CloseHandle(handle);
        }
    }
}

fn query_attribute_tag(handle: HANDLE) -> Result<FILE_ATTRIBUTE_TAG_INFO, WorkspaceOpenError> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO {
        FileAttributes: 0,
        ReparseTag: 0,
    };
    // SAFETY: info is writable and the pinned windows-sys ABI defines this layout.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_INFO_BY_HANDLE_CLASS_ATTRIBUTE_TAG,
            &mut info as *mut FILE_ATTRIBUTE_TAG_INFO as *mut c_void,
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(WorkspaceOpenError::Metadata(io::Error::last_os_error()));
    }
    Ok(info)
}

fn open_component_native(
    parent: &OwnedHandle,
    component: &str,
    directory: bool,
    disposition: OpenDisposition,
) -> Result<OwnedHandle, WorkspaceOpenError> {
    let name = NativeName::new(component)?;
    if parent.as_raw().is_null() || parent.as_raw() == INVALID_HANDLE_VALUE {
        return Err(WorkspaceOpenError::InvalidParentHandle);
    }
    if directory && disposition == OpenDisposition::CreateNew {
        return Err(WorkspaceOpenError::UnsupportedDisposition);
    }
    let parent_info = query_attribute_tag(parent.as_raw())?;
    if parent_info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
        return Err(WorkspaceOpenError::ReparsePoint);
    }
    if parent_info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE == 0 {
        return Err(WorkspaceOpenError::WrongObjectType);
    }

    name.with_native(|native_name| {
        let attributes = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw(),
            ObjectName: native_name as *const UNICODE_STRING as *mut UNICODE_STRING,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: std::ptr::null_mut(),
            SecurityQualityOfService: std::ptr::null_mut(),
        };
        let mut raw_handle: HANDLE = std::ptr::null_mut();
        let mut io_status = IO_STATUS_BLOCK {
            Anonymous: windows_sys::Win32::System::IO::IO_STATUS_BLOCK_0 { Status: 0 },
            Information: 0,
        };
        let data_access = if directory {
            FILE_LIST_DIRECTORY_VALUE
        } else {
            match disposition {
                OpenDisposition::Existing => FILE_READ_DATA_VALUE,
                OpenDisposition::CreateNew => FILE_WRITE_DATA_VALUE,
            }
        };
        let delete_access = if disposition == OpenDisposition::CreateNew {
            DELETE_ACCESS_VALUE
        } else {
            0
        };
        let desired_access =
            data_access | delete_access | FILE_READ_ATTRIBUTES_VALUE | SYNCHRONIZE_VALUE;
        // Directory handles must deny delete sharing. Otherwise an attacker
        // could rename a traversed directory while its HANDLE remains open,
        // moving the workspace subtree outside the configured location.
        let share_access = if directory {
            FILE_SHARE_READ_VALUE | FILE_SHARE_WRITE_VALUE
        } else if disposition == OpenDisposition::CreateNew {
            // Keep a newly created file exclusive until its write completes.
            // This prevents another process from retaining a handle that could
            // block handle-based rollback after a partial write.
            0
        } else {
            FILE_SHARE_READ_VALUE | FILE_SHARE_WRITE_VALUE | FILE_SHARE_DELETE_VALUE
        };
        let object_kind = if directory {
            FILE_DIRECTORY_FILE_VALUE
        } else {
            FILE_NON_DIRECTORY_FILE_VALUE
        };
        let create_options =
            object_kind | FILE_SYNCHRONOUS_IO_NONALERT_VALUE | FILE_OPEN_REPARSE_POINT_VALUE;
        let create_disposition = match disposition {
            OpenDisposition::Existing => FILE_OPEN_VALUE,
            OpenDisposition::CreateNew => FILE_CREATE_VALUE,
        };

        // SAFETY: all pointers remain valid for this synchronous call. The
        // object name is exactly one validated component, rooted at a retained
        // directory handle. Reparse processing is disabled for the final object.
        let call_status = unsafe {
            NtCreateFile(
                &mut raw_handle,
                desired_access as FILE_ACCESS_RIGHTS,
                &attributes,
                &mut io_status,
                std::ptr::null(),
                0 as FILE_FLAGS_AND_ATTRIBUTES,
                share_access as FILE_SHARE_MODE,
                create_disposition as NTCREATEFILE_CREATE_DISPOSITION,
                create_options as NTCREATEFILE_CREATE_OPTIONS,
                std::ptr::null(),
                0,
            )
        };

        if call_status != 0 {
            close_unadopted_handle(raw_handle);
            return Err(WorkspaceOpenError::NativeCallStatus(call_status));
        }
        // NtCreateFile is synchronous (FILE_SYNCHRONOUS_IO_NONALERT). On exact
        // STATUS_SUCCESS, the I/O status block has been initialized by the API.
        let io_status_code = unsafe { io_status.Anonymous.Status };
        if io_status_code != 0 {
            close_unadopted_handle(raw_handle);
            return Err(WorkspaceOpenError::NativeIoStatus(io_status_code));
        }
        let expected = match disposition {
            OpenDisposition::Existing => FILE_OPENED_INFORMATION,
            OpenDisposition::CreateNew => FILE_CREATED_INFORMATION,
        };
        if io_status.Information != expected {
            let actual = io_status.Information;
            close_unadopted_handle(raw_handle);
            return Err(WorkspaceOpenError::UnexpectedInformation { expected, actual });
        }
        if raw_handle.is_null() || raw_handle == INVALID_HANDLE_VALUE {
            return Err(WorkspaceOpenError::InvalidReturnedHandle);
        }

        // SAFETY: NtCreateFile returned a fresh, successful handle and this
        // function assumes unique ownership until it is transferred to RAII.
        let owned = match unsafe { OwnedHandle::from_raw(raw_handle) } {
            Ok(handle) => handle,
            Err(_) => {
                close_unadopted_handle(raw_handle);
                return Err(WorkspaceOpenError::InvalidReturnedHandle);
            }
        };
        let info = query_attribute_tag(owned.as_raw())?;
        if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
            return Err(WorkspaceOpenError::ReparsePoint);
        }
        let is_directory = info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE != 0;
        if is_directory != directory {
            return Err(WorkspaceOpenError::WrongObjectType);
        }
        Ok(owned)
    })
}

fn reject_dot_segments(path: &Path) -> Result<(), WorkspaceOpenError> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(WorkspaceOpenError::InvalidRootPath);
    }
    for segment in wide.split(|unit| *unit == 92 || *unit == 47) {
        if segment == [b'.' as u16] || segment == [b'.' as u16, b'.' as u16] {
            return Err(WorkspaceOpenError::InvalidRootPath);
        }
    }
    Ok(())
}

/// Maximum payload accepted by the bounded workspace I/O helpers.
pub const MAX_WORKSPACE_IO_BYTES: usize = 100_000;

/// Reads at most `limit` bytes from the current file position.
/// A one-byte sentinel read distinguishes an exact-limit file from an oversized one.
pub fn read_bounded(handle: &OwnedHandle, limit: usize) -> Result<Vec<u8>, io::Error> {
    if limit > MAX_WORKSPACE_IO_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "read limit exceeds workspace policy",
        ));
    }
    let mut output = Vec::with_capacity(limit.min(8 * 1024));
    let mut buffer = vec![0_u8; 8 * 1024];
    loop {
        let remaining_with_sentinel = limit.saturating_sub(output.len()).saturating_add(1);
        let request = buffer.len().min(remaining_with_sentinel);
        let mut read = 0_u32;
        // SAFETY: buffer is writable for request bytes and the handle is owned by the caller.
        let ok = unsafe {
            ReadFile(
                handle.as_raw(),
                buffer.as_mut_ptr(),
                request as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if read as usize > request {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ReadFile returned an invalid byte count",
            ));
        }
        if read == 0 {
            return Ok(output);
        }
        output.extend_from_slice(&buffer[..read as usize]);
        if output.len() > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "workspace file exceeds read limit",
            ));
        }
    }
}

/// Writes the complete payload at the current file position, rejecting oversized input.
pub fn write_bounded(handle: &OwnedHandle, bytes: &[u8]) -> Result<(), io::Error> {
    if bytes.len() > MAX_WORKSPACE_IO_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "write payload exceeds workspace policy",
        ));
    }
    let mut offset = 0_usize;
    while offset < bytes.len() {
        let remaining = bytes.len() - offset;
        let request = remaining.min(u32::MAX as usize);
        let mut written = 0_u32;
        // SAFETY: the source slice contains request readable bytes and the handle is owned by the caller.
        let ok = unsafe {
            WriteFile(
                handle.as_raw(),
                bytes[offset..].as_ptr(),
                request as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if written == 0 || written as usize > request {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "WriteFile made no valid forward progress",
            ));
        }
        offset = offset
            .checked_add(written as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "write offset overflow"))?;
    }
    Ok(())
}

/// Opens a trusted local drive root and walks the configured workspace path
/// one component at a time. UNC, device, relative and reparse ancestors fail closed.
fn open_workspace_root_chain(path: &Path) -> Result<Vec<OwnedHandle>, WorkspaceOpenError> {
    reject_dot_segments(path)?;
    let mut components = path.components();
    let prefix = match components.next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)) => {
            prefix
        }
        _ => return Err(WorkspaceOpenError::InvalidRootPath),
    };
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(WorkspaceOpenError::InvalidRootPath);
    }

    let mut drive_root: Vec<u16> = prefix.as_os_str().encode_wide().collect();
    drive_root.extend("\\".encode_utf16());
    drive_root.push(0);

    // Open the drive root without following a reparse point.
    let raw_root = unsafe {
        CreateFileW(
            drive_root.as_ptr(),
            FILE_LIST_DIRECTORY_VALUE | FILE_READ_ATTRIBUTES_VALUE,
            // Keep the configured root pinned against rename/removal for
            // the lifetime of the retained directory handle.
            FILE_SHARE_READ_VALUE | FILE_SHARE_WRITE_VALUE,
            std::ptr::null(),
            OPEN_EXISTING_VALUE,
            FILE_FLAG_BACKUP_SEMANTICS_VALUE | FILE_FLAG_OPEN_REPARSE_POINT_VALUE,
            std::ptr::null_mut(),
        )
    };
    if raw_root.is_null() || raw_root == INVALID_HANDLE_VALUE {
        return Err(WorkspaceOpenError::RootOpen(io::Error::last_os_error()));
    }
    let current = unsafe { OwnedHandle::from_raw(raw_root) }
        .map_err(|_| WorkspaceOpenError::InvalidReturnedHandle)?;
    let root_info = query_attribute_tag(current.as_raw())?;
    if root_info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0 {
        return Err(WorkspaceOpenError::RootReparsePoint);
    }
    if root_info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE == 0 {
        return Err(WorkspaceOpenError::RootNotDirectory);
    }

    // Retain every ancestor handle, not only the final workspace handle.
    // Each directory was opened without FILE_SHARE_DELETE, preventing rename
    // or removal of any ancestor while the WorkspaceFs instance is alive.
    let mut handles = vec![current];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(WorkspaceOpenError::InvalidRootPath);
        };
        let name = name.to_str().ok_or(WorkspaceOpenError::InvalidRootPath)?;
        let parent = handles.last().ok_or(WorkspaceOpenError::InvalidRootPath)?;
        let child = open_directory_at(parent, name)?;
        handles.push(child);
    }
    Ok(handles)
}

/// Opens a trusted local drive root and walks the configured workspace path.
/// The returned final handle is retained, while WorkspaceFs retains the full
/// ancestor chain to prevent rename/removal of the configured path.
pub fn open_workspace_root(path: &Path) -> Result<OwnedHandle, WorkspaceOpenError> {
    let mut handles = open_workspace_root_chain(path)?;
    handles.pop().ok_or(WorkspaceOpenError::InvalidRootPath)
}

/// Opens one regular file relative to an already-retained directory handle.
/// The caller must obtain the parent from the trusted root bootstrap and must
/// repeat this operation for each path component. No path-based fallback exists.
pub fn open_file_at(
    parent: &OwnedHandle,
    component: &str,
) -> Result<OwnedHandle, WorkspaceOpenError> {
    open_component_native(parent, component, false, OpenDisposition::Existing)
}

/// Exclusively creates a new regular file relative to a retained directory
/// handle. Existing files, directories, and links are never overwritten.
pub fn create_file_at(
    parent: &OwnedHandle,
    component: &str,
) -> Result<OwnedHandle, WorkspaceOpenError> {
    open_component_native(parent, component, false, OpenDisposition::CreateNew)
}

/// Opens one directory component relative to a retained directory handle.
pub fn open_directory_at(
    parent: &OwnedHandle,
    component: &str,
) -> Result<OwnedHandle, WorkspaceOpenError> {
    open_component_native(parent, component, true, OpenDisposition::Existing)
}

const FILE_ID_BOTH_DIRECTORY_INFORMATION_CLASS: i32 = 37;
const FILE_ID_BOTH_FIXED_BYTES: usize = 104;
const INITIAL_DIRECTORY_BUFFER_BYTES: usize = 4 * 1024;
const MAX_DIRECTORY_BUFFER_BYTES: usize = 1024 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 10_000;
const STATUS_NO_MORE_FILES: NTSTATUS = 0x8000_0006u32 as i32;
const STATUS_BUFFER_OVERFLOW: NTSTATUS = 0x8000_0005u32 as i32;

/// Metadata returned by native directory enumeration. Reparse entries are
/// reported, never followed; callers must use open_file_at/open_directory_at
/// before accessing an entry.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: String,
    pub file_id: i64,
    pub is_directory: bool,
    pub is_reparse_point: bool,
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, io::Error> {
    let end = offset.checked_add(4).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "directory field offset overflow",
        )
    })?;
    let field: [u8; 4] = bytes
        .get(offset..end)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated directory field"))?
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid directory field"))?;
    Ok(u32::from_le_bytes(field))
}

fn read_i64_le(bytes: &[u8], offset: usize) -> Result<i64, io::Error> {
    let end = offset.checked_add(8).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "directory field offset overflow",
        )
    })?;
    let field: [u8; 8] = bytes
        .get(offset..end)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated directory field"))?
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid directory field"))?;
    Ok(i64::from_le_bytes(field))
}

fn parse_directory_batch(bytes: &[u8]) -> Result<Vec<DirectoryEntry>, io::Error> {
    if bytes.is_empty() || bytes.len() > MAX_DIRECTORY_BUFFER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid directory buffer length",
        ));
    }

    let mut entries = Vec::new();
    let mut cursor = 0usize;
    loop {
        if entries.len() >= MAX_DIRECTORY_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory batch entry limit exceeded",
            ));
        }
        let remaining = bytes.get(cursor..).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "directory offset outside buffer",
            )
        })?;
        if remaining.len() < FILE_ID_BOTH_FIXED_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "truncated directory record",
            ));
        }

        let next_offset = read_u32_le(remaining, 0)? as usize;
        let attributes = read_u32_le(remaining, 56)?;
        let name_bytes = read_u32_le(remaining, 60)? as usize;
        let file_id = read_i64_le(remaining, 96)?;
        if name_bytes == 0 || !name_bytes.is_multiple_of(2) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid UTF-16 filename length",
            ));
        }

        let record_length = if next_offset == 0 {
            remaining.len()
        } else {
            if next_offset < FILE_ID_BOTH_FIXED_BYTES
                || !next_offset.is_multiple_of(8)
                || next_offset > remaining.len()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid next directory record offset",
                ));
            }
            next_offset
        };
        let name_end = FILE_ID_BOTH_FIXED_BYTES
            .checked_add(name_bytes)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "filename length overflow")
            })?;
        if name_end > record_length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "filename extends beyond directory record",
            ));
        }

        let units: Vec<u16> = remaining[FILE_ID_BOTH_FIXED_BYTES..name_end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        if units.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "filename contains NUL",
            ));
        }
        let is_dot = units == [b'.' as u16] || units == [b'.' as u16, b'.' as u16];
        if !is_dot {
            let name = String::from_utf16(&units).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "filename is invalid UTF-16")
            })?;
            entries.push(DirectoryEntry {
                name,
                file_id,
                is_directory: attributes & FILE_ATTRIBUTE_DIRECTORY_VALUE != 0,
                is_reparse_point: attributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0,
            });
        }

        if next_offset == 0 {
            break;
        }
        cursor = cursor.checked_add(next_offset).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "directory cursor overflow")
        })?;
    }
    Ok(entries)
}

/// Enumerates one retained directory HANDLE without resolving entry paths.
/// Reparse-point entries remain metadata only and are explicitly marked.
pub fn list_directory(parent: &OwnedHandle) -> Result<Vec<DirectoryEntry>, io::Error> {
    let info = query_attribute_tag(parent.as_raw()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot inspect directory handle",
        )
    })?;
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE != 0
        || info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handle is not a trusted directory",
        ));
    }

    let mut capacity = INITIAL_DIRECTORY_BUFFER_BYTES;
    let mut entries = Vec::new();
    let mut restart_scan = true;
    loop {
        if capacity > MAX_DIRECTORY_BUFFER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory buffer limit exceeded",
            ));
        }
        let words = capacity.div_ceil(std::mem::size_of::<u64>());
        let mut storage = vec![0u64; words];
        let buffer_bytes = words * std::mem::size_of::<u64>();
        let mut io_status = IO_STATUS_BLOCK {
            Anonymous: windows_sys::Win32::System::IO::IO_STATUS_BLOCK_0 { Status: 0 },
            Information: 0,
        };

        // SAFETY: parent is an owned directory HANDLE; storage is writable,
        // 8-byte aligned and alive for this synchronous query. No APC is used.
        let status = unsafe {
            NtQueryDirectoryFile(
                parent.as_raw(),
                std::ptr::null_mut(),
                None,
                std::ptr::null(),
                &mut io_status,
                storage.as_mut_ptr().cast::<c_void>(),
                u32::try_from(buffer_bytes).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "directory buffer too large")
                })?,
                FILE_ID_BOTH_DIRECTORY_INFORMATION_CLASS,
                false,
                std::ptr::null(),
                restart_scan,
            )
        };

        if status == STATUS_NO_MORE_FILES {
            if io_status.Information != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "terminal directory status returned data",
                ));
            }
            // SAFETY: synchronous NtQueryDirectoryFile completed and initialized Status.
            let io_code = unsafe { io_status.Anonymous.Status };
            if io_code != STATUS_NO_MORE_FILES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory terminal status mismatch",
                ));
            }
            return Ok(entries);
        }
        if status == STATUS_BUFFER_OVERFLOW {
            if capacity < MAX_DIRECTORY_BUFFER_BYTES {
                capacity = (capacity * 2).min(MAX_DIRECTORY_BUFFER_BYTES);
                continue;
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory record exceeds maximum buffer",
            ));
        }
        if status != 0 {
            return Err(io::Error::other(format!(
                "NtQueryDirectoryFile failed: {status:#x}"
            )));
        }
        // SAFETY: synchronous call completed and initialized IO_STATUS_BLOCK.
        let io_code = unsafe { io_status.Anonymous.Status };
        if io_code != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory I/O status failed",
            ));
        }
        let returned = io_status.Information;
        if returned > buffer_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory query returned oversized data",
            ));
        }
        if returned == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory query made no progress",
            ));
        }
        let initialized = unsafe {
            // SAFETY: the native call reported `returned` initialized bytes,
            // bounded above by the allocated aligned buffer length.
            std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), returned)
        };
        let batch = parse_directory_batch(initialized)?;
        let new_len = entries.len().checked_add(batch.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "directory entry count overflow")
        })?;
        if new_len > MAX_DIRECTORY_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory entry limit exceeded",
            ));
        }
        entries.extend(batch);
        restart_scan = false;
    }
}

/// Errors exposed by the higher-level workspace service.
#[derive(Debug)]
pub enum WorkspaceFsError {
    InvalidRelativePath,
    Open(WorkspaceOpenError),
    Io(io::Error),
    Rollback {
        write_error: io::Error,
        rollback_error: io::Error,
    },
    InvalidUtf8,
}

impl From<WorkspaceOpenError> for WorkspaceFsError {
    fn from(error: WorkspaceOpenError) -> Self {
        Self::Open(error)
    }
}

impl From<io::Error> for WorkspaceFsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Marks a newly created file for deletion through its retained HANDLE.
/// The handle is always closed before this function returns.
fn mark_file_for_deletion(file: OwnedHandle) -> Result<(), (OwnedHandle, io::Error)> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is live and was opened with DELETE access; the
    // disposition structure remains valid for the duration of the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw(),
            FileDispositionInfo,
            &disposition as *const FILE_DISPOSITION_INFO as *const std::ffi::c_void,
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        Err((file, io::Error::last_os_error()))
    } else {
        drop(file);
        Ok(())
    }
}

/// A Windows-only workspace pinned to a retained chain of directory HANDLEs.
///
/// Relative paths are split without normalizing dot segments. Every
/// intermediate directory is opened relative to the preceding retained handle.
/// Delete sharing is denied for all pinned directories, preventing rename or
/// removal of the configured root or any of its ancestors while this object lives.
pub struct WorkspaceFs {
    // All handles in the configured path are retained. The final element is
    // the workspace root; preceding elements pin each ancestor against rename.
    directory_chain: Vec<OwnedHandle>,
}

impl WorkspaceFs {
    pub fn new(root: &Path) -> Result<Self, WorkspaceFsError> {
        Ok(Self {
            directory_chain: open_workspace_root_chain(root)?,
        })
    }

    fn components(relative: &str) -> Result<Vec<&str>, WorkspaceFsError> {
        if relative.is_empty() {
            return Ok(Vec::new());
        }
        if relative.starts_with(['/', '\\']) || relative.contains(':') || relative.contains('\0') {
            return Err(WorkspaceFsError::InvalidRelativePath);
        }
        let parts = relative.split(['/', '\\']).collect::<Vec<_>>();
        if parts
            .iter()
            .any(|part| part.is_empty() || validate_component(part).is_err())
        {
            return Err(WorkspaceFsError::InvalidRelativePath);
        }
        Ok(parts)
    }

    fn open_parent(&self, parts: &[&str]) -> Result<OwnedHandle, WorkspaceFsError> {
        // Re-open from the retained root for each operation. Each traversal
        // step remains handle-relative and rejects reparse points.
        let root = self
            .directory_chain
            .last()
            .ok_or(WorkspaceFsError::InvalidRelativePath)?;
        let mut current = open_workspace_root_handle(root)?;
        for component in parts {
            current = open_directory_at(&current, component)?;
        }
        Ok(current)
    }

    pub fn list(&self, relative_directory: &str) -> Result<Vec<DirectoryEntry>, WorkspaceFsError> {
        let parts = Self::components(relative_directory)?;
        let directory = self.open_parent(&parts)?;
        Ok(list_directory(&directory)?)
    }

    pub fn read_text(&self, relative_file: &str) -> Result<String, WorkspaceFsError> {
        let parts = Self::components(relative_file)?;
        let (name, parents) = parts
            .split_last()
            .ok_or(WorkspaceFsError::InvalidRelativePath)?;
        let parent = self.open_parent(parents)?;
        let file = open_file_at(&parent, name)?;
        let bytes = read_bounded(&file, MAX_WORKSPACE_IO_BYTES)?;
        String::from_utf8(bytes).map_err(|_| WorkspaceFsError::InvalidUtf8)
    }

    /// Creates a new UTF-8 text file. Existing names are never overwritten.
    /// If writing fails after creation, the service attempts handle-based deletion.
    /// If rollback also fails, the error reports both failures; a partial file may remain.
    pub fn create_text(&self, relative_file: &str, content: &str) -> Result<(), WorkspaceFsError> {
        if content.len() > MAX_WORKSPACE_IO_BYTES {
            return Err(WorkspaceFsError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "write payload exceeds workspace policy",
            )));
        }
        self.create_text_with_writer(relative_file, |file| {
            write_bounded(file, content.as_bytes())
        })
    }

    fn create_text_with_writer<F>(
        &self,
        relative_file: &str,
        writer: F,
    ) -> Result<(), WorkspaceFsError>
    where
        F: FnOnce(&OwnedHandle) -> io::Result<()>,
    {
        let parts = Self::components(relative_file)?;
        let (name, parents) = parts
            .split_last()
            .ok_or(WorkspaceFsError::InvalidRelativePath)?;
        let parent = self.open_parent(parents)?;
        let file = create_file_at(&parent, name)?;
        if let Err(write_error) = writer(&file) {
            return match mark_file_for_deletion(file) {
                Ok(()) => Err(WorkspaceFsError::Io(write_error)),
                Err((file, rollback_error)) => Err(WorkspaceFsError::Rollback {
                    write_error,
                    rollback_error: {
                        drop(file);
                        rollback_error
                    },
                }),
            };
        }
        Ok(())
    }
}

// Duplicate the root handle with an explicit same-access Win32 handle operation.
// This is intentionally not exposed publicly; each operation gets its own RAII owner.
fn open_workspace_root_handle(root: &OwnedHandle) -> Result<OwnedHandle, WorkspaceFsError> {
    use windows_sys::Win32::Foundation::DuplicateHandle;
    use windows_sys::Win32::Foundation::DUPLICATE_SAME_ACCESS;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut duplicated: HANDLE = std::ptr::null_mut();
    // SAFETY: source is a live owned handle; destination is writable; current
    // process handles are valid for DuplicateHandle.
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            root.as_raw(),
            GetCurrentProcess(),
            &mut duplicated,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(WorkspaceFsError::Io(io::Error::last_os_error()));
    }
    // SAFETY: DuplicateHandle returned a new uniquely owned handle.
    unsafe { OwnedHandle::from_raw(duplicated) }
        .map_err(|_| WorkspaceFsError::Io(io::Error::other("invalid duplicated root handle")))
}

#[cfg(test)]
mod root_bootstrap_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn rejects_relative_unc_and_device_roots() {
        for path in [
            Path::new("relative\\workspace"),
            Path::new(r"\\server\share\workspace"),
            Path::new(r"\\?\C:\workspace"),
            Path::new(r"\\.\PhysicalDrive0"),
        ] {
            assert!(
                matches!(
                    open_workspace_root(path),
                    Err(WorkspaceOpenError::InvalidRootPath)
                ),
                "accepted root path: {path:?}"
            );
        }
    }

    #[test]
    fn rejects_dot_segments_before_path_component_normalization() {
        for path in [
            Path::new(r"C:\workspace\.\child"),
            Path::new(r"C:\workspace\..\outside"),
        ] {
            assert!(matches!(
                reject_dot_segments(path),
                Err(WorkspaceOpenError::InvalidRootPath)
            ));
        }
    }

    #[test]
    fn opens_existing_local_workspace_root() {
        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let handle = open_workspace_root(workspace.path()).expect("open workspace root");
        let info = query_attribute_tag(handle.as_raw()).expect("query opened root");
        assert_ne!(info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE, 0);
        assert_eq!(info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE, 0);
    }

    #[test]
    fn opens_files_and_directories_relative_to_retained_handles() {
        let workspace = tempfile::tempdir().expect("create temporary workspace");
        std::fs::create_dir(workspace.path().join("nested")).expect("create nested directory");
        std::fs::write(
            workspace.path().join("nested").join("note.txt"),
            b"retained",
        )
        .expect("create test file");

        let root = open_workspace_root(workspace.path()).expect("open workspace root");
        let nested = open_directory_at(&root, "nested").expect("open nested directory");
        let file = open_file_at(&nested, "note.txt").expect("open file by directory handle");
        assert!(!file.as_raw().is_null());
    }

    #[test]
    fn exclusive_create_does_not_replace_existing_file() {
        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let existing = workspace.path().join("existing.txt");
        std::fs::write(&existing, b"preserve").expect("create existing file");

        let root = open_workspace_root(workspace.path()).expect("open workspace root");
        assert!(create_file_at(&root, "existing.txt").is_err());
        assert_eq!(
            std::fs::read(&existing).expect("read preserved file"),
            b"preserve"
        );

        let created = create_file_at(&root, "new.txt").expect("create new file");
        created.close().expect("close created file");
        assert!(workspace.path().join("new.txt").is_file());
    }

    #[test]
    fn retained_directory_handle_prevents_rename_and_replacement() {
        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let original_dir = workspace.path().join("original");
        std::fs::create_dir(&original_dir).expect("create original directory");
        std::fs::write(original_dir.join("only-original.txt"), b"original")
            .expect("create original marker");

        let root = open_workspace_root(workspace.path()).expect("open workspace root");
        let retained = open_directory_at(&root, "original").expect("retain directory handle");

        assert!(
            std::fs::rename(&original_dir, workspace.path().join("moved")).is_err(),
            "an opened workspace directory must not be renameable"
        );
        assert!(
            std::fs::remove_dir(&original_dir).is_err(),
            "an opened workspace directory must not be removable"
        );

        let original_file = open_file_at(&retained, "only-original.txt")
            .expect("open file through retained original directory handle");
        assert!(!original_file.as_raw().is_null());
        assert_eq!(
            std::fs::read(original_dir.join("only-original.txt")).expect("read original marker"),
            b"original"
        );
    }

    #[test]
    fn rejects_junction_as_a_directory_component() {
        use std::process::Command;

        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let target = workspace.path().join("target");
        let junction = workspace.path().join("junction");
        std::fs::create_dir(&target).expect("create junction target");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("run mklink");
        assert!(
            output.status.success(),
            "junction creation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let root = open_workspace_root(workspace.path()).expect("open workspace root");
        assert!(open_directory_at(&root, "junction").is_err());
    }

    #[test]
    fn configured_root_rejects_junction_ancestor() {
        use std::process::Command;

        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let target = workspace.path().join("target");
        let junction = workspace.path().join("junction");
        std::fs::create_dir(&target).expect("create junction target");
        std::fs::create_dir(target.join("workspace")).expect("create target workspace");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("run mklink");
        assert!(
            output.status.success(),
            "junction creation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        assert!(open_workspace_root(&junction.join("workspace")).is_err());
    }

    #[test]
    fn rejects_file_symlink_before_returning_handle() {
        use std::os::windows::fs::symlink_file;

        let workspace = tempfile::tempdir().expect("create temporary workspace");
        std::fs::write(workspace.path().join("target.txt"), b"target")
            .expect("create symlink target");
        let link = workspace.path().join("link.txt");
        match symlink_file(workspace.path().join("target.txt"), &link) {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(1314) => return,
            Err(error) => panic!("create symlink failed: {error}"),
        }

        let root = open_workspace_root(workspace.path()).expect("open workspace root");
        assert!(open_file_at(&root, "link.txt").is_err());
    }

    #[test]
    fn opens_nested_workspace_by_retained_handles() {
        let workspace = tempfile::tempdir().expect("create temporary workspace");
        let nested = workspace.path().join("level-one").join("level-two");
        std::fs::create_dir_all(&nested).expect("create nested workspace");
        let handle = open_workspace_root(&nested).expect("open nested workspace");
        let info = query_attribute_tag(handle.as_raw()).expect("query nested root");
        assert_ne!(info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY_VALUE, 0);
        assert_eq!(info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT_VALUE, 0);
    }

    #[test]
    fn native_directory_listing_returns_files_and_directories() {
        let workspace = tempfile::tempdir().expect("create workspace");
        std::fs::create_dir(workspace.path().join("nested")).unwrap();
        std::fs::write(workspace.path().join("alpha.txt"), b"a").unwrap();
        let root = open_workspace_root(workspace.path()).unwrap();
        let entries = list_directory(&root).expect("enumerate workspace");
        assert!(entries
            .iter()
            .any(|entry| entry.name == "alpha.txt" && !entry.is_directory));
        assert!(entries
            .iter()
            .any(|entry| entry.name == "nested" && entry.is_directory));
        assert!(entries.iter().all(|entry| !entry.is_reparse_point));
    }

    #[test]
    fn native_directory_listing_handles_empty_and_large_directories() {
        let workspace = tempfile::tempdir().expect("create workspace");
        let root = open_workspace_root(workspace.path()).unwrap();
        assert!(list_directory(&root).unwrap().is_empty());
        for index in 0..300 {
            std::fs::write(workspace.path().join(format!("entry-{index:03}.txt")), b"x").unwrap();
        }
        let entries = list_directory(&root).expect("enumerate many entries");
        assert_eq!(entries.len(), 300);
        let mut names = entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 300);
    }

    #[test]
    fn directory_listing_reports_but_does_not_follow_junctions() {
        use std::process::Command;
        let workspace = tempfile::tempdir().expect("create workspace");
        let target = workspace.path().join("target");
        let junction = workspace.path().join("junction");
        std::fs::create_dir(&target).unwrap();
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("run mklink");
        assert!(output.status.success(), "junction creation failed");
        let root = open_workspace_root(workspace.path()).unwrap();
        let entries = list_directory(&root).expect("enumerate junction metadata");
        let link = entries
            .iter()
            .find(|entry| entry.name == "junction")
            .unwrap();
        assert!(link.is_directory);
        assert!(link.is_reparse_point);
        assert!(open_directory_at(&root, "junction").is_err());
    }

    #[test]
    fn malformed_directory_records_are_rejected() {
        let truncated = vec![0u8; FILE_ID_BOTH_FIXED_BYTES - 1];
        assert!(parse_directory_batch(&truncated).is_err());
        let mut invalid_name_length = vec![0u8; FILE_ID_BOTH_FIXED_BYTES + 2];
        invalid_name_length[60..64].copy_from_slice(&3u32.to_le_bytes());
        assert!(parse_directory_batch(&invalid_name_length).is_err());
        let mut invalid_next_offset = vec![0u8; FILE_ID_BOTH_FIXED_BYTES + 2];
        invalid_next_offset[0..4].copy_from_slice(&105u32.to_le_bytes());
        invalid_next_offset[60..64].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse_directory_batch(&invalid_next_offset).is_err());
    }

    #[test]
    fn workspace_service_pins_root_and_ancestors_against_rename() {
        let parent = tempfile::tempdir().expect("create parent directory");
        let workspace_path = parent.path().join("workspace");
        std::fs::create_dir(&workspace_path).expect("create workspace directory");
        let moved_parent = parent.path().with_file_name(format!(
            "{}-renamed",
            parent.path().file_name().unwrap().to_string_lossy()
        ));

        let fs = WorkspaceFs::new(&workspace_path).expect("open pinned workspace");
        let root_rename = std::fs::rename(&workspace_path, workspace_path.with_extension("moved"));
        assert!(
            root_rename.is_err(),
            "workspace root must not be renameable while pinned"
        );

        let parent_rename = std::fs::rename(parent.path(), &moved_parent);
        assert!(
            parent_rename.is_err(),
            "workspace ancestor must not be renameable while pinned"
        );

        drop(fs);
        std::fs::rename(&workspace_path, workspace_path.with_extension("moved"))
            .expect("root becomes renameable after handles close");
    }

    #[test]
    fn workspace_service_lists_reads_and_creates_nested_files() {
        let workspace = tempfile::tempdir().expect("create workspace");
        std::fs::create_dir(workspace.path().join("nested")).unwrap();
        std::fs::write(workspace.path().join("nested").join("input.txt"), "hello").unwrap();

        let fs = WorkspaceFs::new(workspace.path()).expect("open service");
        let entries = fs.list("nested").expect("list nested directory");
        assert!(entries.iter().any(|entry| entry.name == "input.txt"));
        assert_eq!(fs.read_text("nested/input.txt").unwrap(), "hello");
        fs.create_text("nested/output.txt", "created").unwrap();
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("nested/output.txt")).unwrap(),
            "created"
        );
        assert!(fs.create_text("nested/output.txt", "overwrite").is_err());
    }

    #[test]
    fn workspace_service_rejects_traversal_and_invalid_utf8() {
        let workspace = tempfile::tempdir().expect("create workspace");
        std::fs::write(workspace.path().join("binary.dat"), [0xff, 0xfe]).unwrap();
        let fs = WorkspaceFs::new(workspace.path()).expect("open service");
        assert!(matches!(
            fs.read_text("binary.dat"),
            Err(WorkspaceFsError::InvalidUtf8)
        ));
        assert!(matches!(
            fs.read_text("../outside.txt"),
            Err(WorkspaceFsError::InvalidRelativePath)
        ));
        assert!(matches!(
            fs.list("nested/../../outside"),
            Err(WorkspaceFsError::InvalidRelativePath)
        ));
        assert!(fs.list("").is_ok());
    }

    #[test]
    fn workspace_service_rolls_back_partial_create_when_writer_fails() {
        let workspace = tempfile::tempdir().expect("create workspace");
        let fs = WorkspaceFs::new(workspace.path()).expect("open service");
        let error = fs
            .create_text_with_writer("partial.txt", |file| {
                write_bounded(file, b"partial payload")?;
                Err(io::Error::other("injected write failure"))
            })
            .expect_err("injected write failure must be returned");
        assert!(matches!(error, WorkspaceFsError::Io(_)));
        assert!(!workspace.path().join("partial.txt").exists());
    }

    #[test]
    fn workspace_service_enforces_io_size_limit() {
        let workspace = tempfile::tempdir().expect("create workspace");
        let oversized = vec![b'x'; MAX_WORKSPACE_IO_BYTES + 1];
        std::fs::write(workspace.path().join("large.txt"), oversized).unwrap();
        let fs = WorkspaceFs::new(workspace.path()).expect("open service");
        assert!(
            matches!(fs.read_text("large.txt"), Err(WorkspaceFsError::Io(error)) if error.kind() == io::ErrorKind::InvalidData)
        );
        assert!(
            matches!(fs.create_text("too-large.txt", &"x".repeat(MAX_WORKSPACE_IO_BYTES + 1)), Err(WorkspaceFsError::Io(error)) if error.kind() == io::ErrorKind::InvalidInput)
        );
        assert!(!workspace.path().join("too-large.txt").exists());
    }
}
