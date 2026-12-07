# Windows fs_at spike

This isolated crate probes a narrow prerequisite for the workspace filesystem
redesign: opening a trusted Windows directory root with `std::fs::File::open`,
then traversing descendants relative to retained directory handles using the
exact `fs_at = 0.2.1` dependency.

Run on Windows:

```powershell
cargo test --manifest-path tools/fs-at-spike/Cargo.toml
```

The tests cover root-handle bootstrap, one-component directory traversal,
leaf-file access through the opened handle, rejection of a final-component
file and directory symlink rejection via `follow(false)`, metadata checks for ordinary objects, non-overwriting `create_new`, rejection of a junction used as the workspace
root, a directory-junction traversal attempt, and rejection of a junction reached
as the next component beneath an already-open ordinary directory handle, and
directory enumeration from a retained handle followed by no-follow reopening
and handle metadata validation, plus rejection of a junction discovered
in a directory listing when reopened relative to the retained parent handle.
The root-junction test accepts
`PermissionDenied`, `NotADirectory` (the reparse-point entry is opened but is
not exposed as a directory), or Windows error 1921
(`ERROR_CANT_RESOLVE_FILENAME`). The child-junction test accepts only a
reparse-point handle rejected by metadata or error 1921; other errors fail.

Latest verified run: GitHub Actions run `47761820497` completed successfully
for commit `4161b085e11bcdfaff82bafd18ea218102290a56`. `cargo fmt --check`,
Clippy with `-D warnings`, and all 11 Windows tests passed. The runner is a
hosted Windows runner, not a regular Windows 11 desktop installation.

The final-file symlink test skips only when Windows reports
`ERROR_PRIVILEGE_NOT_HELD` (1314) while creating the fixture; it does not treat
other creation failures as success. The test expects `fs_at` to reject the
no-follow open; version 0.2.1 does not return the reparse-point handle for
caller-side metadata inspection in this case.

This is not a production filesystem implementation. It does not yet test
directory symbolic-link variants, arbitrary reparse tags, alternate data streams,
high-frequency concurrent rename races, or all Windows access modes. A successful
run must not be interpreted as closing the application's existing TOCTOU issue.

A rename-and-replacement test checks retained-handle identity. The test
requires the rename to succeed, creates a replacement directory at the old
path, and verifies that the retained handle still reads the original
sentinel. This is a deterministic handle-identity probe, not a high-frequency
race stress test and not proof that every path operation is safe.


## Reparse-tag coverage and limits

The implementation deliberately rejects the generic
`FILE_ATTRIBUTE_REPARSE_POINT` bit on an opened handle instead of trying to
interpret an unknown tag. The spike currently exercises symbolic links and
mount-point junctions, but it does not prove that every third-party reparse
implementation can be opened safely with the selected no-follow flags.

Microsoft documents that third-party reparse points use
`REPARSE_GUID_DATA_BUFFER`, which contains a tag, a GUID, and opaque
implementation-defined data. The GUID is selected by the reparse-point
implementer; third-party tags are allocated by Microsoft and the tag/GUID
association is validated by the operating system. Consequently, fabricating
an arbitrary tag/GUID pair is not a valid general-purpose fixture and may be
rejected by the filesystem before the application can inspect it.

References:
- Microsoft Learn, `REPARSE_GUID_DATA_BUFFER`:
  https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-reparse_guid_data_buffer
- Microsoft Learn, third-party reparse-point requirements:
  https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_reparse_guid_data_buffer
- Microsoft Open Specifications, `REPARSE_GUID_DATA_BUFFER`:
  https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/a4d08374-0e92-43e2-8f88-88b94112f070

Before production integration, add a unit-level test for the generic
reparse-attribute predicate and, if a legitimate third-party reparse provider
is available in a controlled Windows test environment, add an OS-level
integration fixture for its assigned tag. Do not invent a tag or treat a
synthetic metadata test as proof of OS-level traversal behavior.


## Exact 0.2.1 Windows source review

The pinned source was reviewed from the published 0.2.1 crate (src/win.rs), not inferred from the public API documentation:

- open_at and open_dir_at call NtCreateFile with the supplied parent handle in OBJECT_ATTRIBUTES.RootDirectory. The crate passes path components as supplied; it does not translate separators. Production code must split and validate components itself and use native Windows separators only for a single component.
- With follow(false), both open paths request FILE_OPEN_REPARSE_POINT. open_dir_at also requests directory access. The spike's one-component-at-a-time traversal is required; passing a multi-component untrusted path would weaken the intended review boundary.
- After opening, the crate's private is_symlink calls FSCTL_GET_REPARSE_POINT, but classifies only IO_REPARSE_TAG_SYMLINK and IO_REPARSE_TAG_MOUNT_POINT. Therefore the application must still inspect MetadataExt::file_attributes() on every returned handle and reject the generic FILE_ATTRIBUTE_REPARSE_POINT bit before any read, write, or enumeration. The new predicate test checks this application-side rule; it does not simulate an OS third-party reparse point.
- create_new(true) maps to FILE_CREATE on Windows and also requests FILE_OPEN_REPARSE_POINT. The source documents atomic create semantics with filesystem caveats. Never combine this with truncate or append.
- The backend requests FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE. Retained directory handles therefore cannot be assumed to block rename; operations must remain relative to the retained handle.
- The backend contains unimplemented! branches for several unexpected successful IO_STATUS_BLOCK.Information values. Production adoption must account for this panic surface or use a backend whose behavior is fully handled. A panic must not be treated as a normal filesystem denial.
- The crate source review does not validate bootstrap of an absolute root path or its ancestor components. The application must define and test the trust boundary for the configured root itself, including whether any parent directory can be attacker-controlled or replaced.

Source:
- Exact crate source, tag 0.2.1, Windows backend: https://raw.githubusercontent.com/rbtcollins/fs_at/0.2.1/src/win.rs
- Public API and platform caveats: https://docs.rs/crate/fs_at/0.2.1/source/src/lib.rs
- Crate README: https://github.com/rbtcollins/fs_at/blob/0.2.1/README.md

This review narrows the candidate implementation but does not approve the crate as a production security boundary. The root bootstrap, panic surface, all reparse tags, and concurrent mutation behavior remain acceptance gates.

## Production decision (2026-12-07)

This experiment is **not approved as the production filesystem backend**.

Review of the exact published `fs_at 0.2.1` Windows source
([`src/win.rs`](https://docs.rs/crate/fs_at/0.2.1/source/src/win.rs))
found `unimplemented!` branches in the shared `do_create_file` status
handling for `FILE_SUPERSEDED`, `FILE_EXISTS`, `FILE_DOES_NOT_EXIST`,
and any other unrecognized `IO_STATUS_BLOCK.Information` value. These
branches can panic instead of returning an I/O error. They are marked by the
upstream source as not covered by tests. The same helper is used by multiple
open/create operations, so callers cannot treat the crate as a fail-closed
security boundary without addressing these branches.

The application will therefore **not add `fs_at` to production dependencies**
at this stage. The spike remains isolated as research/test evidence only.

The next implementation candidate is a small Windows-only adapter using
reviewed Windows APIs directly. It must:
- use a retained directory handle as `RootDirectory` for every descendant
  `NtCreateFile` call;
- pass exactly one validated path component per call;
- request `FILE_OPEN_REPARSE_POINT` and directory-only semantics for
  intermediate components;
- validate the opened handle's type and generic
  `FILE_ATTRIBUTE_REPARSE_POINT` bit before any I/O;
- initialize and validate `IO_STATUS_BLOCK` only after successful NTSTATUS;
- convert every unexpected `Information` value into a normal error, never a
  panic;
- close any handle returned on a rejected path;
- keep the configured root bootstrap and its ancestor trust assumptions
  explicit;
- have Windows integration tests for junctions, symlinks, rename races,
  create collisions, and read limits.

Only ordinary Windows 11 x64 is a production target. No Unix/macOS backend is
in scope. Android remains an API client and does not implement this filesystem
backend. This spike does not establish that the replacement adapter is already
implemented or secure.
