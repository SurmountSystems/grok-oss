//! Named contract: a pooled session turn that fails over writes one unified JSONL line.

use super::support::*;
use super::*;
use std::sync::Arc;
use std::time::Duration;
use xai_grok_login::{GrokAuth, SuperGrokPool};
use xai_grok_sampler::pool_failover::PoolFailoverEvent;
use xai_grok_test_support::EnvGuard;
use xai_grok_test_support::mock_api::{MockApi, MockResponse};

const SLOT_1_KEY: &str = "slot-1-key";
const SLOT_2_KEY: &str = "slot-2-key";
const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";
const FAILOVER_MSG: &str = "limits pool: failover";

fn drain_gateway(mut rx: tokio::sync::mpsc::UnboundedReceiver<xai_acp_lib::AcpClientMessage>) {
    tokio::task::spawn_local(async move {
        while let Some(msg) = rx.recv().await {
            if let xai_acp_lib::AcpClientMessage::SessionNotification(args) = msg {
                let _ = args.response_tx.send(Ok(()));
            }
        }
    });
}

fn seed_two_pool_slots(home: &std::path::Path) {
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &GrokAuth {
            key: SLOT_1_KEY.into(),
            user_id: "user-1".into(),
            email: Some(USER_1.into()),
            refresh_token: Some(format!("{SLOT_1_KEY}-refresh")),
            ..Default::default()
        },
        &[],
    )
    .expect("slot 1");
    pool.add_account(
        &GrokAuth {
            key: SLOT_2_KEY.into(),
            user_id: "user-2".into(),
            email: Some(USER_2.into()),
            refresh_token: Some(format!("{SLOT_2_KEY}-refresh")),
            ..Default::default()
        },
        &[],
    )
    .expect("slot 2");
}

fn retry_surfaces_429() -> xai_grok_sampler::RetryPolicy {
    xai_grok_sampler::RetryPolicy {
        max_retries: 0,
        rate_limit_retry_threshold: xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED,
        retry_only_before_output: false,
    }
}

async fn actor_under_test_unshared(
    mock: &MockApi,
) -> (
    SessionActor,
    tokio::sync::mpsc::UnboundedReceiver<xai_grok_sampler::SamplingEvent>,
) {
    unsafe { std::env::set_var("GROK_DISABLE_SHARED_RATE_LIMIT", "1") };
    let retry_policy = retry_surfaces_429();
    let sampling_cfg = xai_grok_sampler::SamplerConfig {
        base_url: mock.base_url(),
        model: "test".to_string(),
        api_backend: xai_grok_sampler::ApiBackend::ChatCompletions,
        api_key: Some(SLOT_1_KEY.into()),
        context_window: 256_000,
        max_retries: Some(0),
        rate_limit_retry_threshold: Some(xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED),
        idle_timeout_secs: Some(30),
        ..Default::default()
    };
    let (sampler_event_tx, sampler_event_rx) =
        tokio::sync::mpsc::unbounded_channel::<xai_grok_sampler::SamplingEvent>();
    let sampler_handle =
        xai_grok_sampler::SamplerActor::spawn(sampling_cfg, retry_policy, sampler_event_tx);

    let (gateway_tx, gateway_rx) = tokio::sync::mpsc::unbounded_channel();
    drain_gateway(gateway_rx);
    let (persistence_tx, persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    drain_persistence(persistence_rx);

    let mut actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;
    actor.sampler_handle = sampler_handle;
    actor.startup_hints.is_subagent = false;
    actor.max_retries = 0;

    let mut cfg = actor
        .chat_state_handle
        .get_sampling_config()
        .await
        .expect("test actor has sampling config");
    cfg.base_url = mock.base_url();
    cfg.api_backend = xai_grok_sampling_types::ApiBackend::ChatCompletions;
    cfg.model = "test".to_string();
    cfg.max_retries = Some(0);
    cfg.rate_limit_retry_threshold = Some(xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED);
    actor.chat_state_handle.update_sampling_config(cfg);

    (actor, sampler_event_rx)
}

fn start_actor_drainer(
    (actor, mut sampler_event_rx): (
        SessionActor,
        tokio::sync::mpsc::UnboundedReceiver<xai_grok_sampler::SamplingEvent>,
    ),
) -> Arc<SessionActor> {
    let actor = Arc::new(actor);
    let drainer = actor.clone();
    tokio::task::spawn_local(async move {
        while let Some(event) = sampler_event_rx.recv().await {
            drainer.handle_sampling_event(event).await;
        }
    });
    actor
}

async fn actor_under_test(mock: &MockApi) -> Arc<SessionActor> {
    start_actor_drainer(actor_under_test_unshared(mock).await)
}

async fn conversation_request(actor: &Arc<SessionActor>) -> ConversationRequest {
    actor
        .chat_state_handle
        .build_request(
            Vec::new(),
            None,
            false,
            None,
            actor.session_id_string(),
            "req-pooled-failover-jsonl".to_string(),
        )
        .await
        .expect("chat state actor should be alive")
}

fn failover_jsonl_lines(snapshot: &[u8]) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(snapshot)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|value| value.get("msg").and_then(|msg| msg.as_str()) == Some(FAILOVER_MSG))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn a_pooled_session_turn_that_fails_over_writes_one_failover_line_to_unified_jsonl() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    // This test's own grok home and unified log, on this thread only: no other test shares them.
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
        home.path().join("unified.jsonl"),
    );
    // No process-wide GROK_HOME or GROK_CREDENTIALS_FORCE_FILE: tests running in parallel would
    // see this home (and begin turns on its pool), or unset the file backend under this test.
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _hostname = EnvGuard::set("HOSTNAME", "example-host");
    let _disable_shared = EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1");
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_grok_base = EnvGuard::unset("GROK_API_BASE");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");
    let _no_openai_key = EnvGuard::unset("OPENAI_API_KEY");
    let _no_openai_base = EnvGuard::unset("OPENAI_BASE_URL");
    seed_two_pool_slots(home.path());
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();

    let mock = MockApi::start().await;
    mock.on_key(SLOT_1_KEY, MockResponse::status(429));
    mock.on_key(SLOT_2_KEY, MockResponse::streamed_success("ok"));

    tokio::task::LocalSet::new()
        .run_until(async {
            let actor = actor_under_test(&mock).await;
            let reconstructed = actor.reconstruct_full_config().await;
            assert!(
                reconstructed.pool_event_observer.is_some(),
                "reconstruct must keep the pool_event_observer limits pins install"
            );
            assert_eq!(
                reconstructed.auth_pool.len(),
                2,
                "reconstruct must keep the two-slot auth pool"
            );

            let request = conversation_request(&actor).await;
            let mut budget = actor.rate_limit_wait_budget(None);
            let outcome = tokio::time::timeout(
                Duration::from_secs(8),
                actor.run_turn_via_sampler(
                    request,
                    &mut budget,
                    transient_state(0, true),
                    false,
                    TurnParkState::Fresh,
                ),
            )
            .await
            .expect("pooled failover turn should finish")
            .expect("pooled failover turn should succeed");
            assert!(
                matches!(outcome, SamplerTurnOutcome::Response(_, _)),
                "slot 2 should answer after slot 1 429"
            );
        })
        .await;

    assert_eq!(
        mock.seen_api_keys(),
        vec![SLOT_1_KEY, SLOT_2_KEY],
        "pool slot 1 must 429 then slot 2 must answer"
    );

    let snapshot = xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default();
    let lines = failover_jsonl_lines(&snapshot);
    assert_eq!(
        lines.len(),
        1,
        "expected exactly one `{FAILOVER_MSG}` JSONL line, log was:\n{}",
        String::from_utf8_lossy(&snapshot)
    );
    let ctx = lines[0]
        .get("ctx")
        .cloned()
        .expect("failover JSONL line must have ctx");
    assert_eq!(
        ctx.get("from_slot").and_then(serde_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        ctx.get("to_slot").and_then(serde_json::Value::as_u64),
        Some(2)
    );
    let reason = ctx
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    assert!(!reason.is_empty(), "failover ctx must include a reason");
    assert_eq!(
        ctx,
        crate::auth::limits_pins::pool_failover_log_fields(&PoolFailoverEvent {
            action: "failed_over",
            from_slot: 1,
            to_slot: Some(2),
            reason: "rate_limited",
            slots: 2,
        })
    );
    assert_eq!(reason, "rate_limited");
    let raw = lines[0].to_string();
    for secret in [
        USER_1,
        USER_2,
        SLOT_1_KEY,
        SLOT_2_KEY,
        &format!("{SLOT_1_KEY}-refresh"),
        &format!("{SLOT_2_KEY}-refresh"),
    ] {
        assert!(
            !raw.contains(secret),
            "unified JSONL must not contain {secret}: {raw}"
        );
    }
}

/// Live case: an OIDC main session with four pool slots, all carrying a
/// transient refresh backoff. The first slots return the exact HTTP 402
/// monthly-usage error; the turn must move through the pool on the wire.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn oidc_pooled_session_402_monthly_limit_fails_over_across_four_slots() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
        home.path().join("unified.jsonl"),
    );
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _disable_shared = EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1");
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_grok_base = EnvGuard::unset("GROK_API_BASE");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");
    let _no_openai_key = EnvGuard::unset("OPENAI_API_KEY");
    let _no_openai_base = EnvGuard::unset("OPENAI_BASE_URL");

    let mock = MockApi::start().await;
    let pool = SuperGrokPool::open(home.path());
    let keys: Vec<String> = (1..=4)
        .map(|n| format!("oidc-402-pool-slot-{n}-key"))
        .collect();
    for (i, key) in keys.iter().enumerate() {
        let user = format!("oidc-402-pool-user-{}", i + 1);
        pool.add_account(
            &GrokAuth {
                key: key.clone(),
                auth_mode: xai_grok_login::AuthMode::Oidc,
                user_id: user.clone(),
                email: Some(format!("oidc-402-{}@example.com", i + 1)),
                refresh_token: Some(format!("{key}-refresh")),
                ..Default::default()
            },
            &[],
        )
        .expect("seed pool slot");
        pool.set_refresh_block(
            &user,
            jiff::Timestamp::now() + jiff::SignedDuration::from_mins(30),
            "failed",
        )
        .expect("refresh backoff");
        mock.on_key(key, MockResponse::monthly_usage_limit());
    }
    let main_key = "oidc-402-main-login-key";
    mock.on_key(main_key, MockResponse::monthly_usage_limit());

    let outcome = tokio::task::LocalSet::new()
        .run_until(async {
            let mut actor = actor_under_test_unshared(&mock).await;
            let inner = &mut actor.0;

            let am = Arc::new(xai_grok_login::AuthManager::new(
                home.path(),
                xai_grok_login::GrokComConfig {
                    auto_use_included_limits: true,
                    ..Default::default()
                },
            ));
            am.hot_swap(GrokAuth {
                key: main_key.into(),
                auth_mode: xai_grok_login::AuthMode::Oidc,
                refresh_token: Some("oidc-402-main-refresh".into()),
                expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            });
            inner.auth_manager = Some(am);
            inner.auth_method_id = test_auth_method_id("cached_token");
            inner
                .model_auth_memo
                .replace(Some(crate::session::acp_session::ModelAuthMemo {
                    model_id: "test".to_string(),
                    facts: crate::agent::config::ModelAuthFacts {
                        byok: crate::agent::auth_method::ModelByok::NotByok,
                        auth_scheme: Default::default(),
                    },
                    provider: None,
                }));
            inner.sampler_handle.set_api_key(Some(main_key.into()));
            let mut creds = inner.chat_state_handle.get_credentials().await;
            creds.api_key = Some(main_key.into());
            creds.auth_type = xai_chat_state::AuthType::SessionToken;
            inner.chat_state_handle.update_credentials(creds);
            let mut cfg = inner
                .chat_state_handle
                .get_sampling_config()
                .await
                .expect("sampling config");
            cfg.api_backend = xai_grok_sampling_types::ApiBackend::Responses;
            inner.chat_state_handle.update_sampling_config(cfg);

            let actor = start_actor_drainer(actor);

            let logged = actor.with_pooled_slot_log_ctx(serde_json::json!({})).await;
            assert_eq!(logged.get("slots").and_then(|v| v.as_u64()), Some(4));
            assert!(
                logged.get("pool_slot").is_some(),
                "logged context: {logged}"
            );

            let request = conversation_request(&actor).await;
            let mut budget = actor.rate_limit_wait_budget(None);
            let outcome = tokio::time::timeout(
                Duration::from_secs(8),
                actor.run_turn_via_sampler(
                    request,
                    &mut budget,
                    transient_state(0, true),
                    false,
                    TurnParkState::Fresh,
                ),
            )
            .await
            .expect("pooled 402 turn should finish");
            match outcome {
                Err(error) => format!("error: {error:?}"),
                Ok(SamplerTurnOutcome::Response(_, _)) => "response".to_string(),
                Ok(SamplerTurnOutcome::CompactAndResubmit) => "compact".to_string(),
                Ok(SamplerTurnOutcome::RefreshAuthAndResubmit { .. }) => "refresh auth".to_string(),
                Ok(SamplerTurnOutcome::EndChildWithoutCompact) => "end child".to_string(),
                Ok(SamplerTurnOutcome::RetryTransient { .. }) => "retry transient".to_string(),
                Ok(SamplerTurnOutcome::StayUpUnfinishedL2) => "stay up".to_string(),
            }
        })
        .await;

    let seen = mock.seen_api_keys();
    let mut sorted = seen.clone();
    sorted.sort();
    let mut expected = keys.clone();
    expected.sort();
    assert_eq!(
        sorted, expected,
        "HTTP 402 must try every pool slot exactly once; sent: {seen:?}"
    );
    let snapshot = xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default();
    let lines = failover_jsonl_lines(&snapshot);
    assert_eq!(
        lines.len(),
        4,
        "three failovers and one all-slots-out event; log:\n{}",
        String::from_utf8_lossy(&snapshot)
    );
    assert!(
        outcome.starts_with("error:") && outcome.contains("Every pool slot is out"),
        "every slot returned 402; outcome: {outcome}"
    );
}

/// A spawned subagent uses the same current pool as its parent, skips limited
/// slots, and moves through the pool after HTTP 402.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn subagent_pooled_402_uses_current_pool_and_fails_over_on_the_wire() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
        home.path().join("unified.jsonl"),
    );
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _disable_shared = EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1");
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_grok_base = EnvGuard::unset("GROK_API_BASE");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");
    let _no_openai_key = EnvGuard::unset("OPENAI_API_KEY");
    let _no_openai_base = EnvGuard::unset("OPENAI_BASE_URL");

    let mock = MockApi::start().await;
    let pool = SuperGrokPool::open(home.path());
    let keys: Vec<String> = (1..=4)
        .map(|n| format!("subagent-402-pool-slot-{n}-key"))
        .collect();
    for (i, key) in keys.iter().enumerate() {
        let user = format!("subagent-402-pool-user-{}", i + 1);
        pool.add_account(
            &GrokAuth {
                key: key.clone(),
                auth_mode: xai_grok_login::AuthMode::Oidc,
                user_id: user.clone(),
                email: Some(format!("subagent-402-{}@example.com", i + 1)),
                refresh_token: Some(format!("{key}-refresh")),
                ..Default::default()
            },
            &[],
        )
        .expect("seed pool slot");
        pool.set_refresh_block(
            &user,
            jiff::Timestamp::now() + jiff::SignedDuration::from_mins(30),
            "failed",
        )
        .expect("refresh backoff");
        mock.on_key(key, MockResponse::monthly_usage_limit());
    }
    pool.observe_limited_wait("subagent-402-pool-user-1", Duration::from_secs(3600))
        .expect("limit slot 1");
    let main_key = "subagent-402-main-login-key";
    mock.on_key(main_key, MockResponse::monthly_usage_limit());

    let outcome = tokio::task::LocalSet::new()
        .run_until(async {
            let mut actor = actor_under_test_unshared(&mock).await;
            let inner = &mut actor.0;

            let am = Arc::new(xai_grok_login::AuthManager::new(
                home.path(),
                xai_grok_login::GrokComConfig {
                    auto_use_included_limits: true,
                    ..Default::default()
                },
            ));
            am.hot_swap(GrokAuth {
                key: main_key.into(),
                auth_mode: xai_grok_login::AuthMode::Oidc,
                refresh_token: Some("subagent-402-main-refresh".into()),
                expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            });
            inner.auth_manager = Some(am);
            inner.auth_method_id = test_auth_method_id("cached_token");
            inner
                .model_auth_memo
                .replace(Some(crate::session::acp_session::ModelAuthMemo {
                    model_id: "test".to_string(),
                    facts: crate::agent::config::ModelAuthFacts {
                        byok: crate::agent::auth_method::ModelByok::NotByok,
                        auth_scheme: Default::default(),
                    },
                    provider: None,
                }));
            inner.sampler_handle.set_api_key(Some(main_key.into()));
            let mut creds = inner.chat_state_handle.get_credentials().await;
            creds.api_key = Some(main_key.into());
            creds.auth_type = xai_chat_state::AuthType::SessionToken;
            inner.chat_state_handle.update_credentials(creds);
            let mut cfg = inner
                .chat_state_handle
                .get_sampling_config()
                .await
                .expect("sampling config");
            cfg.api_backend = xai_grok_sampling_types::ApiBackend::Responses;
            inner.chat_state_handle.update_sampling_config(cfg);

            inner.startup_hints.is_subagent = true;
            // The parent spawned this subagent before the pool tokens were refreshed.
            let inherited = xai_grok_sampler::SamplerConfig {
                auth_pool: (1..=4)
                    .map(|n| xai_grok_sampler::auth::AuthEntry {
                        email: String::new(),
                        api_key: format!("subagent-402-old-slot-{n}-key"),
                        user_id: format!("subagent-402-pool-user-{n}"),
                    })
                    .collect(),
                ..Default::default()
            };
            for entry in &inherited.auth_pool {
                mock.on_key(&entry.api_key, MockResponse::monthly_usage_limit());
            }
            inner.store_spawn_inherit_pool(&inherited);

            let reconstructed = inner.reconstruct_full_config().await;
            let mut current: Vec<String> = reconstructed
                .auth_pool
                .iter()
                .map(|entry| entry.api_key.clone())
                .collect();
            current.sort();
            let mut expected_current = keys.clone();
            expected_current.sort();
            assert_eq!(
                current, expected_current,
                "subagent must use the current pool, not the pool saved when it was spawned"
            );
            assert!(
                reconstructed
                    .api_key
                    .as_ref()
                    .is_some_and(|key| keys[1..].contains(key)),
                "subagent must start on a healthy pool slot; active={:?}",
                reconstructed.api_key
            );
            assert!(reconstructed.bearer_resolver.is_none());
            assert!(reconstructed.pool_cooldown_probe.is_some());

            let actor = start_actor_drainer(actor);

            let logged = actor.with_pooled_slot_log_ctx(serde_json::json!({})).await;
            assert_eq!(logged.get("slots").and_then(|v| v.as_u64()), Some(4));
            assert!(
                logged.get("pool_slot").is_some(),
                "logged context: {logged}"
            );

            let request = conversation_request(&actor).await;
            let mut budget = actor.rate_limit_wait_budget(None);
            let outcome = tokio::time::timeout(
                Duration::from_secs(8),
                actor.run_turn_via_sampler(
                    request,
                    &mut budget,
                    transient_state(0, true),
                    false,
                    TurnParkState::Fresh,
                ),
            )
            .await
            .expect("pooled 402 turn should finish");
            match outcome {
                Err(error) => format!("error: {error:?}"),
                Ok(SamplerTurnOutcome::Response(_, _)) => "response".to_string(),
                Ok(SamplerTurnOutcome::CompactAndResubmit) => "compact".to_string(),
                Ok(SamplerTurnOutcome::RefreshAuthAndResubmit { .. }) => "refresh auth".to_string(),
                Ok(SamplerTurnOutcome::EndChildWithoutCompact) => "end child".to_string(),
                Ok(SamplerTurnOutcome::RetryTransient { .. }) => "retry transient".to_string(),
                Ok(SamplerTurnOutcome::StayUpUnfinishedL2) => "stay up".to_string(),
            }
        })
        .await;

    let seen = mock.seen_api_keys();
    let mut sorted = seen.clone();
    sorted.sort();
    let mut expected = keys[1..].to_vec();
    expected.sort();
    assert_eq!(
        sorted, expected,
        "subagent HTTP 402 must try every healthy current pool slot exactly once; sent: {seen:?}"
    );
    assert!(
        outcome.starts_with("error:") && outcome.contains("Every pool slot is out"),
        "every healthy pool slot returned 402; outcome: {outcome}"
    );
}
