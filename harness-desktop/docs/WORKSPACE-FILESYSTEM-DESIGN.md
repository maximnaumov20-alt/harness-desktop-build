# Workspace filesystem security design

Status: design proposal, not production implementation.

## 1. Problem statement

The current workspace helpers in `src-tauri/src/lib.rs` validate a relative path, resolve it with `canonicalize()`, and later reopen the resolved pathname with `File::open`, `read_dir`, or `OpenOptions::open`. The validation and the filesystem operation are separate. A concurrent rename or reparse-point replacement can change what a pathname refers to between those operations.

The current implementation therefore does not establish a race-resistant filesystem boundary. This document defines the intended replacement; it does not claim that the production vulnerability is fixed.

## 2. Security invariants

1. The configured workspace root is opened once as a directory handle. The opened object itself must be a directory and must not be a reparse point.
2. All descendant access is relative to an already-open directory handle. No descendant operation may reconstruct an absolute path and reopen it.
3. Every path component is validated before use. Reject absolute paths, drive/UNC prefixes, empty components, `.`, `..`, NUL/control characters, Windows reserved names, trailing spaces/dots, and alternate data stream syntax (`:`).
4. Every component is opened with no-follow semantics. Intermediate components must be opened as directories. A failed or ambiguous open is a denial, not a reason to fall back to pathname resolution.
5. After opening an object, inspect metadata from that handle before reading, writing, or enumerating it. On Windows reject any object with `FILE_ATTRIBUTE_REPARSE_POINT`, not only known symlink/junction tags.
6. Directory enumeration yields untrusted names, not trusted handles. Each entry must be reopened relative to the retained parent handle and revalidated before use.
7. Reads remain bounded (currently 100,000 bytes) and must reject oversize content and invalid UTF-8.
8. Creation must be exclusive and non-destructive. Never use truncate or append as a substitute for safe creation. Existing entries, including links, must cause failure.
9. Errors fail closed. There is no fallback to `canonicalize()` + pathname open.
10. Workspace filesystem access remains subject to the existing tool permission/approval policy. A filesystem-safe primitive does not itself authorize an agent action.

## 3. Windows implementation direction

The isolated `tools/fs-at-spike` experiment uses pinned `fs_at = 0.2.1` APIs to explore handle-relative operations. It is evidence for a possible implementation path, not a security certification.

Before production adoption:

- Pin the exact crate version and review its complete Windows implementation, including handle access/share flags and path parsing.
- Bootstrap the configured root with directory semantics and open-reparse-point semantics, then reject reparse-point metadata on the returned handle.
- Traverse one component at a time using the current directory handle and `follow(false)`. Do not pass a multi-component untrusted path to a single call.
- Verify every returned handle's type and reparse attribute before using it.
- Treat unsupported operations, unexpected OS error codes, and unknown filesystem behavior as denial.
- Verify that the crate's Windows implementation does not silently follow intermediate reparse points. The existing spike demonstrates selected cases only.
- Do not use truncate operations. Do not assume that a successful `create_new` test proves safety on every filesystem or network share.

The Windows reparse-point attribute check is deliberately tag-agnostic: the application should reject the reparse-point attribute without trying to interpret third-party tags. An OS-level third-party reparse fixture requires a legitimate provider/tag in a controlled environment; inventing a synthetic tag is not valid evidence.

## 4. Additional Windows acceptance gates from exact crate-source review

The exact fs_at 0.2.1 Windows backend (src/win.rs) has several implications:

- Its internal reparse classifier recognizes only symbolic-link and mount-point tags. The application must inspect the generic reparse attribute on each opened handle before I/O.
- Its NtCreateFile calls use the retained parent handle as RootDirectory, but paths are not separator-normalized. Production traversal must validate and open one component at a time.
- The backend shares handles with FILE_SHARE_DELETE. Rename of an opened directory is expected to remain possible; correctness must come from subsequent relative operations against the retained handle.
- create_new maps to FILE_CREATE and must not be combined with truncate/append. The crate documents filesystem-dependent atomicity caveats.
- Exact published source review found `unimplemented!` branches in the shared `do_create_file` status handling for `FILE_SUPERSEDED`, `FILE_EXISTS`, `FILE_DOES_NOT_EXIST`, and all other unrecognized `IO_STATUS_BLOCK.Information` values. Upstream marks these branches as not covered by tests. Because the helper is shared by open/create operations, `fs_at 0.2.1` is not approved as the production security boundary. Do not add it to production dependencies unless the panic paths are removed in a reviewed upstream fix/fork and the exact behavior is covered by Windows tests.
- The current implementation candidate is a small Windows-only adapter using reviewed Windows APIs directly. Every unexpected status value must become a normal error, never a panic; returned handles must be closed on rejection. This is a design direction, not implemented code.
- Opening the configured absolute root still requires a separate trust analysis. Checking the final root handle's reparse attribute does not by itself prove that attacker-controlled ancestor components were not traversed during bootstrap.

These are additional gates, not proof that the backend is unsafe or safe. The spike has not tested arbitrary third-party tags or every root-ancestor race.

## 4.1 Native API contract review (2026-12-07)

The Windows adapter must be designed against the documented user-mode
`NtCreateFile` contract, not inferred from the similarly named kernel API:

- Microsoft documents `OBJECT_ATTRIBUTES.RootDirectory` as a directory
  handle obtained by a preceding `NtCreateFile` call; a non-null value makes
  `ObjectName` relative to that directory. The production adapter should
  therefore acquire its initial trusted directory handle through
  `NtCreateFile`, then use that retained handle for each single-component
  descendant open.
- `FILE_OPEN_REPARSE_POINT` bypasses normal reparse processing for the
  final object being opened. It does not by itself establish that no
  intermediate component was reparsed; this is why every descendant call
  must contain exactly one validated component and use the retained parent
  handle.
- `FILE_DIRECTORY_FILE` requests a directory object, while
  `FILE_NON_DIRECTORY_FILE` rejects a directory. Directory opens must not
  request file data read/write access.
- `FILE_CREATE` fails if the name already exists and is the appropriate
  non-overwriting disposition for exclusive creation. Do not use
  `FILE_OPEN_IF`, `FILE_OVERWRITE`, `FILE_OVERWRITE_IF`, or
  `FILE_SUPERSEDE` for workspace creation.
- Microsoft documents the possible successful `IO_STATUS_BLOCK.Information`
  values as `FILE_CREATED`, `FILE_OPENED`, `FILE_OVERWRITTEN`,
  `FILE_SUPERSEDED`, `FILE_EXISTS`, and `FILE_DOES_NOT_EXIST`. Each
  operation must accept only the exact value expected for its chosen
  disposition; every other value must close any returned handle and produce
  an error. Never assume that NTSTATUS success alone proves the requested
  disposition happened.
- The general `OBJECT_ATTRIBUTES` page documents `OBJ_DONT_REPARSE`, but
  the user-mode `NtCreateFile` page describes its Attributes field as zero
  or `OBJ_CASE_INSENSITIVE`. Because those published contracts are not
  aligned, the adapter must not rely on `OBJ_DONT_REPARSE` as its sole
  security control. The required per-component no-follow open and
  post-open reparse-attribute rejection remain mandatory.

The configured root bootstrap should begin at the volume root, reject UNC
and device paths in the user-facing workspace configuration, and traverse
each remaining component with the same handle-relative rules. The initial
volume namespace and drive-letter mapping are part of the trusted Windows
OS boundary and must be documented. This design still needs a Windows 11
integration test proving the exact root-open sequence and rejecting a
configured root containing a symlink/junction at any component.

Primary references:
- Microsoft Learn, NtCreateFile:
  https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntcreatefile
- Microsoft Learn, OBJECT_ATTRIBUTES:
  https://learn.microsoft.com/en-us/windows/win32/api/ntdef/ns-ntdef-_object_attributes
- Rust windows-sys 0.61.2 binding signature:
  https://docs.rs/windows-sys/0.61.2/windows_sys/Wdk/Storage/FileSystem/fn.NtCreateFile.html

This is an API contract review, not an implementation or security approval.

## 4.2 Native enumeration spike results (2026-12-07)

The isolated `tools/windows-ntcreatefile-binding` probe now exercises a live
synchronous `NtQueryDirectoryFile` call on a retained directory handle. The
probe parses bounded `FILE_ID_BOTH_DIR_INFORMATION` records and reopens each
returned name relative to the retained parent handle before accepting it.

The following hosted Windows CI checks passed for commit
`9c011b27f24a547a14826dedc6feea35efd7e765`:

- Windows NtCreateFile binding probe: formatting, exact pinned binding,
  Clippy, and x64 ABI checks passed.
- Windows filesystem handle spike: formatting, Clippy, and isolated tests
  passed.
- Live enumeration tests cover an empty directory, 300 entries across
  multiple query batches, unique returned names, and a junction entry whose
  subsequent handle-relative open is rejected.

These results validate only the isolated test harness on a hosted Windows
runner. They do not validate the production adapter, high-frequency concurrent
mutation behavior, arbitrary third-party reparse providers, or ordinary
Windows 11 desktop runtime behavior. The main Harness checks, Windows E2E, and
model integration smoke workflows were skipped for this commit; they must not
be reported as passing.

The production implementation remains unchanged. The existing
`canonicalize()` followed by pathname-based `File::open` / `read_dir` /
`OpenOptions::open` flow remains a TOCTOU limitation. The next implementation
step is to define and test the production adapter's ownership and error
contracts separately from this test-only probe, then integrate it only after
the full acceptance matrix is met.

## 5. Supported platform scope

The production server target for this project is ordinary Windows 11 x64. The workspace filesystem implementation is Windows-only. Android is an authenticated API client and does not access the server workspace through a local filesystem backend.

- Do not add Unix/macOS backends or platform abstractions without a separate product requirement.
- Compile-time platform guards must prevent the Windows-specific implementation from being accidentally built on unsupported targets.
- On unsupported targets, workspace filesystem operations must be unavailable or return an explicit unsupported-platform error; they must never fall back to the current pathname-based implementation.
- CI on hosted Windows runners is useful for compilation and automated tests, but a separate runtime validation on an ordinary Windows 11 desktop remains mandatory.

## 6. Proposed Rust API boundary

Keep platform-specific handle operations behind a small module, for example:

- `WorkspaceFs::open_root(configured_root)`
- `WorkspaceFs::list(relative_dir)`
- `WorkspaceFs::read(relative_file, max_bytes)`
- `WorkspaceFs::create_new(relative_file, bytes)`

The public API accepts validated relative paths and returns domain errors. It must not expose raw absolute descendant paths to callers. The Windows implementation owns root and intermediate handles for the full operation.

The Tauri command/tool layer should preserve existing user-facing result formats and limits. It should not duplicate path traversal logic. If the implementation cannot provide equivalent guarantees on a platform, workspace filesystem tools must be disabled on that platform rather than silently downgraded.

## 7. Creation and partial-write handling

Exclusive creation prevents replacement but does not make a multi-step write transactional. If a write fails after file creation, the implementation may leave a partial file. The first production version should report this explicitly and must not claim atomic replacement.

A temporary-sibling + rename design is deferred until a handle-relative, race-resistant rename primitive has been verified for the target platform. Never fall back to path-based rename after validating a parent path.

## 8. Required test matrix

### Path policy
- Empty path handling for list-root only.
- Absolute, UNC, drive-prefixed, parent, dot, repeated-separator, trailing-separator paths.
- ADS syntax, NUL/control characters, reserved device names, trailing spaces/dots.
- Unicode names and both accepted separator forms.
- Extremely long path/component and malformed input.

### Handle and reparse behavior
- Ordinary root, file, and nested directory.
- Root symlink/junction rejection.
- Final-component file and directory symlink rejection.
- Intermediate-component symlink/junction rejection.
- Listed reparse entry is rejected when reopened.
- Any reparse attribute is rejected, including unknown tags where a legitimate fixture exists.
- Root rename/replacement after root handle acquisition.
- Intermediate directory rename/replacement after handle acquisition.
- Concurrent replacement stress tests, with no outside sentinel access.
- Access denied, sharing violation, missing path, and unexpected OS errors fail closed.

### Data and limits
- Read exactly at limit and one byte over limit.
- Invalid UTF-8.
- Directory listing cap and deterministic sorting.
- Exclusive create on existing file, directory, and link.
- Partial write/error behavior.
- Repeated create and concurrent create attempts.

### Platform validation
- Run Windows tests on a real Windows 11 machine in addition to hosted CI.
- Do not create or maintain a Unix/macOS filesystem backend for this product scope.
- Keep hosted Windows runner results labelled accurately; a hosted `windows-latest` result is not proof of ordinary Windows 11 desktop runtime behavior.

## 9. Production acceptance gates

Do not replace the current helpers until all of the following are true:

1. The selected crate/API behavior has been reviewed against its exact pinned source.
2. Root and component traversal semantics are demonstrated by tests.
3. All returned handles are validated before I/O.
4. Reparse-point rejection and race tests pass on Windows.
5. Unsupported non-Windows targets cannot fall back to pathname-based workspace operations; the Windows-only module is compile-time guarded.
6. Existing frontend/Tauri command contracts are preserved.
7. `cargo fmt`, `cargo check`, `cargo clippy`, and `cargo test` pass in the applicable Windows CI workflow.
8. A real Windows 11 runtime validation is recorded separately from hosted CI.

Until then, the current workspace path helpers remain a known security limitation and must not be described as race-resistant.


## 10. Implementation status (2026-12-07)

This section supersedes earlier statements in sections 2, 6, 7, and 9 that describe
the production adapter as not yet implemented. The Windows-only crate
`tools/windows-workspace-fs` is now integrated into the Tauri workspace
filesystem read/list paths.

Implemented in the current branch:

- `WorkspaceFs` retains the configured root and ancestor directory handles.
  Root bootstrap rejects relative, UNC, and device paths, then walks local
  drive paths component by component.
- Descendant traversal uses the pinned `windows-sys = 0.61.2` native
  `NtCreateFile` binding, one validated component per call, with
  `FILE_OPEN_REPARSE_POINT`, post-open metadata checks, and explicit
  NTSTATUS / `IO_STATUS_BLOCK.Information` validation.
- Directory handles deny delete sharing while retained, preventing rename
  and replacement of traversed directories through ordinary share-respecting
  Win32 opens. This is not a claim against kernel-mode or raw-volume actors.
- Directory listing uses bounded `NtQueryDirectoryFile` enumeration and
  returns entry metadata without following reparse points.
- Reads are bounded to 100,000 bytes and reject invalid UTF-8.
- Exclusive file creation and bounded writes are implemented. A failed write
  attempts handle-based deletion marking; if rollback fails, both the write
  and rollback errors are preserved.
- Tauri workspace listing and tool listing/read use `WorkspaceFs` on Windows.
  Unsupported targets fail closed. The old canonicalize-then-open workspace
  helpers have been removed from active paths.
- `workspace_create` remains disabled in the Tauri tool dispatcher. A
  predicate marks it as requiring explicit approval, but a complete,
  per-invocation approval protocol enforced by Rust and surfaced in the UI
  is not implemented. Do not enable this tool yet.

Verification and remaining gates:

- The isolated WorkspaceFs CI previously passed 26 tests on a hosted Windows
  runner. This is not a Windows 11 desktop runtime test.
- The partial-write rollback test has been added, but the latest main Harness
  workflow for commit `7945fb3ea3046563c96e196979ef82bac5d56374` was observed
  cancelled during a competing workflow run. A later push-triggered run for
  the same commit was still in progress at the time of this update. Do not
  treat the new rollback path or current Tauri integration as fully CI-verified
  until a completed successful run is recorded.
- Real Windows 11 x64 desktop validation remains outstanding.
- Adversarial high-frequency rename/replacement stress tests, deterministic
  partial-I/O fault injection, legitimate unknown-reparse-provider fixtures,
  and broader error-path tests remain outstanding.
- A failed rollback can leave a partial file marked for deletion or, if the
  OS refuses deletion, an incomplete file. The error is surfaced; the code
  does not claim transactional writes.
- The directory sharing policy is a cooperative Windows sharing boundary,
  not a universal defense against privileged filesystem manipulation.
- The public `open_workspace_root` helper is a convenience API that returns
  only the final root handle. Production `WorkspaceFs` retains the complete
  ancestor chain for the lifetime of the service.

The supported server target remains ordinary Windows 11 x64. Hosted Windows
CI validates compilation and automated behavior only; it does not replace
runtime validation on Windows 11 desktop.
