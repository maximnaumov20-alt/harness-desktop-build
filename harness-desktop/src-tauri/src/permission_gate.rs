//! One-time, exact-action approval ledger.
//!
//! The ledger mints one-time capabilities with the OS CSPRNG. The coordinator
//! keeps original action arguments in Rust memory while exposing only a safe
//! summary and opaque request ID to the frontend. Failed binding checks burn
//! capabilities, and process restart invalidates all pending requests.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MIN_TOKEN_BYTES: usize = 32;
const MAX_TOKEN_BYTES: usize = 256;
const MAX_SESSION_BYTES: usize = 128;
const MAX_TOOL_NAME_BYTES: usize = 128;
const MAX_ARGUMENT_BYTES: usize = 64 * 1024;
const MAX_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_PENDING_APPROVALS: usize = 1_024;

#[derive(Debug, Clone)]
struct PendingBinding {
    session_id: String,
    tool_name: String,
    arguments_digest: [u8; 32],
    expires_at: Instant,
}

fn constant_time_digest_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right.iter())
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

/// In-memory, process-local ledger for pending one-time approvals.
///
/// The ledger is intentionally not persisted: restart invalidates every token.
#[derive(Debug, Default)]
pub struct ApprovalLedger {
    pending: Mutex<HashMap<String, PendingBinding>>,
}

impl ApprovalLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Generate an opaque approval capability using the operating-system CSPRNG,
    /// then bind it to the exact action before returning it to the trusted caller.
    pub fn issue_random(
        &self,
        session_id: String,
        tool_name: String,
        arguments: &Value,
        ttl: Duration,
    ) -> Result<String, &'static str> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| "operating-system random generator failed")?;
        let token = bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.issue(token.clone(), session_id, tool_name, arguments, ttl)?;
        Ok(token)
    }

    /// Register an action with a token generated inside this module.
    fn issue(
        &self,
        token: String,
        session_id: String,
        tool_name: String,
        arguments: &Value,
        ttl: Duration,
    ) -> Result<(), &'static str> {
        if !(MIN_TOKEN_BYTES..=MAX_TOKEN_BYTES).contains(&token.len()) {
            return Err("approval token length is invalid");
        }
        if session_id.is_empty() || session_id.len() > MAX_SESSION_BYTES {
            return Err("approval session identifier is invalid");
        }
        if tool_name.is_empty() || tool_name.len() > MAX_TOOL_NAME_BYTES {
            return Err("approval tool name is invalid");
        }
        if ttl.is_zero() || ttl > MAX_TTL {
            return Err("approval lifetime is invalid");
        }
        let serialized =
            serde_json::to_vec(arguments).map_err(|_| "arguments cannot be serialized")?;
        if serialized.len() > MAX_ARGUMENT_BYTES {
            return Err("approval arguments exceed the size limit");
        }
        let digest: [u8; 32] = Sha256::digest(serialized).into();
        let expires_at = Instant::now()
            .checked_add(ttl)
            .ok_or("approval lifetime overflow")?;
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "approval ledger is unavailable")?;
        let now = Instant::now();
        pending.retain(|_, binding| binding.expires_at > now);
        if pending.contains_key(&token) {
            return Err("approval token already exists");
        }
        if pending.len() >= MAX_PENDING_APPROVALS {
            return Err("approval queue is full");
        }
        pending.insert(
            token,
            PendingBinding {
                session_id,
                tool_name,
                arguments_digest: digest,
                expires_at,
            },
        );
        Ok(())
    }

    /// Consume exactly once. Even a failed binding check burns the token.
    pub fn consume(
        &self,
        token: &str,
        session_id: &str,
        tool_name: &str,
        arguments: &Value,
    ) -> Result<(), &'static str> {
        let binding = self
            .pending
            .lock()
            .map_err(|_| "approval ledger is unavailable")?
            .remove(token)
            .ok_or("approval token is missing or already consumed")?;

        if Instant::now() >= binding.expires_at {
            return Err("approval token has expired");
        }
        if binding.session_id != session_id || binding.tool_name != tool_name {
            return Err("approval token does not match this session or tool");
        }
        let serialized =
            serde_json::to_vec(arguments).map_err(|_| "arguments cannot be serialized")?;
        if serialized.len() > MAX_ARGUMENT_BYTES {
            return Err("approval arguments exceed the size limit");
        }
        let digest: [u8; 32] = Sha256::digest(serialized).into();
        if !constant_time_digest_eq(&digest, &binding.arguments_digest) {
            return Err("approval token does not match these arguments");
        }
        Ok(())
    }

    pub fn revoke_session(&self, session_id: &str) -> Result<usize, &'static str> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "approval ledger is unavailable")?;
        let before = pending.len();
        pending.retain(|_, binding| binding.session_id != session_id);
        Ok(before - pending.len())
    }

    pub fn pending_count(&self) -> Result<usize, &'static str> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "approval ledger is unavailable")?;
        let now = Instant::now();
        pending.retain(|_, binding| binding.expires_at > now);
        Ok(pending.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::thread;

    fn token(byte: char) -> String {
        byte.to_string().repeat(48)
    }

    #[test]
    fn digest_comparison_checks_equal_and_different_values() {
        let first = [0x5a_u8; 32];
        let same = [0x5a_u8; 32];
        let mut different = [0x5a_u8; 32];
        different[31] ^= 1;

        assert!(constant_time_digest_eq(&first, &same));
        assert!(!constant_time_digest_eq(&first, &different));
    }

    #[test]
    fn issue_random_mints_a_unique_one_time_capability() {
        let ledger = ApprovalLedger::new();
        let args = json!({"operation":"write"});
        let first = ledger
            .issue_random(
                "session".into(),
                "workspace_create".into(),
                &args,
                Duration::from_secs(30),
            )
            .unwrap();
        let second = ledger
            .issue_random(
                "session".into(),
                "workspace_create".into(),
                &args,
                Duration::from_secs(30),
            )
            .unwrap();

        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        ledger
            .consume(&first, "session", "workspace_create", &args)
            .unwrap();
        assert!(ledger
            .consume(&first, "session", "workspace_create", &args)
            .is_err());
    }

    #[test]
    fn approval_is_bound_to_session_tool_and_exact_arguments() {
        let ledger = ApprovalLedger::new();
        let args = json!({"path":"reports/summary.txt","overwrite":false});
        ledger
            .issue(
                token('a'),
                "session-1".into(),
                "workspace_create".into(),
                &args,
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(ledger
            .consume(&token('a'), "session-2", "workspace_create", &args)
            .is_err());
        assert!(ledger
            .consume(&token('a'), "session-1", "workspace_create", &args)
            .is_err());
        assert_eq!(ledger.pending_count().unwrap(), 0);
    }

    #[test]
    fn approval_is_consumed_once() {
        let ledger = ApprovalLedger::new();
        let args = json!({"id":7});
        ledger
            .issue(
                token('b'),
                "session".into(),
                "mcp_update".into(),
                &args,
                Duration::from_secs(30),
            )
            .unwrap();
        ledger
            .consume(&token('b'), "session", "mcp_update", &args)
            .unwrap();
        assert!(ledger
            .consume(&token('b'), "session", "mcp_update", &args)
            .is_err());
    }

    #[test]
    fn approval_rejects_modified_arguments_and_burns_token() {
        let ledger = ApprovalLedger::new();
        ledger
            .issue(
                token('c'),
                "session".into(),
                "workspace_create".into(),
                &json!({"path":"a"}),
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(ledger
            .consume(
                &token('c'),
                "session",
                "workspace_create",
                &json!({"path":"b"})
            )
            .is_err());
        assert!(ledger
            .consume(
                &token('c'),
                "session",
                "workspace_create",
                &json!({"path":"a"})
            )
            .is_err());
    }

    #[test]
    fn expired_approval_is_rejected() {
        let ledger = ApprovalLedger::new();
        ledger
            .issue(
                token('d'),
                "session".into(),
                "mcp_write".into(),
                &json!({}),
                Duration::from_millis(1),
            )
            .unwrap();
        thread::sleep(Duration::from_millis(5));
        assert!(ledger
            .consume(&token('d'), "session", "mcp_write", &json!({}))
            .is_err());
    }

    #[test]
    fn revoking_session_removes_only_its_tokens() {
        let ledger = ApprovalLedger::new();
        ledger
            .issue(
                token('e'),
                "session-a".into(),
                "tool".into(),
                &json!({}),
                Duration::from_secs(30),
            )
            .unwrap();
        ledger
            .issue(
                token('f'),
                "session-b".into(),
                "tool".into(),
                &json!({}),
                Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(ledger.revoke_session("session-a").unwrap(), 1);
        assert_eq!(ledger.pending_count().unwrap(), 1);
    }

    #[test]
    fn expired_entries_are_pruned_from_pending_count() {
        let ledger = ApprovalLedger::new();
        ledger
            .issue(
                token('h'),
                "session".into(),
                "tool".into(),
                &json!({}),
                Duration::from_millis(1),
            )
            .unwrap();
        thread::sleep(Duration::from_millis(5));
        assert_eq!(ledger.pending_count().unwrap(), 0);
    }

    #[test]
    fn pending_approval_queue_has_a_hard_capacity() {
        let ledger = ApprovalLedger::new();
        for index in 0..MAX_PENDING_APPROVALS {
            let value = format!("{index:048x}");
            ledger
                .issue(
                    value,
                    "session".into(),
                    "tool".into(),
                    &json!({}),
                    Duration::from_secs(30),
                )
                .unwrap();
        }
        assert_eq!(ledger.pending_count().unwrap(), MAX_PENDING_APPROVALS);
        assert!(ledger
            .issue(
                token('z'),
                "session".into(),
                "tool".into(),
                &json!({}),
                Duration::from_secs(30)
            )
            .is_err());
    }

    #[test]
    fn invalid_token_and_lifetime_are_rejected() {
        let ledger = ApprovalLedger::new();
        assert!(ledger
            .issue(
                "short".into(),
                "s".into(),
                "tool".into(),
                &json!({}),
                Duration::from_secs(1)
            )
            .is_err());
        assert!(ledger
            .issue(
                token('g'),
                "s".into(),
                "tool".into(),
                &json!({}),
                Duration::from_secs(301)
            )
            .is_err());
    }
}

/// Safe UI projection of an action waiting for an explicit decision.
/// The capability and original arguments are never included in this structure.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingActionSummary {
    pub request_id: String,
    pub tool_name: String,
    pub description: String,
    pub details: String,
    pub expires_in_seconds: u64,
}

fn redact_sensitive_arguments(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for (key, value) in object.iter_mut() {
                let key = key.to_ascii_lowercase();
                if [
                    "token",
                    "secret",
                    "password",
                    "api_key",
                    "apikey",
                    "private_key",
                    "authorization",
                    "credential",
                    // Payload-bearing fields may contain private documents or prompts.
                    "content",
                    "body",
                    "text",
                    "prompt",
                    "query",
                    "input",
                    "data",
                    "document",
                    "messages",
                ]
                .iter()
                .any(|needle| key.contains(needle))
                {
                    *value = Value::String("[REDACTED]".into());
                } else {
                    redact_sensitive_arguments(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_sensitive_arguments(item);
            }
        }
        _ => {}
    }
}

fn safe_argument_preview(arguments: &Value) -> String {
    let mut sanitized = arguments.clone();
    redact_sensitive_arguments(&mut sanitized);
    let serialized = serde_json::to_string_pretty(&sanitized)
        .unwrap_or_else(|_| "{\"details\":\"unavailable\"}".into());
    let preview = serialized.chars().take(1_200).collect::<String>();
    if serialized.chars().count() > 1_200 {
        format!("{preview}…")
    } else {
        preview
    }
}

struct PendingAction {
    session_id: String,
    tool_name: String,
    arguments: Value,
    token: String,
    expires_at: Instant,
    decision: tokio::sync::oneshot::Sender<Result<Value, &'static str>>,
}

/// Coordinates the paused agent task with UI decisions. Original arguments stay
/// in Rust memory; the frontend receives only an opaque request ID and summary.
#[derive(Default)]
pub struct ApprovalCoordinator {
    ledger: ApprovalLedger,
    pending: Mutex<HashMap<String, PendingAction>>,
}

impl ApprovalCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    fn safe_description(tool_name: &str, arguments: &Value) -> String {
        if tool_name == "workspace_create" {
            let path = arguments
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("(путь не указан)");
            let bounded: String = path.chars().take(240).collect();
            return format!("Создание файла: {bounded}");
        }
        format!("Выполнение внешнего инструмента: {tool_name}")
    }

    pub fn list_pending(&self) -> Result<Vec<PendingActionSummary>, &'static str> {
        let now = Instant::now();
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "approval queue unavailable")?;
        pending.retain(|_, action| action.expires_at > now);
        let mut items = pending
            .iter()
            .map(|(id, action)| PendingActionSummary {
                request_id: id.clone(),
                tool_name: action.tool_name.clone(),
                description: Self::safe_description(&action.tool_name, &action.arguments),
                details: safe_argument_preview(&action.arguments),
                expires_in_seconds: action.expires_at.saturating_duration_since(now).as_secs(),
            })
            .collect::<Vec<_>>();
        items.sort_by(|a, b| a.request_id.cmp(&b.request_id));
        Ok(items)
    }

    /// Pauses the caller until a decision arrives or the capability expires.
    /// The caller can execute only the returned original arguments.
    pub async fn request_and_wait(
        &self,
        tool_name: String,
        arguments: Value,
        ttl: Duration,
    ) -> Result<Value, &'static str> {
        let expires_at = Instant::now()
            .checked_add(ttl)
            .ok_or("approval lifetime overflow")?;
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| "operating-system random generator failed")?;
        let session_id = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let (decision, receiver) = tokio::sync::oneshot::channel();
        let token;
        {
            // Acquire the queue before minting the ledger capability. If the
            // queue is poisoned or full, no orphaned capability is created.
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| "approval queue unavailable")?;
            let now = Instant::now();
            pending.retain(|_, action| action.expires_at > now);
            if pending.len() >= 128 {
                return Err("approval queue is full");
            }
            token = self.ledger.issue_random(
                session_id.clone(),
                tool_name.clone(),
                &arguments,
                ttl,
            )?;
            pending.insert(
                token.clone(),
                PendingAction {
                    session_id: session_id.clone(),
                    tool_name,
                    arguments,
                    token: token.clone(),
                    expires_at,
                    decision,
                },
            );
        }

        let result = tokio::time::timeout(ttl, receiver).await;
        match result {
            Ok(Ok(value)) => value,
            Ok(Err(_)) => Err("approval request was cancelled"),
            Err(_) => {
                if let Ok(mut pending) = self.pending.lock() {
                    pending.remove(&token);
                }
                let _ = self.ledger.revoke_session(&session_id);
                Err("approval request expired")
            }
        }
    }

    /// Approve or deny by opaque request ID. No action arguments are accepted
    /// from the frontend, preventing argument substitution at decision time.
    pub fn decide(&self, request_id: &str, approve: bool) -> Result<(), &'static str> {
        let action = self
            .pending
            .lock()
            .map_err(|_| "approval queue unavailable")?
            .remove(request_id)
            .ok_or("approval request is missing or expired")?;
        if Instant::now() >= action.expires_at {
            let _ = self.ledger.revoke_session(&action.session_id);
            let _ = action.decision.send(Err("approval request expired"));
            return Err("approval request expired");
        }
        if !approve {
            let _ = self.ledger.revoke_session(&action.session_id);
            let _ = action.decision.send(Err("user denied the action"));
            return Ok(());
        }
        if self
            .ledger
            .consume(
                &action.token,
                &action.session_id,
                &action.tool_name,
                &action.arguments,
            )
            .is_err()
        {
            let _ = self.ledger.revoke_session(&action.session_id);
            let _ = action
                .decision
                .send(Err("approval capability could not be consumed"));
            return Err("approval capability could not be consumed");
        }
        action
            .decision
            .send(Ok(action.arguments))
            .map_err(|_| "agent task is no longer waiting")
    }
}
#[cfg(test)]
mod coordinator_tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    async fn wait_for_pending(coordinator: &ApprovalCoordinator) -> PendingActionSummary {
        for _ in 0..100 {
            if let Some(item) = coordinator.list_pending().unwrap().into_iter().next() {
                return item;
            }
            tokio::task::yield_now().await;
        }
        panic!("approval request did not enter the queue");
    }

    #[test]
    fn pending_action_preview_redacts_secret_fields() {
        let preview = safe_argument_preview(&json!({
            "path": "reports/output.txt",
            "api_key": "do-not-show",
            "content": "private document contents",
            "nested": {"password": "also-secret"}
        }));
        assert!(preview.contains("reports/output.txt"));
        assert!(preview.contains("[REDACTED]"));
        assert!(!preview.contains("do-not-show"));
        assert!(!preview.contains("also-secret"));
        assert!(!preview.contains("private document contents"));
        assert!(preview.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn coordinator_returns_original_arguments_only_after_approval() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let original = json!({"path":"reports/final.txt","content":"approved payload"});
        let expected = original.clone();
        let task_coordinator = Arc::clone(&coordinator);
        let task = tokio::spawn(async move {
            task_coordinator
                .request_and_wait("workspace_create".into(), original, Duration::from_secs(5))
                .await
        });

        let item = wait_for_pending(&coordinator).await;
        assert_eq!(item.tool_name, "workspace_create");
        assert!(item.description.contains("reports/final.txt"));
        coordinator.decide(&item.request_id, true).unwrap();
        assert_eq!(task.await.unwrap().unwrap(), expected);
    }

    #[tokio::test]
    async fn coordinator_denial_never_returns_action_arguments() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let task_coordinator = Arc::clone(&coordinator);
        let task = tokio::spawn(async move {
            task_coordinator
                .request_and_wait(
                    "mcp_7_write_file".into(),
                    json!({"content":"secret"}),
                    Duration::from_secs(5),
                )
                .await
        });

        let item = wait_for_pending(&coordinator).await;
        coordinator.decide(&item.request_id, false).unwrap();
        assert!(task.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn coordinator_rejects_replayed_or_unknown_decisions() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let task_coordinator = Arc::clone(&coordinator);
        let task = tokio::spawn(async move {
            task_coordinator
                .request_and_wait(
                    "mcp_7_write_file".into(),
                    json!({"content":"x"}),
                    Duration::from_secs(5),
                )
                .await
        });

        let item = wait_for_pending(&coordinator).await;
        coordinator.decide(&item.request_id, true).unwrap();
        assert!(coordinator.decide(&item.request_id, true).is_err());
        assert!(task.await.unwrap().is_ok());
    }
    #[tokio::test]
    async fn coordinator_timeout_removes_pending_action_and_expires_capability() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let task_coordinator = Arc::clone(&coordinator);
        let task = tokio::spawn(async move {
            task_coordinator
                .request_and_wait(
                    "workspace_create".into(),
                    json!({"path":"reports/expired.txt"}),
                    Duration::from_millis(20),
                )
                .await
        });

        let item = wait_for_pending(&coordinator).await;
        assert_eq!(item.tool_name, "workspace_create");
        assert!(task.await.unwrap().is_err());
        assert!(coordinator.list_pending().unwrap().is_empty());
        assert_eq!(coordinator.ledger.pending_count().unwrap(), 0);
        assert!(coordinator.decide(&item.request_id, true).is_err());
    }
    #[tokio::test]
    async fn invalidated_capability_releases_waiting_action_with_error() {
        let coordinator = Arc::new(ApprovalCoordinator::new());
        let task_coordinator = Arc::clone(&coordinator);
        let task = tokio::spawn(async move {
            task_coordinator
                .request_and_wait(
                    "workspace_create".into(),
                    json!({"path":"reports/revoked.txt"}),
                    Duration::from_secs(5),
                )
                .await
        });

        let item = wait_for_pending(&coordinator).await;
        let session_id = {
            let pending = coordinator.pending.lock().unwrap();
            pending.get(&item.request_id).unwrap().session_id.clone()
        };
        assert_eq!(coordinator.ledger.revoke_session(&session_id).unwrap(), 1);
        assert!(coordinator.decide(&item.request_id, true).is_err());
        assert!(task.await.unwrap().is_err());
        assert!(coordinator.list_pending().unwrap().is_empty());
    }
}
