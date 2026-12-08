//! Authenticated HTTPS API for the Android companion client.
//!
//! The listener is disabled unless a TLS certificate and private key are configured.
//! It binds to loopback by default; LAN exposure requires an explicit opt-in.
use crate::remote_api::{
    ApiError, ChatRequest, ChatStreamEvent, RemoteApiToken, ServerInfo, API_VERSION,
};
use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Request, State,
    },
    http::{header::AUTHORIZATION, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::OptionalExtension;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock, RwLock,
    },
    time::Duration,
};
use tauri::Manager;
use tokio::sync::Semaphore;

const MAX_BODY_BYTES: usize = 1_200_000;
const MAX_CONCURRENT_REQUESTS: usize = 4;
const CHAT_TIMEOUT: Duration = Duration::from_secs(300);

struct ServerState {
    app: tauri::AppHandle,
    token: Arc<RwLock<RemoteApiToken>>,
    permits: Semaphore,
}

static AUTH_TOKEN: OnceLock<Arc<RwLock<RemoteApiToken>>> = OnceLock::new();
static SERVER_STARTED: AtomicBool = AtomicBool::new(false);

pub fn install_token(token: RemoteApiToken) -> Result<(), String> {
    if let Some(current) = AUTH_TOKEN.get() {
        *current
            .write()
            .map_err(|_| "remote API auth lock poisoned")? = token;
    } else {
        let _ = AUTH_TOKEN.set(Arc::new(RwLock::new(token)));
    }
    Ok(())
}

pub fn start_if_configured(app: tauri::AppHandle) {
    let cert = std::env::var_os("HARNESS_REMOTE_API_CERT");
    let key = std::env::var_os("HARNESS_REMOTE_API_KEY");
    match (cert, key) {
        (None, None) => {
            tracing::info!("Удалённый API выключен: не заданы HARNESS_REMOTE_API_CERT и HARNESS_REMOTE_API_KEY");
            return;
        }
        (Some(_), None) | (None, Some(_)) => {
            tracing::error!(
                "Удалённый API не запущен: для HTTPS нужны оба файла сертификата и ключа"
            );
            return;
        }
        (Some(cert), Some(key)) => {
            if SERVER_STARTED.load(Ordering::Acquire) {
                return;
            }
            let token = match load_token(&app) {
                Ok(Some(token)) => token,
                Ok(None) => {
                    tracing::warn!("Удалённый API не запущен: сначала создай токен через remote_api_generate_token");
                    return;
                }
                Err(error) => {
                    tracing::error!(%error, "Не удалось загрузить verifier удалённого API");
                    return;
                }
            };
            let _ = install_token(token);
            let Some(auth) = AUTH_TOKEN.get().cloned() else {
                return;
            };
            let bind = std::env::var("HARNESS_REMOTE_API_BIND")
                .unwrap_or_else(|_| "127.0.0.1:8765".to_string());
            let address: SocketAddr = match bind.parse() {
                Ok(address) => address,
                Err(error) => {
                    tracing::error!(%error, "Некорректный HARNESS_REMOTE_API_BIND");
                    return;
                }
            };
            if !address.ip().is_loopback()
                && !std::env::var("HARNESS_REMOTE_API_ALLOW_LAN")
                    .map(|value| value == "1")
                    .unwrap_or(false)
            {
                tracing::error!("LAN bind отклонён: установи HARNESS_REMOTE_API_ALLOW_LAN=1 после настройки firewall");
                return;
            }
            if SERVER_STARTED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
            let state = Arc::new(ServerState {
                app,
                token: auth,
                permits: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            });
            let cert = PathBuf::from(cert);
            let key = PathBuf::from(key);
            tauri::async_runtime::spawn(async move {
                if let Err(error) = serve(address, cert, key, state).await {
                    SERVER_STARTED.store(false, Ordering::Release);
                    tracing::error!(%error, "Удалённый HTTPS API завершился с ошибкой");
                }
            });
        }
    }
}

fn load_token(app: &tauri::AppHandle) -> Result<Option<RemoteApiToken>, String> {
    let db = crate::open_memory_db(app)?;
    let digest: Option<String> = db
        .query_row(
            "SELECT value FROM app_settings WHERE key='remote_api_token_sha256'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    digest
        .map(|value| RemoteApiToken::from_digest_hex(&value).map_err(str::to_owned))
        .transpose()
}

async fn serve(
    address: SocketAddr,
    cert: PathBuf,
    key: PathBuf,
    state: Arc<ServerState>,
) -> Result<(), String> {
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
        .await
        .map_err(|error| format!("Не удалось загрузить TLS certificate/key: {error}"))?;
    let protected = Router::new()
        .route("/api/v1/server", get(server_info))
        .route("/api/v1/chat", post(chat))
        .route("/api/v1/chat/ws", get(chat_websocket))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    let app = Router::new()
        .route("/api/v1/health", get(health))
        .merge(protected)
        .with_state(state)
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES));
    tracing::info!(%address, "Harness HTTPS API listening");
    axum_server::bind_rustls(address, tls)
        .serve(app.into_make_service())
        .await
        .map_err(|error| format!("HTTPS listener error: {error}"))
}

async fn authenticate(
    State(state): State<Arc<ServerState>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let candidate = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let valid = candidate
        .and_then(|candidate| state.token.read().ok().map(|token| token.verify(candidate)))
        .unwrap_or(false);
    if !valid {
        return (
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: "unauthorized".into(),
                message: "A valid bearer token is required".into(),
            }),
        )
            .into_response();
    }
    next.run(request).await
}

async fn health() -> Json<ServerInfo> {
    Json(ServerInfo {
        api_version: API_VERSION,
        server_version: env!("CARGO_PKG_VERSION").to_string(),
        capabilities: vec!["chat".into(), "websocket".into(), "bearer_auth".into()],
    })
}

async fn server_info() -> Json<ServerInfo> {
    health().await
}

async fn chat(State(state): State<Arc<ServerState>>, Json(request): Json<ChatRequest>) -> Response {
    match execute_chat(&state, request).await {
        Ok(reply) => Json(reply).into_response(),
        Err((status, error)) => (status, Json(error)).into_response(),
    }
}

async fn chat_websocket(
    State(state): State<Arc<ServerState>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade
        .max_message_size(MAX_BODY_BYTES)
        .max_frame_size(MAX_BODY_BYTES)
        .on_upgrade(move |socket| websocket_session(socket, state))
}

async fn websocket_session(mut socket: WebSocket, state: Arc<ServerState>) {
    while let Some(Ok(message)) = socket.recv().await {
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        let request: ChatRequest = match serde_json::from_str(text.as_str()) {
            Ok(request) => request,
            Err(_) => {
                let event = ChatStreamEvent::Failed {
                    request_id: "invalid".into(),
                    error: ApiError {
                        code: "invalid_json".into(),
                        message: "Malformed chat request".into(),
                    },
                };
                if send_event(&mut socket, event).await.is_err() {
                    break;
                }
                continue;
            }
        };
        let request_id = request.request_id.clone();
        if send_event(
            &mut socket,
            ChatStreamEvent::Started {
                request_id: request_id.clone(),
            },
        )
        .await
        .is_err()
        {
            break;
        }
        match execute_chat(&state, request).await {
            Ok(reply) => {
                let _ = send_event(
                    &mut socket,
                    ChatStreamEvent::Status {
                        message: "Generation completed".into(),
                    },
                )
                .await;
                let _ =
                    send_event(&mut socket, ChatStreamEvent::Token { text: reply.answer }).await;
                if send_event(&mut socket, ChatStreamEvent::Completed { request_id })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Err((_, error)) => {
                if send_event(&mut socket, ChatStreamEvent::Failed { request_id, error })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

async fn send_event(socket: &mut WebSocket, event: ChatStreamEvent) -> Result<(), String> {
    let json = serde_json::to_string(&event).map_err(|error| error.to_string())?;
    socket
        .send(Message::Text(json.into()))
        .await
        .map_err(|error| error.to_string())
}

async fn execute_chat(
    state: &Arc<ServerState>,
    request: ChatRequest,
) -> Result<crate::AgentReply, (StatusCode, ApiError)> {
    request
        .validate()
        .map_err(|error| (StatusCode::BAD_REQUEST, error.as_api_error()))?;
    let _permit = state.permits.try_acquire().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            ApiError {
                code: "server_busy".into(),
                message: "The server is processing its maximum number of requests".into(),
            },
        )
    })?;
    let history = request
        .history
        .into_iter()
        .map(|message| crate::ChatMessage {
            role: message.role,
            content: Some(message.content),
            tool_calls: Vec::new(),
            tool_call_id: None,
        })
        .collect();
    let workspace = state
        .app
        .path()
        .app_data_dir()
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiError {
                    code: "workspace_unavailable".into(),
                    message: error.to_string(),
                },
            )
        })?
        .join("remote-workspace");
    std::fs::create_dir_all(&workspace).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiError {
                code: "workspace_unavailable".into(),
                message: error.to_string(),
            },
        )
    })?;
    let workspace = workspace.to_string_lossy().into_owned();
    let result = tokio::time::timeout(
        CHAT_TIMEOUT,
        crate::run_agent(
            state.app.clone(),
            "router-managed".into(),
            "router-managed".into(),
            request.prompt,
            history,
            workspace,
        ),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::GATEWAY_TIMEOUT,
            ApiError {
                code: "request_timeout".into(),
                message: "Agent request timed out".into(),
            },
        )
    })?
    .map_err(|error| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError {
                code: "agent_error".into(),
                message: error.chars().take(1000).collect(),
            },
        )
    })?;
    Ok(result)
}
