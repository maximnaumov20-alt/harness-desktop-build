# Harness Desktop 2.4.6: статус сборки и публичной подготовки

Срез состояния: 23 ноября 2026 года.

## Репозиторий и опубликованная сборка

- Репозиторий: `maximnaumov20-alt/harness-desktop`, основная ветка `main`.
- Текущая видимость: **private**. Изменения ниже не открывают репозиторий и не меняют его настройки видимости.
- Последний опубликованный релиз: `v2.4.6`.
- Успешная сборка релиза из `main` SHA `ab70a935f2d449e227ee4023abce579bb4112356`: [GitHub Actions run 44989386493](https://github.com/maximnaumov20-alt/harness-desktop/actions/runs/44989386493).
- Этот запуск подтвердил frontend contract tests, TypeScript/Vite build, Rust format/check/Clippy/tests и сборку Windows MSI/NSIS. Это подтверждение только указанного SHA, а не последующих изменений.

## Открытые Pull Requests

- [PR #7](https://github.com/maximnaumov20-alt/harness-desktop/pull/7): Windows Admin panel с двумя read-only диагностиками через штатный UAC. Три CI-проверки прошли на текущем SHA; ручная проверка UAC всё ещё нужна.
- [PR #8](https://github.com/maximnaumov20-alt/harness-desktop/pull/8): обновление интерфейса, светлая/тёмная темы и доступность. Последние CI-проверки на его SHA не стартовали из-за исчерпанной квоты.
- [PR #9](https://github.com/maximnaumov20-alt/harness-desktop/pull/9): исправление отмены UAC и ограничение GitHub file reads. Ветка основана на PR #7; сначала нужно включить исправления #9 в ветку #7, затем проверять итоговую ветку.
- [PR #10](https://github.com/maximnaumov20-alt/harness-desktop/pull/10): аудит приложения и подготовка к публичному открытию. Черновик; изменения не объединены с `main`.
- [PR #11](https://github.com/maximnaumov20-alt/harness-desktop/pull/11): отдельный черновик с пересекающимися изменениями release gate и draft CI. Не объединять отдельно от аудита PR #10 без сверки различий.

## Что добавлено в ветку PR #10

### Ограничения и безопасность приложения

- Ограничено потоковое чтение HTTP-ответов; добавлены лимиты истории чата, вывода агентов, аргументов инструментов, MCP-инструментов/схем и файловых списков.
- Загрузка установщика обновления переведена на потоковую запись с ограничением размера и SHA-256; хеш перепроверяется перед запуском.
- Ужесточена проверка URL официального GitHub Release asset.
- Усилены проверки указателей и размеров данных Windows Credential Manager.
- Исправлены создание файла в корне workspace, чтение журналов и конкурентные SQLite-миграции.
- Исправлен интервал GitHub OAuth Device Flow, включая ответ `slow_down`.

### Публичная инфраструктура

- Добавлены `SECURITY.md`, `CONTRIBUTING.md`, Dependabot, шаблон Pull Request и формы Issues.
- В README описаны участие в разработке и безопасная отправка сообщений об уязвимостях.
- Внешние GitHub Actions в активных workflow закреплены на полные commit SHA; Node.js в CI обновлён до 24.
- Добавлен CodeQL workflow для Rust, TypeScript/JavaScript и GitHub Actions. Он автоматически включится после перевода репозитория в public и пока не расходует Actions minutes в private.
- Draft PR пропускают Windows runners; при переводе в ready-for-review проверки запускаются.
- Release workflow запускается только после фактического merge PR в `main`, проверяет пять файлов версий, собирает merge commit и выполняет frontend/Rust/Windows build.
- Публикация требует SHA-256 digest установщиков. Старый publisher по произвольному push тега удалён.

## CI и фактическая проверка

- PR #10 остаётся draft. Его последние три workflow-запуска имеют результат `skipped` намеренно: новые draft guards не выделяют runners для черновиков.
- Более ранние запуски PR #10 завершались до первого шага с пустым списком steps и без журналов. Уведомление GitHub указывало на расходование 2 000 из 2 000 Actions minutes; сброс квоты указан на 1 декабря 2026 года.
- Успешного `cargo check`, Clippy, Rust tests, frontend build и Windows E2E для последнего SHA PR #10 пока нет. Не считать статические проверки заменой компиляции.
- После готовности PR к review нужно запустить все обязательные проверки на точном SHA и проверить реальные job logs, а не только итоговый статус.

## Блокеры до публичного открытия

1. **Лицензия не выбрана.** `LICENSE` намеренно не добавлен. Без лицензии публикация исходников не даёт пользователям стандартного разрешения на использование, изменение и распространение кода.
2. **OAuth scope слишком широкий.** Приложение запрашивает `repo` (read/write), хотя текущие GitHub-инструменты преимущественно читают данные. Нужна проверка минимально достаточной модели разрешений с сохранением доступа к приватным репозиториям.
3. **Полный secret scan не завершён.** Поиск типовых маркеров токенов/ключей в основной ветке не обнаружил совпадений, но ветки PR и вся Git-история не проверены. До открытия требуется сканирование всех refs и истории.
4. **Аудит зависимостей не завершён.** Полные `npm audit` и `cargo audit` не запускались. В Cargo.lock есть upstream-предупреждение RustSec о неподдерживаемом `chrono 0.4.45`; это не подтверждённая уязвимость приложения, но требует оценки.
5. **Нет защиты основной ветки.** Для `main` не настроены обязательные status checks/ruleset.
6. **Нет CI-подтверждения последнего кода.** Нужны успешные frontend, Rust, Windows build, E2E и model integration проверки на финальном SHA.
7. **Нужны ручные проверки Windows:** OAuth и Credential Manager, принятие/отмена UAC, обе темы, прокрутка чата, обновление, проверка digest и установка.
8. **Нужно проверить публикационные настройки GitHub:** private vulnerability reporting, Actions permissions, Dependabot alerts и ограничения для release workflow.

## Команды локальной проверки

```powershell
npm ci
npm run test:contract
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo check --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets
npm run tauri build
```

## Ограничения автоматических тестов

- Windows E2E проверяет сборку и запуск главного окна, но не проходит весь интерфейс мышью и клавиатурой.
- Model integration использует маленькую тестовую GGUF и CPU llama.cpp; это не проверяет CUDA-производительность или совместимость всех моделей.
- Ручные системные диалоги, OAuth consent, UAC, установка и удаление требуют тестирования на реальном Windows-компьютере.
- GitHub Actions SHA-256 digest обеспечивает проверку целостности загруженного файла, но не заменяет Authenticode-подпись издателя.
