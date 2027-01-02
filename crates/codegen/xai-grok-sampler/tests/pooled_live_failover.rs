//! Live failover between pool slots in pooled mode (Grok OSS). Every pool
//! slot is a peer; a failed slot moves to the next healthy pool slot and
//! never to a console key. Loopback mock only; temp GROK_HOME only.

use std::sync::{Arc, Mutex};

use xai_grok_sampler::auth::AuthEntry;
use xai_grok_sampler::config::SamplerConfig;
use xai_grok_sampler::pool_failover::PoolFailoverEvent;
use xai_grok_test_support::mock_api::{MockApi, MockResponse};

fn isolated_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("temp GROK_HOME");
    // SAFETY: test process isolation; no concurrent readers of this var.
    unsafe {
        std::env::set_var("GROK_FORCE_FILE_CREDENTIALS", "1");
        std::env::set_var("GROK_HOME", home.path());
    }
    home
}

fn pool(tag: &str, slots: usize) -> Vec<AuthEntry> {
    (1..=slots)
        .map(|n| AuthEntry {
            email: String::new(),
            api_key: format!("{tag}-pool-key-{n}"),
            user_id: format!("{tag}-pool-user-{n}"),
        })
        .collect()
}

fn pooled_config(
    mock: &MockApi,
    home: &tempfile::TempDir,
    tag: &str,
    slots: usize,
) -> SamplerConfig {
    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.rate_limit_home = Some(home.path().to_path_buf());
    cfg.auth_pool = pool(tag, slots);
    cfg
}

fn capture_events(cfg: &mut SamplerConfig) -> Arc<Mutex<Vec<PoolFailoverEvent>>> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    cfg.pool_event_observer = Some(Arc::new(move |event: &PoolFailoverEvent| {
        sink.lock().expect("events").push(event.clone());
    }));
    events
}

/// A 429 on pool slot 1 moves the live request to pool slot 2.
#[tokio::test]
async fn pooled_turn_fails_over_to_next_slot_on_429() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    mock.on_key("t429-pool-key-1", MockResponse::status(429));
    mock.on_key("t429-pool-key-2", MockResponse::streamed_success("ok"));
    let mut cfg = pooled_config(&mock, &home, "t429", 2);
    let events = capture_events(&mut cfg);

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("turn");
    assert!(outcome.ok, "pool slot 2 finishes the turn");
    assert_eq!(
        mock.seen_api_keys(),
        vec!["t429-pool-key-1".to_string(), "t429-pool-key-2".to_string()]
    );
    let events = events.lock().expect("events").clone();
    assert_eq!(
        events,
        vec![PoolFailoverEvent {
            action: "failed_over",
            from_slot: 1,
            to_slot: Some(2),
            reason: "rate_limited",
            slots: 2,
        }]
    );
}

/// A credential rejection refreshes that slot once; when the refreshed key
/// is still rejected, the request moves to the next pool slot.
#[tokio::test]
async fn pooled_turn_refreshes_then_fails_over_on_auth_rejection() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    mock.on_key("tauth-pool-key-1", MockResponse::status(401));
    mock.on_key("tauth-fresh-key-1", MockResponse::status(401));
    mock.on_key("tauth-pool-key-2", MockResponse::streamed_success("ok"));
    let mut cfg = pooled_config(&mock, &home, "tauth", 2);
    let events = capture_events(&mut cfg);
    let refreshed_users = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_refresh = Arc::clone(&refreshed_users);
    cfg.pool_token_refresher = Some(Arc::new(move |user_id: String| {
        seen_refresh.lock().expect("refreshes").push(user_id);
        Box::pin(async { Some("tauth-fresh-key-1".to_string()) })
    }));

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("turn");
    assert!(outcome.ok, "pool slot 2 finishes the turn");
    assert_eq!(
        mock.seen_api_keys(),
        vec![
            "tauth-pool-key-1".to_string(),
            "tauth-fresh-key-1".to_string(),
            "tauth-pool-key-2".to_string(),
        ],
        "slot 1, slot 1 refreshed once, then slot 2"
    );
    assert_eq!(
        refreshed_users.lock().expect("refreshes").clone(),
        vec!["tauth-pool-user-1".to_string()],
        "refreshed exactly once"
    );
    let actions: Vec<(&str, usize, Option<usize>)> = events
        .lock()
        .expect("events")
        .iter()
        .map(|e| (e.action, e.from_slot, e.to_slot))
        .collect();
    assert_eq!(
        actions,
        vec![("refreshed", 1, Some(1)), ("failed_over", 1, Some(2))]
    );
}

/// A rate limit that resets later than a request is willing to wait.
fn long_rate_limit() -> MockResponse {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    MockResponse::status(429).with_reset_at(now + 3600)
}

/// With every pool slot out for a long time the turn fails, after trying each slot once.
/// Short cooldowns are retried; see the sampler's pooled_short_cooldown_tests.
#[tokio::test]
async fn pooled_turn_reports_all_slots_exhausted() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    mock.on_key("tout-pool-key-1", long_rate_limit());
    mock.on_key("tout-pool-key-2", MockResponse::status(401));
    let mut cfg = pooled_config(&mock, &home, "tout", 2);
    let events = capture_events(&mut cfg);

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("turn");
    assert!(!outcome.ok, "every pool slot is out");
    assert_eq!(
        mock.seen_api_keys(),
        vec!["tout-pool-key-1".to_string(), "tout-pool-key-2".to_string()],
        "each slot tried once, no console key"
    );
    let last = events.lock().expect("events").last().cloned();
    assert_eq!(last.map(|e| e.action), Some("all_slots_out"));
}

/// Pooled mode with a console key left on the failover list (the old stale
/// auth.json path) still never sends it.
#[tokio::test]
async fn pooled_live_failover_never_uses_stale_console_api_key() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    mock.on_key("tstale-pool-key-1", long_rate_limit());
    mock.on_key("tstale-pool-key-2", long_rate_limit());
    mock.on_key(
        "tstale-console-key",
        MockResponse::streamed_success("console"),
    );
    let mut cfg = pooled_config(&mock, &home, "tstale", 2);
    cfg.failover_api_keys = vec!["tstale-console-key".into()];

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("turn");
    assert!(!outcome.ok);
    assert!(
        !mock
            .seen_api_keys()
            .iter()
            .any(|k| k == "tstale-console-key"),
        "the console key is never sent in pooled mode"
    );
}

/// Single-login mode (no pool) keeps the old failover: a 429 on the live key
/// moves to the next failover key.
#[tokio::test]
async fn single_login_mode_failover_unchanged() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    mock.on_key("tsingle-live-key", MockResponse::status(429));
    mock.on_key("tsingle-failover-key", MockResponse::streamed_success("ok"));
    let mut cfg = SamplerConfig::test_defaults(mock.base_url());
    cfg.rate_limit_home = Some(home.path().to_path_buf());
    cfg.api_key = Some("tsingle-live-key".into());
    cfg.failover_api_keys = vec!["tsingle-failover-key".into()];
    let events = capture_events(&mut cfg);

    let outcome = xai_grok_sampler::request_once_for_test(cfg)
        .await
        .expect("turn");
    assert!(outcome.ok);
    assert_eq!(
        mock.seen_api_keys(),
        vec![
            "tsingle-live-key".to_string(),
            "tsingle-failover-key".to_string()
        ]
    );
    assert!(events.lock().expect("events").is_empty(), "no pool steps");
}

/// GitHub #382: seven slots, 30s server-error cooldown, max_retries 5.
/// After the cap the turn stops. Cooldown expiry must not keep Retrying.
#[tokio::test]
async fn pooled_failover_382_retry_respects_max_retries() {
    let home = isolated_home();
    let mock = MockApi::start().await;
    for n in 1..=7 {
        let key = format!("p382-pool-key-{n}");
        mock.on_key(&key, MockResponse::status(500));
    }
    let mut cfg = pooled_config(&mock, &home, "p382", 7);
    cfg.api_key = Some("p382-pool-key-1".into());
    cfg.max_retries = Some(5);
    let _events = capture_events(&mut cfg);

    let run = tokio::time::timeout(
        std::time::Duration::from_secs(12),
        xai_grok_sampler::request_once_for_test(cfg),
    )
    .await;
    let outcome = match run {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(err)) => panic!("turn error: {err}"),
        Err(_) => panic!(
            "pooled HTTP 500 failover must stop at max_retries 5, not loop past the 30s cooldown"
        ),
    };
    assert!(!outcome.ok, "seven slots returning 500 must fail the turn");
    let seen = mock.seen_api_keys().len();
    assert!(
        seen <= 6,
        "max_retries 5 allows the first try plus 5 failovers (6 attempts), got {seen}"
    );
}
