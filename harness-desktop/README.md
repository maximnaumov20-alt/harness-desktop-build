# Harness Desktop 2.4.6

Локальная агентная desktop-платформа на Rust + Tauri 2 для GGUF-моделей, обслуживаемых через `llama-server` (llama.cpp). В проект входят чат, пользовательские агенты, локальные инструменты, MCP Streamable HTTP, SQLite-память и визуальный редактор workflow.

## Возможности 2.4.5 — аудит и защита HTTP

- Все HTTP-клиенты LLM и MCP отключают автоматические перенаправления и системные proxy, чтобы запросы к loopback endpoint не уходили через внешний прокси или перенаправление.
- Быстрые кнопки рабочей папки и runtime открывают соответствующие разделы.

## Исправления интерфейса и GitHub integration (в разработке)

- Область сообщений чата получила независимую вертикальную прокрутку. Автопрокрутка следует за новыми сообщениями, пока пользователь находится внизу истории; при чтении более ранних сообщений позиция не должна сбрасываться.
- Добавлено подключение GitHub через OAuth Device Flow. Пользователь создаёт собственное OAuth App, включает Device Flow и вводит Client ID в разделе Tools.
- После подтверждения входа приложение проверяет аккаунт и показывает до 50 недавно обновлённых репозиториев.
- На Windows OAuth token сохраняется в Windows Credential Manager, не в SQLite и не в обычном конфигурационном файле. На других ОС безопасное хранилище пока не реализовано.
- OAuth запрашивает scopes `repo read:user`. Scope `repo` даёт приложению широкий read/write доступ к публичным и приватным репозиториям. Выдавай разрешение только если доверяешь этой сборке.
- Интеграция пока подтверждает вход и перечисляет репозитории. Просмотр файлов, создание коммитов, веток и Pull Requests из UI ещё не реализованы.
- GitHub Device Flow требует регистрации OAuth App и включения параметра **Enable Device Flow**. См. [GitHub OAuth Apps](https://github.com/settings/developers).

## Возможности 2.4.4 — выбор папки моделей

- В разделе Models кнопка «Выбрать папку» открывает системный диалог Windows через Tauri Dialog Plugin.
- Выбранный путь автоматически подставляется в поле папки GGUF; после смены папки результаты предыдущего поиска очищаются.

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

- Общая очередь генерации с консервативным лимитом в один одновременный LLM-запрос. Дополнительные запросы ожидают свободный слот; повышение лимита отложено до внедрения согласованного RAM/VRAM budgeting и управления резидентностью моделей.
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

## Повторяемая сборка и проверка

В репозитории сохранены `package-lock.json` и `src-tauri/Cargo.lock`. Для воспроизводимой установки и проверки используйте:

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

Сборка Tauri создаёт Windows-пакеты в `src-tauri/target/release/bundle/`. GitHub Actions публикует временный CI-артефакт, который доступен ограниченное время. Это не постоянный релиз и не автообновление приложения.

Текущий подтверждённый статус проверок и границы автоматического тестирования описаны в [BUILD-STATUS.md](BUILD-STATUS.md). Успешный запуск главного окна не означает, что все пользовательские сценарии вручную или автоматически проверены.

## Разработка и участие

Правила подготовки среды, проверок и отправки Pull Request описаны в [CONTRIBUTING.md](CONTRIBUTING.md). Для сообщения об ошибке используйте шаблоны Issues. Потенциальные уязвимости не публикуйте открыто: порядок безопасного сообщения указан в [SECURITY.md](SECURITY.md).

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

Проверки выполняются в GitHub Actions на Windows. Релиз `v2.4.6` собран и опубликован; текущие изменения в запросах на слияние проверяются отдельно. Статус нужно оценивать по последнему коммиту соответствующей ветки в [GitHub Actions](https://github.com/maximnaumov20-alt/harness-desktop/actions), а не по историческим результатам предыдущих сборок.

Результаты относятся только к конкретному SHA. Успешный запуск старой ревизии не подтверждает новый коммит. Не считать сборку или тесты успешными, пока соответствующие GitHub Actions для точного коммита не завершились с `success`.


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

Общий Tokio Semaphore ограничивает генерацию одним активным запросом. Запросы обычного чата, пользовательских агентов и мультиагентной команды проходят через общий лимит. Research и Planner в Team mode фактически выполняются последовательно. Параллелизм будет включён только после внедрения оценки RAM/VRAM и координации загрузки моделей. В Model Manager добавлена только ориентировочная оценка размера GGUF относительно свободной NVIDIA VRAM с запасом 15%; точное размещение весов/KV cache и автоматическое управление GPU layers не заявляются.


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


## Автоматические проверки репозитория

Команда `npm run test:contract` запускает `scripts/check-tauri-contract.mjs`. Скрипт статически сверяет вызовы Tauri `invoke()` в React-интерфейсе с командами из `tauri::generate_handler!` и проверяет несколько критичных UI-контрактов, включая подключение кнопки выбора папки моделей и разрешение `dialog:allow-open`.

Эта проверка не нажимает кнопки и не запускает модель. Она дополняет, но не заменяет:
- `npm run build` — TypeScript и production-сборка Vite;
- `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`;
- `cargo check --manifest-path src-tauri/Cargo.toml`;
- `cargo test --manifest-path src-tauri/Cargo.toml`;
- `npm run tauri build` — сборка Windows-приложения;
- Windows E2E smoke test — запуск exe и проверка главного окна.

Текущий статус каждого запуска и SHA коммита доступны в [GitHub Actions](https://github.com/maximnaumov20-alt/harness-desktop/actions). Smoke test проверяет запуск окна, а не полную интерактивную работу всех экранов.


## Обновление приложения

В разделе **Updates** приложение проверяет последний опубликованный GitHub Release репозитория `maximnaumov20-alt/harness-desktop`, сравнивает SemVer-версию с установленной и показывает дату публикации и описание изменений. При наличии Windows NSIS-установщика приложение загружает его напрямую из официального GitHub Release, сверяет SHA-256 с полем `digest` GitHub Releases API и сохраняет проверенный файл в системную папку загрузок (при недоступности — в cache приложения). Запуск установщика выполняется только после отдельного подтверждения пользователя; перед запуском Harness закрывается. Поскольку репозиторий закрытый, перед проверкой обновлений нужно подключить GitHub в разделе **Tools**; токен читается только из Windows Credential Manager и не передаётся интерфейсу.

Публикация установщиков выполняется workflow `.github/workflows/auto-release.yml` после фактического слияния PR в `main`, если PR меняет файлы версий или `CHANGELOG.md`. Workflow собирает merge commit, сверяет версии в `package.json`, `package-lock.json`, `tauri.conf.json`, `Cargo.toml` и `Cargo.lock`, выполняет frontend/Rust/Windows build и публикует GitHub Release с MSI/NSIS. SHA-256 digest каждого установщика проверяется после загрузки. Произвольный запуск publisher через push тега отключён.

Это обновление с проверкой целостности и подтверждением установки, а не фоновая или бесшумная установка. SHA-256 digest, полученный через GitHub API по HTTPS, защищает от случайного повреждения и подмены файла при загрузке, но не заменяет Authenticode-подпись издателя или отдельную подпись Tauri Updater.
