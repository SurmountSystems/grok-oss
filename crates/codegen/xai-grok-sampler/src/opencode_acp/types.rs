//! Client-facing OpenCode ACP types. GitHub #373.
//!
//! [`PermissionDecision`] is the stdio callback (`Allow` / `Deny`). It is not
//! [`super::permissions::GrokPermissionDecision`] (policy Allow / Ask / Deny).

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use super::jsonrpc::JsonRpcError;
use super::limits::{
    DEFAULT_OPENCODE_MODEL, OPENCODE_BACKEND, OpenCodeLimitKind, classify_opencode_limit,
    redact_credentials,
};
use super::permissions::PermissionRequest;
use xai_grok_sampling_types::anthropic_block::{
    is_blocked_anthropic_messages_backend, is_blocked_anthropic_or_claude,
    reject_blocked_anthropic_or_claude,
};

/// Production Antigravity ACP binary. Stdio JSON-RPC via `agy acp`.
pub const AGY_COMMAND: &str = "agy";
/// Production Antigravity ACP stdio argument.
pub const AGY_ACP_ARG: &str = "acp";

/// Spawn config for a local agy ACP child. `env` values are never logged.
#[derive(Debug, Clone)]
pub struct OpenCodeAcpConfig {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub model: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Default for OpenCodeAcpConfig {
    fn default() -> Self {
        Self {
            command: PathBuf::from(AGY_COMMAND),
            args: vec![AGY_ACP_ARG.to_string()],
            model: DEFAULT_OPENCODE_MODEL.to_string(),
            cwd: PathBuf::from("."),
            env: Vec::new(),
        }
    }
}

/// True when the last path segment matches `gemini-4-neon` or `gemini-4-neon-*`.
pub fn is_gemini_4_neon_model(model: &str) -> bool {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let slug = match lower.rsplit('/').next() {
        Some(s) => s,
        None => lower.as_str(),
    };
    slug.starts_with("gemini-4-neon-") || slug == "gemini-4-neon"
}

impl OpenCodeAcpConfig {
    /// Fail closed before any child spawn or prompt. Claude is an explicit
    /// reject. Gemini limits stay on agy. No silent xAI hop.
    pub fn reject_blocked_for_spawn(&self) -> Result<(), OpenCodeAcpError> {
        reject_blocked_anthropic_or_claude(
            Some(self.model.as_str()),
            None,
            Some(OPENCODE_BACKEND),
            None,
        )
        .map_err(|err| OpenCodeAcpError::protocol(err.to_string()))?;
        // agy ACP is not Anthropic Messages. Consult that gate so Messages+Claude
        // cannot hop onto this spawn.
        if is_blocked_anthropic_messages_backend(Some("messages"))
            && is_blocked_anthropic_or_claude(Some(self.model.as_str()), None, None, None)
        {
            return Err(OpenCodeAcpError::protocol(
                "Anthropic Messages backend Claude is permanently blocked on agy ACP; no silent fallback to xAI, Chat Completions, or Gemini",
            ));
        }
        if !is_gemini_4_neon_model(&self.model) {
            return Err(OpenCodeAcpError::protocol(format!(
                "agy ACP allows only gemini-4-neon-* models; refused {}; provider stays agy/gemini, no xAI Chat Completions hop",
                self.model
            )));
        }
        Ok(())
    }
}

/// grok-oss permission callback result for ACP `session/request_permission`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Deny,
}

impl PermissionDecision {
    pub fn allows(self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// Callback consulted on `session/request_permission`.
pub type PermissionCallback = Arc<dyn Fn(&PermissionRequest) -> PermissionDecision + Send + Sync>;

/// Classified OpenCode ACP failure. Limits stay on OpenCode / Gemini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenCodeAcpErrorKind {
    RateLimited,
    ModelUnavailable,
    Protocol,
    Io,
    Spawn,
}

/// OpenCode ACP client error. `kind` is public for the limits contract.
#[derive(Debug, Clone)]
pub struct OpenCodeAcpError {
    pub kind: OpenCodeAcpErrorKind,
    message: String,
}

impl OpenCodeAcpError {
    pub fn new(kind: OpenCodeAcpErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: redact_credentials(&message.into()),
        }
    }

    pub fn spawn(message: impl Into<String>) -> Self {
        Self::new(OpenCodeAcpErrorKind::Spawn, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(OpenCodeAcpErrorKind::Io, message)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(OpenCodeAcpErrorKind::Protocol, message)
    }

    pub fn from_rpc(err: &JsonRpcError) -> Self {
        let retry_after = err
            .data
            .as_ref()
            .and_then(|data| data.get("retryAfter"))
            .and_then(serde_json::Value::as_u64);
        let classified =
            classify_opencode_limit(None, &err.message, retry_after).or(match err.code {
                -32029 | 429 => Some(OpenCodeLimitKind::RateLimited {
                    retry_after_secs: retry_after,
                }),
                -32004 | 404 => Some(OpenCodeLimitKind::ModelUnavailable),
                _ => None,
            });
        let kind = match classified {
            Some(OpenCodeLimitKind::RateLimited { .. }) => OpenCodeAcpErrorKind::RateLimited,
            Some(OpenCodeLimitKind::ModelUnavailable) => OpenCodeAcpErrorKind::ModelUnavailable,
            None => OpenCodeAcpErrorKind::Protocol,
        };
        let redacted = redact_credentials(&err.message);
        let message = match kind {
            OpenCodeAcpErrorKind::RateLimited
                if !redacted.to_ascii_lowercase().contains("rate") =>
            {
                format!("rate limit: {redacted}")
            }
            OpenCodeAcpErrorKind::ModelUnavailable
                if !redacted.to_ascii_lowercase().contains("unavailable")
                    && !redacted.to_ascii_lowercase().contains("not found") =>
            {
                format!("model unavailable: {redacted}")
            }
            _ => redacted,
        };
        Self { kind, message }
    }

    pub fn retry_after_secs(err: &JsonRpcError) -> Option<u64> {
        err.data
            .as_ref()
            .and_then(|data| data.get("retryAfter"))
            .and_then(serde_json::Value::as_u64)
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for OpenCodeAcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OpenCodeAcpError {}

impl From<std::io::Error> for OpenCodeAcpError {
    fn from(err: std::io::Error) -> Self {
        Self::io(err.to_string())
    }
}
