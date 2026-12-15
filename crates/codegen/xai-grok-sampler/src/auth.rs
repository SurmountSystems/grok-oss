//! Pool account rows the sampler can walk on HTTP 429.
//!
//! SuperGrok is a paid product. The sampler does not depend on `xai-grok-login`
//! (that crate already depends on this one). Shell wires
//! [`SharedPoolLimitedWaitObserver`] to `SuperGrokPool::observe_limited_wait`.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// One pooled SuperGrok account the sampler may try.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthEntry {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub user_id: String,
}

/// Called after a pooled HTTP 429 is written to [`grok_rate_limit::SharedRateLimitStore`].
///
/// Arguments are the pool user id (email when `user_id` is empty) and the wait.
pub type SharedPoolLimitedWaitObserver = Arc<dyn Fn(&str, Duration) + Send + Sync>;
