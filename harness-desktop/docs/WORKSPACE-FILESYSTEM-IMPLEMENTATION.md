# Workspace filesystem hardening: implementation spike

Status: design and API review only. The production workspace operations still use
`canonicalize()` followed by a separate filesystem operation and are therefore
not considered race-safe.

## Decision

Do not replace the current implementation with another path-prefix check or a
standalone `symlink_metadata()` preflight. The operation must remain anchored to
an already-open directory handle while each path component is resolved.

The first candidate for a Windows + Unix implementation is the exact
`fs_at = 0.2.1` release. It is not yet approved for production use. A small
Windows CI spike must establish the root-handle bootstrap and handle metadata
checks before the dependency is added to the application crate.

## Verified fs_at 0.2.1 API

The published 0.2.1 source documents these APIs:

- `OpenOptions::open_dir_at(&File, component)`
- `OpenOptions::open_at(&File, component)`
- `OpenOptions::open_path_at(&File, path)`
- `OpenOptions::create_new(true)`
- `OpenOptions::follow(false)`
- `read_dir(&mut File)`

The crate documents that `follow(false)` disables following only for the final
path component. Therefore, production traversal must pass exactly one validated
component per call. Passing a multi-component string would not establish a
no-follow guarantee for every intermediate component.

On Windows, `open_at` uses `NtCreateFile` and expects native Windows separators
if a path contains separators. Single-component traversal avoids that ambiguity.
For `open_dir_at`, no-follow uses `FILE_FLAG_OPEN_REPARSE_POINT`.

The crate documents `create_new(true)` as an OS-requested atomic create that
rejects existing entries, including links and directories, subject to the
semantics of the underlying filesystem.

**Never use truncate with no-follow.** The crate explicitly documents a Windows
case where truncating a file symlink with no-follow can convert the link into
an empty file.

## Required traversal model

1. Open the configured workspace root once and retain its directory handle.
2. Verify that the root handle refers to a directory. Define whether a root
   that is itself a reparse point is rejected; the secure default is reject.
3. Parse the user path into normal components only. Reject absolute paths,
   prefixes, parent/current components, empty components, alternate data
   streams, invalid Windows characters, reserved device names, trailing dots
   and spaces.
4. For each intermediate component, call `open_dir_at` against the current
   directory handle with following disabled. Inspect metadata on the returned
   handle and reject non-directories and Windows reparse points.
5. Open the leaf relative to the final parent handle with following disabled.
   Inspect metadata on that opened handle, reject reparse points and require a
   regular file for reads.
6. Read only through the returned handle and enforce the byte limit while
   streaming.
7. Create files only with `create_new(true)`; never open an existing file for
   overwrite or truncate as part of this tool.
8. Enumerate entries from an already-open directory handle using `read_dir`.
   Treat names as untrusted input and re-open entries relative to that handle
   before operating on them.

On Windows, reparse-point rejection must check
`std::os::windows::fs::MetadataExt::file_attributes() &
FILE_ATTRIBUTE_REPARSE_POINT` (0x400) on metadata obtained from the opened
handle. Checking only `file_type().is_symlink()` is insufficient because
junctions and other reparse-point types share this attribute.

## Windows spike: acceptance criteria

The isolated spike must compile and run on `windows-latest` before production
code is changed. It must prove:

- How the trusted root directory handle is opened with the required directory
  access and sharing semantics. Do not assume `File::open(directory)` works.
- Metadata can be queried from the returned handle and identifies directories.
- A normal nested directory and regular file can be traversed.
- Symlinks and junctions are rejected as intermediate and final components.
- A reparse point is rejected based on the opened handle's attributes.
- File/directory type mismatches fail closed.
- Alternate data streams and reserved names are rejected before filesystem
  access.
- `create_new(true)` does not overwrite an existing file.
- A bounded read stops at limit + 1 and rejects oversized content.
- Replacing an intermediate path entry concurrently cannot redirect traversal
  outside the retained directory handle.

If root bootstrap, handle metadata, or the race test cannot be demonstrated,
do not adopt the crate as the production security boundary. Evaluate a small
Windows-specific implementation using native handle-relative APIs instead.

## Current implementation status

This document does not claim the TOCTOU issue is fixed. The current
`safe_path()`, `workspace_read`, `workspace_list`, and `workspace_create`
remain unchanged pending the Windows spike and CI evidence.

## References

- https://docs.rs/fs_at/0.2.1/fs_at/
- https://docs.rs/fs_at/0.2.1/fs_at/struct.OpenOptions.html
- https://docs.rs/crate/fs_at/0.2.1/source/src/win.rs
- https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-point-operations
