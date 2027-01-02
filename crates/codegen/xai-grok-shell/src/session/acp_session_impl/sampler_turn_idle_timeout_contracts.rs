//! HB-14 Section 4 addendum: idle-timeout after partial streamed reasoning.
//!
//! Hunter live (`grok-oss 1.0.45`): attempt 2/5 on pool slot 4, then
//! `"Stopped after 5 retries (idle timeout after streamed output)"` with
//! zero post-stall failover. Cap stays [`xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT`]
//! (5). Silent mid-thinking idle stays retry-eligible and must hop.

use super::rate_limit_backoff_tests::{drain_gateway, drain_persistence};
use super::support::*;
use super::*;
use crate::extensions::notification::RetryState;
use agent_client_protocol::v1::schema as acp;
use std::path::Path;
use std::sync::Arc;
use xai_grok_login::{GrokAuth, SuperGrokPool};
use xai_grok_test_support::EnvGuard;

const SLOT_1_KEY: &str = "slot-1-key";
const SLOT_2_KEY: &str = "slot-2-key";
const SLOT_3_KEY: &str = "slot-3-key";
const SLOT_4_KEY: &str = "slot-4-key";
const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";
const USER_3: &str = "user3@example.com";
const USER_4: &str = "user4@example.com";
const SILENT_IDLE_POOL_HOP: &str = "shell.turn.silent_idle_pool_hop";
const HUNTER_HARDCODED_FIVE: &str = "Stopped after 5 retries (idle timeout after streamed output)";
const ATTEMPT_TWO_STOP: &str = "Stopped after 2 retries (idle timeout after streamed output)";

fn silent_idle_info() -> xai_grok_sampler::SamplingErrorInfo {
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: cap },
    )
}

fn error_blob(err: &acp::Error) -> String {
    format!("{err} {err:?}")
}

fn seed_four_pool_slots(home: &Path) {
    let pool = SuperGrokPool::open(home);
    for (key, user_id, email) in [
        (SLOT_1_KEY, "user-1", USER_1),
        (SLOT_2_KEY, "user-2", USER_2),
        (SLOT_3_KEY, "user-3", USER_3),
        (SLOT_4_KEY, "user-4", USER_4),
    ] {
        pool.add_account(
            &GrokAuth {
                key: key.into(),
                user_id: user_id.into(),
                email: Some(email.into()),
                refresh_token: Some(format!("{key}-refresh")),
                ..Default::default()
            },
            &[],
        )
        .unwrap_or_else(|err| panic!("seed SuperGrok pool {email}: {err}"));
    }
}

fn assert_four_healthy_slots(home: &Path) {
    let pool = SuperGrokPool::open(home);
    let slots = pool.load_slots().expect("load SuperGrok pool slots");
    assert_eq!(
        slots.len(),
        4,
        "fixture is four SuperGrok pool slots, got {slots:?}"
    );
    for slot in &slots {
        assert!(
            slot.reset_time.is_none(),
            "slot {} must be healthy before the idle timeout",
            slot.user_id
        );
    }
    pool.pick_failover(&[], jiff::Timestamp::now(), |_| std::time::Duration::ZERO)
        .expect("four healthy slots must not be all-slots-out");
}

fn snapshot_text() -> String {
    String::from_utf8_lossy(&xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default())
        .into_owned()
}

fn silent_idle_pool_hops(snapshot: &str) -> Vec<(u64, u64)> {
    snapshot
        .lines()
        .filter_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).ok()?;
            if value.get("msg").and_then(|msg| msg.as_str()) != Some(SILENT_IDLE_POOL_HOP) {
                return None;
            }
            let ctx = value.get("ctx")?;
            Some((
                ctx.get("from_slot")?.as_u64()?,
                ctx.get("to_slot")?.as_u64()?,
            ))
        })
        .collect()
}

fn seed_streamed_reasoning_at_attempt_two(actor: &SessionActor) {
    let mut cap = actor.streaming_turn_capture.lock();
    cap.begin_turn(Some("prompt-idle-timeout-attempt-two".to_string()), 1);
    cap.start_stream(0);
    cap.start_stream(1);
    cap.append(true, "partial streamed reasoning");
    assert_eq!(
        cap.attempt_count, 2,
        "live capture must show attempt 2 of the post-output cap"
    );
    assert!(
        !cap.reasoning_text.is_empty() || cap.reasoning_chunks > 0 || !cap.segments.is_empty(),
        "live capture must hold partial streamed reasoning"
    );
}

fn bind_four_slot_grok_home() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    xai_dirs::ThreadGrokHomeGuard,
    xai_grok_telemetry::unified_log::ThreadLogGuard,
    xai_grok_login::credentials_store::ThreadForceFileGuard,
    [EnvGuard; 7],
) {
    let home = tempfile::TempDir::new().expect("temp grok home");
    let log_dir = tempfile::TempDir::new().expect("temp unified log dir");
    let thread_home = xai_dirs::set_thread_grok_home_for_tests(home.path());
    let thread_log = xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(
        log_dir.path().join("unified.jsonl"),
    );
    let thread_file_store =
        xai_grok_login::credentials_store::force_file_backend_on_this_thread_for_tests();
    let env = [
        EnvGuard::set("GROK_DISABLE_SHARED_RATE_LIMIT", "1"),
        EnvGuard::unset("GROK_API_KEY"),
        EnvGuard::unset("GROK_API_BASE"),
        EnvGuard::unset("GROK_CODE_XAI_API_KEY"),
        EnvGuard::unset("XAI_API_KEY"),
        EnvGuard::unset("OPENAI_API_KEY"),
        EnvGuard::unset("OPENAI_BASE_URL"),
    ];
    seed_four_pool_slots(home.path());
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();
    (
        home,
        log_dir,
        thread_home,
        thread_log,
        thread_file_store,
        env,
    )
}

/// Reconstruct ranked overlay puts slot 1 in `api_key`. Hop identity is the
/// live sampler JWT (`live_api_key`), not reconstruct's pooled primary.
fn live_sampler_key(actor: &SessionActor) -> Option<String> {
    actor
        .sampler_handle
        .live_api_key()
        .filter(|key| !key.trim().is_empty())
}

fn pool_slot_of(config: &xai_grok_sampler::SamplerConfig, key: &str) -> Option<u64> {
    let active = key.trim();
    config
        .auth_pool
        .iter()
        .position(|entry| !active.is_empty() && entry.api_key.trim() == active)
        .map(|i| i as u64 + 1)
}

async fn l1_slot_four_actor() -> (
    Arc<SessionActor>,
    super::rate_limit_backoff_tests::CapturedRetries,
) {
    let retry_policy = xai_grok_sampler::RetryPolicy {
        max_retries: 0,
        rate_limit_retry_threshold: xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED,
        retry_only_before_output: false,
    };
    let sampling_cfg = xai_grok_sampler::SamplerConfig {
        model: "test".to_string(),
        api_key: Some(SLOT_4_KEY.into()),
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
    let captured = drain_gateway(gateway_rx);
    let (persistence_tx, persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    drain_persistence(persistence_rx);

    let mut actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;
    actor.sampler_handle = sampler_handle;
    actor.startup_hints.is_subagent = false;
    actor.transient_retry_enabled = true;
    let mut creds = actor.chat_state_handle.get_credentials().await;
    creds.api_key = Some(SLOT_4_KEY.into());
    actor.chat_state_handle.update_credentials(creds);
    actor.sampler_handle.set_api_key(Some(SLOT_4_KEY.into()));

    let actor = Arc::new(actor);
    let drainer = actor.clone();
    tokio::task::spawn_local(async move {
        let mut sampler_event_rx = sampler_event_rx;
        while let Some(event) = sampler_event_rx.recv().await {
            drainer.handle_sampling_event(event).await;
        }
    });
    (actor, captured)
}

fn failed_retry_blobs(captured: &super::rate_limit_backoff_tests::CapturedRetries) -> String {
    captured
        .lock()
        .expect("retry capture")
        .iter()
        .filter_map(|state| match state {
            RetryState::Failed { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn user_facing_stop_blob(
    result: &Result<SamplerFailureRecovery, acp::Error>,
    captured: &super::rate_limit_backoff_tests::CapturedRetries,
) -> String {
    let mut blob = failed_retry_blobs(captured);
    if let Err(err) = result {
        blob.push('\n');
        blob.push_str(&error_blob(err));
    }
    blob.push('\n');
    blob.push_str(&snapshot_text());
    blob
}

/// Hunter live: attempt 2/5 after partial streamed reasoning, then the
/// user-facing stop names hardcoded 5. Actual attempts used are 2.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn idle_timeout_after_streamed_reasoning_error_reports_actual_attempt_count_not_hardcoded_max()
 {
    assert_eq!(
        xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT,
        5,
        "post-output cap stays 5; do not invent a second event type"
    );
    assert_eq!(
        xai_grok_sampler::stream::SILENT_REASONING_IDLE,
        std::time::Duration::from_secs(180),
        "do not weaken GitHub #372 SILENT_REASONING_IDLE 180s"
    );

    let (home, _log_dir, _thread_home, _thread_log, _thread_file_store, _env) =
        bind_four_slot_grok_home();
    assert_four_healthy_slots(home.path());

    tokio::task::LocalSet::new()
        .run_until(async {
            let (actor, captured) = l1_slot_four_actor().await;
            seed_streamed_reasoning_at_attempt_two(&actor);

            let result = actor
                .handle_sampling_failure(
                    silent_idle_info(),
                    0,
                    transient_state(2, true),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            let blob = user_facing_stop_blob(&result, &captured);
            assert!(
                !blob.contains(HUNTER_HARDCODED_FIVE)
                    && !blob.to_ascii_lowercase().contains("stopped after 5 retries"),
                "user-facing idle-timeout stop at attempt 2 must not hardcode 5; live fail is `{HUNTER_HARDCODED_FIVE}`; got {blob}"
            );
            if result.is_err() {
                assert!(
                    blob.contains(ATTEMPT_TWO_STOP),
                    "when the turn stops after idle timeout at attempt 2 of the post-output cap, name 2 not 5; got {blob}"
                );
            }
        })
        .await;
}

/// Idle timeout after partial streamed reasoning at attempt 2/5 with another
/// healthy pool slot must hop and continue. Immediate abort with zero
/// post-stall failover is the fail. Consecutive hops must advance across
/// distinct healthy slots (not loop 1→2 because reconstruct starts at slot 1).
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn idle_timeout_after_streamed_reasoning_at_attempt_two_hops_another_healthy_pool_slot() {
    assert_eq!(
        xai_grok_sampler::stream::SILENT_REASONING_IDLE,
        std::time::Duration::from_secs(180),
        "do not weaken GitHub #372 SILENT_REASONING_IDLE 180s"
    );
    assert_eq!(xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT, 5);

    let (home, _log_dir, _thread_home, _thread_log, _thread_file_store, _env) =
        bind_four_slot_grok_home();
    assert_four_healthy_slots(home.path());

    tokio::task::LocalSet::new()
        .run_until(async {
            let (actor, captured) = l1_slot_four_actor().await;
            seed_streamed_reasoning_at_attempt_two(&actor);

            let before = actor.reconstruct_full_config().await;
            assert_eq!(
                before.auth_pool.len(),
                4,
                "reconstruct must keep the four-slot auth pool"
            );
            let live_before = live_sampler_key(&actor);
            assert_eq!(
                live_before.as_deref().map(str::trim),
                Some(SLOT_4_KEY),
                "live SuperGrok pool key starts on slot 4"
            );
            let slot_before = pool_slot_of(&before, SLOT_4_KEY);
            assert_eq!(slot_before, Some(4), "live key starts on pool slot 4");

            let first = actor
                .handle_sampling_failure(
                    silent_idle_info(),
                    0,
                    transient_state(2, true),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            match &first {
                Ok(SamplerFailureRecovery::RetryTransient { kind, .. }) => {
                    assert_eq!(*kind, xai_grok_sampler::SamplingErrorKind::IdleTimeout);
                }
                Ok(other) => panic!(
                    "idle timeout after partial streamed reasoning at attempt 2 must hop and RetryTransient, got {other:?}"
                ),
                Err(err) => {
                    let blob = user_facing_stop_blob(&first, &captured);
                    panic!(
                        "immediate abort with zero post-stall failover is the fail; Hunter live `{HUNTER_HARDCODED_FIVE}`; got {err:?} blob={blob}"
                    );
                }
            }

            let after_first = actor.reconstruct_full_config().await;
            let live_after_first = live_sampler_key(&actor);
            let slot_after_first = live_after_first
                .as_deref()
                .and_then(|key| pool_slot_of(&after_first, key));
            assert_ne!(
                live_after_first.as_deref().map(str::trim),
                Some(SLOT_4_KEY),
                "must hop off hung pool slot 4; still on {live_after_first:?} slot={slot_after_first:?}"
            );
            assert_ne!(
                slot_after_first,
                Some(4),
                "must hop to another healthy pool slot, still on slot {slot_after_first:?}"
            );

            let hops_after_first = silent_idle_pool_hops(&snapshot_text());
            assert!(
                !hops_after_first.is_empty(),
                "must emit {SILENT_IDLE_POOL_HOP} after streamed-reasoning idle at attempt 2; hops={hops_after_first:?}"
            );
            assert_eq!(
                hops_after_first[0].0, 4,
                "first hop must leave the hung live slot 4, not reconstruct-from-slot-1; hops={hops_after_first:?}"
            );
            assert_ne!(
                hops_after_first[0].0, hops_after_first[0].1,
                "hop must land on a different healthy slot; hops={hops_after_first:?}"
            );

            let second = actor
                .handle_sampling_failure(
                    silent_idle_info(),
                    0,
                    transient_state(2, true),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            match &second {
                Ok(SamplerFailureRecovery::RetryTransient { kind, .. }) => {
                    assert_eq!(*kind, xai_grok_sampler::SamplingErrorKind::IdleTimeout);
                }
                Ok(other) => panic!(
                    "consecutive idle-timeout hop at attempt 2 must still RetryTransient, got {other:?}"
                ),
                Err(err) => panic!(
                    "consecutive idle-timeout hop must not abort; got {err:?}"
                ),
            }

            let hops = silent_idle_pool_hops(&snapshot_text());
            assert!(
                hops.len() >= 2,
                "consecutive idle-timeout hops must advance across distinct healthy slots; hops={hops:?}"
            );
            assert_ne!(
                hops[0], hops[1],
                "must not loop 1→2 because reconstruct still starts at slot 1; hops={hops:?}"
            );
            assert_eq!(
                hops[0].1, hops[1].0,
                "second hop must start from the slot the first hop landed on; hops={hops:?}"
            );
            let after_second = actor.reconstruct_full_config().await;
            let live_after_second = live_sampler_key(&actor);
            let slot_after_second = live_after_second
                .as_deref()
                .and_then(|key| pool_slot_of(&after_second, key));
            assert_ne!(
                live_after_second.as_deref().map(str::trim),
                live_after_first.as_deref().map(str::trim),
                "consecutive hops must land on a third distinct healthy slot; first={live_after_first:?} second={live_after_second:?} hops={hops:?}"
            );
            assert_ne!(
                slot_after_second, slot_after_first,
                "consecutive hops must land on a third distinct healthy slot; first={slot_after_first:?} second={slot_after_second:?} hops={hops:?}"
            );
        })
        .await;
}
