# Windows WorkspaceFs

Windows-only, server-side filesystem adapter for the Harness host on Windows 11. The crate is integrated into the Tauri workspace commands and the agent's file tools on Windows. Non-Windows builds fail closed for these filesystem operations.

## Implemented

- RAII ownership of Win32 HANDLE values, explicit close reporting, ownership transfer, and rejection of null / INVALID_HANDLE_VALUE.
- Exact NTSTATUS and IO_STATUS_BLOCK.Information validation for existing-open and exclusive-create dispositions.
- Conservative single-component Windows name validation: traversal, separators, ADS syntax, reserved DOS device names, forbidden characters, trailing spaces/dots, and the 255 UTF-16-unit limit.
- Synchronous NtCreateFile traversal relative to retained parent directory handles, one validated component per native open. Directory opens deny delete sharing.
- FILE_OPEN_REPARSE_POINT, directory/non-directory options, and opened-object metadata checks. Reparse points are rejected for path traversal.
- Local drive-letter root bootstrap; relative, UNC, device, dot-segment, and reparse-ancestor roots are rejected. WorkspaceFs retains the full opened ancestor chain and denies delete sharing so the configured root and its ancestors cannot be renamed while the service is alive.
- Bounded handle-based ReadFile / WriteFile operations with a 100,000-byte limit, byte-count validation, zero-progress write rejection, and exact-limit sentinel reads.
- Native NtQueryDirectoryFile enumeration with aligned bounded buffers and defensive directory-record parsing.
- Directory listing reports reparse entries as metadata without following them.
- WorkspaceFs service provides list, bounded UTF-8 text read, and exclusive text create.
- Tauri `list_workspace`, `workspace_list`, and `workspace_read` use WorkspaceFs on Windows. The old canonicalize-then-open helper has been removed.
- Non-Windows workspace file operations return an explicit unsupported-platform error rather than falling back to path-based access.

## Approval-gated operations

- `workspace_create` is wired through the Rust `ApprovalCoordinator`: the agent pauses, exposes a redacted pending-action summary, and only the Rust coordinator releases the original arguments after a one-time approval decision. The tool also remains subject to the selected agent profile allowlist and is unavailable in medical requests.
- MCP tool execution uses the same per-action approval coordinator and is revalidated against the current server endpoint, enabled state, profile permissions, and live tool list before execution.
- Approval timeout, denial, replay rejection, and capability-consumption failure have unit tests; current GitHub Actions runner failures have prevented a fresh run of the full suite.

## Security boundaries and remaining work

- Every path component is opened relative to a retained directory HANDLE. No canonicalize-then-open fallback is used for workspace traversal.
- Reparse points may appear in listings, but are never followed by WorkspaceFs.
- The configured root is limited to local drive-letter paths. UNC and device namespace paths are unsupported.
- `create_text` uses exclusive create, bounded writes, and handle-based deletion marking if a write fails. The original write error is returned when rollback succeeds; if rollback fails, both errors are preserved. The Tauri tool is exposed only through the Rust per-action approval coordinator and profile allowlist; current-head CI verification is still pending.
- Additional hardening remains: adversarial high-frequency rename/replacement stress tests, deterministic partial-I/O failure injection, real fixtures for unusual third-party reparse tags, and broader error-path testing. The new handle-based rollback path needs Windows CI confirmation.
- Physical Windows 11 desktop validation remains a release gate. GitHub-hosted `windows-latest` runners are not a substitute for testing on the target consumer OS.

## Verification

- Earlier baseline commit `ec7c725a648ae4c29b9c91d7476b8995f400be1f` passed the dedicated Windows WorkspaceFs workflow. That result predates the latest root-pinning, rollback, and service-integration changes and must not be treated as verification of the current HEAD.
- The latest runs for commit `3b6cbbdcd3407f7424da9c9e6b47a2e0d77c9acc` were created, but the GitHub Actions jobs ended before runner assignment: `runner_id=0`, empty step lists, and unavailable job-log blobs. No fmt/check/Clippy/test steps ran in those attempts.
- The dedicated workflow includes formatting check, all-targets cargo check, Clippy with warnings denied, and all-targets tests. Their current-HEAD status is **unverified**.
- The main Harness CI is also **unverified** for the current HEAD. A physical Windows 11 desktop validation remains a release gate; GitHub-hosted `windows-latest` is not a substitute for testing on the target consumer OS.
