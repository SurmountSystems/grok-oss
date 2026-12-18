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

async fn actor_under_test(mock: &MockApi) -> Arc<SessionActor> {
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

    let actor = Arc::new(actor);
    {
        let drainer = actor.clone();
        let mut sampler_event_rx = sampler_event_rx;
        tokio::task::spawn_local(async move {
            while let Some(event) = sampler_event_rx.recv().await {
                drainer.handle_sampling_event(event).await;
            }
        });
    }
    actor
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
