# Dual-model runtime switching

Status: partially implemented. This document describes the current implementation on `feat/local-dual-model-agent` and separates verified behavior from remaining work.

## Current implementation

- `ManagedLlamaServer` owns at most one managed `std::process::Child` and retains the last launch configuration.
- A Tokio runtime-operation gate serializes direct agent inference, custom-agent inference, team specialist execution, role-bound profile activation, and routed inference. Manual lifecycle operations refuse to alter the process while the gate is occupied.
- Saved `general` and `medical` bindings map a role to a saved llama profile and an exact expected Model ID.
- When a binding exists, it is authoritative. The router activates that profile, polls its loopback `/v1/models` endpoint, and requires an exact Model ID match. It does not silently fall back to legacy routes if the binding is invalid or unavailable.
- The previous managed process configuration is snapshotted before a switch. If startup, readiness, or Model ID validation fails, the manager attempts to restore the previous process. A failed rollback marks the runtime unavailable.
- Main-agent and custom-agent requests retain the runtime gate through profile selection and inference. Team execution holds it for the complete team operation; medical team tasks are rejected until a dedicated safe medical team pipeline exists.
- Before an automatic role-bound switch, the RAM preflight reads the target GGUF file size and OS memory telemetry. It estimates target memory as 1.2× GGUF size, adds a 1 GiB reserve, and credits an estimate for the currently managed model that may be released. Missing telemetry or an insufficient estimate blocks the switch before stopping the current process.
- The RAM estimate is heuristic, not a guarantee. Actual use depends on context size, mmap behavior, backend, GPU offload, quantization, and other processes.

## Resource telemetry

- Host RAM telemetry is implemented for Linux, Windows, and macOS using OS-specific system interfaces.
- GPU telemetry currently queries the first reported NVIDIA GPU through `nvidia-smi`.
- AMD, Intel, and Apple GPU memory are not currently queried by this implementation. Missing NVIDIA telemetry is not evidence that no GPU exists.
- VRAM is advisory only. It is not a hard admission limit because GPU-layer offload is partial/configurable and telemetry coverage is incomplete.
- Do not infer that a model will fit in VRAM from the GGUF file size alone.

## Runtime contract

A routed inference must remain one serialized operation:

1. Acquire the runtime operation gate.
2. Resolve and validate the role binding and saved profile.
3. Run host-memory preflight. Treat the estimate as a conservative heuristic, not a measured prediction.
4. If the running process matches the requested profile, verify its API and exact Model ID.
5. Otherwise snapshot the previous known-good configuration and activate the requested profile.
6. Poll the loopback `/v1/models` endpoint with a bounded timeout.
7. Require the exact configured Model ID before sending inference.
8. Keep the operation gate until inference completes.
9. On activation or readiness failure, attempt rollback and verify the restored endpoint/model.
10. If rollback cannot be verified, expose the runtime as unavailable and do not send the prompt through a different model role.

## Concurrency and cancellation

- The operation gate prevents profile switching from interleaving with routed inference.
- Synchronous lifecycle commands use non-blocking gate acquisition and fail rather than interrupt an active inference.
- The backend now exposes `runtime_state` in the llama status response with the explicit states `stopped / starting / ready / switching / rolling_back / unavailable`. The Models UI displays the current state.
- `starting` means the process has spawned but readiness has not yet been confirmed. `ready` is set only after the managed API readiness check succeeds. A process exit without a successful restart is represented as `unavailable`.
- Role-bound activation uses an RAII cancellation guard. If its async future is dropped while waiting for startup, revalidating an already-running profile, or rollback, the guard synchronously stops the managed child and marks the runtime unavailable; it never leaves a half-started process reported as ready. Even a process previously marked `ready` is changed to `starting` before its API and exact Model ID are revalidated, so a readiness timeout cannot leave a stale `ready` state.
- If activation is cancelled during rollback, the guard also stops the in-progress restored child and marks the runtime unavailable. This deliberately prefers a stopped, explicit failure state over claiming that rollback completed.
- Cancellation cleanup clears stale process metadata (`binary`, `model`, `port`, launch config, log path, launch timestamp and health counters) and has unit coverage for unavailable-state transitions, metadata clearing and idempotent no-child cleanup.
- Readiness now has loopback HTTP integration tests using a local mock `/v1/models` server: successful model-list response, empty-list timeout, and rejection of non-loopback endpoints.
- Real child-process termination during cancellation and end-to-end rollback cancellation remain untested; the mock server does not emulate llama.cpp process lifecycle.
- The runtime uses a single managed inference process. It does not load Gemma and MedGemma concurrently.

## Model compatibility

- Saved llama profiles currently target GGUF files and llama.cpp-compatible launch parameters.
- This does not prove that every Gemma or MedGemma checkpoint is compatible with llama.cpp.
- Compatibility must be checked for the exact checkpoint, tokenizer, architecture, quantization, and backend version before recommending a profile. No generic MedGemma-to-GGUF compatibility claim is made here.

## Tests and verification status

Unit tests have been added for:
- exact Model ID matching;
- profile identity comparison;
- host-memory estimate rounding and insufficient/unknown telemetry;
- role separation and fail-closed routing.

The GitHub Actions runs associated with the currently inspected PR head were skipped because the PR remains a draft. Cargo formatting, compilation, Clippy, unit tests, process integration tests, and hardware-specific model loading have not been verified on that head. Do not treat the presence of tests as evidence that they pass.

## Remaining work

1. **Implemented partially:** expose the runtime state enum through the status API and display it in the Models UI. A stale-`ready` edge in the already-active profile path was corrected by setting `starting` before revalidation and guarding the entire readiness wait. Add broader transition tests and review every failure edge before treating the state machine as complete.
2. **Partially implemented:** activation cancellation now has RAII cleanup and state-transition unit tests. Add end-to-end cancellation tests with a controllable child process and verify rollback cancellation. Mock HTTP readiness coverage is now present.
3. Add deterministic tests using a local mock HTTP server and a fake child process.
4. Test concurrent routed requests and manual lifecycle operations under contention.
5. Add vendor-specific GPU telemetry only with a documented, testable source; retain advisory behavior where telemetry is unavailable.
6. Validate concrete Gemma and MedGemma checkpoints against the selected inference backend.
7. Run `cargo fmt --check`, `cargo check`, `cargo clippy --all-targets --all-features`, and `cargo test` in CI on a non-draft validation run, then perform Windows hardware testing.

## Дополнительные исправления жизненного цикла процесса

- Если запуск нового профиля отклонён из-за уже работающего процесса, состояние менеджера восстанавливается к предыдущему значению вместо ошибочного `starting`.
- Если проверка/остановка прежнего процесса завершается ошибкой до подтверждённого завершения, handle процесса сохраняется и предыдущее состояние восстанавливается.
- Если процесс был остановлен, но `wait()` завершился ошибкой, runtime помечается `unavailable`; неопределённое состояние не выдаётся за `ready`.
- При ошибке `wait()` в ручной команде остановки handle дочернего процесса возвращается менеджеру, чтобы последующая проверка статуса могла повторно проверить/забрать процесс.
- Добавлены тесты контракта сериализации всех значений RuntimeState в стабильный snake_case и проверки значения по умолчанию.

Эти изменения прошли проверку записи и повторного чтения через GitHub. Rust-тесты и Windows CI ещё не запускались, поэтому поведение дочернего процесса в реальной ОС пока не считается подтверждённым.

## Watchdog: защита от гонок и некорректного восстановления

- Результат HTTP health probe применяется только если порт всё ещё принадлежит текущему runtime и состояние остаётся `ready`. Ответ, полученный для предыдущего профиля во время переключения, игнорируется.
- Watchdog переводит runtime в `switching` перед остановкой дочернего процесса.
- Если остановка прежнего процесса не подтверждена, новый процесс не запускается; runtime помечается `unavailable`.
- Если запуск восстановленного процесса завершился ошибкой, runtime также переходит в `unavailable`, а не остаётся в `switching`.
- Добавлены unit tests для текущего порта, устаревшего порта и всех нетерминальных/не-ready состояний.

Проверено повторным чтением файлов GitHub. Исполнение Rust-тестов и системные тесты процессов пока не подтверждены.

## Проверка идентичности при восстановлении

- Watchdog автоматически восстанавливает процесс только если текущая конфигурация однозначно сопоставляется с одной сохранённой привязкой роли и Model ID.
- При отсутствии привязки или конфликтующих Model ID автоматический запуск запрещён.
- Проверка статуса процесса больше не запускает процессы побочно. Если дочерний процесс завершился, статус переводится в `unavailable`; восстановление выполняется через Model Router.
- После автоматического запуска runtime остаётся в `starting`. Перед использованием Model Router повторно проверяет API и точное совпадение Model ID. Один лишь HTTP 200 не означает готовность модели.
- Добавлены unit tests для отсутствующей, единственной и неоднозначной привязки Model ID.

Rust-тесты и end-to-end запуск реального llama-server ещё не выполнялись.

## Сериализация health probe и ручной перезапуск

- Health probe получает общий runtime operation gate до HTTP-запроса. Это исключает ситуацию, когда ответ старого процесса на повторно используемом порту ошибочно применяется к новому профилю.
- Ручной `restart_llama_server` теперь асинхронный и удерживает тот же gate на всём жизненном цикле перезапуска.
- Перед остановкой проверяется сохранённая однозначная привязка роли и Model ID.
- Результат `wait()` после остановки обязателен: при ошибке старый child handle сохраняется, runtime становится `unavailable`, новый процесс не запускается.
- После запуска выполняется readiness-проверка API и точное сравнение Model ID. Только после этого состояние меняется на `ready`.
- Ошибка readiness останавливает запущенный child через activation guard и оставляет runtime в `unavailable`.

Не проверено запуском: Rust compile/test, реальный llama-server и отмена команды во время 90-секундного readiness ожидания. Синхронный cleanup в `Drop` остаётся отдельной задачей аудита блокировок Tokio worker.

## Отмена переключения и проверка rollback

- `switch_llama_profile` теперь создаёт cancellation guard сразу после успешного запуска целевого процесса. Отмена команды во время readiness ожидания не должна оставлять непроверенный child в менеджере.
- Перед переключением проверяется однозначная привязка целевого профиля к Model ID.
- Целевой профиль переводится в `Ready` только после совпадения точного Model ID, а не только после HTTP-ответа.
- При неудачном старте новой модели проверяется автоматически восстановленный предыдущий процесс: API readiness и точный прежний Model ID.
- При неудаче readiness новой модели rollback также проверяет точный Model ID старого профиля. Неоднозначная или отсутствующая привязка приводит к fail-closed состоянию.
- Если rollback не подтверждён, runtime переводится в `Unavailable`, а не объявляется готовым.

Ограничения: синхронный `Child::wait` в `RuntimeActivationGuard::drop` и `ManagedLlamaServer::drop` пока остаётся. Это может кратковременно блокировать поток Tokio при отмене или завершении приложения; менять на фоновый reaper без отдельной синхронизации нельзя, иначе следующий запуск может столкнуться с ещё завершающимся процессом на том же порту.
