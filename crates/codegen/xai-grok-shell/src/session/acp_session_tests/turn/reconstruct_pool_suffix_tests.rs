//! Nested reconstruct keeps inherit pool hooks, post-output cap names the
//! real failure kind, and shell sampling attempt/retry logs carry 1-based
//! `pool_slot`.

use super::support::*;
use super::*;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use xai_grok_login::{GrokAuth, SuperGrokPool};
use xai_grok_sampler::{RequestId, SamplingErrorKind, SamplingEvent};
use xai_grok_test_support::EnvGuard;
use xai_grok_test_support::{MockInferenceServer, MockModelEntry};

const SLOT_1_KEY: &str = "slot-1-key";
const SLOT_2_KEY: &str = "slot-2-key";
const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";
const INHERIT_SLOT_1_KEY: &str = "inherit-slot-1-key";
const INHERIT_SLOT_2_KEY: &str = "inherit-slot-2-key";
const INHERIT_USER_1: &str = "inherit-user-1";
const INHERIT_USER_2: &str = "inherit-user-2";

fn error_of_kind(
    kind: SamplingErrorKind,
    status_code: Option<u16>,
) -> xai_grok_sampler::SamplingErrorInfo {
    xai_grok_sampler::SamplingErrorInfo {
        kind,
        message: "test sampling failure".to_string(),
        status_code,
        is_retryable: false,
        retry_after_secs: None,
        should_retry: None,
        error_code: None,
        model_metadata: None,
        empty_response_context: None,
        doom_loop_triggers: None,
        doom_loop_aborted_at_chunk: None,
        credential: xai_grok_sampling_types::SentCredential::Unknown,
    }
}

fn error_blob(err: &acp::Error) -> String {
    format!("{err} {err:?}")
}

const IDLE_TIMEOUT_AFTER_STREAMED: &str = "idle timeout after streamed output";

fn fill_post_output_cap(actor: &SessionActor) {
    let mut cap = actor.streaming_turn_capture.lock();
    cap.begin_turn(Some("prompt-api-post-output-cap".to_string()), 1);
    for i in 0..xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT {
        cap.start_stream(i as i64);
    }
    cap.append(true, "thinking about the fix");
    assert!(
        cap.attempt_count >= xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT,
        "live capture must show the post-output cap used"
    );
}

fn assert_exhaustion_uses_status_or_kind_not_idle_timeout(
    err: &acp::Error,
    kind: SamplingErrorKind,
    status: Option<u16>,
) {
    let blob = error_blob(err).to_ascii_lowercase();
    assert!(
        !blob.contains(IDLE_TIMEOUT_AFTER_STREAMED),
        "{kind:?} post-output-cap exhaustion must not use idle-timeout wording, got {blob}"
    );
    let kind_str = kind.as_ref();
    let names_status = status.is_some_and(|sc| blob.contains(&sc.to_string()));
    let names_kind = blob.contains(kind_str);
    let names_status_word = blob.contains("status") || blob.contains("http_status");
    assert!(
        names_status || names_kind || names_status_word,
        "{kind:?} exhaustion suffix must name HTTP status {status:?} or error.kind {kind_str}, got {blob}"
    );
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

fn dummy_pool_hooks() -> (
    xai_grok_sampler::pool_failover::SharedPoolTokenRefresher,
    xai_grok_sampler::pool_failover::SharedPoolEventObserver,
    xai_grok_sampler::pool_failover::SharedPoolHealthProbe,
    xai_grok_sampler::pool_failover::SharedPoolHeadroomOrder,
    xai_grok_sampler::auth::SharedPoolLimitedWaitObserver,
) {
    (
        Arc::new(|_id: String| {
            Box::pin(async { None::<String> })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>
        }),
        Arc::new(|_ev: &xai_grok_sampler::pool_failover::PoolFailoverEvent| {}),
        Arc::new(Box::new(|_id: &str| false)),
        Arc::new(Box::new(|| {
            vec![INHERIT_USER_1.to_string(), INHERIT_USER_2.to_string()]
        })),
        Arc::new(|_id: &str, _d: Duration| {}),
    )
}

fn inherit_nested_sampling_config() -> xai_grok_sampler::SamplerConfig {
    let (refresher, observer, probe, order, wait) = dummy_pool_hooks();
    xai_grok_sampler::SamplerConfig {
        api_key: Some(INHERIT_SLOT_1_KEY.into()),
        base_url: "https://cli-chat-proxy.x.ai/v1".into(),
        model: "test".into(),
        context_window: 256_000,
        auth_pool: vec![
            xai_grok_sampler::auth::AuthEntry {
                email: String::new(),
                api_key: INHERIT_SLOT_1_KEY.into(),
                user_id: INHERIT_USER_1.into(),
            },
            xai_grok_sampler::auth::AuthEntry {
                email: String::new(),
                api_key: INHERIT_SLOT_2_KEY.into(),
                user_id: INHERIT_USER_2.into(),
            },
        ],
        pool_token_refresher: Some(refresher),
        pool_event_observer: Some(observer),
        pool_health_probe: Some(probe),
        pool_cooldown_probe: None,
        pool_headroom_order: Some(order),
        pool_limited_wait_observer: Some(wait),
        ..Default::default()
    }
}

fn unified_entries(snapshot: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(snapshot)
        .lines()
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn entry_msg(entry: &Value) -> &str {
    entry.get("msg").and_then(Value::as_str).unwrap_or("")
}

fn ctx_u64(entry: &Value, key: &str) -> Option<u64> {
    entry
        .get("ctx")
        .and_then(|ctx| ctx.get(key))
        .and_then(Value::as_u64)
}

fn assert_1_based_pool_slot(entry: &Value, what: &str) {
    let slot = ctx_u64(entry, "pool_slot").unwrap_or(0);
    let slots = ctx_u64(entry, "slots").unwrap_or(0);
    assert!(
        slot >= 1 && slots >= slot,
        "{what} must include 1-based pool_slot and slots, got pool_slot={slot:?} slots={slots:?} entry={entry}"
    );
}

/// Exhausting the post-output cap on an HTTP API failure must name the status
/// / `error.kind`. Idle-timeout wording is only for `SamplingErrorKind::IdleTimeout`.
#[tokio::test(flavor = "current_thread")]
async fn post_output_cap_exhausted_reports_api_status_not_idle_timeout() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel();
            let (persistence_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let actor =
                Arc::new(create_test_actor(50_000, 100_000, 85, gateway_tx, persistence_tx).await);
            fill_post_output_cap(&actor);
            let state = TransientRetryState {
                step_attempts: 0,
                prompt_attempts: actor.transient_retries_prompt_total.get(),
                episode_start: actor.transient_episode_start.get(),
                enabled: true,
                ..Default::default()
            };
            let api = actor
                .handle_sampling_failure(
                    error_of_kind(SamplingErrorKind::Api, Some(500)),
                    0,
                    state,
                    false,
                    TurnParkState::Fresh,
                )
                .await
                .expect_err("API 500 past the post-output cap must be terminal");
            assert_exhaustion_uses_status_or_kind_not_idle_timeout(
                &api,
                SamplingErrorKind::Api,
                Some(500),
            );

            fill_post_output_cap(&actor);
            let http = actor
                .handle_sampling_failure(
                    error_of_kind(SamplingErrorKind::Http, Some(503)),
                    0,
                    state,
                    false,
                    TurnParkState::Fresh,
                )
                .await
                .expect_err("HTTP 503 past the post-output cap must be terminal");
            assert_exhaustion_uses_status_or_kind_not_idle_timeout(
                &http,
                SamplingErrorKind::Http,
                Some(503),
            );

            fill_post_output_cap(&actor);
            let idle = actor
                .handle_sampling_failure(
                    error_of_kind(SamplingErrorKind::IdleTimeout, None),
                    0,
                    state,
                    false,
                    TurnParkState::Fresh,
                )
                .await
                .expect_err("idle timeout past the post-output cap must be terminal");
            let idle_blob = error_blob(&idle).to_ascii_lowercase();
            assert!(
                idle_blob.contains("idle timeout"),
                "IdleTimeout may keep idle-timeout wording, got: {idle_blob}"
            );
        })
        .await;
}

/// Nested reconstruct must keep the spawn-time inherit `auth_pool` and pool
/// failover hooks. Ranked auto-home stays off for nested. Pins on an empty
/// GROK_HOME must not be the only source.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn nested_reconstruct_keeps_auth_pool_and_pool_hooks() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let inherit = inherit_nested_sampling_config();
            let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
            let handle = xai_grok_sampler::SamplerActor::spawn(
                inherit.clone(),
                xai_grok_sampler::RetryPolicy::default(),
                event_tx,
            );
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel();
            let (persistence_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let mut actor =
                create_test_actor(50_000, 100_000, 85, gateway_tx, persistence_tx).await;
            actor.chat_state_handle.update_sampling_config(
                xai_grok_sampling_types::SamplingConfig {
                    base_url: "https://cli-chat-proxy.x.ai/v1".into(),
                    model: "test".into(),
                    context_window: std::num::NonZeroU64::new(256_000).unwrap(),
                    ..Default::default()
                },
            );
            actor
                .chat_state_handle
                .update_credentials(xai_chat_state::Credentials {
                    api_key: Some(INHERIT_SLOT_1_KEY.into()),
                    failover_api_keys: Vec::new(),
                    auth_type: xai_chat_state::AuthType::SessionToken,
                    ..Default::default()
                });
            actor.startup_hints.is_subagent = true;
            actor.sampler_handle = handle;
            // Nested spawn snapshots the SamplerActor spawn config (same clone
            // as `agent/subagent/mod.rs`). Reconstruct zeros `auth_pool` and
            // the pool hooks, then apply_reconstruct_turn_credentials_keeping_recovered
            // with ranked_auto_home off. Pins on empty GROK_HOME must not refill.
            actor.store_spawn_inherit_pool(&inherit);
            let mut after_zeros = inherit.clone();
            after_zeros.auth_pool.clear();
            after_zeros.pool_token_refresher = None;
            after_zeros.pool_event_observer = None;
            after_zeros.pool_health_probe = None;
            after_zeros.pool_headroom_order = None;
            after_zeros.pool_limited_wait_observer = None;
            crate::agent::inference_override::apply_reconstruct_turn_credentials_keeping_recovered(
                &mut after_zeros,
                None,
                None,
            );
            assert!(
                after_zeros.auth_pool.is_empty()
                    && after_zeros.pool_token_refresher.is_none()
                    && after_zeros.pool_event_observer.is_none()
                    && after_zeros.pool_health_probe.is_none()
                    && after_zeros.pool_headroom_order.is_none()
                    && after_zeros.pool_limited_wait_observer.is_none(),
                "zeros + apply_reconstruct_turn_credentials_keeping_recovered with ranked_auto_home off must not refill from empty home"
            );
            let reconstructed = actor.reconstruct_full_config().await;
            assert_eq!(
                reconstructed.auth_pool.len(),
                2,
                "nested reconstruct must keep the inherit two-slot auth_pool"
            );
            let keys: Vec<&str> = reconstructed
                .auth_pool
                .iter()
                .map(|entry| entry.api_key.as_str())
                .collect();
            assert_eq!(
                keys,
                vec![INHERIT_SLOT_1_KEY, INHERIT_SLOT_2_KEY],
                "nested reconstruct must keep inherit pool keys, not an empty or pins-only pool"
            );
            assert!(
                reconstructed
                    .auth_pool
                    .iter()
                    .all(|entry| entry.email.is_empty()),
                "inherit pool rows must not carry emails"
            );
            assert!(
                reconstructed.pool_token_refresher.is_some(),
                "nested reconstruct must keep pool_token_refresher"
            );
            assert!(
                reconstructed.pool_event_observer.is_some(),
                "nested reconstruct must keep pool_event_observer"
            );
            assert!(
                reconstructed.pool_health_probe.is_some(),
                "nested reconstruct must keep pool_health_probe"
            );
            assert!(
                reconstructed.pool_headroom_order.is_some(),
                "nested reconstruct must keep pool_headroom_order"
            );
            assert!(
                reconstructed.pool_limited_wait_observer.is_some(),
                "nested reconstruct must keep pool_limited_wait_observer"
            );
        })
        .await;
}

/// Shell sampling attempt (`shell.turn.inference_start`) and retry
/// (`shell.turn.inference_retry`) logs include 1-based `pool_slot` and `slots`.
/// Never keys or emails. The turn loop emits `inference_start`; a Retrying
/// sampling event emits `inference_retry`.
#[test]
#[serial_test::serial]
fn shell_sampling_attempt_and_retry_logs_include_1_based_pool_slot() {
    use super::rate_limit_backoff_tests::{SessionKind, actor_under_test};
    use super::transient_retry_loop_tests::{on_session_stack, run_paused, sampler_surfaces_5xx};

    on_session_stack(|| {
        run_paused(|| async {
            let home = tempfile::TempDir::new().expect("temp grok home");
            let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
            let _thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
                home.path().join("unified.jsonl"),
            );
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

            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let (actor, _retries) =
                actor_under_test(&server, SessionKind::Main, sampler_surfaces_5xx(), false).await;
            // Drive the turn loop so `shell.turn.inference_start` is written even
            // when reconstruct still zeros the pool. Retrying is injected next so
            // `shell.turn.inference_retry` is written too. pool_slot asserts follow.
            let _ = tokio::time::timeout(
                Duration::from_secs(300),
                actor.process_conversation_turn_with_recovery(
                    "req-shell-pool-slot-logs",
                    None,
                    None,
                    None,
                    &mut length_salvage::LengthSalvage::new(None),
                    &mut Default::default(),
                ),
            )
            .await
            .expect("turn must finish within timeout");

            let req = RequestId::random();
            let (tx, _rx) = tokio::sync::oneshot::channel();
            actor.turn_stream_drained.lock().insert(
                req.clone(),
                crate::session::acp_session::StreamOwnership::with_waiter(Some(tx)),
            );
            actor
                .handle_sampling_event(SamplingEvent::Retrying {
                    request_id: req,
                    attempt: 1,
                    max_retries: 2,
                    kind: SamplingErrorKind::Api,
                    reason: "http 500".to_string(),
                    doom_loop_triggers: None,
                    doom_loop_aborted_at_chunk: None,
                })
                .await;

            let snapshot = xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default();
            let text = String::from_utf8_lossy(&snapshot);
            for secret in [
                USER_1,
                USER_2,
                SLOT_1_KEY,
                SLOT_2_KEY,
                &format!("{SLOT_1_KEY}-refresh"),
                &format!("{SLOT_2_KEY}-refresh"),
            ] {
                assert!(
                    !text.contains(secret),
                    "unified JSONL must not contain pool secrets: {secret}"
                );
            }

            let entries = unified_entries(&snapshot);
            let start = entries
                .iter()
                .find(|entry| entry_msg(entry).contains("shell.turn.inference_start"))
                .expect("unified_log shell.turn.inference_start");
            assert_1_based_pool_slot(start, "inference_start");
            assert_eq!(ctx_u64(start, "slots"), Some(2), "attempt log slots");
            assert_eq!(
                ctx_u64(start, "pool_slot"),
                Some(1),
                "attempt pool_slot is 1-based"
            );

            let retry = entries
                .iter()
                .find(|entry| entry_msg(entry).contains("shell.turn.inference_retry"))
                .expect("unified_log shell.turn.inference_retry");
            assert_1_based_pool_slot(retry, "inference_retry");
            assert_eq!(ctx_u64(retry, "slots"), Some(2), "retry log slots");
            assert_eq!(
                ctx_u64(retry, "pool_slot"),
                Some(1),
                "retry pool_slot is 1-based"
            );
        });
    });
}

/// Regression: when chat credentials and the live sampler both hold an
/// auth.json JWT (chat_holds_live_sampler_jwt == true) while pooled mode is
/// active, reconstruct_sampling_config must NOT overwrite the pool slot key
/// back to live_sampler_jwt and must NOT install InheritedSessionBearerResolver
/// over the pooled slot key.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn reconstruct_pooled_keeps_pool_slot_key_over_chat_live_sampler_jwt_and_omits_bearer_resolver()
 {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _disable_shared = EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1");
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_grok_base = EnvGuard::unset("GROK_API_BASE");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");
    let _no_openai_key = EnvGuard::unset("OPENAI_API_KEY");
    let _no_openai_base = EnvGuard::unset("OPENAI_BASE_URL");
    seed_two_pool_slots(home.path());

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let auth_json_jwt = "us1_stale_auth_json_jwt_not_in_pool";
            let mut seed =
                xai_grok_sampler::SamplerConfig::test_defaults("https://cli-chat-proxy.x.ai/v1");
            seed.api_key = Some(auth_json_jwt.into());
            let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
            let handle = xai_grok_sampler::SamplerActor::spawn(
                seed,
                xai_grok_sampler::RetryPolicy::default(),
                event_tx,
            );
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel();
            let (persistence_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let mut actor =
                create_test_actor(50_000, 100_000, 85, gateway_tx, persistence_tx).await;
            actor.chat_state_handle.update_sampling_config(
                xai_grok_sampling_types::SamplingConfig {
                    base_url: "https://cli-chat-proxy.x.ai/v1".into(),
                    model: "grok-4.6".into(),
                    context_window: std::num::NonZeroU64::new(256_000).unwrap(),
                    ..Default::default()
                },
            );
            actor
                .chat_state_handle
                .update_credentials(xai_chat_state::Credentials {
                    api_key: Some(auth_json_jwt.into()),
                    failover_api_keys: Vec::new(),
                    auth_type: xai_chat_state::AuthType::SessionToken,
                    ..Default::default()
                });
            actor.sampler_handle = handle;

            let reconstructed = actor.reconstruct_full_config().await;
            assert_eq!(reconstructed.auth_pool.len(), 2, "pool must have 2 slots");
            assert!(
                xai_grok_sampler::pool_failover::active_key_is_pool_slot(&reconstructed),
                "reconstruct in pooled mode must keep a pool slot key instead of overwriting with auth.json live_sampler_jwt; active={:?}",
                reconstructed.api_key
            );
            let (pool_slot, slots) = SessionActor::pooled_slot_log_fields(&reconstructed);
            assert_eq!(slots, 2);
            assert!(pool_slot.is_some(), "pool_slot must be 1-based Some, not None");
            assert!(
                reconstructed.bearer_resolver.is_none(),
                "pooled mode must not install InheritedSessionBearerResolver over pool slot api_key"
            );
        })
        .await;
}

/// Regression: a subagent spawned before the parent had a populated auth_pool
/// carries an empty InheritPoolSnapshot. Applying that empty snapshot during
/// reconstruct_sampling_config must NOT wipe auth_pool populated from disk.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn subagent_empty_inherit_pool_snapshot_does_not_wipe_reconstructed_auth_pool() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let _disable_shared = EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1");
    let _no_grok_key = EnvGuard::unset("GROK_API_KEY");
    let _no_grok_base = EnvGuard::unset("GROK_API_BASE");
    let _no_code_key = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _no_xai_key = EnvGuard::unset("XAI_API_KEY");
    let _no_openai_key = EnvGuard::unset("OPENAI_API_KEY");
    let _no_openai_base = EnvGuard::unset("OPENAI_BASE_URL");
    seed_two_pool_slots(home.path());

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut seed =
                xai_grok_sampler::SamplerConfig::test_defaults("https://cli-chat-proxy.x.ai/v1");
            seed.api_key = Some("us1_stale_subagent_seed".into());
            let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
            let handle = xai_grok_sampler::SamplerActor::spawn(
                seed,
                xai_grok_sampler::RetryPolicy::default(),
                event_tx,
            );
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel();
            let (persistence_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let mut actor =
                create_test_actor(50_000, 100_000, 85, gateway_tx, persistence_tx).await;
            actor.chat_state_handle.update_sampling_config(
                xai_grok_sampling_types::SamplingConfig {
                    base_url: "https://cli-chat-proxy.x.ai/v1".into(),
                    model: "grok-4.6".into(),
                    context_window: std::num::NonZeroU64::new(256_000).unwrap(),
                    ..Default::default()
                },
            );
            actor
                .chat_state_handle
                .update_credentials(xai_chat_state::Credentials {
                    api_key: Some("us1_stale_subagent_seed".into()),
                    failover_api_keys: Vec::new(),
                    auth_type: xai_chat_state::AuthType::SessionToken,
                    ..Default::default()
                });
            actor.startup_hints.is_subagent = true;
            actor.sampler_handle = handle;
            let reconstructed = actor.reconstruct_full_config().await;
            assert_eq!(
                reconstructed.auth_pool.len(),
                2,
                "empty InheritPoolSnapshot must not wipe auth_pool populated from disk"
            );
            assert!(
                xai_grok_sampler::pool_failover::active_key_is_pool_slot(&reconstructed),
                "subagent in pooled mode must use a pool slot key"
            );
        })
        .await;
}
