//! Fail-closed gate for Anthropic and Claude models.
//!
//! Callers must reject before any prompt or code is sent. This crate has no I/O;
//! the functions only classify model, display, provider, backend, and base URL.

use std::fmt;

/// Operator-facing refuse text. No silent fallback. Does not include secrets or raw URLs.
pub const ANTHROPIC_BLOCKED_REASON: &str = "Anthropic and Claude models are permanently blocked. grok-oss will not send this prompt or any code to Anthropic or Claude. There is no silent fallback to xAI, Chat Completions, or Gemini.";

/// Why a request was refused as Anthropic or Claude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicBlockedError {
    pub reason: String,
}

impl fmt::Display for AnthropicBlockedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for AnthropicBlockedError {}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// Left-bounded ASCII substring. `claudette` matches `claude`; `notanthropic` does not match `anthropic`.
fn contains_left_bounded(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.to_ascii_lowercase();
    let mut offset = 0usize;
    let mut rest = h.as_str();
    while let Some(pos) = rest.find(needle_lower) {
        let abs = offset + pos;
        let left_ok = abs == 0
            || h.as_bytes()
                .get(abs - 1)
                .is_some_and(|b| !b.is_ascii_alphanumeric());
        if left_ok {
            return true;
        }
        let step = pos + 1;
        match rest.get(step..) {
            Some(next) if !next.is_empty() => {
                rest = next;
                offset += step;
            }
            _ => break,
        }
    }
    false
}

fn is_version_token(token: &str) -> bool {
    let rest = token.strip_prefix('v').unwrap_or(token);
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// Opus / Sonnet / Haiku as model or display tokens, plus optional version numbers.
/// `opus-mt-en-de` and `magnum opus notes` stay unblocked.
fn looks_like_claude_family_name(s: &str) -> bool {
    const FAMILY: [&str; 3] = ["opus", "sonnet", "haiku"];
    let mut saw_family = false;
    let mut saw_any = false;
    for token in s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        saw_any = true;
        let t = token.to_ascii_lowercase();
        if FAMILY.iter().any(|name| *name == t) {
            saw_family = true;
            continue;
        }
        if is_version_token(&t) {
            continue;
        }
        return false;
    }
    saw_any && saw_family
}

fn field_is_blocked(field: Option<&str>) -> bool {
    let Some(s) = nonempty(field) else {
        return false;
    };
    contains_left_bounded(s, "claude")
        || contains_left_bounded(s, "anthropic")
        || looks_like_claude_family_name(s)
}

fn host_is_domain(host: &str, domain: &str) -> bool {
    if host == domain {
        return true;
    }
    let Some(dot_at) = host.len().checked_sub(domain.len().saturating_add(1)) else {
        return false;
    };
    host.ends_with(domain) && host.as_bytes().get(dot_at) == Some(&b'.')
}

fn is_google_ai_host(host: &str) -> bool {
    host_is_domain(host, "googleapis.com") || host_is_domain(host, "vertexai.goog")
}

fn parse_host_and_path(raw: &str) -> (String, &str) {
    let after_scheme = match raw.split_once("://") {
        Some((_, rest)) => rest,
        None => raw,
    };
    let (hostport, path) = match after_scheme.split_once('/') {
        Some((host, path)) => (host, path),
        None => (after_scheme, ""),
    };
    let hostport = match hostport.rsplit_once('@') {
        Some((_, host)) => host,
        None => hostport,
    };
    let host = if hostport.starts_with('[') {
        match hostport.split_once(']') {
            Some((inside, _)) => inside.trim_start_matches('['),
            None => hostport,
        }
    } else {
        match hostport.split_once(':') {
            Some((h, _)) => h,
            None => hostport,
        }
    };
    (host.to_ascii_lowercase(), path)
}

fn url_is_blocked(base_url: Option<&str>) -> bool {
    let Some(raw) = nonempty(base_url) else {
        return false;
    };
    let (host, path) = parse_host_and_path(raw);
    if host_is_domain(&host, "anthropic.com") || host_is_domain(&host, "claude.ai") {
        return true;
    }
    if is_google_ai_host(&host)
        && (contains_left_bounded(path, "anthropic")
            || contains_left_bounded(path, "claude")
            || contains_left_bounded(raw, "anthropic")
            || contains_left_bounded(raw, "claude"))
    {
        return true;
    }
    false
}

/// Returns true when the model, display name, provider, or base URL is Anthropic or Claude.
///
/// Empty or missing fields are ignored. Matching is case-insensitive.
#[must_use]
pub fn is_blocked_anthropic_or_claude(
    model_id: Option<&str>,
    display_name: Option<&str>,
    provider_id: Option<&str>,
    base_url: Option<&str>,
) -> bool {
    field_is_blocked(model_id)
        || field_is_blocked(display_name)
        || field_is_blocked(provider_id)
        || url_is_blocked(base_url)
}

/// Rejects Anthropic and Claude before any sampler HTTP send.
///
/// Ok means the fields are not a blocked Anthropic or Claude selection.
pub fn reject_blocked_anthropic_or_claude(
    model_id: Option<&str>,
    display_name: Option<&str>,
    provider_id: Option<&str>,
    base_url: Option<&str>,
) -> Result<(), AnthropicBlockedError> {
    if is_blocked_anthropic_or_claude(model_id, display_name, provider_id, base_url) {
        return Err(AnthropicBlockedError {
            reason: ANTHROPIC_BLOCKED_REASON.to_owned(),
        });
    }
    Ok(())
}

/// Anthropic Messages backend (`api_backend = "messages"`). Permanently blocked.
#[must_use]
pub fn is_blocked_anthropic_messages_backend(api_backend: Option<&str>) -> bool {
    nonempty(api_backend).is_some_and(|s| s.eq_ignore_ascii_case("messages"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rejected(
        model_id: Option<&str>,
        display_name: Option<&str>,
        provider_id: Option<&str>,
        base_url: Option<&str>,
    ) {
        assert!(
            is_blocked_anthropic_or_claude(model_id, display_name, provider_id, base_url),
            "expected Anthropic/Claude block for model_id={model_id:?} display_name={display_name:?} provider_id={provider_id:?} base_url={base_url:?}"
        );
        let err = reject_blocked_anthropic_or_claude(model_id, display_name, provider_id, base_url)
            .expect_err("reject must fail before any sampler HTTP send");
        let text = err.to_string();
        let lower = text.to_ascii_lowercase();
        assert!(
            lower.contains("permanently blocked"),
            "error must say Anthropic/Claude is permanently blocked, got {text}"
        );
        assert!(
            text.contains("Anthropic") && text.contains("Claude"),
            "error must name Anthropic and Claude, got {text}"
        );
        assert_eq!(err.reason, text);
    }

    fn assert_allowed(
        model_id: Option<&str>,
        display_name: Option<&str>,
        provider_id: Option<&str>,
        base_url: Option<&str>,
    ) {
        assert!(
            !is_blocked_anthropic_or_claude(model_id, display_name, provider_id, base_url),
            "must not block model_id={model_id:?} display_name={display_name:?} provider_id={provider_id:?} base_url={base_url:?}"
        );
        assert!(
            reject_blocked_anthropic_or_claude(model_id, display_name, provider_id, base_url)
                .is_ok()
        );
    }

    #[test]
    fn blocked_claude_slug_is_rejected_before_sampler_http() {
        assert_rejected(Some("claude-sonnet-4-5"), None, None, None);
        assert_rejected(Some("claude-3-opus"), None, None, None);
        assert_rejected(Some("claude-3-5-haiku-20241022"), None, None, None);
        assert_rejected(Some("CLAUDE-OPUS-4"), None, None, None);
        assert_allowed(Some("grok-4.7"), None, None, None);
        assert_allowed(Some("gemini-4-neon-preview"), None, None, None);
        assert_allowed(None, None, None, None);
        assert_allowed(Some(""), None, None, None);
        assert_allowed(Some("   "), None, None, None);
    }

    #[test]
    fn blocked_anthropic_messages_backend_is_rejected() {
        assert!(
            is_blocked_anthropic_messages_backend(Some("messages")),
            "api_backend=messages is the Anthropic Messages API and must be blocked"
        );
        assert!(is_blocked_anthropic_messages_backend(Some("Messages")));
        assert!(is_blocked_anthropic_messages_backend(Some("  MESSAGES  ")));
        assert!(!is_blocked_anthropic_messages_backend(Some(
            "chat_completions"
        )));
        assert!(!is_blocked_anthropic_messages_backend(Some("responses")));
        assert!(!is_blocked_anthropic_messages_backend(Some("opencode_acp")));
        assert!(!is_blocked_anthropic_messages_backend(None));
        assert!(!is_blocked_anthropic_messages_backend(Some("")));
        assert!(!is_blocked_anthropic_messages_backend(Some("   ")));
    }

    #[test]
    fn blocked_google_hosted_claude_is_rejected() {
        let vertex = "https://us-east5-aiplatform.googleapis.com/v1/projects/demo/locations/us-east5/publishers/anthropic/models/claude-3-5-sonnet";
        assert_rejected(Some("claude-3-5-sonnet@20241022"), None, None, Some(vertex));
        assert_rejected(
            Some("publishers/anthropic/models/claude-3-opus"),
            None,
            None,
            Some("https://aiplatform.googleapis.com/v1"),
        );
        assert_rejected(None, None, None, Some(vertex));
        assert_allowed(
            Some("gemini-4-neon-preview"),
            None,
            Some("google"),
            Some("https://generativelanguage.googleapis.com/v1beta"),
        );
        assert_allowed(
            Some("grok-4.7"),
            None,
            None,
            Some("https://us-east5-aiplatform.googleapis.com/v1"),
        );
    }

    #[test]
    fn opus_sonnet_haiku_display_or_id_is_blocked() {
        assert_rejected(Some("opus"), None, None, None);
        assert_rejected(Some("Opus 4.5"), None, None, None);
        assert_rejected(None, Some("Sonnet"), None, None);
        assert_rejected(None, Some("Haiku 3.5"), None, None);
        assert_rejected(Some("sonnet-4-5"), None, None, None);
        assert_rejected(Some("haiku-3-5"), None, None, None);
        assert_allowed(Some("opus-mt-en-de"), None, None, None);
        assert_allowed(None, Some("magnum opus notes"), None, None);
        assert_allowed(Some("grok-4.7"), Some("Grok 4.7"), Some("xai"), None);
    }

    #[test]
    fn anthropic_com_and_claude_ai_hosts_are_blocked() {
        assert_rejected(None, None, None, Some("https://api.anthropic.com/v1"));
        assert_rejected(None, None, None, Some("https://anthropic.com"));
        assert_rejected(None, None, None, Some("https://claude.ai/api"));
        assert_rejected(None, None, None, Some("https://www.claude.ai"));
        assert_allowed(None, None, None, Some("https://api.x.ai/v1"));
        assert_allowed(None, None, None, Some("https://not-anthropic.example/v1"));
        assert_allowed(None, None, None, Some("https://claude.example.com"));
    }

    #[test]
    fn provider_id_anthropic_is_blocked() {
        assert_rejected(None, None, Some("anthropic"), None);
        assert_rejected(None, None, Some("Anthropic"), None);
        assert_rejected(None, None, Some("anthropic-vertex"), None);
        assert_allowed(None, None, Some("xai"), None);
        assert_allowed(None, None, Some("openai"), None);
        assert_allowed(None, None, Some("google"), None);
        assert_allowed(None, None, Some("messages-gateway"), None);
    }
}
