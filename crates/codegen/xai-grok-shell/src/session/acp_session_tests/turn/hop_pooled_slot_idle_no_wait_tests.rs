//! HB-14: `hop_pooled_slot` must not hop 1→2 (or 2→1) while L1 is idle/thinking
//! with no limited wait and no all-slots-out condition. `observe_limited_wait`
//! errors must not be swallowed (`let _ =` / dropped Result).
//!
//! GitHub #372 still retries a silent mid-thinking idle (`RetryTransient`).
//! That retry is not a SuperGrok pool hop when every slot is healthy.

use super::super::rate_limit_backoff_tests::{drain_gateway, drain_persistence};
use super::super::support::*;
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use xai_grok_login::{GrokAuth, SuperGrokPool};
use xai_grok_test_support::EnvGuard;

const SLOT_1_KEY: &str = "slot-1-key";
const SLOT_2_KEY: &str = "slot-2-key";
const USER_1: &str = "user1@example.com";
const USER_2: &str = "user2@example.com";
const SILENT_IDLE_POOL_HOP: &str = "shell.turn.silent_idle_pool_hop";

fn silent_idle_info() -> xai_grok_sampler::SamplingErrorInfo {
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: cap },
    )
}

fn seed_two_pool_slots(home: &Path) {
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

/// Two SuperGrok slots, neither limited, so this is not all-slots-out.
fn assert_two_healthy_slots_no_limited_wait(home: &Path) {
    let pool = SuperGrokPool::open(home);
    let slots = pool.load_slots().expect("load SuperGrok pool slots");
    assert_eq!(
        slots.len(),
        2,
        "fixture is two SuperGrok pool slots, got {slots:?}"
    );
    for slot in &slots {
        assert!(
            slot.reset_time.is_none(),
            "slot {} must not already be limited; idle/thinking is not a limited wait",
            slot.user_id
        );
    }
    pool.pick_failover(&[], jiff::Timestamp::now(), |_| std::time::Duration::ZERO)
        .expect("two healthy slots must not be all-slots-out");
}

fn snapshot_text() -> String {
    String::from_utf8_lossy(&xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default())
        .into_owned()
}

/// 1-based `(from_slot, to_slot)` pairs from `shell.turn.silent_idle_pool_hop`.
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

fn observe_limited_wait_error_visible(snapshot: &str) -> bool {
    snapshot.lines().any(|line| {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            return false;
        };
        let lvl = value.get("lvl").and_then(|lvl| lvl.as_str());
        if lvl != Some("warn") && lvl != Some("error") {
            return false;
        }
        let msg = value.get("msg").and_then(|m| m.as_str()).unwrap_or("");
        let ctx = value
            .get("ctx")
            .map(ToString::to_string)
            .unwrap_or_default();
        let blob = format!("{msg} {ctx}").to_ascii_lowercase();
        blob.contains("observe_limited_wait")
            || blob.contains("limited wait")
            || (blob.contains("pool")
                && (blob.contains("i/o")
                    || blob.contains("permission")
                    || blob.contains("write")
                    || blob.contains("no pool accounts")))
    })
}

struct RestoreUnixMode {
    path: std::path::PathBuf,
    mode: u32,
}

impl Drop for RestoreUnixMode {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.mode));
    }
}

async fn l1_two_slot_actor() -> Arc<SessionActor> {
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
    actor
}

fn bind_two_slot_grok_home() -> (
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
    seed_two_pool_slots(home.path());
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

/// Idle/thinking with two healthy SuperGrok slots is not a limited wait and
/// not all-slots-out. `hop_pooled_slot` must not rotate 1→2. RetryTransient
/// for the silent idle may still run.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn hop_pooled_slot_must_not_rotate_while_idle_thinking_with_no_limited_wait() {
    let (home, _log_dir, _thread_home, _thread_log, _thread_file_store, _env) =
        bind_two_slot_grok_home();
    assert_two_healthy_slots_no_limited_wait(home.path());

    tokio::task::LocalSet::new()
        .run_until(async {
            let actor = l1_two_slot_actor().await;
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
                Ok(other) => panic!(
                    "silent idle may still RetryTransient without a pool hop, got {other:?}"
                ),
                Err(e) => panic!("attempt 1 silent idle must not be terminal: {e:?}"),
            }

            let after = actor.reconstruct_full_config().await;
            let (slot_after, slots_after) = SessionActor::pooled_slot_log_fields(&after);
            assert_eq!(slots_after, 2);
            assert_eq!(
                slot_after,
                Some(1),
                "must not hop 1→2 while idle/thinking with no limited wait; still on {slot_after:?}"
            );
            assert_eq!(
                after.api_key.as_deref().map(str::trim),
                Some(SLOT_1_KEY),
                "live SuperGrok pool key must stay on slot 1 when no slot is limited"
            );

            let hops = silent_idle_pool_hops(&snapshot_text());
            assert!(
                hops.is_empty(),
                "must not emit {SILENT_IDLE_POOL_HOP} without a limited wait or all-slots-out; hops={hops:?}"
            );
        })
        .await;
}

/// Repeated idle/thinking timeouts with no limited wait must not ping-pong
/// slot 1→2 and 2→1 (or repeat 1→2 because reconstruct still starts at slot 1).
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn hop_pooled_slot_must_not_loop_one_to_two_while_idle_thinking_with_no_limited_wait() {
    let (home, _log_dir, _thread_home, _thread_log, _thread_file_store, _env) =
        bind_two_slot_grok_home();
    assert_two_healthy_slots_no_limited_wait(home.path());

    tokio::task::LocalSet::new()
        .run_until(async {
            let actor = l1_two_slot_actor().await;
            let before = actor.reconstruct_full_config().await;
            let (slot_before, _) = SessionActor::pooled_slot_log_fields(&before);
            assert_eq!(slot_before, Some(1), "live key starts on pool slot 1");

            actor.hop_pooled_slot_after_idle_timeout().await;
            actor.hop_pooled_slot_after_idle_timeout().await;

            let hops = silent_idle_pool_hops(&snapshot_text());
            let ping_pong = hops
                .iter()
                .any(|(from, to)| matches!((*from, *to), (1, 2) | (2, 1)));
            assert!(
                !ping_pong && hops.is_empty(),
                "must not loop 1→2 or 2→1 while idle/thinking with no limited wait; hops={hops:?}"
            );

            let live = actor.sampler_handle.current_api_key().await;
            assert_eq!(
                live.as_deref().map(str::trim),
                Some(SLOT_1_KEY),
                "repeated idle hops must not move the live SuperGrok key off slot 1"
            );
        })
        .await;
}

/// When `observe_limited_wait` cannot write the SuperGrok pool file, that
/// `Result` must not be discarded. A successful-looking 1→2 hop with no error
/// log is the swallow.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn hop_pooled_slot_must_not_swallow_observe_limited_wait_errors() {
    let (home, _log_dir, _thread_home, _thread_log, _thread_file_store, _env) =
        bind_two_slot_grok_home();
    assert_two_healthy_slots_no_limited_wait(home.path());

    tokio::task::LocalSet::new()
        .run_until(async {
            let actor = l1_two_slot_actor().await;
            let before = actor.reconstruct_full_config().await;
            let (slot_before, _) = SessionActor::pooled_slot_log_fields(&before);
            assert_eq!(slot_before, Some(1), "live key starts on pool slot 1");

            let mode = std::fs::metadata(home.path())
                .expect("grok home metadata")
                .permissions()
                .mode();
            let _restore = RestoreUnixMode {
                path: home.path().to_path_buf(),
                mode,
            };
            std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o555))
                .expect("make grok home unwritable so observe_limited_wait cannot write");

            actor.hop_pooled_slot_after_idle_timeout().await;

            let snap = snapshot_text();
            let hops = silent_idle_pool_hops(&snap);
            let live = actor.sampler_handle.current_api_key().await;
            let hopped = !hops.is_empty()
                || live.as_deref().map(str::trim) == Some(SLOT_2_KEY);
            let error_visible = observe_limited_wait_error_visible(&snap);
            assert!(
                !hopped || error_visible,
                "observe_limited_wait errors must not be swallowed: a 1→2 hop without an error log discards the pool write Result; hopped={hopped} hops={hops:?} live={live:?} log={snap}"
            );
        })
        .await;
}
