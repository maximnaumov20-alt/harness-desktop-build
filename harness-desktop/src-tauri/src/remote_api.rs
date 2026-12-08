//! Versioned, transport-neutral contract for the Windows Harness server.
//!
//! The Android client must not choose model endpoints, model IDs, or filesystem
//! paths. Those remain server-owned so requests always pass through Model Router
//! and the server's permission checks. This module deliberately does not start a
//! network listener; transport must be added only with authentication and TLS.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const API_VERSION: u16 = 1;
pub const MAX_REQUEST_ID_BYTES: usize = 64;
pub const MAX_PROMPT_BYTES: usize = 20_000;
pub const MAX_HISTORY_MESSAGES: usize = 100;
pub const MAX_HISTORY_MESSAGE_BYTES: usize = 100_000;
pub const MAX_HISTORY_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatRequest {
    pub api_version: u16,
    pub request_id: String,
    pub prompt: String,
    #[serde(default)]
    pub history: Vec<RemoteChatMessage>,
}

impl ChatRequest {
    /// Validate untrusted client input before it reaches the existing agent core.
    /// The client cannot supply a model name, runtime URL, or workspace path.
    pub fn validate(&self) -> Result<(), ApiContractError> {
        if self.api_version != API_VERSION {
            return Err(ApiContractError::UnsupportedVersion);
        }
        if self.request_id.is_empty()
            || self.request_id.len() > MAX_REQUEST_ID_BYTES
            || !self
                .request_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(ApiContractError::InvalidRequestId);
        }
        if self.prompt.trim().is_empty() || self.prompt.len() > MAX_PROMPT_BYTES {
            return Err(ApiContractError::InvalidPrompt);
        }
        if self.history.len() > MAX_HISTORY_MESSAGES {
            return Err(ApiContractError::HistoryTooLarge);
        }

        let mut total_bytes = 0usize;
        for message in &self.history {
            if !matches!(message.role.as_str(), "user" | "assistant") {
                return Err(ApiContractError::InvalidHistoryRole);
            }
            if message.content.len() > MAX_HISTORY_MESSAGE_BYTES {
                return Err(ApiContractError::HistoryTooLarge);
            }
            total_bytes = total_bytes.saturating_add(message.content.len());
            if total_bytes > MAX_HISTORY_BYTES {
                return Err(ApiContractError::HistoryTooLarge);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerInfo {
    pub api_version: u16,
    pub server_version: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatStreamEvent {
    Started { request_id: String },
    Token { text: String },
    Status { message: String },
    Completed { request_id: String },
    Failed { request_id: String, error: ApiError },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiContractError {
    UnsupportedVersion,
    InvalidRequestId,
    InvalidPrompt,
    HistoryTooLarge,
    InvalidHistoryRole,
}

impl ApiContractError {
    pub fn as_api_error(self) -> ApiError {
        let (code, message) = match self {
            Self::UnsupportedVersion => ("unsupported_version", "Unsupported API version"),
            Self::InvalidRequestId => ("invalid_request_id", "Request ID is invalid"),
            Self::InvalidPrompt => (
                "invalid_prompt",
                "Prompt is empty or exceeds the size limit",
            ),
            Self::HistoryTooLarge => (
                "history_too_large",
                "Chat history exceeds configured limits",
            ),
            Self::InvalidHistoryRole => (
                "invalid_history_role",
                "Chat history contains an unsupported role",
            ),
        };
        ApiError {
            code: code.to_owned(),
            message: message.to_owned(),
        }
    }
}

/// In-memory verifier for a single remote API bearer token.
///
/// The plaintext token is returned only once by `generate`; callers must
/// persist it using the Windows secure-storage layer. This type stores only
/// its SHA-256 digest and never formats the secret in Debug output.
#[derive(Clone)]
pub struct RemoteApiToken {
    digest: [u8; 32],
}

impl std::fmt::Debug for RemoteApiToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteApiToken")
            .field("digest", &"[REDACTED]")
            .finish()
    }
}

impl RemoteApiToken {
    /// Generate a cryptographically random 256-bit bearer token.
    ///
    /// The returned string must be shown or stored securely exactly once.
    pub fn generate() -> Result<(Self, String), &'static str> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| "operating-system random generator failed")?;
        let token = bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let digest = Sha256::digest(token.as_bytes()).into();
        Ok((Self { digest }, token))
    }

    /// Build a verifier from an existing 64-character hexadecimal token.
    pub fn from_token(token: &str) -> Result<Self, &'static str> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("remote API token must be 32 bytes encoded as hexadecimal");
        }
        Ok(Self {
            digest: Sha256::digest(token.as_bytes()).into(),
        })
    }

    /// Restore a verifier from its persisted SHA-256 digest (hexadecimal).
    pub fn from_digest_hex(encoded: &str) -> Result<Self, &'static str> {
        if encoded.len() != 64 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("remote API token digest must be 32 bytes encoded as hexadecimal");
        }
        let mut digest = [0_u8; 32];
        let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("invalid digest");
        }
        for (index, pair) in pairs.iter().enumerate() {
            let high = (pair[0] as char).to_digit(16).ok_or("invalid digest")?;
            let low = (pair[1] as char).to_digit(16).ok_or("invalid digest")?;
            digest[index] = ((high << 4) | low) as u8;
        }
        Ok(Self { digest })
    }

    /// Export only the one-way digest for local persistence.
    pub fn digest_hex(&self) -> String {
        self.digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Verify a presented bearer token without comparing secret strings.
    pub fn verify(&self, candidate: &str) -> bool {
        if candidate.len() != 64 || !candidate.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return false;
        }
        let candidate_digest: [u8; 32] = Sha256::digest(candidate.as_bytes()).into();
        self.digest
            .iter()
            .zip(candidate_digest.iter())
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_request() -> ChatRequest {
        ChatRequest {
            api_version: API_VERSION,
            request_id: "android-req_01".into(),
            prompt: "Привет".into(),
            history: vec![RemoteChatMessage {
                role: "user".into(),
                content: "Предыдущий вопрос".into(),
            }],
        }
    }

    #[test]
    fn accepts_valid_android_request() {
        assert_eq!(valid_request().validate(), Ok(()));
    }

    #[test]
    fn rejects_unsupported_api_version() {
        let mut request = valid_request();
        request.api_version = API_VERSION + 1;
        assert_eq!(
            request.validate(),
            Err(ApiContractError::UnsupportedVersion)
        );
    }

    #[test]
    fn rejects_invalid_request_id() {
        let mut request = valid_request();
        request.request_id = "../memory.sqlite".into();
        assert_eq!(request.validate(), Err(ApiContractError::InvalidRequestId));
    }

    #[test]
    fn rejects_empty_or_oversized_prompt() {
        let mut request = valid_request();
        request.prompt = "  ".into();
        assert_eq!(request.validate(), Err(ApiContractError::InvalidPrompt));

        request.prompt = "x".repeat(MAX_PROMPT_BYTES + 1);
        assert_eq!(request.validate(), Err(ApiContractError::InvalidPrompt));
    }

    #[test]
    fn rejects_unsupported_history_roles() {
        let mut request = valid_request();
        request.history[0].role = "system".into();
        assert_eq!(
            request.validate(),
            Err(ApiContractError::InvalidHistoryRole)
        );
    }

    #[test]
    fn rejects_history_count_and_byte_overflow() {
        let mut request = valid_request();
        request.history = (0..=MAX_HISTORY_MESSAGES)
            .map(|_| RemoteChatMessage {
                role: "user".into(),
                content: "x".into(),
            })
            .collect();
        assert_eq!(request.validate(), Err(ApiContractError::HistoryTooLarge));

        request.history = vec![RemoteChatMessage {
            role: "user".into(),
            content: "x".repeat(MAX_HISTORY_MESSAGE_BYTES + 1),
        }];
        assert_eq!(request.validate(), Err(ApiContractError::HistoryTooLarge));
    }

    #[test]
    fn serializes_stream_events_with_stable_discriminator() {
        let event = ChatStreamEvent::Token {
            text: "Ответ".into(),
        };
        let value = serde_json::to_value(event).expect("event serializes");
        assert_eq!(value["type"], "token");
        assert_eq!(value["text"], "Ответ");
    }

    #[test]
    fn request_contract_roundtrips() {
        let request = valid_request();
        let encoded = serde_json::to_vec(&request).expect("request serializes");
        let decoded: ChatRequest = serde_json::from_slice(&encoded).expect("request deserializes");
        assert_eq!(decoded, request);
    }
    #[test]
    fn generated_remote_token_verifies_and_is_not_debugged() {
        let (verifier, token) = RemoteApiToken::generate().expect("token generation");
        assert_eq!(token.len(), 64);
        assert!(verifier.verify(&token));
        assert!(!format!("{verifier:?}").contains(&token));
    }

    #[test]
    fn remote_token_rejects_wrong_or_malformed_candidates() {
        let (verifier, token) = RemoteApiToken::generate().expect("token generation");
        let mut changed = token.into_bytes();
        changed[0] = if changed[0] == b'0' { b'1' } else { b'0' };
        let changed = String::from_utf8(changed).expect("ASCII token");
        assert!(!verifier.verify(&changed));
        assert!(!verifier.verify("short"));
        assert!(!verifier.verify(&"z".repeat(64)));
    }

    #[test]
    fn remote_token_can_be_restored_from_hex() {
        let (_, token) = RemoteApiToken::generate().expect("token generation");
        let restored = RemoteApiToken::from_token(&token).expect("valid token");
        assert!(restored.verify(&token));
        assert!(RemoteApiToken::from_token("not-a-token").is_err());
    }
}
