//! Live failover between SuperGrok pool slots (Grok OSS: pooled mode).
//!
//! In pooled mode every pool slot is a peer: there is no primary. When a
//! live request on a pool slot gets an HTTP 429, an HTTP 500, a credential
//! rejection (401, or 403/400 with credential-rejected wording) or an
//! exhausted limit, this module:
//!
//! 1. refreshes that slot once (credential rejection only, when the caller
//!    wired [SamplerConfig::pool_token_refresher]) and retries on it;
//! 2. otherwise marks the slot unhealthy for a cooldown and moves the live
//!    key to the next healthy pool slot;
//! 3. never moves to a console API key on its own: pool keys only;
//! 4. reports [PooledStep::AllSlotsOut] with a clear message only when every
//!    pool slot is out.
//!
//! Each step goes to [SamplerConfig::pool_event_observer] (slot order and
//! reason, never a key). Single-login mode (an empty auth_pool) is
//! [PooledStep::NotPooled] and nothing changes. A live key that is not a
//! pool slot, with a filled auth_pool, fails over to the first healthy pool
//! slot in headroom order and does not mark a pool slot unhealthy.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use xai_grok_sampling_types::SamplingError;

use crate::config::SamplerConfig;

/// Cooldown after an HTTP 429 with no retry-after hint.
pub const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
/// Cooldown after a pool slot's credentials are rejected (after one refresh).
pub const AUTH_REJECTED_COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// Cooldown after a pool slot's limit is used up.
pub const EXHAUSTED_COOLDOWN: Duration = Duration::from_secs(60 * 60);
/// Cooldown after an HTTP 500 on a pool slot.
pub const SERVER_ERROR_COOLDOWN: Duration = Duration::from_secs(30);
/// A slot is refreshed at most once in this window.
pub const REFRESH_ONCE_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Why a pool slot failed a live request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolFailure {
    RateLimited,
    AuthRejected,
    Exhausted,
    ServerError,
}

impl PoolFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimited => "rate_limited",
            Self::AuthRejected => "auth_rejected",
            Self::Exhausted => "exhausted",
            Self::ServerError => "server_error",
        }
    }
}

/// One pooled failover step for logs. Slot numbers are 1-based positions in
/// auth_pool; never carries a key or an email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolFailoverEvent {
    /// "refreshed", "failed_over" or "all_slots_out".
    pub action: &'static str,
    pub from_slot: usize,
    pub to_slot: Option<usize>,
    pub reason: &'static str,
    pub slots: usize,
}

/// Refresh one pool slot by user id. Returns the new access token, or None
/// when the refresh was rejected or failed.
pub type SharedPoolTokenRefresher = Arc<
    dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>
        + Send
        + Sync,
>;

/// Receives each pooled failover step (for unified.jsonl).
pub type SharedPoolEventObserver = Arc<dyn Fn(&PoolFailoverEvent) + Send + Sync>;

/// True when another session already marked this pool slot (by user id)
/// unhealthy in the shared pool store, so every session agrees.
///
/// Boxed inside the Arc so the field is one pointer wide: SamplerConfig rides
/// in a SessionCommand variant, and clippy's large_enum_variant counts bytes.
pub type SharedPoolHealthProbe = Arc<Box<dyn Fn(&str) -> bool + Send + Sync>>;

/// Pool user ids, best headroom first (least used first), read at failover
/// time from the shared limits snapshot.
/// Boxed inside the Arc for the same reason as [SharedPoolHealthProbe].
pub type SharedPoolHeadroomOrder = Arc<Box<dyn Fn() -> Vec<String> + Send + Sync>>;

/// What the request loop should do after a pooled failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PooledStep {
    /// Not pooled, or not a failure this module handles: run the old path.
    NotPooled,
    /// config.api_key now holds a refreshed or different pool key: retry.
    Retry { reason: String },
    /// Every pool slot is out: fail the request with this message.
    AllSlotsOut { message: String },
}

/// Classify a live request error for pool failover.
pub fn classify_pool_failure(err: &SamplingError) -> Option<PoolFailure> {
    if err.is_credit_exhausted() {
        Some(PoolFailure::Exhausted)
    } else if err.is_rate_limited() {
        Some(PoolFailure::RateLimited)
    } else if err.is_auth_error() {
        Some(PoolFailure::AuthRejected)
    } else if matches!(
        err,
        SamplingError::Api { status, .. } if status.as_u16() == 500
    ) {
        Some(PoolFailure::ServerError)
    } else {
        None
    }
}

fn health() -> &'static Mutex<HashMap<String, Instant>> {
    static HEALTH: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    HEALTH.get_or_init(|| Mutex::new(HashMap::new()))
}

fn refreshed() -> &'static Mutex<HashMap<String, Instant>> {
    static REFRESHED: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    REFRESHED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Process-local health key: host plus a fingerprint of the slot's user id
/// (or key when the user id is empty). Never stores a key in the clear.
fn slot_health_key(config: &SamplerConfig, entry: &crate::auth::AuthEntry) -> String {
    let who = if entry.user_id.trim().is_empty() {
        entry.api_key.trim()
    } else {
        entry.user_id.trim()
    };
    format!(
        "{}|{}",
        config.base_url,
        grok_rate_limit::fingerprint_secret(who)
    )
}

fn mark_unhealthy(config: &SamplerConfig, entry: &crate::auth::AuthEntry, cooldown: Duration) {
    if let Ok(mut map) = health().lock() {
        map.insert(slot_health_key(config, entry), Instant::now() + cooldown);
    }
    let who = if entry.user_id.trim().is_empty() {
        entry.email.trim()
    } else {
        entry.user_id.trim()
    };
    if !who.is_empty()
        && let Some(observe) = &config.pool_limited_wait_observer
    {
        observe(who, cooldown);
    }
}

fn is_healthy(config: &SamplerConfig, entry: &crate::auth::AuthEntry) -> bool {
    let key = entry.api_key.trim();
    if key.is_empty() || crate::exhausted_identity::is_credential_exhausted(key) {
        return false;
    }
    // Another session may have marked this slot out in the shared pool store.
    let user = entry.user_id.trim();
    if !user.is_empty()
        && config
            .pool_health_probe
            .as_ref()
            .is_some_and(|probe| probe(user))
    {
        return false;
    }
    if !crate::limits::store_for_config(config)
        .remaining(&crate::limits::provider_key_for_secret(config, key))
        .is_zero()
    {
        return false;
    }
    let now = Instant::now();
    match health().lock() {
        Ok(map) => map
            .get(&slot_health_key(config, entry))
            .is_none_or(|until| *until <= now),
        Err(_) => true,
    }
}

fn take_refresh_once(config: &SamplerConfig, entry: &crate::auth::AuthEntry) -> bool {
    let key = slot_health_key(config, entry);
    let now = Instant::now();
    let Ok(mut map) = refreshed().lock() else {
        return false;
    };
    if map
        .get(&key)
        .is_some_and(|at| now.duration_since(*at) < REFRESH_ONCE_WINDOW)
    {
        return false;
    }
    map.insert(key, now);
    true
}

fn cooldown_for(failure: PoolFailure, err: &SamplingError) -> Duration {
    match failure {
        PoolFailure::RateLimited => match err {
            SamplingError::Api {
                retry_after_secs: Some(secs),
                ..
            } if *secs > 0 => Duration::from_secs(*secs),
            _ => RATE_LIMIT_COOLDOWN,
        },
        PoolFailure::AuthRejected => AUTH_REJECTED_COOLDOWN,
        PoolFailure::Exhausted => EXHAUSTED_COOLDOWN,
        PoolFailure::ServerError => SERVER_ERROR_COOLDOWN,
    }
}

fn emit(config: &SamplerConfig, event: PoolFailoverEvent) {
    tracing::info!(
        action = event.action,
        from_slot = event.from_slot,
        to_slot = event.to_slot,
        reason = event.reason,
        slots = event.slots,
        "pool failover"
    );
    if let Some(observe) = &config.pool_event_observer {
        observe(&event);
    }
}

/// Slots to try after `from`, best first: by headroom when the caller wired
/// [SamplerConfig::pool_headroom_order] (slots it does not name come after,
/// in pool order), otherwise in pool order. Never a ring from `from`.
fn failover_candidates(config: &SamplerConfig, from: usize) -> Vec<usize> {
    let mut candidates: Vec<usize> = (0..config.auth_pool.len())
        .filter(|&idx| idx != from)
        .collect();
    if let Some(order) = config.pool_headroom_order.as_ref() {
        let ranked = order();
        let rank = |idx: &usize| {
            config
                .auth_pool
                .get(*idx)
                .and_then(|entry| ranked.iter().position(|id| id == entry.user_id.trim()))
                .unwrap_or(usize::MAX)
        };
        candidates.sort_by_key(rank);
    }
    candidates
}

/// The user-facing error when every pool slot is out.
pub fn all_slots_out_message(slots: usize, last: PoolFailure) -> String {
    format!(
        "Every pool slot is out ({slots} of {slots}; last: {}). Wait for a limit to reset, or sign in to a pool slot again with grok-oss login --pool.",
        last.as_str().replace('_', " ")
    )
}

/// Pool slots carry their own static SuperGrok bearer in `config.api_key`.
/// Clear any auth.json `bearer_resolver` so `SamplingClient::stamped_headers`
/// sends the rotated or refreshed pool slot key on the wire.
fn clear_bearer_resolver_for_pool_slot(config: &mut SamplerConfig) {
    if let Some(resolver) = config.bearer_resolver.take()
        && config.stashed_bearer_resolver.is_none()
    {
        config.stashed_bearer_resolver = Some(resolver);
    }
}

/// Handle a failed live request in pooled mode. See the module docs.
pub async fn handle_pooled_failure(config: &mut SamplerConfig, err: &SamplingError) -> PooledStep {
    if config.auth_pool.is_empty() {
        return PooledStep::NotPooled;
    }
    let Some(failure) = classify_pool_failure(err) else {
        return PooledStep::NotPooled;
    };
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let from = config
        .auth_pool
        .iter()
        .position(|entry| !active.is_empty() && entry.api_key.trim() == active);
    let Some(from) = from else {
        // Live key is not a pool slot. Fail over without marking a pool slot
        // unhealthy for this failure.
        return fail_over_to_healthy_slot(config, None, failure);
    };
    let slots = config.auth_pool.len();
    let Some(failed) = config.auth_pool.get(from).cloned() else {
        return PooledStep::NotPooled;
    };

    // Credential rejected: refresh that slot once, then retry on it.
    if failure == PoolFailure::AuthRejected
        && let Some(refresher) = config.pool_token_refresher.clone()
        && !failed.user_id.trim().is_empty()
        && take_refresh_once(config, &failed)
        && let Some(fresh) = refresher(failed.user_id.clone()).await
        && !fresh.trim().is_empty()
        && fresh.trim() != active
    {
        if let Some(entry) = config.auth_pool.get_mut(from) {
            entry.api_key = fresh.clone();
        }
        config.api_key = Some(fresh);
        clear_bearer_resolver_for_pool_slot(config);
        emit(
            config,
            PoolFailoverEvent {
                action: "refreshed",
                from_slot: from + 1,
                to_slot: Some(from + 1),
                reason: failure.as_str(),
                slots,
            },
        );
        return PooledStep::Retry {
            reason: format!(
                "pool slot {} refreshed after {}",
                from + 1,
                failure.as_str()
            ),
        };
    }

    mark_unhealthy(config, &failed, cooldown_for(failure, err));
    fail_over_to_healthy_slot(config, Some(from), failure)
}

/// Move the live key to the first healthy pool slot in headroom order.
/// `from` is the 0-based failing pool slot, or None when the live key is
/// not a pool slot (event from_slot is then 0; no pool slot is marked).
fn fail_over_to_healthy_slot(
    config: &mut SamplerConfig,
    from: Option<usize>,
    failure: PoolFailure,
) -> PooledStep {
    let slots = config.auth_pool.len();
    let skip = from.unwrap_or(slots);
    let next = failover_candidates(config, skip).into_iter().find(|&idx| {
        config
            .auth_pool
            .get(idx)
            .is_some_and(|entry| is_healthy(config, entry))
    });
    let from_slot = from.map(|idx| idx + 1).unwrap_or(0);
    match next {
        Some(idx) => {
            let key = config
                .auth_pool
                .get(idx)
                .map(|entry| entry.api_key.clone())
                .unwrap_or_default();
            config.failover_api_keys.retain(|k| k.trim() != key.trim());
            config.api_key = Some(key);
            clear_bearer_resolver_for_pool_slot(config);
            emit(
                config,
                PoolFailoverEvent {
                    action: "failed_over",
                    from_slot,
                    to_slot: Some(idx + 1),
                    reason: failure.as_str(),
                    slots,
                },
            );
            PooledStep::Retry {
                reason: format!(
                    "pool slot {} {}; trying pool slot {}",
                    from_slot,
                    failure.as_str().replace('_', " "),
                    idx + 1
                ),
            }
        }
        None => {
            emit(
                config,
                PoolFailoverEvent {
                    action: "all_slots_out",
                    from_slot,
                    to_slot: None,
                    reason: failure.as_str(),
                    slots,
                },
            );
            // A caller that explicitly set console_api_key opted into console
            // last (the sampler's own pooled tests). The shell never sets it
            // in pooled mode, so a stale auth.json console key is never used.
            // A non-pool live key never hops to console.
            if from.is_some()
                && config
                    .console_api_key
                    .as_deref()
                    .is_some_and(|k| !k.trim().is_empty())
            {
                return PooledStep::NotPooled;
            }
            PooledStep::AllSlotsOut {
                message: all_slots_out_message(slots, failure),
            }
        }
    }
}

/// Longest cooldown a pooled request waits for before giving up.
pub const SHORT_POOL_COOLDOWN: Duration = Duration::from_secs(60);

/// Remaining shared cooldown of a pool slot by user id.
pub type SharedPoolCooldownProbe = Arc<Box<dyn Fn(&str) -> Duration + Send + Sync>>;

/// Remaining cooldown for one slot, or None when the slot cannot be used again
/// soon (empty key or a credential recorded as exhausted).
fn slot_cooldown_remaining(
    config: &SamplerConfig,
    entry: &crate::auth::AuthEntry,
) -> Option<Duration> {
    let key = entry.api_key.trim();
    if key.is_empty() || crate::exhausted_identity::is_credential_exhausted(key) {
        return None;
    }
    let mut remaining = crate::limits::store_for_config(config)
        .remaining(&crate::limits::provider_key_for_secret(config, key));
    if let Ok(map) = health().lock()
        && let Some(until) = map.get(&slot_health_key(config, entry))
    {
        remaining = remaining.max(until.saturating_duration_since(Instant::now()));
    }
    let user = entry.user_id.trim();
    if !user.is_empty() {
        if let Some(probe) = config.pool_cooldown_probe.as_ref() {
            remaining = remaining.max(probe(user));
        } else if config
            .pool_health_probe
            .as_ref()
            .is_some_and(|probe| probe(user))
        {
            // The shared probe only says the slot is out; its reset is unknown.
            return None;
        }
    }
    Some(remaining)
}

/// The slot whose cooldown ends first, when that cooldown is short.
fn earliest_short_cooldown(config: &SamplerConfig) -> Option<(usize, Duration)> {
    config
        .auth_pool
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            slot_cooldown_remaining(config, entry)
                .filter(|wait| *wait <= SHORT_POOL_COOLDOWN)
                .map(|wait| (idx, wait))
        })
        .min_by_key(|(_, wait)| *wait)
}

/// Outcome of waiting for a briefly cooling pool slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolCooldownWait {
    /// The live key is now a pool slot that can take the request.
    Retry { reason: String },
    /// No slot becomes available soon.
    Unavailable,
    /// The request was cancelled while waiting.
    Cancelled,
}

/// After AllSlotsOut, wait for the earliest short cooldown and select that slot.
/// Long cooldowns (exhausted credits, rejected credentials) are not waited for.
pub async fn wait_for_short_pool_cooldown(
    config: &mut SamplerConfig,
    cancel: &tokio_util::sync::CancellationToken,
) -> PoolCooldownWait {
    if config.auth_pool.is_empty() {
        return PoolCooldownWait::Unavailable;
    }
    let Some((_, wait)) = earliest_short_cooldown(config) else {
        return PoolCooldownWait::Unavailable;
    };
    if !wait.is_zero() {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return PoolCooldownWait::Cancelled,
            _ = tokio::time::sleep(wait + Duration::from_millis(5)) => {}
        }
    }
    if cancel.is_cancelled() {
        return PoolCooldownWait::Cancelled;
    }
    let mut order: Vec<usize> = (0..config.auth_pool.len()).collect();
    if let Some(headroom) = config.pool_headroom_order.as_ref() {
        let ranked = headroom();
        order.sort_by_key(|&idx| {
            config
                .auth_pool
                .get(idx)
                .and_then(|entry| ranked.iter().position(|id| id == entry.user_id.trim()))
                .unwrap_or(usize::MAX)
        });
    }
    let Some(idx) = order.into_iter().find(|&idx| {
        config
            .auth_pool
            .get(idx)
            .is_some_and(|e| is_healthy(config, e))
    }) else {
        return PoolCooldownWait::Unavailable;
    };
    let Some(entry) = config.auth_pool.get(idx) else {
        return PoolCooldownWait::Unavailable;
    };
    let key = entry.api_key.trim().to_owned();
    config.failover_api_keys.retain(|k| k.trim() != key);
    config.api_key = Some(key);
    clear_bearer_resolver_for_pool_slot(config);
    emit(
        config,
        PoolFailoverEvent {
            action: "failed_over",
            from_slot: 0,
            to_slot: Some(idx + 1),
            reason: "cooldown_reset",
            slots: config.auth_pool.len(),
        },
    );
    PoolCooldownWait::Retry {
        reason: format!("pool cooldown ended; trying pool slot {}", idx + 1),
    }
}

/// True when the live key is one of the pool slots in auth_pool.
pub fn active_key_is_pool_slot(config: &SamplerConfig) -> bool {
    let active = config.api_key.as_deref().unwrap_or("").trim();
    !active.is_empty()
        && config
            .auth_pool
            .iter()
            .any(|entry| entry.api_key.trim() == active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthEntry;
    use reqwest::StatusCode;

    fn api_err(status: u16, message: &str) -> SamplingError {
        SamplingError::Api {
            status: StatusCode::from_u16(status).expect("status"),
            message: message.to_owned(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        }
    }

    fn pooled_config(tag: &str, slots: usize) -> SamplerConfig {
        let mut config =
            SamplerConfig::test_defaults(format!("http://example-host.invalid/{tag}/v1"));
        config.auth_pool = (1..=slots)
            .map(|n| AuthEntry {
                email: String::new(),
                api_key: format!("{tag}-pool-key-{n}"),
                user_id: format!("{tag}-pool-user-{n}"),
            })
            .collect();
        config.api_key = Some(format!("{tag}-pool-key-1"));
        config.failover_api_keys = (2..=slots).map(|n| format!("{tag}-pool-key-{n}")).collect();
        config
    }

    /// Grok OSS: pooled mode never moves to a console key, even when one is
    /// still on the failover list (the old stale auth.json path).
    #[tokio::test]
    async fn pooled_failure_never_moves_to_a_console_key_on_the_failover_list() {
        let mut config = pooled_config("stale-console", 2);
        config.failover_api_keys.push("stale-console-key".into());
        let step = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(config.api_key.as_deref(), Some("stale-console-pool-key-2"));
        let step = handle_pooled_failure(&mut config, &api_err(401, "unauthorized")).await;
        assert!(
            matches!(step, PooledStep::AllSlotsOut { .. }),
            "got {step:?}"
        );
        assert_ne!(config.api_key.as_deref(), Some("stale-console-key"));
    }

    /// Grok OSS: with every pool slot out the message says so plainly and
    /// names how to recover; it never contains a key.
    #[tokio::test]
    async fn all_slots_out_message_is_clear_and_has_no_key() {
        let mut config = pooled_config("all-out", 2);
        let _ = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        let step = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        let PooledStep::AllSlotsOut { message } = step else {
            panic!("expected AllSlotsOut, got {step:?}");
        };
        assert!(
            message.starts_with("Every pool slot is out (2 of 2"),
            "{message}"
        );
        assert!(message.contains("grok-oss login --pool"), "{message}");
        assert!(!message.contains("pool-key"), "no key in the message");
    }

    /// Grok OSS: single-login mode (no auth_pool) is untouched.
    #[tokio::test]
    async fn single_login_failure_is_not_pooled_and_changes_nothing() {
        let mut config = SamplerConfig::test_defaults("http://example-host.invalid/single/v1");
        config.api_key = Some("single-login-key".into());
        config.failover_api_keys = vec!["single-login-failover".into()];
        let before = (config.api_key.clone(), config.failover_api_keys.clone());
        for err in [api_err(429, "rate limited"), api_err(401, "unauthorized")] {
            let step = handle_pooled_failure(&mut config, &err).await;
            assert_eq!(step, PooledStep::NotPooled);
        }
        assert_eq!(
            (config.api_key.clone(), config.failover_api_keys.clone()),
            before
        );
    }

    /// Grok OSS: pooled HTTP 500 is ServerError. It rotates to the next
    /// healthy slot instead of staying on the old same-slot retry path.
    #[tokio::test]
    async fn pooled_http_500_rotates_instead_of_the_old_retry_path() {
        let err = api_err(500, "boom");
        assert_eq!(classify_pool_failure(&err), Some(PoolFailure::ServerError));
        let mut config = pooled_config("server-error", 2);
        let step = handle_pooled_failure(&mut config, &err).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(config.api_key.as_deref(), Some("server-error-pool-key-2"));
    }

    /// Grok OSS: a slot another session marked unhealthy in the shared pool
    /// store is skipped, so every session agrees on which slots are out.
    #[tokio::test]
    async fn failover_skips_a_slot_another_session_marked_unhealthy() {
        let mut config = pooled_config("shared-health", 3);
        config.pool_health_probe = Some(Arc::new(Box::new(|user: &str| {
            user == "shared-health-pool-user-2"
        })));
        let step = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(
            config.api_key.as_deref(),
            Some("shared-health-pool-key-3"),
            "slot 2 is out in the shared store; slot 3 is next"
        );
    }

    /// Grok OSS: mid-turn failover takes the slot with the most headroom, not
    /// the next slot in a ring.
    #[tokio::test]
    async fn failover_prefers_the_best_headroom_slot_over_the_next_in_the_ring() {
        let mut config = pooled_config("headroom", 4);
        config.api_key = Some("headroom-pool-key-3".into());
        config.pool_headroom_order = Some(Arc::new(Box::new(|| {
            vec![
                "headroom-pool-user-2".to_owned(),
                "headroom-pool-user-4".to_owned(),
                "headroom-pool-user-1".to_owned(),
                "headroom-pool-user-3".to_owned(),
            ]
        })));
        let step = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(
            config.api_key.as_deref(),
            Some("headroom-pool-key-2"),
            "slot 2 has the most headroom; the ring would have picked slot 4"
        );
    }

    /// Grok OSS: without a headroom order the first healthy slot in pool
    /// order is next (the shell lists auth_pool in headroom order already).
    #[tokio::test]
    async fn failover_without_a_headroom_order_takes_the_first_healthy_slot_in_pool_order() {
        let mut config = pooled_config("pool-order", 4);
        config.api_key = Some("pool-order-pool-key-3".into());
        let step = handle_pooled_failure(&mut config, &api_err(429, "rate limited")).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(config.api_key.as_deref(), Some("pool-order-pool-key-1"));
    }

    /// Grok OSS: HTTP 500 on a pooled request rotates to the next healthy
    /// pool slot with a 30s cooldown. HTTP 429, 401, exhausted, and 502 are
    /// not this class.
    #[tokio::test]
    async fn pooled_http_500_rotates_to_next_healthy_slot() {
        assert_eq!(SERVER_ERROR_COOLDOWN, Duration::from_secs(30));
        assert_eq!(PoolFailure::ServerError.as_str(), "server_error");
        let err_500 = api_err(500, "internal server error");
        assert_eq!(
            classify_pool_failure(&err_500),
            Some(PoolFailure::ServerError)
        );
        assert_ne!(
            classify_pool_failure(&api_err(429, "rate limited")),
            Some(PoolFailure::ServerError)
        );
        assert_ne!(
            classify_pool_failure(&api_err(401, "unauthorized")),
            Some(PoolFailure::ServerError)
        );
        assert_ne!(
            classify_pool_failure(&api_err(402, "credits exhausted")),
            Some(PoolFailure::ServerError)
        );
        assert_ne!(
            classify_pool_failure(&api_err(502, "bad gateway")),
            Some(PoolFailure::ServerError)
        );

        let mut config = pooled_config("http-500-rotate", 2);
        let step = handle_pooled_failure(&mut config, &err_500).await;
        let PooledStep::Retry { reason } = step else {
            panic!("expected Retry to the next healthy slot, got {step:?}");
        };
        assert!(
            reason.contains("pool slot 1") && reason.contains("trying pool slot 2"),
            "{reason}"
        );
        assert!(reason.contains("server error"), "{reason}");
        assert_eq!(
            config.api_key.as_deref(),
            Some("http-500-rotate-pool-key-2")
        );
    }

    /// Grok OSS: HTTP 402 on a non-pool fallback key with a filled auth_pool
    /// fails over to the first healthy pool slot in headroom order. The
    /// failing key is not a pool slot, so from_slot is 0 and no pool slot is
    /// marked unhealthy for that 402.
    #[tokio::test]
    async fn pooled_http_402_on_non_pool_key_fails_over_to_healthy_pool_slot() {
        let err = api_err(402, "monthly additional usage limit");
        assert!(err.is_credit_exhausted());
        assert_eq!(classify_pool_failure(&err), Some(PoolFailure::Exhausted));

        let mut config = pooled_config("non-pool-402", 4);
        let fallback = "non-pool-fallback-key";
        let console = "non-pool-402-console-key";
        config.api_key = Some(fallback.into());
        config.console_api_key = Some(console.into());
        config.failover_api_keys.push(console.into());
        config.pool_headroom_order = Some(Arc::new(Box::new(|| {
            vec![
                "non-pool-402-pool-user-2".to_owned(),
                "non-pool-402-pool-user-4".to_owned(),
                "non-pool-402-pool-user-1".to_owned(),
                "non-pool-402-pool-user-3".to_owned(),
            ]
        })));
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        config.pool_event_observer = Some(Arc::new(move |event: &PoolFailoverEvent| {
            sink.lock().expect("events").push(event.clone());
        }));

        let step = handle_pooled_failure(&mut config, &err).await;
        assert!(
            matches!(step, PooledStep::Retry { .. }),
            "non-pool 402 in pooled mode must Retry, got {step:?}"
        );
        assert_eq!(
            config.api_key.as_deref(),
            Some("non-pool-402-pool-key-2"),
            "first healthy pool slot in headroom order"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(fallback),
            "must leave the non-pool fallback"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(console),
            "must not hop to a console key"
        );
        let events = events.lock().expect("events").clone();
        assert_eq!(
            events,
            vec![PoolFailoverEvent {
                action: "failed_over",
                from_slot: 0,
                to_slot: Some(2),
                reason: "exhausted",
                slots: 4,
            }]
        );

        // The 402 on the non-pool key must not mark a pool slot unhealthy.
        let step = handle_pooled_failure(&mut config, &err).await;
        assert!(
            matches!(step, PooledStep::Retry { .. }),
            "all four pool slots stay healthy after a non-pool 402, got {step:?}"
        );
        assert_eq!(
            config.api_key.as_deref(),
            Some("non-pool-402-pool-key-4"),
            "next headroom slot after the live pool slot is marked"
        );
    }

    /// Grok OSS: when every pool slot is cooling after HTTP 500, the step is
    /// AllSlotsOut with the existing clear message and no key.
    #[tokio::test]
    async fn pooled_http_500_all_slots_cooling_is_all_slots_out() {
        let mut config = pooled_config("http-500-all-out", 2);
        let err = api_err(500, "internal server error");
        let step = handle_pooled_failure(&mut config, &err).await;
        assert!(matches!(step, PooledStep::Retry { .. }), "got {step:?}");
        assert_eq!(
            config.api_key.as_deref(),
            Some("http-500-all-out-pool-key-2")
        );
        let step = handle_pooled_failure(&mut config, &err).await;
        let PooledStep::AllSlotsOut { message } = step else {
            panic!("expected AllSlotsOut, got {step:?}");
        };
        assert!(
            message.starts_with("Every pool slot is out (2 of 2"),
            "{message}"
        );
        assert!(message.contains("last: server error"), "{message}");
        assert!(message.contains("grok-oss login --pool"), "{message}");
        assert!(!message.contains("pool-key"), "no key in the message");
        assert_eq!(SERVER_ERROR_COOLDOWN, Duration::from_secs(30));
    }

    /// Grok OSS: HTTP 500 with an empty auth_pool stays NotPooled; the live
    /// key does not rotate.
    #[tokio::test]
    async fn unpooled_http_500_is_not_pooled() {
        let err = api_err(500, "internal server error");
        assert_eq!(classify_pool_failure(&err), Some(PoolFailure::ServerError));
        let mut config =
            SamplerConfig::test_defaults("http://example-host.invalid/unpooled-500/v1");
        config.api_key = Some("unpooled-500-key".into());
        config.failover_api_keys = vec!["unpooled-500-failover".into()];
        assert!(config.auth_pool.is_empty());
        let before = (config.api_key.clone(), config.failover_api_keys.clone());
        let step = handle_pooled_failure(&mut config, &err).await;
        assert_eq!(step, PooledStep::NotPooled);
        assert_eq!(
            (config.api_key.clone(), config.failover_api_keys.clone()),
            before
        );
    }

    /// Regression: pooled failover on HTTP 402 and slot refresh on HTTP 401
    /// must clear bearer_resolver, otherwise SamplingClient::stamped_headers
    /// keeps sending the old resolver bearer instead of the rotated/refreshed slot key.
    #[tokio::test]
    async fn pooled_failover_clears_bearer_resolver_so_next_slot_key_is_sent_on_wire() {
        #[derive(Debug)]
        struct StaleResolver(&'static str);
        impl crate::config::BearerResolver for StaleResolver {
            fn current_bearer(&self) -> Option<String> {
                Some(self.0.to_string())
            }
        }

        let mut config = pooled_config("http://example-host.invalid/go72-bearer-402/v1", 2);
        config.bearer_resolver = Some(Arc::new(StaleResolver("stale-auth-json-jwt")));

        let step =
            handle_pooled_failure(&mut config, &api_err(402, "monthly additional usage limit"))
                .await;
        assert!(
            matches!(step, PooledStep::Retry { .. }),
            "expected Retry, got {step:?}"
        );
        let expected_slot_2 = "http://example-host.invalid/go72-bearer-402/v1-pool-key-2";
        assert_eq!(config.api_key.as_deref(), Some(expected_slot_2));
        assert!(
            config.bearer_resolver.is_none(),
            "pool failover must clear bearer_resolver so the next pool slot key is sent"
        );
        let client = crate::SamplingClient::new(config.clone()).expect("client");
        let auth = client
            .post_headers()
            .get(reqwest::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        assert_eq!(
            auth.as_deref(),
            Some(format!("Bearer {expected_slot_2}").as_str())
        );

        // Also verify the 401 refresh-once branch clears bearer_resolver.
        let mut config_refresh = pooled_config("http://example-host.invalid/go72-bearer-401/v1", 2);
        config_refresh.bearer_resolver = Some(Arc::new(StaleResolver("stale-auth-json-jwt")));
        config_refresh.pool_token_refresher = Some(Arc::new(|_uid| {
            Box::pin(async { Some("pool-key-1-refreshed".to_string()) })
        }));
        let step_ref = handle_pooled_failure(&mut config_refresh, &api_err(401, "expired")).await;
        assert!(
            matches!(step_ref, PooledStep::Retry { .. }),
            "expected Retry, got {step_ref:?}"
        );
        assert_eq!(
            config_refresh.api_key.as_deref(),
            Some("pool-key-1-refreshed")
        );
        assert!(
            config_refresh.bearer_resolver.is_none(),
            "pool slot refresh must clear bearer_resolver so the refreshed slot key is sent"
        );
    }
}
