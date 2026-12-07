# Harness Desktop Build

Публичный репозиторий Harness Desktop. Здесь находятся исходный проект приложения и инфраструктура его сборки.

## Структура

- `harness-desktop/` — приложение Harness Desktop: Rust/Tauri backend, React frontend, документация и Windows filesystem crates.
- `.github/workflows/build-windows.yml` — ручная сборка Windows MSI/EXE установщиков.
- `.github/workflows/harness-checks.yml` — CI для frontend, Rust backend и Windows WorkspaceFs.

## Разработка

Рабочий каталог приложения — `harness-desktop/`.

Локальные команды из этого каталога:

```powershell
npm ci
npm run test:contract
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo check --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets
```

Windows WorkspaceFs проверяется отдельно:

```powershell
cargo fmt --manifest-path tools/windows-workspace-fs/Cargo.toml --all -- --check
cargo check --locked --manifest-path tools/windows-workspace-fs/Cargo.toml --all-targets
cargo clippy --locked --manifest-path tools/windows-workspace-fs/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path tools/windows-workspace-fs/Cargo.toml --all-targets
```

CI запускается для pull request и push в `main`, когда меняется каталог приложения. Workflow не получает секретов и не обращается к приватному репозиторию.

## Сборка установщиков

1. Откройте вкладку Actions.
2. Выберите **Build Harness Desktop**.
3. Нажмите **Run workflow**.
4. После успешного завершения скачайте артефакт `harness-desktop-installers`.

Сборка выполняется из текущего checkout этого репозитория, каталог приложения: `harness-desktop/`. Доступ к приватному репозиторию и PAT больше не требуются.

## История переноса

Исходный снимок импортирован из `maximnaumov20-alt/harness-desktop`, ветка `feat/local-dual-model-agent`, commit `bbfa0adcd426ea1f9e57a822086590174d24c3d7`. Дальнейшая разработка в этом репозитории ведётся в каталоге `harness-desktop/`.

Перенос исходников не означает, что приложение прошло сборку или тестирование. Результаты CI являются единственным основанием отмечать проверки как пройденные.
