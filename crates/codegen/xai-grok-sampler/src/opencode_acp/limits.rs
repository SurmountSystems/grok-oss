//! Explicit agy ACP rate-limit and model-unavailable events.
//!
//! Provider stays agy / Gemini. Never silent-switch to xAI. Never log
//! credentials. GitHub #373, repurposed from retired OpenCode ACP.

use grok_rate_limit::ProviderKey;
use reqwest::StatusCode;

use crate::events::{SamplingErrorInfo, SamplingErrorKind, SamplingEvent};
use crate::types::RequestId;
use xai_grok_sampling_types::SamplingError;

pub const OPENCODE_BACKEND: &str = "agy";
pub const OPENCODE_GEMINI_HOST: &str = "google-ai-plan";
pub const DEFAULT_OPENCODE_MODEL: &str = "gemini-4-neon-preview";
/// Default agy ACP model (`gemini-4-neon-preview`).
pub const OPENCODE_ACP_DEFAULT_MODEL: &str = DEFAULT_OPENCODE_MODEL;
pub const XAI_BACKEND: &str = "xai";
pub const XAI_HOST: &str = "api.x.ai";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenCodeLimitsPlan {
    Gemini,
}

impl OpenCodeLimitsPlan {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
        }
    }
}

/// OpenCode ACP provider identity. Limits stay on this identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeProvider {
    pub backend: &'static str,
    pub host: &'static str,
    pub limits_plan: OpenCodeLimitsPlan,
    pub model: String,
}

impl OpenCodeProvider {
    pub fn gemini(model: impl Into<String>) -> Self {
        Self {
            backend: OPENCODE_BACKEND,
            host: OPENCODE_GEMINI_HOST,
            limits_plan: OpenCodeLimitsPlan::Gemini,
            model: model.into(),
        }
    }

    pub fn provider_id(&self) -> &'static str {
        self.backend
    }

    pub fn selected_model(&self) -> &str {
        self.model.as_str()
    }

    pub fn default_gemini() -> Self {
        Self::gemini(DEFAULT_OPENCODE_MODEL)
    }

    pub fn provider_key(&self) -> ProviderKey {
        ProviderKey::new(format!("{}.{}", self.backend, self.host))
    }

    pub fn is_xai(&self) -> bool {
        self.backend == XAI_BACKEND || self.host == XAI_HOST
    }
}

impl Default for OpenCodeProvider {
    fn default() -> Self {
        Self::default_gemini()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenCodeLimitKind {
    RateLimited { retry_after_secs: Option<u64> },
    ModelUnavailable,
}

impl OpenCodeLimitKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::RateLimited { .. } => "rate_limited",
            Self::ModelUnavailable => "model_unavailable",
        }
    }

    pub fn sampling_error_kind(&self) -> SamplingErrorKind {
        match self {
            Self::RateLimited { .. } => SamplingErrorKind::RateLimited,
            Self::ModelUnavailable => SamplingErrorKind::Api,
        }
    }
}

/// JSON-RPC codes from the OpenCode ACP mock in `opencode_acp_limits_tests`.
pub const OPENCODE_RPC_RATE_LIMIT: i64 = -32029;
pub const OPENCODE_RPC_MODEL_UNAVAILABLE: i64 = -32004;

/// Classified OpenCode ACP limit. `switched_provider` is always false.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeLimitEvent {
    pub kind: OpenCodeLimitKind,
    pub provider: OpenCodeProvider,
    pub message: String,
    pub switched_provider: bool,
}

pub fn xai_provider_key() -> ProviderKey {
    ProviderKey::new(XAI_HOST)
}

/// Classify HTTP / JSON-RPC errors from OpenCode ACP. None = not a limit event.
pub fn classify_opencode_limit(
    status: Option<u16>,
    message: &str,
    retry_after_secs: Option<u64>,
) -> Option<OpenCodeLimitKind> {
    let lower = message.to_ascii_lowercase();
    if status == Some(429)
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("resource_exhausted")
        || lower.contains("too many requests")
    {
        return Some(OpenCodeLimitKind::RateLimited { retry_after_secs });
    }
    let model_missing = (lower.contains("model")
        && (lower.contains("unavailable")
            || lower.contains("not found")
            || lower.contains("not_found")
            || lower.contains("does not exist")))
        || lower.contains("model_not_found");
    if model_missing || status == Some(404) {
        return Some(OpenCodeLimitKind::ModelUnavailable);
    }
    None
}

/// Classify a JSON-RPC error from the ACP child. Codes match the stdio mock.
pub fn classify_opencode_rpc_error(
    code: i64,
    message: &str,
    retry_after_secs: Option<u64>,
) -> Option<OpenCodeLimitKind> {
    if code == OPENCODE_RPC_RATE_LIMIT {
        return Some(OpenCodeLimitKind::RateLimited { retry_after_secs });
    }
    if code == OPENCODE_RPC_MODEL_UNAVAILABLE {
        return Some(OpenCodeLimitKind::ModelUnavailable);
    }
    classify_opencode_limit(None, message, retry_after_secs)
}

/// Strip secrets from error text before events or logs.
pub fn redact_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        if let Some(skip) = redacted_prefix(rest) {
            out.push_str("[redacted]");
            rest = rest.get(skip..).unwrap_or("");
            continue;
        }
        let mut chars = rest.chars();
        match chars.next() {
            Some(ch) => {
                out.push(ch);
                rest = chars.as_str();
            }
            None => break,
        }
    }
    out
}

fn redacted_prefix(rest: &str) -> Option<usize> {
    let lower = rest.to_ascii_lowercase();
    for marker in ["bearer ", "authorization: ", "api_key=", "api-key=", "aiza"] {
        if lower.starts_with(marker) {
            let after = marker.len();
            let token_len = rest
                .get(after..)
                .map(|tail| {
                    tail.chars()
                        .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
                        .map(char::len_utf8)
                        .sum::<usize>()
                })
                .unwrap_or(0);
            return Some(after.saturating_add(token_len));
        }
    }
    None
}

/// Provider after a limit: same OpenCode/Gemini identity. Never xAI.
pub fn provider_after_limit(
    current: &OpenCodeProvider,
    _kind: &OpenCodeLimitKind,
) -> OpenCodeProvider {
    current.clone()
}

pub fn is_silent_xai_switch(before: &OpenCodeProvider, after: &OpenCodeProvider) -> bool {
    after.is_xai() || after.backend != before.backend || after.limits_plan != before.limits_plan
}

pub fn limit_event(
    provider: OpenCodeProvider,
    kind: OpenCodeLimitKind,
    raw_message: &str,
) -> OpenCodeLimitEvent {
    let after = provider_after_limit(&provider, &kind);
    OpenCodeLimitEvent {
        kind,
        message: redact_credentials(raw_message),
        switched_provider: is_silent_xai_switch(&provider, &after),
        provider: after,
    }
}

pub fn sampling_error_for_limit(event: &OpenCodeLimitEvent) -> SamplingError {
    match event.kind {
        OpenCodeLimitKind::RateLimited { retry_after_secs } => SamplingError::Api {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: format!(
                "OpenCode ACP rate limit on {} (plan {}); provider stays {}/{}; {}",
                event.provider.model,
                event.provider.limits_plan.as_str(),
                event.provider.backend,
                event.provider.host,
                event.message
            ),
            model_metadata: None,
            retry_after_secs,
            should_retry: None,
            error_code: None,
        },
        OpenCodeLimitKind::ModelUnavailable => SamplingError::Api {
            status: StatusCode::NOT_FOUND,
            message: format!(
                "OpenCode ACP model unavailable: {} (plan {}); provider stays {}/{}; {}",
                event.provider.model,
                event.provider.limits_plan.as_str(),
                event.provider.backend,
                event.provider.host,
                event.message
            ),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: Some(false),
            error_code: None,
        },
    }
}

pub fn sampling_event_for_limit(
    request_id: impl Into<RequestId>,
    event: &OpenCodeLimitEvent,
) -> SamplingEvent {
    SamplingEvent::Failed {
        request_id: request_id.into(),
        error: SamplingErrorInfo::from(&sampling_error_for_limit(event)),
    }
}

pub fn trace_limit_event(event: &OpenCodeLimitEvent) {
    tracing::warn!(
        backend = event.provider.backend,
        host = event.provider.host,
        limits_plan = event.provider.limits_plan.as_str(),
        model = %event.provider.model,
        kind = event.kind.as_str(),
        switched_provider = event.switched_provider,
        message = %event.message,
        "OpenCode ACP limit"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{SamplingErrorKind, SamplingEvent};

    fn failed_kind(event: &SamplingEvent) -> Option<&SamplingErrorKind> {
        match event {
            SamplingEvent::Failed { error, .. } => Some(&error.kind),
            _ => None,
        }
    }

    fn failed_message(event: &SamplingEvent) -> Option<&str> {
        match event {
            SamplingEvent::Failed { error, .. } => Some(error.message.as_str()),
            _ => None,
        }
    }

    #[test]
    fn opencode_acp_reports_rate_limit_and_unavailable_without_silent_provider_switch() {
        let provider = OpenCodeProvider::default_gemini();
        assert!(!provider.is_xai());
        assert_ne!(provider.provider_key(), xai_provider_key());

        let rate = classify_opencode_limit(
            Some(429),
            "Bearer super-secret-token rate limit exceeded",
            Some(30),
        );
        assert_eq!(
            rate,
            Some(OpenCodeLimitKind::RateLimited {
                retry_after_secs: Some(30)
            })
        );
        let rate_event = limit_event(
            provider.clone(),
            rate.expect("rate"),
            "Bearer super-secret-token rate limit exceeded",
        );
        assert!(!rate_event.switched_provider);
        assert_eq!(rate_event.provider.backend, OPENCODE_BACKEND);
        assert_eq!(rate_event.provider.limits_plan, OpenCodeLimitsPlan::Gemini);
        assert_eq!(rate_event.provider.host, OPENCODE_GEMINI_HOST);
        assert!(
            !rate_event
                .message
                .to_ascii_lowercase()
                .contains("bearer super-secret-token")
        );
        assert!(rate_event.message.contains("[redacted]"));

        let rate_sampling = sampling_event_for_limit("opencode-limit-1", &rate_event);
        assert_eq!(
            failed_kind(&rate_sampling),
            Some(&SamplingErrorKind::RateLimited)
        );
        let rate_msg = failed_message(&rate_sampling).unwrap_or("");
        assert!(
            rate_msg.contains(OPENCODE_BACKEND),
            "rate limit event must name OpenCode: {rate_msg}"
        );
        assert!(
            !rate_msg.contains(XAI_BACKEND) && !rate_msg.contains(XAI_HOST),
            "rate limit must not switch to xAI: {rate_msg}"
        );
        assert!(!rate_msg.to_ascii_lowercase().contains("super-secret-token"));

        let unavailable = classify_opencode_limit(
            Some(404),
            "model google-ai-plan/gemini-4-neon is unavailable",
            None,
        );
        assert_eq!(unavailable, Some(OpenCodeLimitKind::ModelUnavailable));
        let unavail_event = limit_event(
            provider.clone(),
            unavailable.expect("unavailable"),
            "api_key=AIzaSySecretModelKey model unavailable",
        );
        assert!(!unavail_event.switched_provider);
        assert_eq!(unavail_event.provider, provider);
        assert!(unavail_event.message.contains("[redacted]"));
        assert!(!unavail_event.message.contains("AIzaSySecretModelKey"));

        let unavail_sampling = sampling_event_for_limit("opencode-limit-2", &unavail_event);
        assert_eq!(
            failed_kind(&unavail_sampling),
            Some(&SamplingErrorKind::Api)
        );
        let unavail_msg = failed_message(&unavail_sampling).unwrap_or("");
        assert!(
            unavail_msg.contains("unavailable"),
            "unavailable must be explicit: {unavail_msg}"
        );
        assert!(unavail_msg.contains(OPENCODE_BACKEND));
        assert!(!unavail_msg.contains(XAI_HOST));

        let after_rate = provider_after_limit(
            &provider,
            &OpenCodeLimitKind::RateLimited {
                retry_after_secs: None,
            },
        );
        let after_unavail = provider_after_limit(&provider, &OpenCodeLimitKind::ModelUnavailable);
        assert!(
            !is_silent_xai_switch(&provider, &after_rate)
                && !is_silent_xai_switch(&provider, &after_unavail),
            "OpenCode/Gemini must stay OpenCode/Gemini after limits"
        );
        assert_ne!(after_rate.provider_key(), xai_provider_key());
        assert_ne!(after_unavail.provider_key(), xai_provider_key());
        assert_eq!(provider.provider_id(), OPENCODE_BACKEND);
        assert!(provider.selected_model().contains("gemini"));
        assert_eq!(
            classify_opencode_rpc_error(OPENCODE_RPC_RATE_LIMIT, "Rate limit exceeded", Some(30)),
            Some(OpenCodeLimitKind::RateLimited {
                retry_after_secs: Some(30)
            })
        );
        assert_eq!(
            classify_opencode_rpc_error(
                OPENCODE_RPC_MODEL_UNAVAILABLE,
                "Model google-ai-plan/gemini-4-neon is unavailable",
                None
            ),
            Some(OpenCodeLimitKind::ModelUnavailable)
        );
        assert_eq!(
            rate_event.kind.sampling_error_kind(),
            SamplingErrorKind::RateLimited
        );
        assert_eq!(
            unavail_event.kind.sampling_error_kind(),
            SamplingErrorKind::Api
        );
        trace_limit_event(&rate_event);
        trace_limit_event(&unavail_event);
    }
}
