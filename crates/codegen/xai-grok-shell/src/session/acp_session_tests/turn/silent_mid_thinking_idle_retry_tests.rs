//! GitHub #372: a silent mid-thinking idle is retry-eligible and hops pool slots.
//! Text-stream idle (3600s) is not this cap. Nested 500-only resubmit stays in
//! `nested_edit_plus_l2_thought_only_turn_does_not_wedge_tests`.

use super::super::rate_limit_backoff_tests::{drain_gateway, drain_persistence};
use super::super::support::*;
use super::*;
use std::sync::Arc;
use xai_grok_login::{GrokAuth, SuperGrokPool};
use xai_grok_test_support::EnvGuard;

const SLOT_1_KEY: &str = "slot-1-key";
const SLOT_2_KEY: &str = "slot-2-key";
const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";

fn silent_idle_info() -> xai_grok_sampler::SamplingErrorInfo {
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: cap },
    )
}

fn http_should_retry_false() -> xai_grok_sampler::SamplingErrorInfo {
    xai_grok_sampler::SamplingErrorInfo {
        kind: xai_grok_sampler::SamplingErrorKind::Http,
        message: "test sampling failure".to_string(),
        status_code: None,
        is_retryable: false,
        retry_after_secs: None,
        should_retry: Some(false),
        error_code: None,
        model_metadata: None,
        empty_response_context: None,
        doom_loop_triggers: None,
        doom_loop_aborted_at_chunk: None,
        credential: xai_grok_sampling_types::SentCredential::Unknown,
    }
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

/// Silent mid-thinking idle at `SILENT_REASONING_IDLE` is retry-eligible,
/// including when the sampler stamps `should_retry = false`. HTTP
/// `x-should-retry: false` still vetoes. 3600s text idle is not this cap.
#[tokio::test(flavor = "current_thread")]
async fn silent_mid_thinking_idle_is_retry_eligible() {
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    let mut info = silent_idle_info();
    assert!(
        super::silent_reasoning_idle_timeout(&info),
        "silent mid-thinking idle must match the sampler cap ({cap}s)"
    );
    assert_eq!(
        info.should_retry,
        Some(false),
        "sampler From stamps should_retry=false at the silent cap"
    );
    assert!(
        super::transient_retry_eligible(&info),
        "silent mid-thinking idle must be retry-eligible with sampler should_retry=false"
    );
    info.should_retry = None;
    assert!(
        super::silent_reasoning_idle_timeout(&info),
        "message parse must still match when should_retry is unset"
    );
    assert!(
        super::transient_retry_eligible(&info),
        "silent mid-thinking idle must stay retry-eligible without should_retry"
    );

    let hour = xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: 3600 },
    );
    assert!(
        !super::silent_reasoning_idle_timeout(&hour),
        "a 3600s text-stream idle is not the silent mid-thinking cap"
    );
    assert!(
        super::transient_retry_eligible(&hour),
        "3600s IdleTimeout without a silent-cap veto stays retry-eligible"
    );

    if cap != 900 {
        let nine_hundred = xai_grok_sampler::SamplingErrorInfo::from(
            &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: 900 },
        );
        assert!(
            !super::silent_reasoning_idle_timeout(&nine_hundred),
            "900s is not the live silent cap once sampler is {cap}s"
        );
    }

    assert!(
        !super::transient_retry_eligible(&http_should_retry_false()),
        "HTTP x-should-retry: false must still veto"
    );

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel();
            let (persistence_tx, _persistence_rx) = tokio::sync::mpsc::unbounded_channel();
            let actor =
                Arc::new(create_test_actor(50_000, 100_000, 85, gateway_tx, persistence_tx).await);
            let result = actor
                .handle_sampling_failure(
                    silent_idle_info(),
                    0,
                    transient_state(0, true),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            match result {
                Ok(SamplerFailureRecovery::RetryTransient { kind, status_code }) => {
                    assert_eq!(kind, xai_grok_sampler::SamplingErrorKind::IdleTimeout);
                    assert_eq!(status_code, None);
                }
                Ok(other) => panic!("expected RetryTransient, got {other:?}"),
                Err(e) => {
                    panic!("silent mid-thinking idle must retry within budget, not terminal: {e:?}")
                }
            }
        })
        .await;
}

/// After a silent idle RetryTransient, the live SuperGrok pool key must move
/// off the hung slot. Do not retry the same slot. Do not give up on attempt 1.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn silent_mid_thinking_retry_rotates_to_another_pool_slot() {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let _thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
        home.path().join("unified.jsonl"),
    );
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
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();

    tokio::task::LocalSet::new()
        .run_until(async {
            let retry_policy = xai_grok_sampler::RetryPolicy {
                max_retries: 0,
                rate_limit_retry_threshold: xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED,
                retry_only_before_output: false,
            };
            let sampling_cfg = xai_grok_sampler::SamplerConfig {
                model: "test".to_string(),
                api_key: Some(SLOT_1_KEY.into()),
                context_window: 256_000,
                max_retries: Some(0),
                rate_limit_retry_threshold: Some(xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED),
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
            actor.transient_retry_enabled = true;
            let mut creds = actor.chat_state_handle.get_credentials().await;
            creds.api_key = Some(SLOT_1_KEY.into());
            actor.chat_state_handle.update_credentials(creds);

            let actor = Arc::new(actor);
            let drainer = actor.clone();
            tokio::task::spawn_local(async move {
                let mut sampler_event_rx = sampler_event_rx;
                while let Some(event) = sampler_event_rx.recv().await {
                    drainer.handle_sampling_event(event).await;
                }
            });

            let before = actor.reconstruct_full_config().await;
            assert_eq!(
                before.auth_pool.len(),
                2,
                "reconstruct must keep the two-slot auth pool"
            );
            let (slot_before, slots_before) = SessionActor::pooled_slot_log_fields(&before);
            assert_eq!(slot_before, Some(1), "live key starts on pool slot 1");
            assert_eq!(slots_before, 2);

            let result = actor
                .handle_sampling_failure(
                    silent_idle_info(),
                    0,
                    transient_state(0, true),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            match result {
                Ok(SamplerFailureRecovery::RetryTransient { kind, .. }) => {
                    assert_eq!(kind, xai_grok_sampler::SamplingErrorKind::IdleTimeout);
                }
                Ok(other) => panic!("expected RetryTransient so the hop can run, got {other:?}"),
                Err(e) => panic!("attempt 1 silent idle must not be terminal: {e:?}"),
            }

            let after = actor.reconstruct_full_config().await;
            let (slot_after, slots_after) = SessionActor::pooled_slot_log_fields(&after);
            assert_eq!(
                slot_after,
                Some(2),
                "silent idle retry must rotate to another pool slot, still on {slot_after:?}"
            );
            assert_eq!(slots_after, 2);
            assert_eq!(
                after.api_key.as_deref().map(str::trim),
                Some(SLOT_2_KEY),
                "live SuperGrok pool key must leave the hung slot"
            );
            assert_ne!(
                after.api_key.as_deref().map(str::trim),
                Some(SLOT_1_KEY),
                "must not retry the same hung pool slot"
            );
        })
        .await;
}
