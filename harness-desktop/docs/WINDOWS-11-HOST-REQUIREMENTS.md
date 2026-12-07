# Windows 11 desktop host requirements

Status: target-platform specification and release checklist. This document does
not claim that the application has already been validated on a physical
Windows 11 installation.

## 1. Supported deployment target

- Primary host: ordinary Windows 11 x64 desktop PC in a standard interactive user session.
- Windows Server is not the deployment target.
- GitHub Actions hosted Windows runners are useful for compilation and automated tests, but their image is not evidence of runtime compatibility with a regular Windows 11 desktop.
- The Rust/Tauri application, local model runtimes, Gemma, MedGemma, model routing, local database, and tools execute on this Windows host.
- Android 10+ devices are remote clients. They do not host the models.

## 2. User-session and installation requirements

Release validation must verify:
- Installation and first launch from a non-administrator account.
- Application data, configuration, logs, and model metadata are stored under the current user's approved application-data directories, not beside the executable in a protected installation directory.
- The application does not require elevation for normal chat, model management, or local database operations.
- Uninstall removes application binaries and shortcuts without silently deleting user conversations, model files, or user-created documents.
- Upgrade preserves compatible user data and has documented rollback or recovery behavior.
- Paths containing spaces and non-ASCII characters work.
- Startup, shutdown, sleep/resume, and repeated launches do not leave orphaned inference processes or locked database files.

## 3. Network boundary

- The desktop API binds to loopback by default.
- LAN listening is disabled until the user explicitly enables it.
- LAN mode requires authenticated device enrollment, TLS, revocable sessions, request limits, and per-operation authorization.
- The raw model-runtime endpoint must never be exposed directly to the LAN.
- The application must not silently open inbound firewall rules. If a firewall exception is needed, explain the scope and require user approval.
- Test Windows network profiles (Private and Public); do not assume that a home network is always classified as Private.
- Verify that disabling LAN access returns the API to loopback-only operation.
- Verify behavior when the network adapter changes, the PC sleeps, or the server restarts.

## 4. Local privacy and process lifecycle

- Cloud inference and telemetry are disabled by default.
- Normal operation after model/runtime installation must not require internet access.
- Logs must exclude tokens, credentials, medical text, document contents, and full request bodies.
- Model processes must be started with bounded resources and terminated predictably when unloaded or when the application exits.
- Model files and the local database must remain inside configured user-owned storage locations.
- A user must be able to disable network access without disabling local inference.

## 5. Windows 11 release validation matrix

Record the exact Windows 11 edition, build, architecture, hardware, runtime version, and application commit for every manual run.

| Area | Required validation |
|---|---|
| Install | Fresh install as standard user; no unexpected elevation |
| Launch | Start, restart, and close from an ordinary desktop session |
| Storage | User profile paths, spaces, Unicode paths, permissions |
| Upgrade | Upgrade over existing user data; verify data preservation |
| Uninstall | Remove binaries without deleting user data unexpectedly |
| Network | Loopback default, explicit LAN enablement, firewall approval |
| TLS/API | Enrollment, authentication, revocation, expired sessions |
| Offline | Disable internet and verify local model operation |
| Runtime | Load/unload models, cancellation, timeout, clean process exit |
| Recovery | Sleep/resume, network loss, forced app restart, database recovery |
| Security | No secrets or medical content in logs; no raw inference port exposure |

A row is passed only when the test is executed on a regular Windows 11 desktop and the result, machine/build details, and tested commit are recorded.

## 6. CI interpretation

- `windows-latest` is a hosted GitHub Actions image. Use it for reproducible compilation, unit tests, packaging, and checks that do not depend on the interactive Windows desktop environment.
- Do not label a hosted-runner pass as a Windows 11 desktop runtime pass.
- A true automated Windows 11 runtime job requires a controlled Windows 11 self-hosted runner. Do not register one or expose a user's PC as a runner without explicit authorization and a separate threat review.
- Until such a runner exists, maintain a manual Windows 11 release-validation record and clearly mark it as not yet executed.

## 7. Release blockers

A release must not be described as Windows 11 validated until the release validation matrix has been executed on a regular Windows 11 desktop. A successful Windows hosted CI build alone is insufficient.
