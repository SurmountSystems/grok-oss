//! Pooled SuperGrok failover: four accounts, then console, on HTTP 429.
//! SuperGrok is a paid product. These tests use a temp GROK_HOME only.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use xai_grok_sampler::auth::AuthEntry;
use xai_grok_sampler::config::SamplerConfig;
use xai_grok_test_support::mock_api::{MockApi, MockResponse};

const FORCE_FILE_ENV: &str = "GROK_FORCE_FILE_CREDENTIALS";

const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";
const USER_3: &str = "user3@example.com";
const USER_4: &str = "user4@example.com";

const POOL_KEY_1: &str = "pool-key-1";
const POOL_KEY_2: &str = "pool-key-2";
const POOL_KEY_3: &str = "pool-key-3";
const POOL_KEY_4: &str = "pool-key-4";
const CONSOLE_KEY: &str = "console-key";

fn unix_secs_from_now(secs: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
        .saturating_add(secs)
}

fn temp_grok_home() -> tempfile::TempDir {
    tempfile::tempdir().expect("temp GROK_HOME")
}

fn force_file_credentials() {
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var(FORCE_FILE_ENV, "1");
    }
}

fn pool_auth_entries() -> Vec<AuthEntry> {
    vec![
        AuthEntry {
            email: USER_1.to_string(),
            api_key: POOL_KEY_1.to_string(),
            ..AuthEntry::default()
        },
        AuthEntry {
            email: USER_2.to_string(),
            api_key: POOL_KEY_2.to_string(),
            ..AuthEntry::default()
        },
        AuthEntry {
            email: USER_3.to_string(),
            api_key: POOL_KEY_3.to_string(),
            ..AuthEntry::default()
        },
        AuthEntry {
            email: USER_4.to_string(),
            api_key: POOL_KEY_4.to_string(),
            ..AuthEntry::default()
        },
    ]
}

fn mock_429_then_console_success(mock: &MockApi) {
    mock.on_key(POOL_KEY_1, MockResponse::status(429));
    mock.on_key(POOL_KEY_2, MockResponse::status(429));
    mock.on_key(POOL_KEY_3, MockResponse::status(429));
    mock.on_key(POOL_KEY_4, MockResponse::status(429));
    mock.on_key(CONSOLE_KEY, MockResponse::streamed_success("ok"));
}

/// Walks pool-key-1, pool-key-2, pool-key-3, pool-key-4, then console-key.
/// One success.
#[tokio::test]
async fn pooled_failover_walks_all_four_accounts_then_console_key() {
    force_file_credentials();
    let _home = temp_grok_home();
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var("GROK_HOME", _home.path());
    }

    let mock = MockApi::start().await;
    mock_429_then_console_success(&mock);

    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.console_api_key = Some(CONSOLE_KEY.to_string());
    cfg.auth_pool = pool_auth_entries();
    cfg.session_identity_key = Some("unused-auth-json-jwt".to_string());
    xai_grok_sampler::limits::apply_limits_pins_to_sampler_config(&mut cfg, _home.path());
    assert_eq!(
        cfg.api_key.as_deref(),
        Some(POOL_KEY_1),
        "first unlimited pool account is the spend-order live key"
    );
    assert_eq!(
        cfg.session_identity_key.as_deref(),
        Some("unused-auth-json-jwt"),
        "pooled mode has no primary; unused auth.json JWT stays session identity"
    );

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("one success");
    assert!(outcome.ok, "one success after four 429s then console");

    let keys = mock.seen_api_keys();
    assert_eq!(
        keys,
        vec![
            POOL_KEY_1.to_string(),
            POOL_KEY_2.to_string(),
            POOL_KEY_3.to_string(),
            POOL_KEY_4.to_string(),
            CONSOLE_KEY.to_string(),
        ],
        "order is pool-key-1,2,3,4, then console-key"
    );
}

/// A 429 marks that pooled account limited; the next request skips it.
#[tokio::test]
async fn pooled_account_limited_by_a_429_is_skipped_on_the_next_request() {
    force_file_credentials();
    let _home = temp_grok_home();
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var("GROK_HOME", _home.path());
    }

    let mock = MockApi::start().await;
    mock.on_key(POOL_KEY_1, MockResponse::status(429));
    mock.on_key(POOL_KEY_2, MockResponse::streamed_success("ok"));
    mock.on_key(CONSOLE_KEY, MockResponse::streamed_success("ok"));

    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.console_api_key = Some(CONSOLE_KEY.to_string());
    cfg.auth_pool = pool_auth_entries();
    xai_grok_sampler::limits::apply_limits_pins_to_sampler_config(&mut cfg, _home.path());

    let first = xai_grok_sampler::request_once_for_test(cfg.clone())
        .await
        .expect("first success on pool-key-2");
    assert!(first.ok);

    mock.reset_seen();
    mock.on_key(POOL_KEY_2, MockResponse::streamed_success("ok-again"));

    let second = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("second success skips limited pool-key-1");
    assert!(second.ok);

    let keys = mock.seen_api_keys();
    assert_eq!(
        keys.first().map(String::as_str),
        Some(POOL_KEY_2),
        "limited pool-key-1 is skipped on the next request"
    );
    assert!(
        !keys.iter().any(|k| k == POOL_KEY_1),
        "pool-key-1 must not be tried while limited"
    );
}

/// After the limited window, the pooled account is tried again.
#[tokio::test]
async fn pooled_account_is_used_again_after_its_reset() {
    force_file_credentials();
    let _home = temp_grok_home();
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var("GROK_HOME", _home.path());
    }

    let mock = MockApi::start().await;
    mock.on_key(
        POOL_KEY_1,
        MockResponse::status(429).with_reset_at(unix_secs_from_now(1)),
    );
    mock.on_key(POOL_KEY_2, MockResponse::streamed_success("ok"));

    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.console_api_key = Some(CONSOLE_KEY.to_string());
    cfg.auth_pool = pool_auth_entries();
    xai_grok_sampler::limits::apply_limits_pins_to_sampler_config(&mut cfg, _home.path());

    let first = xai_grok_sampler::request_once_for_test(cfg.clone())
        .await
        .expect("first request fails over past 429");
    assert!(first.ok);

    tokio::time::sleep(Duration::from_secs(2)).await;

    mock.reset_seen();
    mock.on_key(POOL_KEY_1, MockResponse::streamed_success("after-reset"));

    let second = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("pool-key-1 is eligible after reset");
    assert!(second.ok);

    let keys = mock.seen_api_keys();
    assert_eq!(
        keys.first().map(String::as_str),
        Some(POOL_KEY_1),
        "pooled account is used again after its reset"
    );
}

/// When every pool account is limited, name the earliest reset and use console.
#[tokio::test]
async fn all_pool_accounts_limited_names_earliest_reset_and_uses_console() {
    force_file_credentials();
    let _home = temp_grok_home();
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var("GROK_HOME", _home.path());
    }

    let earliest = unix_secs_from_now(30);
    let later = unix_secs_from_now(90);

    let mock = MockApi::start().await;
    mock.on_key(POOL_KEY_1, MockResponse::status(429).with_reset_at(later));
    mock.on_key(
        POOL_KEY_2,
        MockResponse::status(429).with_reset_at(earliest),
    );
    mock.on_key(POOL_KEY_3, MockResponse::status(429).with_reset_at(later));
    mock.on_key(POOL_KEY_4, MockResponse::status(429).with_reset_at(later));
    mock.on_key(CONSOLE_KEY, MockResponse::streamed_success("console"));

    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.console_api_key = Some(CONSOLE_KEY.to_string());
    cfg.auth_pool = pool_auth_entries();
    xai_grok_sampler::limits::apply_limits_pins_to_sampler_config(&mut cfg, _home.path());

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("console success while pool is limited");
    assert!(outcome.ok);
    assert_eq!(
        mock.seen_api_keys().last().map(String::as_str),
        Some(CONSOLE_KEY),
        "uses console-key after all pool accounts are limited"
    );
    let named = outcome
        .earliest_pool_reset
        .expect("names earliest reset among limited pool accounts");
    assert!(
        named.abs_diff(earliest) <= 1,
        "earliest reset is pool-key-2's window, got {named}, want {earliest}"
    );
}
