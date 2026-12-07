# Harness Android Client Architecture

Status: proposed architecture; no Android application code exists yet.
Target: Android 10 (API 29) and newer, including Android 14.
Server: a regular Windows 11 desktop PC (not Windows Server), running the Rust/Tauri backend and local model runtimes. Windows 11 is the primary target; Windows Server is not a deployment target.

## 1. Platform boundary

The Android application is a remote client, not a second inference host.

- Gemma, MedGemma, model routing, model lifecycle, SQLite agent memory, tool execution, and document processing remain on the Windows computer.
- Android provides the conversation UI, device enrollment, secure transport, upload/download UI, and an optional encrypted local cache for explicitly selected client-side data.
- Android must never silently fall back to a cloud model or upload data to a third-party service.
- A disconnected client must show a clear offline state. It must not pretend that a request was processed by a local model.

## 2. Android technology

- Kotlin.
- Jetpack Compose and Material 3 for UI.
- AndroidX lifecycle and navigation components.
- OkHttp for HTTPS transport, with bounded timeouts and response sizes.
- Kotlin serialization or Moshi for typed JSON DTOs; select one after checking the existing API contract.
- Android Keystore for device-held private keys and encryption key material.
- Room only if a persistent client-side cache is required. The Windows server remains the authoritative store.

Set minSdk = 29. Compile/target SDK versions and plugin versions must be selected together from currently supported Android Gradle Plugin, Kotlin, Gradle, and Compose compatibility matrices. Do not copy arbitrary version numbers into the initial project.

## 3. Suggested module layout

~~~text
android/
  app/
    src/main/
      AndroidManifest.xml
      java/dev/harness/android/
        app/
        auth/
        data/
        device/
        network/
        security/
        feature/chat/
        feature/models/
        feature/settings/
        feature/documents/
  build.gradle.kts
  settings.gradle.kts
  gradle/
    libs.versions.toml
  gradle.properties
~~~

Keep the first release as a single app module unless code ownership or build time justifies splitting it. Package boundaries should still separate UI, transport, authentication, and storage.

## 4. Enrollment and device identity

1. The Windows server displays a short-lived pairing challenge initiated by the user.
2. The Android user enters or scans that challenge while both devices are on a trusted network.
3. The Android client generates a device key pair in Android Keystore. Private key material must be non-exportable where the selected key algorithm and device support allow it.
4. The client submits the public key and pairing challenge over authenticated TLS.
5. The Windows server verifies the challenge, expiry, one-time use, and user approval before creating a device record.
6. The server issues a revocable device credential bound to that device key.
7. The user can view and revoke enrolled devices from the Windows application.

Do not use a permanent shared password embedded in the APK. Pairing challenges must be rate-limited, expire quickly, and be invalidated after successful use or repeated failures.

## 5. Transport security

- HTTPS only. Cleartext traffic must be disabled in the Android network security configuration.
- The server binds to loopback by default for desktop-only use. LAN access is an explicit setting with a clear warning and authenticated device enrollment.
- Do not expose the inference runtime's llama.cpp port directly to the LAN. Android talks only to the authenticated Harness API.
- Use TLS 1.2 or newer. Certificate provisioning and rotation must be designed before implementation.
- If certificate pinning is used, include a safe rotation strategy and backup pin. Pinning must not turn certificate renewal into a permanent lockout.
- Every request is authenticated and authorized on the server. Device identity is not a substitute for per-operation authorization.
- Enforce request body, response body, document upload, and concurrent request limits on both client and server.
- Apply bounded connect/read/write timeouts, cancellation, and retry only for idempotent operations.
- Never log access tokens, private keys, medical text, document contents, or full request bodies.

## 6. API contract

The Android client must use a versioned API contract implemented by the Windows Rust server. Candidate routes, subject to reconciliation with existing Tauri commands:

- GET /api/v1/health — server availability and protocol version, no sensitive data.
- POST /api/v1/devices/enroll — one-time pairing and public-key enrollment.
- POST /api/v1/session — obtain a short-lived session after device authentication.
- DELETE /api/v1/session — revoke the current session.
- GET /api/v1/devices and DELETE /api/v1/devices/{id} — list and revoke devices.
- POST /api/v1/chat — submit a user request.
- GET /api/v1/chat/stream — optional streaming transport, only after reconnect/cancellation semantics are specified.
- GET /api/v1/models — model profiles and runtime state, without exposing local filesystem paths.
- POST /api/v1/documents — bounded document upload after explicit user selection and confirmation.

These paths are proposals, not existing endpoints. Before implementing the Android client, define request/response DTOs, error codes, API version negotiation, cancellation semantics, and authorization rules in a shared contract. Do not expose generic filesystem, shell, or raw MCP endpoints to the phone.

## 7. Medical-data handling

- Medical content is transmitted only to the user's enrolled Windows server over the authenticated encrypted channel.
- Android must not include medical text in analytics, crash reports, notifications, clipboard previews, or diagnostic logs.
- The server remains responsible for medical consent, routing to MedGemma, and medical-memory isolation.
- The client must display which model handled the request and must not relabel a Gemma response as a MedGemma response.
- Do not persist medical conversations in the Android cache by default. If a local cache is later introduced, require explicit opt-in and protect it with Android Keystore-backed encryption.
- The application presents MedGemma as an information assistant, not a diagnostic or treatment service.

## 8. Offline behavior

- Display server connection state and last successful connection time.
- Do not queue sensitive or side-effecting requests for automatic execution after reconnection.
- A draft message may remain in transient UI state; persistent drafts require an explicit local-storage policy.
- Cached history, if implemented, must be clearly distinguished from live server data and support user-controlled deletion.
- Reconnection must re-authenticate and re-check device revocation and server API compatibility.

## 9. Android 10 and Android 14 verification

Required validation before release:

- Build with minSdk = 29 and install/run on an API 29 emulator or device.
- Run a separate API 34 test pass for Android 14 behavior.
- Verify TLS, certificate rotation, enrollment expiry, device revocation, session expiry, and server restart recovery.
- Verify process death, activity recreation, network changes, and interrupted uploads.
- Verify that cleartext connections are rejected.
- Verify upload size limits and malformed response handling.
- Verify that sensitive data does not appear in Logcat, crash reports, or notification previews.
- Verify compatibility with a Windows server on a private LAN and with the server bound to loopback only.
- Test multiple Android devices enrolled to one Windows server and revoke one device without invalidating the others.

No Android test is considered passed until it runs on the corresponding API level in CI or on a documented test device.

## 10. Implementation sequence

1. Inspect and document the existing Windows Rust command/API surface.
2. Define versioned HTTP DTOs and server-side authorization before exposing any network listener.
3. Implement Windows API listener with loopback default, explicit LAN enablement, TLS, pairing, session lifecycle, and rate limits.
4. Add Android Gradle project and a minimal Compose shell with API 29 minimum.
5. Implement enrollment, secure device credentials, and revocation.
6. Implement chat, model/runtime status, cancellation, and offline state.
7. Add bounded document transfer and explicit upload confirmation.
8. Add API 29 and API 34 automated test jobs.
9. Conduct a security review before enabling LAN access by default.

## 11. Release gates

The Android client is not release-ready until all of the following are true:

- Windows API listener is authenticated and TLS-protected.
- Device enrollment and revocation work end to end.
- The client cannot access raw inference ports or unrestricted desktop tools.
- API 29 and API 34 tests pass.
- Medical data is excluded from logs and unconsented persistent caches.
- Network access is disabled or restricted by default and never silently falls back to cloud services.
- Server and client API versions are compatible and incompatibility is reported clearly.
