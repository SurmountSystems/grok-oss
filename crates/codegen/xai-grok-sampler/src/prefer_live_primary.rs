//! Prefer a live failover identity after a memoized-dead primary.
//!
//! Leftover SuperGrok HTTP 402 hops the next request to the next spend-order
//! source. A client printout of included SuperGrok period limits at 100% /
//! remaining 0 / SuperGrok dollar credits $0 still must not hop. Stay
//! reconstruct that cleared the memo keeps SuperGrok. This request hops after
//! SuperGrok HTTP 402 (`apply_retry_decision`).
//!
//! When a console primary is memoized out of allowance and a live failover
//! remains, reorder [`SamplerConfig`] so the first HTTP attempt already uses
//! the next live identity.
//!
//! Shell may call [`prefer_live_identity_after_credit_exhaust`] after rebuilding
//! session config each turn (`reconstruct_full_config` / `prepare_sampler_for_turn`).

use grok_rate_limit::fingerprint_secret;

use crate::config::SamplerConfig;
use crate::exhausted_identity::{self, CredentialLabel, HopCause};

/// Cli-chat-proxy header names injected by the shell for session hosts.
/// Stripped when hopping to the public console API; re-added for session host.
const CLI_CHAT_PROXY_HEADER_NAMES: &[&str] = &[
    "X-XAI-Token-Auth",
    "x-authenticateresponse",
    "x-grok-client-mode",
];

fn looks_like_cli_chat_proxy_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("cli-chat-proxy") || lower.contains("cli_chat_proxy")
}

fn strip_cli_chat_proxy_headers(headers: &mut indexmap::IndexMap<String, String>) {
    headers.retain(|k, _| {
        !CLI_CHAT_PROXY_HEADER_NAMES
            .iter()
            .any(|n| k.eq_ignore_ascii_case(n))
    });
}

fn ensure_cli_chat_proxy_headers(headers: &mut indexmap::IndexMap<String, String>) {
    headers
        .entry("X-XAI-Token-Auth".to_string())
        .or_insert_with(|| "xai-grok-cli".to_string());
    headers
        .entry("x-authenticateresponse".to_string())
        .or_insert_with(|| "authenticate-response".to_string());
    headers
        .entry("x-grok-client-mode".to_string())
        .or_insert_with(|| "interactive".to_string());
}

/// Switch API host with the identity (SuperGrok proxy ↔ `api.x.ai`) and adjust
/// cli-chat-proxy headers.
pub(crate) fn switch_api_host_with_identity(config: &mut SamplerConfig, new_base_url: &str) {
    let prev = config.base_url.clone();
    if prev.trim_end_matches('/') == new_base_url.trim_end_matches('/') {
        return;
    }
    config.base_url = new_base_url.to_owned();
    strip_cli_chat_proxy_headers(&mut config.extra_headers);
    if looks_like_cli_chat_proxy_url(new_base_url) {
        ensure_cli_chat_proxy_headers(&mut config.extra_headers);
    }
    tracing::info!(
        target: crate::sampling_log::TARGET,
        from_host = %prev,
        to_host = %new_base_url,
        "switching API host with identity (SuperGrok proxy ↔ console API)"
    );
}

/// Compact JWT shape (`header.payload.sig`). SuperGrok session and pool tokens
/// are JWTs; console API keys are not.
fn token_looks_like_jwt(token: &str) -> bool {
    let t = token.trim();
    if !t.starts_with("eyJ") {
        return false;
    }
    let mut dots = 0usize;
    for ch in t.chars() {
        if ch == '.' {
            dots += 1;
            if dots > 2 {
                return false;
            }
        } else if !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-' {
            return false;
        }
    }
    dots == 2
}

fn is_auth_json_session_identity(config: &SamplerConfig, token: &str) -> bool {
    config
        .session_identity_key
        .as_deref()
        .is_some_and(|s| s.trim() == token.trim())
}

/// SuperGrok identity: the `auth.json` session JWT, or a pool JWT (cli-chat-proxy
/// + bearer). Reconstruct keeps `session_identity_key` as the `auth.json` token,
/// so a pool JWT in failover is identified by JWT shape, not that field.
pub(crate) fn is_session_identity(config: &SamplerConfig, token: &str) -> bool {
    let t = token.trim();
    if t.is_empty() {
        return false;
    }
    is_auth_json_session_identity(config, t) || token_looks_like_jwt(t)
}

/// Label for hop status/toast: session JWT vs console API key (no secrets).
pub(crate) fn credential_label(
    config: &SamplerConfig,
    token: &str,
    is_session_side: bool,
) -> CredentialLabel {
    if is_session_side || is_session_identity(config, token) {
        CredentialLabel::SuperGrokSession
    } else {
        CredentialLabel::ConsoleKey
    }
}

/// True when the configured primary should be left alone (skipped) because it is
/// memoized out of allowance / credit.
///
/// Matches either:
/// - live `api_key` fingerprint memoized exhausted, or
/// - SuperGrok session side (bearer resolver / session_identity_key) when the
///   **session identity** fingerprint is exhausted — covers OIDC refresh where
///   the live JWT differs from the memoized prior token but is still SuperGrok.
pub fn primary_is_memoized_credit_exhausted(config: &SamplerConfig) -> bool {
    let active = config.api_key.as_deref().unwrap_or("").trim();
    if !active.is_empty() && exhausted_identity::is_exhausted(&fingerprint_secret(active)) {
        return true;
    }
    let Some(sess) = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    if !exhausted_identity::is_exhausted(&fingerprint_secret(sess)) {
        return false;
    }
    // Session-side primary: live token may have rotated after mark.
    // A live pool JWT is a different SuperGrok identity than `session_identity_key`.
    config.bearer_resolver.is_some()
        || is_auth_json_session_identity(config, active)
        || active.is_empty()
        || active == sess
}

/// Pop the next distinct live failover key and switch API host / bearer with it.
/// Returns switch reason (no secrets). Does **not** rebuild a client.
///
/// For [`HopCause::CreditExhausted`] and [`HopCause::CredentialRejected`],
/// marks the left identity exhausted and does not keep it in
/// [`SamplerConfig::failover_api_keys`] (the used-up retain would drop it).
/// For [`HopCause::RateLimited`], appends the left credential so a later
/// non-rate-limit outcome can return to it. Does not write auth.json or
/// Secret Service.
pub(crate) fn rotate_identity_config(
    config: &mut SamplerConfig,
    cause: HopCause,
) -> Option<String> {
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let active_fp = if active.is_empty() {
        String::new()
    } else {
        fingerprint_secret(&active)
    };
    // Process-local credit memo: do not re-select keys already known dead.
    // Drop blanks + active duplicate + memoized fingerprints.
    config.failover_api_keys.retain(|k| {
        let t = k.trim();
        if t.is_empty() || t == active {
            return false;
        }
        !exhausted_identity::is_exhausted(&fingerprint_secret(t))
    });
    let next_key = config.failover_api_keys.first().cloned()?;
    config.failover_api_keys.remove(0);
    // Also drop any further duplicates of the key we are switching to.
    let next_trim = next_key.trim().to_owned();
    config.failover_api_keys.retain(|k| k.trim() != next_trim);
    let prev_fp = fingerprint_secret(&active);
    let next_fp = fingerprint_secret(&next_key);
    let had_bearer = config.bearer_resolver.is_some();
    let next_is_session = is_session_identity(config, &next_trim);
    let active_is_session = is_session_identity(config, &active) || had_bearer;
    let left_pool_jwt =
        token_looks_like_jwt(&active) && !is_auth_json_session_identity(config, &active);
    let log_msg = match cause {
        HopCause::CreditExhausted => {
            "out of allowance on active credential; switching to next identity"
        }
        HopCause::RateLimited => "rate limited on active credential; switching to next identity",
        HopCause::CredentialRejected => {
            "credentials rejected on active key; switching to next identity"
        }
    };
    tracing::info!(
        target: crate::sampling_log::TARGET,
        from_key = %prev_fp,
        to_key = %next_fp,
        remaining_failover = config.failover_api_keys.len(),
        next_is_session,
        ?cause,
        "{log_msg}"
    );
    config.api_key = Some(next_key);

    if next_is_session {
        // SuperGrok (auth.json session or pool JWT): cli-chat-proxy + bearer.
        if let Some(url) = config.session_base_url.clone() {
            switch_api_host_with_identity(config, &url);
        }
        if looks_like_cli_chat_proxy_url(&config.base_url) {
            ensure_cli_chat_proxy_headers(&mut config.extra_headers);
        }
        if is_auth_json_session_identity(config, &next_trim) {
            if let Some(resolver) = config.stashed_bearer_resolver.take() {
                config.bearer_resolver = Some(resolver);
            } else if let Some(resolver) = config.session_bearer_resolver.clone() {
                // Live re-bind without prior stash (key-primary mid-switch / next turn).
                config.bearer_resolver = Some(resolver);
            } else {
                config.bearer_resolver = None;
            }
        } else {
            // Pool JWT: static SuperGrok bearer. Do not reinstall the auth.json
            // resolver, which would send a different account.
            if config.bearer_resolver.is_some() {
                config.stashed_bearer_resolver = config.bearer_resolver.take();
            }
            config.bearer_resolver = None;
        }
    } else {
        // Session → key (or key → key): never re-inject exhausted session JWT.
        if config.bearer_resolver.is_some() {
            config.stashed_bearer_resolver = config.bearer_resolver.take();
        }
        config.bearer_resolver = None;
        // Use console host when dual-auth split hosts are configured.
        if active_is_session || is_session_identity(config, &active) {
            if let Some(url) = config.failover_base_url.clone() {
                switch_api_host_with_identity(config, &url);
            }
        } else if let Some(url) = config.failover_base_url.clone() {
            // Console→console stays on console host; if somehow still on session host, fix.
            if looks_like_cli_chat_proxy_url(&config.base_url)
                && !looks_like_cli_chat_proxy_url(&url)
            {
                switch_api_host_with_identity(config, &url);
            }
        }
    }

    let from_label = credential_label(config, &active, active_is_session);
    let to_label = credential_label(config, &next_trim, next_is_session);
    let hop_reason = exhausted_identity::format_hop_reason(from_label, to_label, cause);

    // Credit / allowance and rejected keys: 1h memo so later turns skip dead keys.
    // Rate-limit switches rely on shared cooldown, not this memo.
    if matches!(
        cause,
        HopCause::CreditExhausted | HopCause::CredentialRejected
    ) {
        if !active_fp.is_empty() {
            exhausted_identity::mark_exhausted(&active_fp);
        }
        // JWT refresh: also mark session_identity_key when leaving the auth.json
        // SuperGrok login. A pool JWT is a different identity; do not take the
        // unused auth.json fingerprint down with it.
        if !(left_pool_jwt && !had_bearer)
            && active_is_session
            && let Some(sess) = config
                .session_identity_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != active.as_str())
        {
            exhausted_identity::mark_exhausted(&fingerprint_secret(sess));
        }
    } else if matches!(cause, HopCause::RateLimited) && !active.is_empty() {
        // Return-to key: used-up retain would not drop this identity.
        let already = config.failover_api_keys.iter().any(|k| k.trim() == active);
        if !already {
            config.failover_api_keys.push(active);
        }
    }

    Some(hop_reason)
}

/// After a rate-limit hop, HTTP 400 on the new key is not a rate limit.
/// Put the session credential first so rotate returns to it and skips any
/// remaining failovers. No-op when the session is active, missing, or
/// memoized used-up.
pub(crate) fn prefer_session_return_after_non_rate_limit(config: &mut SamplerConfig) {
    let Some(sess) = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    else {
        return;
    };
    let active = config.api_key.as_deref().unwrap_or("").trim();
    if sess == active {
        return;
    }
    if exhausted_identity::is_exhausted(&fingerprint_secret(&sess)) {
        return;
    }
    let Some(idx) = config
        .failover_api_keys
        .iter()
        .position(|k| k.trim() == sess)
    else {
        return;
    };
    let session_key = config.failover_api_keys.remove(idx);
    config.failover_api_keys.insert(0, session_key);
}

/// Memoize the live key as rejected when a 400 hop has no remaining identity.
/// Does not delete the session credential from stores.
pub(crate) fn mark_active_credential_rejected(config: &SamplerConfig) {
    let active = config.api_key.as_deref().unwrap_or("").trim();
    if !active.is_empty() {
        exhausted_identity::mark_exhausted(&fingerprint_secret(active));
    }
    let had_bearer = config.bearer_resolver.is_some();
    let active_is_session = is_session_identity(config, active) || had_bearer;
    let left_pool_jwt =
        token_looks_like_jwt(active) && !is_auth_json_session_identity(config, active);
    if !(left_pool_jwt && !had_bearer)
        && active_is_session
        && let Some(sess) = config
            .session_identity_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != active)
    {
        exhausted_identity::mark_exhausted(&fingerprint_secret(sess));
    }
}

/// Operator-facing copy when the session credential and the console key both
/// fail after a hop. Names both labels. Does not mention secrets.
pub(crate) fn both_identities_rejected_user_message() -> String {
    format!(
        "credentials rejected on {} and {}; no further request this turn",
        CredentialLabel::SuperGrokSession.as_str(),
        CredentialLabel::ConsoleKey.as_str(),
    )
}

/// Drop blank, active-duplicate, and memoized-out-of-allowance keys from the
/// failover list (no secrets logged).
///
/// Always safe to call after resolve rebuild. Keeps exhausted SuperGrok session
/// JWT from sitting as a silent next hop when console is already primary
/// (`preferred_method = api_key` + included weekly marked used up).
pub fn prune_exhausted_failover_candidates(config: &mut SamplerConfig) {
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    config.failover_api_keys.retain(|k| {
        let t = k.trim();
        if t.is_empty() || (!active.is_empty() && t == active) {
            return false;
        }
        !exhausted_identity::is_exhausted(&fingerprint_secret(t))
    });
}

/// Switch live identity to the console key because the operator asked
/// (`use-console` sidecar). Does **not** mark SuperGrok used up and does not
/// require `[auth] preferred_method = "api_key"`.
pub fn prefer_console_identity_for_use_console_pin(config: &mut SamplerConfig) -> bool {
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let sess = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();

    let already_console = !active.is_empty()
        && !is_session_identity(config, &active)
        && config.bearer_resolver.is_none();
    if already_console {
        if let Some(url) = config.failover_base_url.clone()
            && looks_like_cli_chat_proxy_url(&config.base_url)
            && !looks_like_cli_chat_proxy_url(&url)
        {
            switch_api_host_with_identity(config, &url);
            return true;
        }
        return false;
    }

    let idx = config.failover_api_keys.iter().position(|k| {
        let t = k.trim();
        !t.is_empty()
            && t != active
            && (sess.is_empty() || t != sess)
            && !is_session_identity(config, t)
    });
    let Some(idx) = idx else {
        return false;
    };
    let console = config.failover_api_keys.remove(idx);
    let console_trim = console.trim().to_owned();
    config
        .failover_api_keys
        .retain(|k| k.trim() != console_trim);
    if !active.is_empty() {
        config.failover_api_keys.retain(|k| k.trim() != active);
        config.failover_api_keys.insert(0, active);
    }
    config.api_key = Some(console);
    if config.bearer_resolver.is_some() {
        config.stashed_bearer_resolver = config.bearer_resolver.take();
    }
    config.bearer_resolver = None;
    if let Some(url) = config.failover_base_url.clone() {
        switch_api_host_with_identity(config, &url);
    }
    true
}

/// Keep or restore SuperGrok as primary because the operator asked
/// (`stay-supergrok` sidecar). Fail-open: does not mark SuperGrok used up.
/// A session key is the primary when one is set. An OIDC login has no session
/// key; the session bearer is the request instead of the console key.
pub fn prefer_supergrok_identity_for_stay_pin(config: &mut SamplerConfig) -> bool {
    let sess = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let Some(sess) = sess else {
        if config.bearer_resolver.is_some() {
            if let Some(url) = config.session_base_url.clone() {
                switch_api_host_with_identity(config, &url);
            }
            return false;
        }
        return install_session_bearer_as_request(config, &active);
    };
    if is_session_identity(config, &active) || config.bearer_resolver.is_some() {
        if let Some(url) = config.session_base_url.clone() {
            switch_api_host_with_identity(config, &url);
        }
        return false;
    }

    config.failover_api_keys.retain(|k| k.trim() != sess);
    if !active.is_empty() && active != sess {
        config.failover_api_keys.retain(|k| k.trim() != active);
        config.failover_api_keys.insert(0, active);
    }
    config.api_key = Some(sess);
    if let Some(resolver) = config.stashed_bearer_resolver.take() {
        config.bearer_resolver = Some(resolver);
    } else if let Some(resolver) = config.session_bearer_resolver.clone() {
        config.bearer_resolver = Some(resolver);
    }
    if let Some(url) = config.session_base_url.clone() {
        switch_api_host_with_identity(config, &url);
    }
    true
}

/// OIDC keeps the SuperGrok session on the bearer. Install that bearer as the
/// request and move a console `api_key` to failover. No bearer means there is
/// no session to select.
fn install_session_bearer_as_request(config: &mut SamplerConfig, active: &str) -> bool {
    let resolver = config
        .stashed_bearer_resolver
        .take()
        .or_else(|| config.session_bearer_resolver.clone());
    let Some(resolver) = resolver else {
        return false;
    };
    if !active.is_empty() {
        config.failover_api_keys.retain(|k| k.trim() != active);
        config.failover_api_keys.insert(0, active.to_owned());
    }
    let session_token = resolver
        .current_bearer()
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty());
    if let Some(token) = session_token {
        config.failover_api_keys.retain(|k| k.trim() != token);
        config.api_key = Some(token);
    } else {
        config.api_key = None;
    }
    config.bearer_resolver = Some(resolver);
    if let Some(url) = config.session_base_url.clone() {
        switch_api_host_with_identity(config, &url);
    }
    true
}

/// If primary is memoized empty (real HTTP 402) and a live failover remains,
/// rotate config to that failover before any HTTP (silent preference).
///
/// Always prunes memoized-dead failover candidates first (even when primary is
/// already a live console key).
///
/// A leftover real SuperGrok HTTP 402 mark hops the next request to the next
/// source in spend order. Fail-open: a client remaining 0 / SuperGrok dollar
/// credits $0 printout does not mark and must not hop. Stay reconstruct that
/// cleared the memo keeps SuperGrok. This request still hops after SuperGrok
/// HTTP 402 (`apply_retry_decision`).
///
/// Returns switch reason when rotation applied (callers may log; UI chrome for
/// already-memoized apply is optional, prefer silence so turns do not look
/// like Retrying every prompt). Mid-request credit switches still use the
/// request-task Retrying path.
///
/// Shell: call after `reconstruct_full_config`.
pub fn prefer_live_identity_after_credit_exhaust(config: &mut SamplerConfig) -> Option<String> {
    prune_exhausted_failover_candidates(config);

    if !primary_is_memoized_credit_exhausted(config) {
        return None;
    }
    let active = config.api_key.as_deref().unwrap_or("").trim();
    let has_live = config.failover_api_keys.iter().any(|k| {
        let t = k.trim();
        !t.is_empty() && t != active && !exhausted_identity::is_exhausted(&fingerprint_secret(t))
    });
    if !has_live {
        return None;
    }
    rotate_identity_config(config, HopCause::CreditExhausted)
}

/// Compact uses a one-shot [`crate::SamplingClient`] (not the sampler actor
/// retry loop). After a real compact HTTP 402 / credit response, hop the same
/// way turns hop in `apply_retry_decision`. Do not call this from a client
/// remaining printout: fail-open SuperGrok stays until this request 402s.
pub fn rotate_sampling_client_after_credit_exhaust(
    config: &mut SamplerConfig,
    client: &mut crate::SamplingClient,
) -> Option<String> {
    ensure_supergrok_recovery_after_console_credit_exhaust(config);
    let hop_reason = rotate_identity_config(config, HopCause::CreditExhausted)?;
    match crate::SamplingClient::new(config.clone()) {
        Ok(fresh) => {
            *client = fresh;
            Some(hop_reason)
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                "failed to rebuild sampling client after compact credit hop"
            );
            None
        }
    }
}

/// After a **console** credit/spend death, make SuperGrok recovery hoppable once.
///
/// Free-period-first ExhaustedAll marks SuperGrok out of allowance so the next
/// turn starts on console (prefer_live). That preemptive memo also pruned
/// SuperGrok from failover, so a console team 403 had nowhere to go. On credit
/// exhaust while active is console and `session_identity_key` is set:
/// clear the SuperGrok memo once and put that JWT first in failover so rotate
/// can hop to SuperGrok. Console team prepaid 403 on SuperGrok-live is not
/// included SuperGrok period limits empty; `apply_retry_decision` must not
/// mark SuperGrok exhausted from that body.
///
/// No-op when active is already SuperGrok session, or no session identity key.
pub fn ensure_supergrok_recovery_after_console_credit_exhaust(config: &mut SamplerConfig) {
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    if active.is_empty() {
        return;
    }
    // Active SuperGrok session (JWT match or live bearer) is not console-dead.
    if is_session_identity(config, &active) || config.bearer_resolver.is_some() {
        return;
    }
    let Some(sess) = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    else {
        return;
    };
    if sess == active {
        return;
    }
    let sess_fp = fingerprint_secret(&sess);
    if exhausted_identity::is_exhausted(&sess_fp) {
        // One recovery attempt after console team credit death. Period may have
        // reset; if SuperGrok is still full, wire credit error re-marks.
        exhausted_identity::clear_exhausted(&sess_fp);
    }
    // Prefer SuperGrok recovery first on the credit path (before other console keys).
    config.failover_api_keys.retain(|k| k.trim() != sess);
    config.failover_api_keys.insert(0, sess);
}

/// True when the included-period session and every other key on this config
/// each have a real refusal memo. A client 100% printout does not write that
/// memo. No other key means this is not both refused.
pub fn both_included_session_and_console_key_refused(config: &SamplerConfig) -> bool {
    let Some(session) = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
    else {
        return false;
    };
    if !exhausted_identity::is_credential_exhausted(session) {
        return false;
    }
    let mut others: Vec<&str> = Vec::new();
    if let Some(active) = config.api_key.as_deref().map(str::trim) {
        if !active.is_empty() && active != session && !others.contains(&active) {
            others.push(active);
        }
    }
    for key in &config.failover_api_keys {
        let token = key.trim();
        if !token.is_empty() && token != session && !others.contains(&token) {
            others.push(token);
        }
    }
    !others.is_empty()
        && others
            .iter()
            .all(|token| exhausted_identity::is_credential_exhausted(token))
}

/// Clear the live key so no further model request is sent. Keeps the session
/// identity and the refused failover keys. Does not select SuperGrok dollar
/// credits and does not switch the API host.
pub fn withhold_model_request_when_both_refused(config: &mut SamplerConfig) -> bool {
    if !both_included_session_and_console_key_refused(config) {
        return false;
    }
    config.api_key = None;
    config.bearer_resolver = None;
    config.session_bearer_resolver = None;
    config.stashed_bearer_resolver = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SamplerConfig;

    /// After a real SuperGrok HTTP 402 mark, the next reconstruct hops to the
    /// next source in spend order before HTTP. A client remaining 0 / SuperGrok
    /// dollar credits $0 printout does not mark and must not use this path.
    #[test]
    fn prefer_live_next_request_uses_next_source_after_real_supergrok_http_402() {
        exhausted_identity::with_memo_lock(|| {
            let session = "prefer-live-next-after-402-session";
            let console = "prefer-live-next-after-402-console";
            exhausted_identity::mark_exhausted(&fingerprint_secret(session));

            let mut config = SamplerConfig {
                api_key: Some(session.into()),
                failover_api_keys: vec![console.into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            let reason = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("next request after real SuperGrok HTTP 402 must hop");
            assert_eq!(config.api_key.as_deref(), Some(console));
            assert!(
                config.base_url.contains("api.x.ai"),
                "must switch to console host: {}",
                config.base_url
            );
            assert!(config.bearer_resolver.is_none());
            assert!(exhausted_identity::is_credential_hop_reason(&reason));
            assert!(
                reason.contains("console key"),
                "hop reason must name the console key: {reason}"
            );
        });
    }

    /// Named contract: memoized-dead console primary + live failover hops before
    /// HTTP. Leftover SuperGrok HTTP 402 uses the same reconstruct hop.
    #[test]
    fn prefer_live_dead_console_hops_to_next_console_before_request() {
        exhausted_identity::with_memo_lock(|| {
            let dead = "prefer-live-dead-console-key";
            let live = "prefer-live-next-console-key";
            exhausted_identity::mark_exhausted(&fingerprint_secret(dead));

            let mut config = SamplerConfig {
                api_key: Some(dead.into()),
                failover_api_keys: vec![live.into()],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                ..Default::default()
            };
            let reason = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("must prefer next console when console primary is memoized exhausted");
            assert_eq!(config.api_key.as_deref(), Some(live));
            assert!(config.bearer_resolver.is_none());
            assert!(exhausted_identity::is_credential_hop_reason(&reason));
            assert!(reason.contains("console key"), "{reason}");
            assert!(
                prefer_live_identity_after_credit_exhaust(&mut config).is_none(),
                "already on live console; no further switch"
            );
            assert_eq!(config.api_key.as_deref(), Some(live));
        });
    }

    /// OIDC refresh: leftover SuperGrok HTTP 402 memo on session_identity_key
    /// hops the next request to the next source even when the live api_key is a
    /// rotated jwt with a bearer resolver. Same empty wallet after refresh.
    #[test]
    fn leftover_supergrok_http_402_memo_bearer_only_hops_prefer_live_on_next_request() {
        exhausted_identity::with_memo_lock(|| {
            let old_sess = "session-jwt-before-refresh";
            let new_sess = "session-jwt-after-refresh";
            let console = "console-after-refresh";
            exhausted_identity::mark_exhausted(&fingerprint_secret(old_sess));

            #[derive(Debug)]
            struct FixedBearer(&'static str);
            impl crate::config::BearerResolver for FixedBearer {
                fn current_bearer(&self) -> Option<String> {
                    Some(self.0.to_owned())
                }
            }

            let mut config = SamplerConfig {
                api_key: Some(new_sess.into()),
                failover_api_keys: vec![console.into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(old_sess.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                bearer_resolver: Some(std::sync::Arc::new(FixedBearer(new_sess))),
                session_bearer_resolver: Some(std::sync::Arc::new(FixedBearer(new_sess))),
                ..Default::default()
            };
            assert!(primary_is_memoized_credit_exhausted(&config));
            let reason = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("bearer-only SuperGrok leftover HTTP 402 memo must hop next request");
            assert_eq!(config.api_key.as_deref(), Some(console));
            assert!(
                config.base_url.contains("api.x.ai"),
                "must switch to console host: {}",
                config.base_url
            );
            assert!(exhausted_identity::is_credential_hop_reason(&reason));
        });
    }

    #[test]
    fn prefer_live_noop_when_primary_live() {
        exhausted_identity::with_memo_lock(|| {
            let mut config = SamplerConfig {
                api_key: Some("live-session".into()),
                failover_api_keys: vec!["console".into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some("live-session".into()),
                ..Default::default()
            };
            assert!(prefer_live_identity_after_credit_exhaust(&mut config).is_none());
            assert_eq!(config.api_key.as_deref(), Some("live-session"));
        });
    }

    /// Leftover SuperGrok HTTP 402 memo hops prefer_live on the next request.
    /// Stay reconstruct that cleared the memo keeps SuperGrok. Fail-open
    /// printout does not mark.
    #[test]
    fn leftover_supergrok_http_402_memo_hops_prefer_live_on_next_request() {
        exhausted_identity::with_memo_lock(|| {
            let session = "reconstruct-leftover-402-session-jwt";
            let console = "reconstruct-leftover-402-console-key";
            exhausted_identity::mark_exhausted(&fingerprint_secret(session));
            assert!(exhausted_identity::is_exhausted(&fingerprint_secret(
                session
            )));

            let mut config = SamplerConfig {
                api_key: Some(session.into()),
                failover_api_keys: vec![console.into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            let reason = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("leftover SuperGrok HTTP 402 memo must hop reconstruct");
            assert_eq!(config.api_key.as_deref(), Some(console));
            assert!(
                config.base_url.contains("api.x.ai"),
                "must switch to console host: {}",
                config.base_url
            );
            assert!(exhausted_identity::is_credential_hop_reason(&reason));
        });
    }

    /// Fail-open default: a memo that only exists because the client printed
    /// included SuperGrok period limits at 100% (remaining 0) is unproven.
    /// Operator Usage / Billing pages they can see win. Do not skip SuperGrok
    /// or hop to the console key from that printout. A real SuperGrok HTTP 402
    /// on this request still hops after send (`apply_retry_decision`).
    #[test]
    fn prefer_live_does_not_skip_supergrok_on_false_exhaust_memo_when_fail_open() {
        exhausted_identity::with_memo_lock(|| {
            let session = "prefer-live-false-printout-jwt";
            let console = "prefer-live-false-printout-console";
            // Current product marks from this printout. Fail-open must still
            // keep SuperGrok primary (do not skip on that unproven memo).
            let _ =
                exhausted_identity::sync_allowance_exhaust_from_usage(100.0, Some(session), true);

            let mut config = SamplerConfig {
                api_key: Some(session.into()),
                failover_api_keys: vec![console.into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            assert!(
                prefer_live_identity_after_credit_exhaust(&mut config).is_none(),
                "prefer_live must not skip SuperGrok on an unproven client 100% printout memo"
            );
            assert_eq!(
                config.api_key.as_deref(),
                Some(session),
                "SuperGrok must stay primary; console hop is 402 or preferred_method=api_key only"
            );
            assert!(
                config.base_url.contains("cli-chat-proxy"),
                "must stay on SuperGrok host: {}",
                config.base_url
            );
        });
    }

    /// Multi console keys stay ordered: dead console primary hops to the first
    /// live console; remaining console keys stay in list; memoized SuperGrok
    /// session is not re-queued.
    #[test]
    fn prefer_live_multi_console_keys_stable_order_first_live() {
        exhausted_identity::with_memo_lock(|| {
            let session = "b2-session-jwt";
            let business = "b2-console-business";
            let personal = "b2-console-personal";
            exhausted_identity::mark_exhausted(&fingerprint_secret(session));
            exhausted_identity::mark_exhausted(&fingerprint_secret(business));

            let mut config = SamplerConfig {
                api_key: Some(business.into()),
                failover_api_keys: vec![session.into(), personal.into()],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            let reason = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("must prefer first live console key");
            assert_eq!(config.api_key.as_deref(), Some(personal));
            assert!(
                config.failover_api_keys.is_empty(),
                "remaining console keys keep multi-add / collect order: {:?}",
                config.failover_api_keys
            );
            assert!(
                !config.failover_api_keys.iter().any(|k| k.trim() == session),
                "exhausted SuperGrok must not sit before remaining console keys"
            );
            assert!(
                config.base_url.contains("api.x.ai"),
                "must use console host: {}",
                config.base_url
            );
            assert!(reason.contains("console key"), "{reason}");
        });
    }

    /// First console key also out of allowance: skip to next live console.
    #[test]
    fn prefer_live_skips_exhausted_first_console_to_next() {
        exhausted_identity::with_memo_lock(|| {
            let dead_console = "b2-dead-console";
            let also_dead = "b2-also-dead-console";
            let live_console = "b2-live-console";
            exhausted_identity::mark_exhausted(&fingerprint_secret(dead_console));
            exhausted_identity::mark_exhausted(&fingerprint_secret(also_dead));

            let mut config = SamplerConfig {
                api_key: Some(dead_console.into()),
                failover_api_keys: vec![also_dead.into(), live_console.into()],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                ..Default::default()
            };
            let _ = prefer_live_identity_after_credit_exhaust(&mut config)
                .expect("must reach second live console");
            assert_eq!(config.api_key.as_deref(), Some(live_console));
            assert!(config.failover_api_keys.is_empty());
            assert!(config.base_url.contains("api.x.ai"));
        });
    }

    /// B2: console already primary (`preferred_method=api_key`) + SuperGrok
    /// session memoized out of allowance in failover → drop session so extras
    /// are not the silent next hop; primary stays on console.
    #[test]
    fn prefer_live_console_primary_prunes_exhausted_session_from_failover() {
        exhausted_identity::with_memo_lock(|| {
            let session = "b2-prune-session-jwt";
            let business = "b2-prune-business";
            let other = "b2-prune-other-console";
            exhausted_identity::mark_exhausted(&fingerprint_secret(session));

            let mut config = SamplerConfig {
                api_key: Some(business.into()),
                failover_api_keys: vec![other.into(), session.into()],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            assert!(
                prefer_live_identity_after_credit_exhaust(&mut config).is_none(),
                "console primary is live; no rotate"
            );
            assert_eq!(config.api_key.as_deref(), Some(business));
            assert_eq!(
                config.failover_api_keys,
                vec![other.to_string()],
                "exhausted SuperGrok session must be pruned; other console kept"
            );
        });
    }

    /// Named contract: console credit death with SuperGrok memoized exhausted
    /// must reinject SuperGrok recovery (clear preemptive memo once).
    #[test]
    fn ensure_supergrok_recovery_after_console_credit_clears_memo_and_queues() {
        exhausted_identity::with_memo_lock(|| {
            let session = "recovery-session-jwt";
            let console = "recovery-console-key";
            exhausted_identity::mark_exhausted(&fingerprint_secret(session));

            let mut config = SamplerConfig {
                api_key: Some(console.into()),
                failover_api_keys: vec![],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            ensure_supergrok_recovery_after_console_credit_exhaust(&mut config);
            assert!(
                !exhausted_identity::is_credential_exhausted(session),
                "preemptive SuperGrok memo must clear for one recovery attempt"
            );
            assert_eq!(
                config.failover_api_keys.first().map(String::as_str),
                Some(session),
                "SuperGrok recovery must be first failover: {:?}",
                config.failover_api_keys
            );

            let reason = rotate_identity_config(&mut config, HopCause::CreditExhausted)
                .expect("console→SuperGrok recovery hop");
            assert_eq!(config.api_key.as_deref(), Some(session));
            assert!(
                config.base_url.contains("cli-chat-proxy"),
                "must switch to SuperGrok host: {}",
                config.base_url
            );
            assert!(reason.contains("out of allowance"), "{reason}");
            assert!(
                reason.contains("SuperGrok") || reason.contains("session"),
                "{reason}"
            );
        });
    }

    /// No hop invent when SuperGrok session identity is absent (also dead).
    #[test]
    fn ensure_supergrok_recovery_noop_without_session_identity() {
        exhausted_identity::with_memo_lock(|| {
            let mut config = SamplerConfig {
                api_key: Some("console-only".into()),
                failover_api_keys: vec![],
                base_url: "https://api.x.ai/v1".into(),
                model: "grok-4".into(),
                session_identity_key: None,
                ..Default::default()
            };
            ensure_supergrok_recovery_after_console_credit_exhaust(&mut config);
            assert!(config.failover_api_keys.is_empty());
            assert!(rotate_identity_config(&mut config, HopCause::CreditExhausted).is_none());
        });
    }

    /// Compact's one-shot client hops SuperGrok to console after a real
    /// HTTP 402 wrap (`is_credit_exhausted_compact_wrap`, same gate as shell
    /// `compact_failure_is_credit`). HTTP 502 and bare Payment Required
    /// without status must not pass that gate. The helper then hops the
    /// client the same way turns hop after send.
    #[test]
    fn compact_client_hops_supergrok_to_console_after_real_http_402() {
        exhausted_identity::with_memo_lock(|| {
            let wrap_402 =
                "compact failed: API error (status 402 Payment Required): Payment Required";
            assert!(
                xai_grok_sampling_types::is_credit_exhausted_compact_wrap(wrap_402),
                "compact HTTP 402 wrap must be hop eligible"
            );
            let wrap_502 = "compact failed: API error (status 502 Bad Gateway): Payment Required";
            assert!(
                !xai_grok_sampling_types::is_credit_exhausted_compact_wrap(wrap_502),
                "HTTP 502 must not hop compact as an empty wallet"
            );
            let wrap_bare = "compact failed: Payment Required";
            assert!(
                !xai_grok_sampling_types::is_credit_exhausted_compact_wrap(wrap_bare),
                "bare Payment Required without HTTP 402 must not hop compact"
            );

            let session = "compact-hop-session-jwt";
            let console = "compact-hop-console-key";
            let mut config = SamplerConfig {
                api_key: Some(session.into()),
                failover_api_keys: vec![console.into()],
                base_url: "https://cli-chat-proxy.grok.com/v1".into(),
                model: "grok-4".into(),
                session_identity_key: Some(session.into()),
                failover_base_url: Some("https://api.x.ai/v1".into()),
                session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
                ..Default::default()
            };
            let mut client =
                crate::SamplingClient::new(config.clone()).expect("build compact client");
            let reason = rotate_sampling_client_after_credit_exhaust(&mut config, &mut client)
                .expect("compact 402 must hop to console failover");
            assert_eq!(config.api_key.as_deref(), Some(console));
            assert!(
                config.base_url.contains("api.x.ai"),
                "must switch host to console API: {}",
                config.base_url
            );
            assert!(
                reason.contains("console") || reason.contains("out of allowance"),
                "{reason}"
            );
            assert!(
                crate::exhausted_identity::is_credential_exhausted(session),
                "real compact HTTP 402 may leave SuperGrok; printout must not be why"
            );
        });
    }

    /// Unsigned JWT-shaped SuperGrok pool tokens for user1@example.com and
    /// user2@example.com. Reconstruct keeps `session_identity_key` as the
    /// unused auth.json JWT (user3@example.com), so these must not match it.
    const POOL_JWT_USER1: &str =
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyMS1leGFtcGxlLWNvbSJ9.sig1";
    const POOL_JWT_USER2: &str =
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyMi1leGFtcGxlLWNvbSJ9.sig2";
    const AUTH_JSON_JWT_USER3: &str =
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyMy1leGFtcGxlLWNvbSJ9.sig3";
    const CONSOLE_KEY_EXAMPLE_HOST: &str = "xai-console-example-host";

    fn pooled_mode_sampler() -> SamplerConfig {
        SamplerConfig {
            api_key: Some(POOL_JWT_USER1.into()),
            failover_api_keys: vec![POOL_JWT_USER2.into(), CONSOLE_KEY_EXAMPLE_HOST.into()],
            base_url: "https://cli-chat-proxy.example-host/v1".into(),
            model: "grok-4".into(),
            session_identity_key: Some(AUTH_JSON_JWT_USER3.into()),
            failover_base_url: Some("https://api.example-host/v1".into()),
            session_base_url: Some("https://cli-chat-proxy.example-host/v1".into()),
            ..Default::default()
        }
    }

    fn has_cli_chat_proxy_bearer_headers(config: &SamplerConfig) -> bool {
        config
            .extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("X-XAI-Token-Auth"))
            && config
                .extra_headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("x-authenticateresponse"))
    }

    /// Frozen Stream C: a pool JWT is a SuperGrok identity. A real HTTP 402 on
    /// that JWT memoizes it the same way the single-login session JWT does, hops
    /// to the next pool JWT as SuperGrok (cli-chat-proxy + bearer), and labels
    /// SuperGrokSession, not ConsoleKey. Unused auth.json is not that identity.
    #[test]
    fn real_402_on_a_pool_account_hops_like_the_single_login() {
        exhausted_identity::with_memo_lock(|| {
            let mut config = pooled_mode_sampler();
            let reason = rotate_identity_config(&mut config, HopCause::CreditExhausted)
                .expect("real HTTP 402 on a pool JWT must hop to the next identity");
            assert_eq!(
                config.api_key.as_deref(),
                Some(POOL_JWT_USER2),
                "402 on the user1@example.com pool JWT must hop to user2@example.com"
            );
            assert!(
                config.base_url.contains("cli-chat-proxy"),
                "pool JWT hop must stay on SuperGrok cli-chat-proxy, not console: {}",
                config.base_url
            );
            assert!(
                !config.base_url.contains("api.example-host"),
                "must not switch to the console host for a pool JWT: {}",
                config.base_url
            );
            assert!(
                has_cli_chat_proxy_bearer_headers(&config),
                "pool JWT hop must keep cli-chat-proxy bearer headers: {:?}",
                config.extra_headers.keys().collect::<Vec<_>>()
            );
            assert!(
                config.bearer_resolver.is_none(),
                "pool JWT is a static SuperGrok bearer; do not reinstall the auth.json resolver"
            );
            assert_eq!(
                reason, "Switched to next SuperGrok session (out of allowance)",
                "pool JWT hop must label SuperGrokSession, not ConsoleKey: {reason}"
            );
            assert!(exhausted_identity::is_credential_hop_reason(&reason));
            assert!(
                exhausted_identity::is_credential_exhausted(POOL_JWT_USER1),
                "real HTTP 402 must memoize the pool JWT the same way the session JWT is memoized"
            );
            assert!(
                !exhausted_identity::is_credential_exhausted(AUTH_JSON_JWT_USER3),
                "402 on a pool account must not memoize the unused auth.json SuperGrok JWT"
            );
            assert!(
                !exhausted_identity::is_credential_exhausted(POOL_JWT_USER2),
                "the next pool JWT must stay live"
            );
            assert!(
                config
                    .failover_api_keys
                    .iter()
                    .any(|k| k.trim() == CONSOLE_KEY_EXAMPLE_HOST),
                "console key stays last after pool peers: {:?}",
                config.failover_api_keys
            );

            // Next request leftover memo (same reconstruct hop as single-login 402).
            let mut next_turn = pooled_mode_sampler();
            let leftover = prefer_live_identity_after_credit_exhaust(&mut next_turn)
                .expect("leftover pool HTTP 402 memo must hop the next request");
            assert_eq!(next_turn.api_key.as_deref(), Some(POOL_JWT_USER2));
            assert!(
                next_turn.base_url.contains("cli-chat-proxy"),
                "leftover pool 402 hop must stay SuperGrok: {}",
                next_turn.base_url
            );
            assert_eq!(
                leftover, "Switched to next SuperGrok session (out of allowance)",
                "leftover pool hop must label SuperGrokSession: {leftover}"
            );
        });
    }

    /// Frozen Stream C fail-open: a client printout of included SuperGrok period
    /// limits at 100% (remaining 0) must not memoize or skip a pool account and
    /// must not hop. Leave that pool JWT only after a real SuperGrok HTTP 402.
    #[test]
    fn client_printout_100_percent_does_not_skip_a_pool_account() {
        exhausted_identity::with_memo_lock(|| {
            let action = exhausted_identity::sync_allowance_exhaust_from_usage(
                100.0,
                Some(POOL_JWT_USER1),
                true,
            );
            assert_eq!(
                action,
                exhausted_identity::AllowanceExhaustAction::None,
                "client 100% printout must not mark a pool JWT; got {action:?}"
            );
            assert!(
                !exhausted_identity::is_credential_exhausted(POOL_JWT_USER1),
                "must not skip the user1@example.com pool account from a 100% printout"
            );

            let mut config = pooled_mode_sampler();
            assert!(
                prefer_live_identity_after_credit_exhaust(&mut config).is_none(),
                "prefer_live must not hop a pool JWT on an unproven client 100% printout"
            );
            assert_eq!(
                config.api_key.as_deref(),
                Some(POOL_JWT_USER1),
                "user1@example.com must stay the live pool JWT"
            );
            assert!(
                config.base_url.contains("cli-chat-proxy"),
                "must stay on SuperGrok host: {}",
                config.base_url
            );
            prune_exhausted_failover_candidates(&mut config);
            assert!(
                config
                    .failover_api_keys
                    .iter()
                    .any(|k| k.trim() == POOL_JWT_USER2),
                "100% printout must not prune the user2@example.com pool JWT: {:?}",
                config.failover_api_keys
            );
        });
    }
}
