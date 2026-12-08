import { existsSync, readFileSync } from 'node:fs';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const app = read('../src/App.tsx');
const rust = read('../src-tauri/src/lib.rs');
const gate = read('../src-tauri/src/permission_gate.rs');
const workspaceFs = read('../tools/windows-workspace-fs/src/lib.rs');
const windowsMain = read('../src-tauri/src/main.rs');
const capability = read('../src-tauri/capabilities/default.json');
const cargo = read('../src-tauri/Cargo.toml');
const lock = read('../src-tauri/Cargo.lock');
const reqwestLock = lock.split('[[package]]').find((entry) => entry.includes('\nname = "reqwest"\nversion = "0.12.')) ?? '';
const mcpPost = rust.match(/async fn mcp_post\([\s\S]*?\n}\n/)?.[0] ?? '';
const installerDownload = rust.match(/async fn write_response_to_verified_file\([\s\S]*?\n}\n/)?.[0] ?? '';
const autoReleaseWorkflow = read('../.github/workflows/auto-release.yml');
const checksWorkflow = read('../.github/workflows/checks-2.4.5.yml');
const windowsE2eWorkflow = read('../.github/workflows/windows-e2e.yml');
const modelIntegrationWorkflow = read('../.github/workflows/model-integration.yml');
const codeqlWorkflow = read('../.github/workflows/codeql.yml');
const workflows = [
  autoReleaseWorkflow,
  checksWorkflow,
  windowsE2eWorkflow,
  modelIntegrationWorkflow,
  codeqlWorkflow,
].join('\n');

const actionRefs = [...workflows.matchAll(/^\s*(?:-\s*)?uses:\s*([^\s#]+)/gm)]
  .map(([, reference]) => reference)
  .filter((reference) => !reference.startsWith('./'));

const handlerBlock = rust.match(/tauri::generate_handler!\s*\[([\s\S]*?)\]\)/)?.[1];
if (!handlerBlock) throw new Error('Не найден список зарегистрированных Tauri-команд.');

const registered = new Set(handlerBlock.match(/\b[a-z][a-z0-9_]*\b/g) ?? []);
const invoked = new Set();
const invokePattern = /\binvoke(?:<[^>]+>)?\(\s*(?:[A-Za-z_$][\w$]*\s*\?\s*)?(['"])([a-z][a-z0-9_]*)\1(?:\s*:\s*(['"])([a-z][a-z0-9_]*)\3)?/g;
for (const match of app.matchAll(invokePattern)) {
  invoked.add(match[2]);
  if (match[4]) invoked.add(match[4]);
}

const missing = [...invoked].filter((name) => !registered.has(name)).sort();
if (missing.length) {
  throw new Error(`Frontend вызывает незарегистрированные Tauri-команды: ${missing.join(', ')}`);
}
if (invoked.size < 40) {
  throw new Error(`Проверено подозрительно мало команд: ${invoked.size}`);
}

const requiredUiContracts = [
  ['импорт диалога папок', /open as openDialog/.test(app)],
  ['вызов диалога выбора папки', /openDialog\(\{\s*directory:\s*true,\s*multiple:\s*false/.test(app)],
  ['кнопка выбора папки связана с обработчиком', /onClick=\{chooseModelsFolder\}/.test(app)],
  ['разрешение dialog:allow-open', capability.includes('dialog:allow-open')],
  ['экран Models', /active==='Models'/.test(app)],
  ['экран Workflows', /active==='Workflows'/.test(app)],
  ['экран Agents', /active==='Agents'/.test(app)],
  ['экран Tools', /active==='Tools'/.test(app)],
  ['экран Memory', /active==='Memory'/.test(app)],
  ['экран Updates', /active==='Updates'/.test(app)],
  ['Windows GUI subsystem for release builds', /cfg_attr\(not\(debug_assertions\),\s*windows_subsystem\s*=\s*\"windows\"\)/.test(windowsMain)],
  ['helper processes use CREATE_NO_WINDOW', /command\.creation_flags\(CREATE_NO_WINDOW\)/.test(rust)],
  ['all process creation is routed through hidden_command', [...rust.matchAll(/Command::new\(/g)].length === 1 && [...rust.matchAll(/hidden_command\(/g)].length >= 9],
  ['проверка релизов', /invoke<AppUpdateInfo>\('check_for_updates'\)/.test(app)],
  ['открытие страницы релиза', /invoke\('open_update_release'\)/.test(app)],
];
requiredUiContracts.push(['GitHub OAuth соблюдает интервал Device Flow и увеличивает его при slow_down', /interval_seconds/.test(rust) && /githubPollIntervalSeconds/.test(app) && /slow_down/.test(rust)]);
requiredUiContracts.push(['GitHub Actions используют закреплённые совместимые версии checkout, setup-node, upload-artifact и github-script', /actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/.test(workflows) && /actions\/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1/.test(workflows) && /actions\/upload-artifact@b7c566a772e6b6bfb58ed0dc250532a479d7789f/.test(workflows) && /actions\/github-script@3a2844b7e9c422d3c10d287c895573f7108da1b3/.test(workflows)]);
requiredUiContracts.push(['релиз проверяет согласованность версий и публикует артефакты для точного commit SHA push в main', autoReleaseWorkflow.includes('const unique = [...new Set(Object.values(versions))]') && autoReleaseWorkflow.includes('RELEASE_COMMIT_SHA: ${{ github.sha }}') && autoReleaseWorkflow.includes('--target "$env:RELEASE_COMMIT_SHA"') && autoReleaseWorkflow.includes("  push:\n    branches:\n      - main")]);
requiredUiContracts.push(['все workflow с установкой Node используют Node.js 24', [...workflows.matchAll(/node-version:\s*(\d+)/g)].length >= 3 && [...workflows.matchAll(/node-version:\s*(\d+)/g)].every(([, version]) => version === '24')]);
requiredUiContracts.push(['model integration использует Node 24-compatible actions', /actions\/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1/.test(modelIntegrationWorkflow) && /actions\/cache@caa296126883cff596d87d8935842f9db880ef25/.test(modelIntegrationWorkflow) && /actions\/upload-artifact@b7c566a772e6b6bfb58ed0dc250532a479d7789f/.test(modelIntegrationWorkflow)]);
requiredUiContracts.push(['все внешние GitHub Actions закреплены на 40-символьные commit SHA', actionRefs.length >= 15 && actionRefs.every((reference) => /^[^@]+@[0-9a-f]{40}$/.test(reference))]);
requiredUiContracts.push(['ответы HTTP разбираются только после проверки лимита размера', !/\.json\(\)\s*\.await/.test(rust) && !/\.text\(\)\s*\.await/.test(rust) && /MAX_LLM_RESPONSE_BYTES/.test(rust) && /MAX_GITHUB_RESPONSE_BYTES/.test(rust) && /read_response_limited/.test(rust)]);
requiredUiContracts.push(['GitHub Credential Manager проверяет размер и указатель blob', /size > 64 \* 1024/.test(rust) && /credential_blob\.is_null\(\)/.test(rust) && /token\.len\(\) > 64 \* 1024/.test(rust)]);
requiredUiContracts.push(['workspace_create исполняется только после Rust approval и использует атомарное создание нового файла', /"workspace_create"\s*=>\s*\{[\s\S]*?fs\.create_text\(rel, content\)/.test(rust) && /Ok\(args\) if tool_requires_explicit_approval\(&call\.function\.name\)/.test(rust) && /fn tool_requires_explicit_approval\(name: &str\) -> bool\s*\{\s*name == "workspace_create" \|\| name\.starts_with\("mcp_"\)/.test(rust)]);
requiredUiContracts.push(['workspace_create доступен только в allowlist и отключён для медицинских запросов', /fn agent_tool_allowed\(name: &str, medical_request: bool, allowed_tools: &\[String\]\) -> bool\s*\{\s*!medical_request && allowed_tools\.iter\(\)\.any\(\|allowed\| allowed == name\)/.test(rust) && /workspace_create_is_available_only_when_explicitly_allowlisted_and_not_medical/.test(rust) && /name":"workspace_create"/.test(rust)]);
requiredUiContracts.push(['история чата ограничена 100 сообщениями и 1 MiB', /MAX_CHAT_HISTORY_MESSAGES: usize = 100/.test(rust) && /MAX_CHAT_HISTORY_BYTES: usize = 1024 \* 1024/.test(rust) && /validate_chat_history\(&mut history, &prompt\)/.test(rust) && /trims_oldest_chat_messages_to_fit_history_byte_limit/.test(rust)]);
requiredUiContracts.push(['frontend отправляет только последние 100 сообщений истории', /messages\.slice\(-100\)\.map/.test(app)]);
requiredUiContracts.push(['ответы модели и аргументы инструментов ограничены по размеру', /MAX_AGENT_OUTPUT_BYTES: usize = 512 \* 1024/.test(rust) && /MAX_TOOL_ARGUMENT_BYTES: usize = 100_000/.test(rust) && /validate_assistant_message\(&assistant\)/.test(rust)]);
requiredUiContracts.push(['лимиты истории чата и вызовов инструментов покрыты тестами', /rejects_oversized_chat_history_and_non_text_roles/.test(rust) && /rejects_oversized_model_tool_arguments/.test(rust)]);
requiredUiContracts.push(['MCP discovery ограничивает инструменты и размер схем', /MAX_MCP_TOOLS: usize = 64/.test(rust) && /MAX_MCP_TOOL_SCHEMA_BYTES: usize = 64 \* 1024/.test(rust) && /sanitize_mcp_tools\(&result\)/.test(rust) && /mcp_tool_discovery_limits_count_and_schema_size/.test(rust)]);
requiredUiContracts.push(['список рабочей папки и GGUF ограничен 500 файлами', /fn list_workspace[\s\S]*?\.list\(&relative\)/.test(rust) && /fn list_gguf_models[\s\S]*?\.take\(501\)/.test(rust) && /items\.truncate\(500\)/.test(rust) && /files\.truncate\(500\)/.test(rust)]);
requiredUiContracts.push(['списки локальных профилей и workflow ограничены 500 строками', /FROM model_routes ORDER BY priority DESC,id ASC LIMIT 500/.test(rust) && /FROM llama_profiles ORDER BY name COLLATE NOCASE LIMIT 500/.test(rust) && /FROM agent_profiles ORDER BY name COLLATE NOCASE LIMIT 500/.test(rust) && /FROM workflows ORDER BY updated_at DESC LIMIT 500/.test(rust) && /FROM mcp_servers ORDER BY name COLLATE NOCASE LIMIT 500/.test(rust)]);
requiredUiContracts.push(['URL установщика проверяется по точному HTTPS-хосту и пути', /fn is_trusted_release_asset_url/.test(rust) && /url\.host_str\(\) == Some\("github\.com"\)/.test(rust) && /is_trusted_release_asset_url\(url\)/.test(rust)]);
requiredUiContracts.push(['GitHub OAuth-токен используется при загрузке приватного релизного asset', /download_request\.bearer_auth\(token\)/.test(rust)]);
requiredUiContracts.push(['диагностика читает не более заданного размера журнала', /file\.take\(limit\)\s*\.read_to_end/.test(rust)]);
requiredUiContracts.push(['в HTTP-ответах не осталось неограниченного bytes/text/json чтения', !/\.bytes\(\)\s*\.await|\.text\(\)\s*\.await|\.json\(\)\s*\.await/.test(rust)]);
requiredUiContracts.push(['MCP HTTP-ответы ограничены 1 MiB до полного чтения', /MAX_MCP_RESPONSE_BYTES: usize = 1024 \* 1024/.test(rust) && /\.chunk\(\)/.test(rust) && /read_response_limited\s*\(\s*response,\s*MAX_MCP_RESPONSE_BYTES/.test(rust) && /read_mcp_response_limited\s*\(\s*response\s*\)/.test(mcpPost) && !/response\.text\(\)/.test(mcpPost)]);
requiredUiContracts.push(['лимит MCP покрыт тестами границы и переполнения', /mcp_response_limit_accepts_exact_boundary/.test(rust) && /mcp_response_limit_rejects_oversized_chunks/.test(rust)]);
requiredUiContracts.push(['Cargo.lock содержит зависимости reqwest stream feature', /features = \["json", "rustls-tls", "stream"\]/.test(cargo) && /"futures-util"/.test(reqwestLock) && /"tokio-util"/.test(reqwestLock) && /"wasm-streams(?: [^"]+)?"/.test(reqwestLock)]);
requiredUiContracts.push(['чтение файлов агента ограничено до чтения содержимого', /\.read_text\(rel\)/.test(rust) && /read_bounded\(&file, MAX_WORKSPACE_IO_BYTES\)/.test(workspaceFs) && /reader\s*\.take\(limit\.saturating_add\(1\) as u64\)/.test(rust)]);
requiredUiContracts.push(['списки файловых инструментов ограничены 500 элементами', /\.list\(rel\)/.test(rust) && /names\.truncate\(500\)/.test(rust) && /MAX_DIRECTORY_ENTRIES: usize = 10_000/.test(workspaceFs)]);
requiredUiContracts.push(['SHA-256 установщика перепроверяется непосредственно перед запуском', /sha256_file\(&installer, 512 \* 1024 \* 1024\)/.test(rust) && /pending\.sha256/.test(rust) && /Установщик изменился после загрузки/.test(rust)]);
requiredUiContracts.push(['загрузка установщика не перезаписывает существующий путь', installerDownload.includes('.create_new(true)') && installerDownload.includes('file.write_all(&chunk)')]);
requiredUiContracts.push(['основной CI запускается для draft PR, а тяжёлые E2E и model integration jobs пропускают draft PR до ready_for_review', !/if:[^\n]*github\.event\.pull_request\.draft/.test(checksWorkflow) && [windowsE2eWorkflow, modelIntegrationWorkflow].every((source) => /if:[^\n]*github\.event\.pull_request\.draft/.test(source) && /ready_for_review/.test(source))]);
requiredUiContracts.push(['автопубликация ограничена push в main и защищена проверками сборки', autoReleaseWorkflow.includes("  push:\n    branches:\n      - main") && autoReleaseWorkflow.includes('needs: build') && autoReleaseWorkflow.includes("if: needs.build.outputs.should_release == 'true'") && autoReleaseWorkflow.includes('contents: write')]);
requiredUiContracts.push(['устаревший publisher по push тегов удалён', !existsSync(new URL('../.github/workflows/release.yml', import.meta.url))]);
requiredUiContracts.push(['CodeQL запускается только для публичного репозитория и пропускает draft PR', /if: github\.event\.repository\.visibility == 'public' && \(github\.event_name != 'pull_request' \|\| !github\.event\.pull_request\.draft\)/.test(codeqlWorkflow) && /ready_for_review/.test(codeqlWorkflow)]);
requiredUiContracts.push(['CodeQL анализирует Rust, TypeScript/JavaScript и GitHub Actions', ['rust', 'javascript-typescript', 'actions'].every((language) => codeqlWorkflow.includes('- ' + language)) && /github\/codeql-action\/(init|analyze)@1bd86f2fdb4b86187fa4059f16f31a3202acc9ea/.test(codeqlWorkflow)]);

requiredUiContracts.push(['ApprovalCoordinator управляется Rust Tauri State и очередь подтверждений доступна через безопасные команды', /app\.manage\(permission_gate::ApprovalCoordinator::new\(\)\)/.test(rust) && /fn approval_queue_status\([\s\S]*?list_pending\(\)/.test(rust) && /list_pending_actions/.test(rust.slice(rust.indexOf('tauri::generate_handler!')))]);
requiredUiContracts.push(['Rust approval coordinator stores original tool arguments and exposes only safe summaries', /pub struct ApprovalCoordinator/.test(gate) && /pub struct PendingActionSummary/.test(gate) && /request_and_wait/.test(gate) && /decision: tokio::sync::oneshot::Sender/.test(gate)]);
requiredUiContracts.push(['approval decisions accept only an opaque request ID and boolean decision', /fn decide_pending_action\([\s\S]*?request_id: String,[\s\S]*?approve: bool/.test(rust) && /request_id\.len\(\) != 64/.test(rust)]);
requiredUiContracts.push(['both single-agent and custom-agent tool loops pause for explicit approval', /coordinator\s*\.request_and_wait\([\s\S]*?call\.function\.name/.test(rust) && /coordinator\s*\.request_and_wait\([\s\S]*?name\.to_owned\(\)/.test(rust)]);
requiredUiContracts.push(['frontend displays pending approvals and requires a direct user decision', /list_pending_actions/.test(app) && /decide_pending_action/.test(app) && /Разрешить/.test(app) && /Отклонить/.test(app)]);
requiredUiContracts.push(['approval preview redacts secret-like fields and private payload fields before rendering action details', /fn safe_argument_preview/.test(gate) && /redact_sensitive_arguments/.test(gate) && /pending_action_preview_redacts_secret_fields/.test(gate) && /"content"/.test(gate) && /private document contents/.test(gate) && app.includes('<pre className="approvalPreview">{action.details}</pre>')]);
requiredUiContracts.push(['approval coordinator has approve, deny and replay regression tests', /coordinator_returns_original_arguments_only_after_approval/.test(gate) && /coordinator_denial_never_returns_action_arguments/.test(gate) && /coordinator_rejects_replayed_or_unknown_decisions/.test(gate)]);
requiredUiContracts.push(['approval coordinator timeout removes pending action and revokes its capability', /coordinator_timeout_removes_pending_action_and_expires_capability/.test(gate)]);
requiredUiContracts.push(['approval coordinator wakes the waiting agent when its capability cannot be consumed', /invalidated_capability_releases_waiting_action_with_error/.test(gate) && /approval capability could not be consumed/.test(gate)]);
requiredUiContracts.push(['Workflow UI polls background execution and stops on terminal or approval states', /get_workflow_run_result/.test(app) && /window\.setInterval\(\(\)=>\{void poll\(\);\},1000\)/.test(app) && /awaiting_approval.*completed.*failed.*cancelled.*interrupted/.test(app)]);
requiredUiContracts.push(['Workflow UI restores active queued or running task tracking after reload', /list_workflow_runs/.test(app) && /run\.status==='running'\|\|run\.status==='queued'/.test(app) && /setActiveWorkflowRunId\(activeRun\.run_id\)/.test(app)]);
requiredUiContracts.push(['resuming a queued Workflow keeps the busy state until polling reaches a terminal state', /if\(result\.status==='queued'\|\|result\.status==='running'\)\{setActiveWorkflowRunId\(target\);\}/.test(app) && /catch\(e\)\{setWorkflowStatus\(String\(e\)\);setWorkflowBusy\(false\);\}/.test(app)]);

const failed = requiredUiContracts.filter(([, ok]) => !ok).map(([name]) => name);
if (failed.length) throw new Error(`Нарушены UI-контракты: ${failed.join(', ')}`);

const buttonTags = [...app.matchAll(/<button\b[\s\S]*?>/g)].map(([tag]) => tag);
const buttonsWithoutHandlers = buttonTags
  .filter((tag) => !/\bonClick\s*=/.test(tag))
  .map((tag) => tag.slice(0, 180).replace(/\s+/g, ' '));
if (buttonsWithoutHandlers.length) {
  throw new Error(
    'Найдены кнопки без обработчика onClick (' + buttonsWithoutHandlers.length + '): ' + buttonsWithoutHandlers.join(' | '),
  );
}
if (buttonTags.length === 0) {
  throw new Error('Не найдено ни одной кнопки интерфейса для проверки.');
}

console.log(`Tauri contract check: PASS. Проверено ${invoked.size} frontend-команд, ${registered.size} зарегистрированных backend-команд и ${requiredUiContracts.length} UI-контрактов.`);
