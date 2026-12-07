## [2.4.6] - 2026-11-22

### Added and improved
- Добавлен экран Updates для проверки приватных GitHub Releases и загрузки Windows-установщика с проверкой SHA-256 digest.
- Добавлено подключение GitHub через OAuth Device Flow с хранением токена в Windows Credential Manager.
- Исправлена прокрутка истории чата с сохранением позиции чтения.
- Запуск вспомогательных процессов Windows переведён в режим без видимых окон консоли.
- Уточнены CI-проверки и воспроизводимость сборки.

### Validation notes
- CI подтверждает сборку Windows-приложения, запуск главного окна и тест локальной GGUF через llama.cpp.
- Ручная проверка OAuth, прокрутки на целевой машине и полного сценария установки/обновления остаётся обязательной.

## [2.4.5] - 2026-11-21

### Fixed and hardened
- Отключены HTTP redirects во всех клиентах локальных LLM и MCP endpoint.
- Кнопки рабочей папки, контекста и верхней панели подключены к соответствующим разделам.
- Исправлена отображаемая версия приложения.
- Добавлены тесты проверки относительных путей и создания защищённого HTTP-клиента.
- Добавлен статический контрактный тест React-to-Tauri: проверка соответствия frontend-вызовов зарегистрированным Rust-командам и ключевых связей UI.
- Контрактный тест подключён к основному Windows CI и Windows E2E workflow.
- Windows E2E smoke test проверяет запуск приложения и наличие главного окна; полная интерактивная проверка всех функций ещё не реализована.
- Актуальный статус сборки и тестов определяется по GitHub Actions для конкретного SHA, а не по результатам локальной среды аудита.

# Changelog

## [2.4.4] - 2026-11-21

### Fixed
- Добавлен системный диалог выбора папки для каталога GGUF-моделей через Tauri Dialog Plugin.
- Кнопка «Выбрать папку» подставляет выбранный путь и сбрасывает старый список найденных моделей.
- Добавлено разрешение `dialog:allow-open` в capability приложения.

## 2.4.3 — Local endpoint validation hardening

- Centralized loopback-host validation using parsed IP addresses instead of accepting any hostname beginning with `127.`.
- Rejects API and MCP URLs containing embedded credentials, query strings, or fragments.
- Applied endpoint validation to chat, model listing, model server checks, Model Router candidates, specialist agents, orchestrator synthesis, and retry candidates.
- Added Rust unit tests for accepted/rejected API and MCP endpoints.
- Lockfiles were not generated: Cargo is not installed in the preparation environment, and npm registry access timed out. Do not treat dependency resolution as reproducible until `Cargo.lock` and `package-lock.json` are generated on a connected build machine.
- Rust compilation, tests, frontend build, and Windows packaging remain unverified.

# Harness Desktop 2.4.3

Локальная агентная desktop-платформа на Rust + Tauri 2 для GGUF-моделей, обслуживаемых через `llama-server` (llama.cpp). В проект входят чат, пользовательские агенты, локальные инструменты, MCP Streamable HTTP, SQLite-память и визуальный редактор workflow.

## Возможности 2.2.0 — API Health Watchdog

- Помимо проверки процесса, приложение проверяет HTTP endpoint `http://127.0.0.1:<port>/health` управляемого llama-server.
- Проверка выполняется с коротким тайм-аутом и отображает HTTP-статус или причину недоступности.
- Проверка API выполняется вместе с опросом статуса процесса каждые три секунды; результат показывается в карточке процесса.
- Недоступность API сама по себе пока не вызывает автоматический перезапуск: сервер может ещё загружать крупную модель, поэтому агрессивное восстановление могло бы прерывать нормальный старт.

## Возможности 2.1.0 — Runtime Watchdog

- Интерфейс опрашивает состояние управляемого дочернего `llama-server` каждые три секунды, пока приложение открыто.
- Если процесс завершился, при следующем опросе выполняется одна попытка автоматического запуска с последней сохранённой конфигурацией и путём журнала.
- Защита от бесконечного цикла: только одна автоматическая попытка восстановления на цикл запуска. Новый ручной запуск или ручной перезапуск сбрасывает ограничитель.
- Watchdog обнаруживает завершение процесса, но не зависание живого процесса и не проверяет готовность HTTP API. Автоматический restart при неотвечающем API не заявляется.

## Возможности 1.0.0

- Подключение к OpenAI-compatible API `llama-server`.
- Пользовательские агенты с собственными endpoint, Model ID, системными инструкциями и разрешёнными инструментами.
- Встроенные инструменты: калькулятор, список файлов, чтение текстовых файлов и создание новых файлов в рабочей папке.
- MCP-клиент для локальных Streamable HTTP серверов (`initialize`, `tools/list`, `tools/call`).
- SQLite-память с поиском по ключевым словам.
- Редактор workflow до 20 узлов, зависимости, условия запуска, подтверждение перед запуском и параллельное выполнение независимых узлов (до четырёх одновременно).
- Постоянная очередь задач с приоритетами от -10 до +10.
- Фоновый запуск workflow, журнал и восстановление прерванных запусков.
- Кооперативная отмена workflow на безопасной границе между пакетами узлов.

## Возможности 1.5.0 — System Monitor

- Системная телеметрия CPU/RAM: число логических CPU и доступная/занятая/общая память.
- NVIDIA GPU мониторинг через `nvidia-smi`: модель GPU, VRAM total/used/free и процент загрузки.
- В интерфейсе Models доступна ручная команда обновления показателей; данные не подменяются оценками.
- Если NVIDIA GPU или `nvidia-smi` не обнаружены, приложение явно показывает ограничение. AMD/Intel GPU-адаптеры пока не реализованы.
- Сбор телеметрии не запускает процессы, не меняет параметры GPU и не управляет жизненным циклом llama-server.

## Возможности 1.6.0 — Local Model Manager

- Поиск файлов `.gguf` в указанной папке (только один уровень, без рекурсивного обхода).
- Запуск выбранной модели через указанный `llama-server` с параметрами модели, loopback host `127.0.0.1`, порт, контекст и число GPU layers.
- Управление одним процессом llama-server, запущенным самим Harness: статус, PID и остановка.
- При завершении приложения управляемый дочерний процесс получает команду остановки.
- Проверка путей к исполняемому файлу и GGUF, диапазонов параметров; произвольная командная строка не принимается.
- Менеджер не загружает модели в VRAM самостоятельно: этим занимается llama.cpp. Подбор GPU layers остаётся ручным; оценка из 1.7.0 является только ориентиром по размеру файла GGUF.
- Вывод stdout/stderr процесса пока отключён, поэтому диагностические логи llama-server не отображаются в Harness.

## Возможности 1.9.0 — Runtime Supervisor

- stdout и stderr управляемого `llama-server` направляются в локальный файл `llama-server.log` в каталоге логов приложения (с fallback в каталог данных).
- В менеджере доступны путь к журналу, последние данные журнала (до 128 KiB), PID, статус и код/причина последнего завершения.
- Добавлен ручной перезапуск последнего профиля запуска без повторного заполнения полей.
- Проверки бинарного файла, GGUF, loopback host и диапазонов параметров применяются и при перезапуске.
- При штатном завершении приложения `Drop` пытается остановить дочерний процесс.
- Автоматический watchdog/restart после аварии и ротация логов пока не реализованы.

## Возможности 1.7.0 — Resource Guard

- Общая очередь генерации с лимитом в два одновременных LLM-запроса. Дополнительные запросы ожидают свободный слот.
- Ограничитель подключён к обычному чату, пользовательским агентам, специалистам мультиагентной команды и синтезу Orchestrator.
- В боковой панели показывается снимок числа активных запросов и доступных слотов; его можно обновить вручную.
- В Local Model Manager отображаются размер выбранного GGUF, оценка веса с запасом 15% и свободная NVIDIA VRAM, если `nvidia-smi` доступен.
- Оценка VRAM намеренно эвристическая: она не знает точную архитектуру модели, размер KV cache, CUDA/runtime overhead и распределение слоёв. Она не меняет `-ngl` автоматически и не гарантирует, что модель поместится в GPU.
- Управление несколькими параллельно запущенными llama-server и автоматическая выгрузка моделей не реализованы.

## Требования

- Windows 11 x64.
- Rust stable и Visual Studio Build Tools с workload «Desktop development with C++» (MSVC).
- Node.js 20+ и npm.
- Для CUDA: подходящая сборка `llama-server` и совместимый CUDA runtime/driver.

## 1. Запуск локальной GGUF-модели

Пример для уже установленного llama.cpp:

```powershell
llama-server.exe -m "D:\Models\model.gguf" --host 127.0.0.1 --port 8080 -c 8192
```

Оставьте сервер запущенным. API по умолчанию в Harness: `http://127.0.0.1:8080/v1`. Для работы инструментов нужна модель и chat template с поддержкой tool/function calling.

## 2. Установка и запуск

В PowerShell из каталога проекта:

```powershell
npm install
npm run tauri dev
```

Проверка frontend отдельно:

```powershell
npm run build
```

## 3. Сборка Windows

```powershell
npm run tauri build
```

Артефакты Tauri появятся в `src-tauri/target/release/bundle/`.

## Очередь workflow

1. Создайте хотя бы одного пользовательского агента в разделе Agents.
2. В разделе Workflows создайте и сохраните сценарий с узлами.
3. Введите задачу и выберите приоритет.
4. Нажмите «В очередь», чтобы сохранить запуск в SQLite.
5. Нажмите «Запустить следующую из очереди», чтобы взять задачу с наивысшим приоритетом. При одинаковом приоритете первой запускается более ранняя задача.
6. Пока workflow выполняется, можно запросить отмену. Запрос применяется после завершения текущего пакета узлов; уже отправленный запрос к модели не прерывается мгновенно.

Прямой запуск кнопкой «Запустить сейчас» обходит очередь, но также выполняется в фоне. Интерфейс обновляет состояние запуска по его ID.

## Хранение данных

База `harness-memory.sqlite3` находится в системном каталоге данных приложения Tauri. В ней хранятся память, профили агентов, MCP-серверы, workflow и история запусков. Миграции добавляют поля очереди к существующим базам автоматически. ZIP исходников не содержит пользовательскую базу.

## Безопасность и ограничения

- По умолчанию локальные API endpoints должны указывать на loopback; не публикуйте `llama-server` в интернет без отдельной защиты.
- Файловые инструменты ограничены выбранной рабочей папкой и не перезаписывают существующие файлы.
- MCP разрешён только для локальных HTTP endpoints; подключайте только доверенные серверы.
- Очередь не запускает задачи автоматически в фоне после старта приложения: пользователь вручную запускает следующую задачу.
- Отмена кооперативная, не прерывает текущий HTTP-запрос модели.
- Семантическая vector memory, полноценный GPU/VRAM мониторинг и MCP STDIO пока не входят в релиз.

## Статус проверок

Исходный проект подготовлен, но в среде создания отсутствуют Cargo/Rust toolchain, а установка npm-зависимостей завершилась по тайм-ауту. Поэтому Rust compilation, TypeScript production build и Windows installer **не подтверждены**. Выполните команды из разделов 2–3 на целевой Windows-машине и сохраните вывод ошибок, если они появятся.


## Runtime diagnostics (1.1.0)

В правой панели нажмите «Диагностика runtime». Harness проверяет `/v1/models` и дополнительно пытается получить `/health`, `/props` и `/slots` на корневом endpoint llama.cpp (без суффикса `/v1`). Дополнительные endpoint необязательны: сервер может поддерживать только OpenAI-compatible API. Сведения выводятся как диагностические данные, а не как точные показатели GPU/VRAM. Для мониторинга видеопамяти потребуется отдельный системный адаптер под Windows/Linux.


## Model Router (1.2.0–1.3.0)

В разделе Models можно зарегистрировать несколько локальных OpenAI-compatible endpoint и Model ID. Для каждого профиля задаются роль (`fast`, `general`, `reasoning`, `code`) и приоритет от -10 до +10. Маршрутизатор классифицирует текст задачи по эвристикам, сортирует профили и проверяет `/v1/models`; недоступные профили пропускаются.

В 1.3.0 маршрутизация подключена к реальным исполнителям:
- Обычный чат выбирает модель перед отправкой запроса.
- Пользовательские агенты и узлы Workflow выбирают модель по содержимому задачи, сохраняя собственную модель профиля как резерв, если реестр пуст или подходящие модели не подтвердились.
- Команда из Research, Planner, Reviewer и Orchestrator получает отдельное решение маршрутизатора для каждой роли.
- В журнал событий записывается выбранный профиль или причина возврата к настройке по умолчанию.

Ограничение: маршрутизация эвристическая и проверяет наличие Model ID через `/v1/models`. Retry Engine 1.4.0 отдельно повторяет запрос генерации на резервных профилях при сетевых сбоях и временных HTTP-статусах.


## Retry Engine (1.4.0)

В одиночном чате и пользовательских агентах временные сбои генерации обрабатываются повторными попытками. Сначала используется выбранная маршрутизатором модель, затем до двух резервных включённых профилей из реестра моделей (в порядке приоритета). Повтор выполняется при сетевой ошибке, HTTP 408, 429 или 5xx. Ошибки конфигурации и другие постоянные HTTP 4xx не маскируются переключением. События попыток видны в журнале агента. Повторная попытка повторяет только запрос генерации; уже выполненные инструментальные действия не запускаются заново автоматически.


## 1.7.0 — Resource Guard

Добавлен общий Tokio Semaphore с двумя слотами для генерации. Запросы обычного чата, пользовательских агентов и мультиагентной команды проходят через общий лимит; параллельные запросы команды Research/Planner ставятся в ожидание, если слоты заняты. В Model Manager добавлена только ориентировочная оценка размера GGUF относительно свободной NVIDIA VRAM с запасом 15%; точное размещение весов/KV cache и автоматическое управление GPU layers не заявляются.


## 1.9.0 — Launch Profiles

- Persistent SQLite profiles for llama-server launch settings.
- Save, apply, update and delete named profiles containing binary path, GGUF path, port, context size and GPU layers.
- Applying a profile updates the manager form and local API endpoint; it does not start or stop the server.


## 2.0.0 — Runtime Manager

- Added direct launch of saved llama-server profiles without re-entering their paths and parameters.
- Added explicit profile switching: the currently managed server is stopped before the selected saved profile is launched. If the new launch fails, the previous process is already stopped and the error is reported.
- Added a resource preflight for saved profiles: GGUF file size, rough RAM estimate (120% of file size), available RAM and NVIDIA VRAM when reported by the system adapter.
- Preflight is advisory only. GGUF file size is not a reliable prediction of runtime memory: KV cache, architecture, quantization metadata, mmap behavior and GPU offload affect actual use. No automatic GPU-layer tuning is claimed.


## Runtime Watchdog 2.3.0

The Model Manager stores Watchdog settings in SQLite: health-check interval (2–30 seconds), consecutive failure threshold (2–10), startup grace period (10–180 seconds), and automatic recovery toggle. After the grace period, a managed llama-server that fails the configured number of consecutive `/health` probes is restarted once per launch cycle. Runtime events are retained in SQLite and the UI displays the latest 30 entries. Recovery does not control externally launched processes.


## Model Benchmark 2.4.0

- Added a short non-streaming OpenAI-compatible chat completion benchmark for local endpoints.
- Measures end-to-end request latency and reads prompt/completion/total token counts when the server supplies OpenAI-compatible `usage` metadata.
- Calculates a rough completion tokens/second value from completion tokens divided by total request duration. This is not time-to-first-token or pure decode throughput.
- Persists benchmark history in SQLite and exposes the latest runs in the UI.
- Benchmark requests use the shared LLM concurrency semaphore and a bounded 180-second request timeout.


## 2.4.5 — audit hardening

- Disabled automatic HTTP redirects for local LLM and MCP clients. A loopback service can no longer redirect prompts, model requests, or MCP tool calls to a remote host.
- Connected previously inert workspace/context and top-bar controls to their relevant workspace/runtime views.
- Corrected the visible application version label.
- Added tests for workspace path validation and hardened HTTP client construction.
- Full Rust/Windows runtime validation remains pending because the Rust toolchain and Windows runtime are unavailable in the preparation environment.


## Unreleased
- Added an Updates screen that checks the latest GitHub Release and displays version, publication date, and release notes.
- Added a Windows release workflow that publishes MSI/NSIS installers for matching version tags.
- Automatic signed installation remains pending updater key provisioning; current update flow uses official GitHub Releases and manual installer launch.
