# Windows NtCreateFile integration spike

This isolated Windows-only crate pins `windows-sys = 0.61.2` and exercises a
small handle-relative file-open path using `NtCreateFile`.

## What is currently tested

- Compile-time verification of the `NtCreateFile`,
  `NtQueryDirectoryFile`, and `GetFileInformationByHandleEx` signatures
  against the pinned `windows-sys = 0.61.2` dependency.
- x64 ABI layout assertions for `OBJECT_ATTRIBUTES`, `IO_STATUS_BLOCK`,
  `UNICODE_STRING`, and `FILE_ATTRIBUTE_TAG_INFO`.
- UTF-16 single-component name construction, Windows component policy
  (ADS, reserved device names, forbidden characters, trailing dots/spaces,
  and the 255 UTF-16-unit component limit), and scoped `OBJECT_ATTRIBUTES`
  construction.
- Exact validation of the syscall status, `IO_STATUS_BLOCK.Status`, and
  `IO_STATUS_BLOCK.Information` before taking ownership of a returned handle.
- A real `NtCreateFile` open relative to a retained directory HANDLE.
- A test-only root bootstrap that opens the local drive root first, then traverses configured root components relative to retained directory handles and rejects a junction in an ancestor component.
- Configured-root rejection tests for UNC, device, and relative paths.
- Attribute inspection of opened file and directory handles and rejection of
  entries marked with `FILE_ATTRIBUTE_REPARSE_POINT`.
- File-symlink rejection and directory-junction rejection after a directory
  handle is opened with `FILE_DIRECTORY_FILE` and its attributes are inspected.
  The symlink test skips
  only when Windows reports error 1314 (the caller lacks symbolic-link
  privilege); other setup errors fail the test.
- A retained directory HANDLE continuing to reference the original directory after rename and replacement at its former path.
- An exclusive `FILE_CREATE` attempt that rejects an existing file without overwriting its contents, and creates a new file.
- A bounded `ReadFile` loop that reads at most the configured limit plus one sentinel byte, accepts a file exactly at the limit, rejects an oversized file, and rejects invalid UTF-8 when decoding text.
- A bounded `WriteFile` loop that handles successful partial writes, rejects zero or invalid byte counts, and checks the final file contents.
- Input-boundary tests for oversized and empty writes.
- Predicate-level tests showing that an unknown reparse tag is rejected whenever the opened handle reports `FILE_ATTRIBUTE_REPARSE_POINT`.
- A live, synchronous `NtQueryDirectoryFile` enumeration test using an 8-byte-aligned buffer and `FILE_ID_BOTH_DIR_INFORMATION`; it validates terminal `STATUS_NO_MORE_FILES`, rejects partial/unknown statuses and oversized `IO_STATUS_BLOCK.Information`, grows a zero-result buffer up to 1 MiB, and caps results at 10,000 entries.
- A bounds-checked parser for `FILE_ID_BOTH_DIR_INFORMATION` records: validates fixed header size, `NextEntryOffset` alignment and bounds, UTF-16 byte lengths, record boundaries, and a 1 MiB / 10,000-entry cap. Names remain UTF-16 code units.
- Live enumeration integration tests covering ordinary entries, empty directories, multiple buffer batches (300 entries), and junction discovery. Enumerated files/directories are reopened relative to the retained parent HANDLE; junction attributes are preserved and re-opening a junction is rejected.
- RAII closure through `CloseHandle` for handles created by the tested path.

## What this does not prove

This is an integration spike, not a production filesystem backend or a
complete security boundary. It does not yet cover:

- a real filesystem fixture carrying an arbitrary/third-party reparse tag (only the fail-closed attribute predicate is unit-tested);
- mount points and junctions at every path depth beyond the tested final
  directory-junction case;
- complete Windows path normalization for configured roots, including all drive-relative and namespace edge cases (the probe accepts only ordinary absolute drive-letter paths);
- adversarial high-frequency rename/replacement races (one retained-directory-handle rename/replacement case is covered);
- a complete Windows path normalization surface beyond the explicitly rejected
  ADS syntax, reserved device names, trailing dot/space, and tested root forms;
- adversarial concurrent directory mutation during enumeration or snapshot consistency (Windows may expose changes during a scan); forced partial-write simulation or write-failure injection;
- ordinary Windows 11 desktop validation.

The test runner is a hosted Windows runner, not a user's Windows 11 desktop.
Passing CI proves only the tested behavior on that runner and must not be
presented as a full filesystem security audit.

## Security constraints for future work

- Resolve exactly one validated component relative to a retained parent handle.
- Use `FILE_OPEN_REPARSE_POINT` and inspect the opened handle's attributes
  before any file-content I/O.
- Reject every reparse point, not just known symlink or junction tags.
- Never fall back to canonicalize-then-reopen path handling.
- Never use overwrite, supersede, truncate, or append dispositions for the
  workspace create path.
- On any unexpected NTSTATUS, IO status, Information value, or handle state,
  fail closed and release any returned handle.
- Keep this crate isolated until race tests, adversarial path tests, and
  Windows 11 validation are complete.

Production `WorkspaceFs` has not been changed or integrated.
