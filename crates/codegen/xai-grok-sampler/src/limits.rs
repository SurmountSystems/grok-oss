//! Pooled SuperGrok failover helpers used by sampler tests and the 429 path.
//!
//! SuperGrok is a paid product. This module does not open `SuperGrokPool`
//! (that lives in login). HTTP 429 is recorded on
//! [`grok_rate_limit::SharedRateLimitStore`]; shell
//! `limits_pins.rs` then calls `SuperGrokPool::observe_limited_wait` from remaining.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use grok_rate_limit::{ProviderKey, SharedRateLimitStore, fingerprint_secret};
use tokio::sync::mpsc;
use xai_grok_sampling_types::{
    ContentPart, ConversationItem, ConversationRequest, SyntheticReason, UserItem,
};

use crate::config::{RetryPolicy, SamplerConfig};
use crate::types::RequestId;
use crate::{SamplerActor, retry};

/// One sampling request used by pooled-failover tests.
#[derive(Debug, Clone)]
pub struct PooledRequestOutcome {
    pub ok: bool,
    pub earliest_pool_reset: Option<u64>,
}

/// Store for this config: temp-home tests pin [`SamplerConfig::rate_limit_home`].
pub(crate) fn store_for_config(config: &SamplerConfig) -> SharedRateLimitStore {
    if let Some(home) = config.rate_limit_home.as_ref() {
        SharedRateLimitStore::open(home).unwrap_or_else(|_| SharedRateLimitStore::process_default())
    } else {
        SharedRateLimitStore::process_default()
    }
}

pub(crate) fn provider_key_for_secret(config: &SamplerConfig, secret: &str) -> ProviderKey {
    let token = secret.trim();
    if token.is_empty() {
        ProviderKey::from_base_url(&config.base_url)
    } else {
        ProviderKey::from_base_url_and_key_fingerprint(&config.base_url, &fingerprint_secret(token))
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn remaining_for_key(
    store: &SharedRateLimitStore,
    config: &SamplerConfig,
    secret: &str,
) -> Duration {
    store.remaining(&provider_key_for_secret(config, secret))
}

/// Skip currently limited pool accounts, then put console last.
///
/// `grok_home` is the temp `$GROK_HOME` tests pass. SuperGrok is paid.
/// Pooled mode has no primary: the first unlimited pool account is `api_key`
/// for spend order. This does not overwrite `session_identity_key`.
pub fn apply_limits_pins_to_sampler_config(config: &mut SamplerConfig, grok_home: &Path) {
    config.rate_limit_home = Some(PathBuf::from(grok_home));
    let store = store_for_config(config);
    let mut live: Vec<String> = Vec::new();
    for entry in &config.auth_pool {
        let key = entry.api_key.trim();
        if key.is_empty() {
            continue;
        }
        if remaining_for_key(&store, config, key).is_zero() {
            live.push(key.to_owned());
        }
    }
    let console = config
        .console_api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(first) = live.first() {
        config.api_key = Some(first.clone());
        let mut failover: Vec<String> = live.into_iter().skip(1).collect();
        if let Some(console_key) = console
            && !failover.iter().any(|k| k == &console_key)
            && config.api_key.as_deref() != Some(console_key.as_str())
        {
            failover.push(console_key);
        }
        config.failover_api_keys = failover;
    } else if let Some(console_key) = console {
        config.api_key = Some(console_key);
        config.failover_api_keys.clear();
    }
}

fn earliest_reset_among_limited_pool(config: &SamplerConfig) -> Option<u64> {
    if config.auth_pool.is_empty() {
        return None;
    }
    let store = store_for_config(config);
    let now = unix_now();
    let mut earliest: Option<u64> = None;
    let mut all_limited = true;
    for entry in &config.auth_pool {
        let key = entry.api_key.trim();
        if key.is_empty() {
            continue;
        }
        let rem = remaining_for_key(&store, config, key);
        if rem.is_zero() {
            all_limited = false;
            continue;
        }
        let reset = now.saturating_add(rem.as_secs().max(1));
        earliest = Some(match earliest {
            Some(current) if current <= reset => current,
            _ => reset,
        });
    }
    if all_limited { earliest } else { None }
}

fn grok_home_from_env() -> PathBuf {
    if let Some(home) = xai_dirs::thread_grok_home_for_tests() {
        return home;
    }
    if let Ok(v) = std::env::var("GROK_HOME") {
        return PathBuf::from(v);
    }
    let home = xai_dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".grok")
}

/// One user turn against `cfg`. Applies pool pins first so a limited account is skipped.
pub async fn request_once_for_test(mut cfg: SamplerConfig) -> Result<PooledRequestOutcome, String> {
    let home = cfg
        .rate_limit_home
        .clone()
        .unwrap_or_else(grok_home_from_env);
    apply_limits_pins_to_sampler_config(&mut cfg, &home);
    let (event_tx, _event_rx) = mpsc::unbounded_channel();
    let retry_policy = RetryPolicy {
        max_retries: cfg.max_retries.unwrap_or(retry::DEFAULT_MAX_RETRIES),
        rate_limit_retry_threshold: cfg.rate_limit_retry_threshold.unwrap_or(8),
        retry_only_before_output: false,
    };
    let handle = SamplerActor::spawn(cfg.clone(), retry_policy, event_tx);
    let request = ConversationRequest {
        items: vec![ConversationItem::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from("hi"),
            }],
            synthetic_reason: SyntheticReason::Human,
            ..Default::default()
        })],
        ..Default::default()
    };
    let result = handle
        .submit_and_collect(RequestId::from("pooled-failover"), request)
        .await;
    Ok(PooledRequestOutcome {
        ok: result.is_ok(),
        earliest_pool_reset: earliest_reset_among_limited_pool(&cfg),
    })
}
