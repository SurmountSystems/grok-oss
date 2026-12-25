//! These tests run the real turn loop against a mock server that 401s unauthenticated requests and 200s a fresh bearer.
//! A fail-closed (credential-less) 401 must not consume `AuthRetrySchedule` budget.
//! That was the failure seen in the field: each sleep cycle burned one slot.
//! Credentialed 401s must still exhaust after `MAX_RETRIES`.

use super::support::*;
use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use xai_grok_login::{AuthManager, AuthMode, GrokAuth, GrokComConfig};
use xai_grok_test_support::{MockInferenceServer, MockModelEntry, ScriptedResponse};

/// The token the mock server accepts and the refresher mints on success.
const FRESH_TOKEN: &str = "refreshed-test-token";

/// Bearer on the first authenticated send. The mock server rejects it.
const REJECTED_LIVE_BEARER: &str = "rejected-live-bearer";

/// Bearer recovery stores after that 401. The mock server accepts it.
const RECOVERED_BEARER: &str = "recovered-next-bearer";

/// With `fail_pre_request`, mimics the post-wake sequence: `PreRequest` refreshes fail (the send
/// goes out fail-closed) while 401 recovery mints [`FRESH_TOKEN`] for `mint_ttl` — a TTL inside
/// the pre-request buffer (< 5 min) stays wire-valid yet keeps later prepares observable in `calls`.
struct WakeGapRefresher {
    calls: Arc<AtomicU32>,
    fail_pre_request: bool,
    mint_ttl: jiff::SignedDuration,
}

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for WakeGapRefresher {
    async fn refresh(
        &self,
        reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_pre_request && reason == xai_grok_login::refresh::RefreshReason::PreRequest {
            return xai_grok_login::refresh::RefreshOutcome::TransientFailure {
                message: "simulated post-wake network gap".to_string(),
                suspected_consumed_rt: None,
            };
        }
        xai_grok_login::refresh::RefreshOutcome::success(GrokAuth {
            key: FRESH_TOKEN.to_string(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-new".into()),
            expires_at: Some(jiff::Timestamp::now() + self.mint_ttl),
            ..GrokAuth::test_default()
        })
    }
}

/// Mints [`RECOVERED_BEARER`], a different key from the rejected live bearer.
struct MintRecoveredBearer {
    calls: Arc<AtomicU32>,
}

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for MintRecoveredBearer {
    async fn refresh(
        &self,
        _reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        xai_grok_login::refresh::RefreshOutcome::success(GrokAuth {
            key: RECOVERED_BEARER.to_string(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-recovered".into()),
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        })
    }
}

/// `(tempdir, manager)` with a hard-expired OIDC token, so the wire-valid resolver has nothing to stamp until the refresher succeeds.
/// The tempdir must outlive the manager (auth.json path).
fn expired_auth_manager(
    refresher: Arc<dyn xai_grok_login::refresh::TokenRefresher>,
) -> (tempfile::TempDir, Arc<AuthManager>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let am = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    am.hot_swap(GrokAuth {
        key: "initial-test-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    am.set_refresher(refresher);
    (dir, am)
}

/// Wire-valid OIDC bearer minted outside the fresh-mint window, so a 401 recovery
/// stores a new key instead of returning this one.
fn aged_rejected_auth_manager(
    refresher: Arc<dyn xai_grok_login::refresh::TokenRefresher>,
) -> (tempfile::TempDir, Arc<AuthManager>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let am = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    am.hot_swap(GrokAuth {
        key: REJECTED_LIVE_BEARER.into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
        create_time: jiff::Timestamp::now() - jiff::SignedDuration::from_mins(10),
        ..GrokAuth::test_default()
    });
    am.set_refresher(refresher);
    (dir, am)
}

/// `x.ai/session_notification` payloads the client was sent.
type XaiUpdates = Arc<parking_lot::Mutex<Vec<serde_json::Value>>>;

fn drain_gateway(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<xai_acp_lib::AcpClientMessage>,
) -> XaiUpdates {
    let captured = XaiUpdates::default();
    let sink = captured.clone();
    tokio::task::spawn_local(async move {
        while let Some(msg) = rx.recv().await {
            match msg {
                xai_acp_lib::AcpClientMessage::SessionNotification(args) => {
                    let _ = args.response_tx.send(Ok(()));
                }
                xai_acp_lib::AcpClientMessage::ExtNotification(args) => {
                    if let Ok(value) = serde_json::from_str(args.params.get()) {
                        sink.lock().push(value);
                    }
                }
                _ => {}
            }
        }
    });
    captured
}

/// `(error_type, message)` of the turn's terminal `retryState`, if the client was told about one.
fn terminal_failure(updates: &XaiUpdates) -> Option<(String, String)> {
    updates.lock().iter().find_map(|value| {
        let update = value.get("update")?;
        if update.get("sessionUpdate")? != "retry_state" || update.get("type")? != "failed" {
            return None;
        }
        Some((
            update.get("error_type")?.as_str()?.to_owned(),
            update.get("message")?.as_str()?.to_owned(),
        ))
    })
}

/// `(attempt, max_retries, reason)` of every `retryState` Retrying update the
/// client was sent, in order.
fn retrying_updates(updates: &XaiUpdates) -> Vec<(u32, u32, String)> {
    updates
        .lock()
        .iter()
        .filter_map(|value| {
            let update = value.get("update")?;
            if update.get("sessionUpdate")? != "retry_state" || update.get("type")? != "retrying" {
                return None;
            }
            Some((
                update.get("attempt")?.as_u64()? as u32,
                update.get("max_retries")?.as_u64()? as u32,
                update.get("reason")?.as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// Assert the full Retrying stream: attempts count 1..=`expected_len`, each carrying
/// `expected_max` and every reason needle (the retry-copy pin).
fn assert_retrying(
    updates: &XaiUpdates,
    expected_len: usize,
    expected_max: u32,
    reason_needles: &[&str],
) {
    let retrying = retrying_updates(updates);
    assert_eq!(
        retrying.len(),
        expected_len,
        "Retrying update count: {retrying:?}"
    );
    for (i, (attempt, max_retries, reason)) in retrying.iter().enumerate() {
        assert_eq!(
            *attempt,
            (i + 1) as u32,
            "attempts must count consecutively"
        );
        assert_eq!(
            *max_retries, expected_max,
            "every Retrying must carry this path's budget: {retrying:?}"
        );
        for needle in reason_needles {
            assert!(reason.contains(needle), "retry copy regressed: {reason}");
        }
    }
}

fn drain_persistence(mut rx: tokio::sync::mpsc::UnboundedReceiver<PersistenceMsg>) {
    tokio::task::spawn_local(async move {
        while let Some(msg) = rx.recv().await {
            if let PersistenceMsg::FlushAndAck { respond_to } = msg {
                let _ = respond_to.send(Ok(()));
            }
        }
    });
}

/// Shape options for [`session_token_actor`].
#[derive(Default)]
struct ActorShape {
    /// Shape the actor like a spawned subagent turn — the only shape that
    /// gets a 429 wait budget.
    is_subagent: bool,
    /// Budgeted workflow child (`task_output_token_budget` grant) — excluded from the park.
    task_output_budget: Option<u64>,
    /// Flip the `uncharged_401_park` kill switch off.
    park_disabled: bool,
}

/// Keeps this test's auth managers on the file credential store. The
/// keyring backend caches credentials process-wide by credential URL, and
/// every manager here uses the same default config, so two tests running at
/// once read each other's bearers: old_bearer_401_is_not_inside_the_new_bearer_exhaustion
/// next to authenticated_401s_still_exhaust_after_three_retries sent the
/// other test's token and stopped after one NEW send.
fn file_credentials() -> xai_grok_test_support::EnvGuard {
    xai_grok_test_support::EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1")
}

/// Actor wired for session-token auth against the mock server: a real sampler, the `cached_token` method, and the supplied auth manager.
/// `NotByok` model facts keep the session-token gate active against the loopback URL.
async fn session_token_actor(
    server: &MockInferenceServer,
    auth_manager: Arc<AuthManager>,
    shape: ActorShape,
) -> (Arc<SessionActor>, XaiUpdates) {
    let sampling_cfg = xai_grok_sampler::SamplerConfig {
        base_url: server.url(),
        model: "test".to_string(),
        api_backend: xai_grok_sampler::ApiBackend::Responses,
        context_window: 256_000,
        max_retries: Some(0),
        idle_timeout_secs: Some(30),
        ..Default::default()
    };
    let (sampler_event_tx, sampler_event_rx) =
        tokio::sync::mpsc::unbounded_channel::<xai_grok_sampler::SamplingEvent>();
    let sampler_handle = xai_grok_sampler::SamplerActor::spawn(
        sampling_cfg,
        xai_grok_sampler::RetryPolicy {
            max_retries: 0,
            ..Default::default()
        },
        sampler_event_tx,
    );

    let (gateway_tx, gateway_rx) = tokio::sync::mpsc::unbounded_channel();
    let xai_updates = drain_gateway(gateway_rx);
    let (persistence_tx, persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    drain_persistence(persistence_rx);

    let mut actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;
    // A session id of its own. Every test actor is "test-actor", and the paced
    // 429 path keeps its shared rate-limit store under
    // grok-paced-429/<pid>/<session id>/<generation>, so the Retry-After
    // cooldown that parked_429_wait_does_not_drive_refreshes records was read
    // by the next test in the same process: its parked turn then waited on
    // that wall-clock cooldown and never finished.
    static ACTOR_SEQ: AtomicU32 = AtomicU32::new(0);
    actor.session_info.id = acp::SessionId::new(format!(
        "test-actor-auth-retry-{}",
        ACTOR_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    actor.sampler_handle = sampler_handle;
    actor.auth_manager = Some(auth_manager);
    actor.auth_method_id = test_auth_method_id("cached_token");
    if shape.is_subagent {
        let mut hints = actor.startup_hints.clone();
        hints.is_subagent = true;
        actor.startup_hints = hints;
    }
    if shape.park_disabled {
        actor.uncharged_401_park_enabled = false;
    }
    if let Some(grant) = shape.task_output_budget {
        actor.tool_context.task_output_token_budget = Some(
            crate::tools::tool_context::TaskOutputTokenBudget::limited(grant),
        );
    }

    let mut cfg = actor
        .chat_state_handle
        .get_sampling_config()
        .await
        .expect("test actor has sampling config");
    cfg.base_url = server.url();
    cfg.api_backend = xai_grok_sampling_types::ApiBackend::Responses;
    cfg.model = "test".to_string();
    actor.chat_state_handle.update_sampling_config(cfg);
    let mut creds = actor.chat_state_handle.get_credentials().await;
    creds.api_key = None;
    creds.auth_type = xai_chat_state::AuthType::SessionToken;
    actor.chat_state_handle.update_credentials(creds);

    // Definite NotByok: the session-token gate must stay active against the loopback mock URL (an `Unknown` would demand a first-party host)
    actor
        .model_auth_memo
        .replace(Some(crate::session::acp_session::ModelAuthMemo {
            model_id: "test".to_string(),
            facts: crate::agent::config::ModelAuthFacts {
                byok: crate::agent::auth_method::ModelByok::NotByok,
                auth_scheme: Default::default(),
            },
            provider: None,
        }));

    actor
        .workspace_ops
        .bind_local_session(
            &actor.session_id_string(),
            actor.tool_context.cwd.as_path().to_path_buf(),
            actor.tool_context.hunk_tracker_handle.clone(),
            actor.agent.borrow().tool_bridge().toolset(),
            None,
        )
        .expect("bind_local_session");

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
    (actor, xai_updates)
}

async fn run_prompt(
    actor: &Arc<SessionActor>,
    prompt_id: &str,
) -> Result<crate::session::commands::PromptTurnOk, acp::Error> {
    run_prompt_with_cap(actor, prompt_id, 60).await
}

/// [`run_prompt`] with an explicit virtual-time cap: under `start_paused` virtual spend scales
/// with host load, so caps are anti-hang bounds only and never assert timing.
async fn await_with_hang_guard<F: std::future::Future>(cap_secs: u64, fut: F) -> F::Output {
    // Wall-clock hang guard that does not register a tokio virtual timer.
    // Under start_paused(true), tokio::time::timeout auto-advances past the
    // entire budget whenever the current-thread runtime parks on real
    // loopback TCP I/O under host load (issue #323).
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    let (expired_tx, expired_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        if cancel_rx
            .recv_timeout(Duration::from_secs(cap_secs))
            .is_err()
        {
            let _ = expired_tx.send(());
        }
    });
    tokio::pin!(fut);
    let out = tokio::select! {
        res = &mut fut => res,
        _ = expired_rx => panic!("turn must finish within {cap_secs}s wall-clock timeout"),
    };
    let _ = cancel_tx.send(());
    out
}

async fn run_prompt_with_cap(
    actor: &Arc<SessionActor>,
    prompt_id: &str,
    cap_secs: u64,
) -> Result<crate::session::commands::PromptTurnOk, acp::Error> {
    let prompt_blocks = vec![acp::ContentBlock::Text(acp::TextContent::new(
        "hello".to_string(),
    ))];
    await_with_hang_guard(
        cap_secs,
        actor.handle_prompt(
            prompt_id,
            prompt_blocks,
            PromptMode::Agent,
            None,
            None,
            None,
            None,
            true,
            /* send_now */ false,
            None,
            None,
            None,
            false,
        ),
    )
    .await
}

/// The turn future needs a session-sized stack (spawn.rs: 8 MiB); default test stacks overflow.
fn on_session_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(test)
        .expect("spawn test thread")
        .join()
        .expect("test thread panicked");
}

fn run_current_thread<F: std::future::Future>(paused: bool, fut: impl FnOnce() -> F) {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder.enable_all();
    if paused {
        builder.start_paused(true);
    }
    let rt = builder.build().expect("test runtime");
    let local = tokio::task::LocalSet::new();
    rt.block_on(local.run_until(async move {
        fut().await;
    }));
}

/// The wake sequence: the resolver has nothing wire-valid, so the send goes out with no `Authorization` header and the server 401s it.
/// Recovery lands a fresh token; the turn must survive and resubmit with the fresh bearer.
#[test]
#[serial_test::serial]
fn fail_closed_401_is_uncharged_and_turn_survives() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_current_thread(false, || async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");

            let calls = Arc::new(AtomicU32::new(0));
            // Pre-send refreshes fail like a post-wake network gap, so the first send goes out fail-closed; the 401-recovery refresh succeeds
            let refresher = Arc::new(WakeGapRefresher {
                calls: calls.clone(),
                fail_pre_request: true,
                mint_ttl: jiff::SignedDuration::from_hours(1),
            });
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt(&actor, "auth-retry-budget-fail-closed").await;
            assert!(
                outcome.is_ok(),
                "fail-closed 401 must not fail the turn: {outcome:?}"
            );

            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .collect();
            assert!(
                inference.len() >= 2,
                "expected the fail-closed send plus the resubmit; got {}",
                inference.len()
            );
            let Some(first) = inference.first() else {
                panic!("expected inference requests: {inference:?}");
            };
            assert_eq!(
                first.authorization, None,
                "first send must carry no Authorization header"
            );
            assert_eq!(
                inference.last().unwrap().authorization.as_deref(),
                Some(&format!("Bearer {FRESH_TOKEN}") as &str),
                "resubmit must carry the freshly refreshed bearer"
            );
            assert!(
                calls.load(Ordering::SeqCst) >= 2,
                "both the failing pre-flight and the recovery refresh must run"
            );
            // The named invariant: the fail-closed 401 rode the uncharged budget, not a charged slot.
            assert_retrying(
                &updates,
                1,
                AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS,
                &["carried no credential"],
            );
        });
    });
}

/// Rule: kill switch off, a recovered fail-closed 401 resubmits un-parked (no
/// prepare/preflight skips) — full pre-park behavior on rollback.
#[tokio::test(flavor = "current_thread")]
#[serial_test::serial]
async fn park_disabled_recovered_401_still_resubmits() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");
            let calls = Arc::new(AtomicU32::new(0));
            // The minted TTL sits inside the pre-request buffer: wire-valid for the
            // resubmit, yet every refresh-driving prepare stays observable in `calls`.
            let refresher = Arc::new(WakeGapRefresher {
                calls: calls.clone(),
                fail_pre_request: true,
                mint_ttl: jiff::SignedDuration::from_mins(4),
            });
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(
                &server,
                am,
                ActorShape {
                    park_disabled: true,
                    ..Default::default()
                },
            )
            .await;

            let outcome = run_prompt(&actor, "park-disabled-recovered").await;
            assert!(
                outcome.is_ok(),
                "flag off must not break recovered fail-closed 401s: {outcome:?}"
            );
            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .collect();
            assert_eq!(
                inference
                    .last()
                    .expect("at least one send")
                    .authorization
                    .as_deref(),
                Some(&format!("Bearer {FRESH_TOKEN}") as &str),
                "resubmit must carry the recovered bearer"
            );
            assert!(
                terminal_failure(&updates).is_none(),
                "a surviving turn must not report a terminal retryState"
            );
            // Mirror of the flag-on `== 4` pin, exact by design: dropping the
            // kill-switch conjunct from `turn_parked` shows up as missing calls.
            assert_eq!(
                calls.load(Ordering::SeqCst),
                10,
                "flag off must restore every pre-park refresh attempt"
            );
        })
        .await;
}

/// Real credential rejections must still terminate: the escalating budget exhausts after `MAX_RETRIES` when every request carries a rejected bearer.
/// The failure names authenticated rejections, not a generic budget message.
/// `start_paused` auto-advances the backoff ladder.
#[test]
#[serial_test::serial]
fn authenticated_401s_still_exhaust_after_three_retries() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_current_thread(true, || async {
            // The server only accepts a token the refresher never mints, so every authenticated send is rejected
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(WakeGapRefresher {
                calls: Arc::new(AtomicU32::new(0)),
                fail_pre_request: false,
                mint_ttl: jiff::SignedDuration::from_hours(1),
            });
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt_with_cap(&actor, "auth-retry-budget-exhaust", 86_400).await;
            let err = outcome.expect_err("authenticated 401s must exhaust and fail the turn");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            assert!(
                rendered.contains("authenticated inference requests were still rejected"),
                "exhaustion must name authenticated rejections, got: {rendered}"
            );

            let authenticated = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .filter(|r| r.authorization.as_deref() == Some(&format!("Bearer {FRESH_TOKEN}")))
                .count();
            assert_eq!(
                authenticated,
                (AuthRetrySchedule::MAX_RETRIES + 1) as usize,
                "initial send plus MAX_RETRIES resubmits, all authenticated"
            );

            // The budget is the one terminal path outside `handle_sampling_failure`, and it used to return its error with no notification
            // That left the pager with no re-auth prompt and no turn-failed block for a turn that died on 401s
            let (error_type, message) = terminal_failure(&updates)
                .expect("an exhausted turn must report a terminal retryState");
            assert_eq!(
                error_type, "auth",
                "the client keys its re-auth prompt off this: {message}"
            );
            assert!(
                message.contains("authenticated inference requests were still rejected"),
                "the notification must carry the same story as the error: {message}"
            );
            // Inverse of the runaway test's leak guard: "attempt 2/50" here is the bug.
            assert_retrying(
                &updates,
                AuthRetrySchedule::MAX_RETRIES as usize,
                AuthRetrySchedule::MAX_RETRIES,
                &["Re-authenticated after 401"],
            );
        });
    });
}

/// The exhaust sentence prints the rejection count as `MAX_RETRIES + 1` and the retry cap as the `MAX_RETRIES` constant.
/// Those two digits are format arguments in the failure text.
/// They are not the HTTP send count and not the Retrying update fields.
#[test]
#[serial_test::serial]
fn exhaust_sentence_prints_rejection_count_and_retry_cap() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_current_thread(true, || async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(WakeGapRefresher {
                calls: Arc::new(AtomicU32::new(0)),
                fail_pre_request: false,
                mint_ttl: jiff::SignedDuration::from_hours(1),
            });
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt_with_cap(&actor, "auth-retry-printed-counts", 86_400).await;
            let err = outcome.expect_err("the printed exhaust sentence is on the failed turn");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            let painted = terminal_failure(&updates)
                .map(|(_, message)| message)
                .unwrap_or_default();

            let rejection_count = AuthRetrySchedule::MAX_RETRIES + 1;
            let retry_cap = AuthRetrySchedule::MAX_RETRIES;
            let printed_rejections = format!(
                "{rejection_count} authenticated inference requests were still rejected (401)"
            );
            let printed_cap = format!("giving up after {retry_cap} retries");
            assert!(
                rendered.contains(&printed_rejections),
                "the error must print the rejection count as MAX_RETRIES + 1, got: {rendered}"
            );
            assert!(
                rendered.contains(&printed_cap),
                "the error must print the retry cap as the MAX_RETRIES constant, got: {rendered}"
            );
            assert!(
                painted.contains(&printed_rejections),
                "the terminal notification must print the rejection count as MAX_RETRIES + 1, got: {painted}"
            );
            assert!(
                painted.contains(&printed_cap),
                "the terminal notification must print the retry cap as the MAX_RETRIES constant, got: {painted}"
            );
        });
    });
}

/// A non-nested 401 on bearer OLD, then recovery stores bearer NEW.
/// The next request must send NEW, and the turn must not exhaust.
#[test]
#[serial_test::serial]
fn recovered_bearer_is_what_the_next_send_uses() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_current_thread(true, || async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                RECOVERED_BEARER,
            )
            .await
            .expect("mock inference server");

            let calls = Arc::new(AtomicU32::new(0));
            let refresher = Arc::new(MintRecoveredBearer {
                calls: calls.clone(),
            });
            let (_dir, am) = aged_rejected_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt_with_cap(&actor, "recovered-bearer-next-send", 86_400).await;
            assert!(
                outcome.is_ok(),
                "recovery must finish the turn on the new bearer: {outcome:?}"
            );

            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .collect();
            assert!(
                inference.len() >= 2,
                "expected the rejected send plus the recovered send; got {}",
                inference.len()
            );
            assert_eq!(
                inference
                    .first()
                    .expect("first send")
                    .authorization
                    .as_deref(),
                Some(&format!("Bearer {REJECTED_LIVE_BEARER}") as &str),
                "first authenticated send must use the bearer the server rejects"
            );
            assert_eq!(
                inference
                    .get(1)
                    .expect("second send")
                    .authorization
                    .as_deref(),
                Some(&format!("Bearer {RECOVERED_BEARER}") as &str),
                "the next send must use the bearer recovery stored"
            );
            assert!(
                calls.load(Ordering::SeqCst) >= 1,
                "recovery must mint the new bearer instead of resending the rejected one"
            );

            let rendered = format!("{outcome:?}");
            let painted = updates
                .lock()
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !rendered.contains("authenticated inference requests were still rejected"),
                "a turn that sent the recovered bearer must not exhaust: {rendered}"
            );
            assert!(
                !rendered.contains("giving up after"),
                "a turn that sent the recovered bearer must not give up: {rendered}"
            );
            assert!(
                !painted.contains("authenticated inference requests were still rejected"),
                "notifications must not exhaust after the recovered bearer: {painted}"
            );
            assert!(
                !painted.contains("giving up after"),
                "notifications must not give up after the recovered bearer: {painted}"
            );
        });
    });
}

/// One 401 of bearer OLD, then recovery stores bearer NEW, and the server keeps 401ing NEW.
/// The give-up sentence may still appear, but only after NEW itself has been rejected
/// `MAX_RETRIES + 1` times. OLD must not sit inside that four.
#[test]
#[serial_test::serial]
fn old_bearer_401_is_not_inside_the_new_bearer_exhaustion() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_current_thread(true, || async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(MintRecoveredBearer {
                calls: Arc::new(AtomicU32::new(0)),
            });
            let (_dir, am) = aged_rejected_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt_with_cap(&actor, "old-401-does-not-burn-new", 86_400).await;
            let err = outcome.expect_err("NEW must still exhaust once its own budget is spent");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            let painted = terminal_failure(&updates)
                .map(|(_, message)| message)
                .unwrap_or_default();

            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|request| request.path.contains("/responses"))
                .collect();
            let old_sends = inference
                .iter()
                .filter(|request| {
                    request.authorization.as_deref()
                        == Some(&format!("Bearer {REJECTED_LIVE_BEARER}") as &str)
                })
                .count();
            let new_sends = inference
                .iter()
                .filter(|request| {
                    request.authorization.as_deref()
                        == Some(&format!("Bearer {RECOVERED_BEARER}") as &str)
                })
                .count();
            assert_eq!(
                old_sends,
                1,
                "the rejected bearer is sent once, before recovery stores the new one; \
                 got {old_sends} old and {new_sends} new among {}",
                inference.len()
            );
            assert_eq!(
                new_sends,
                (AuthRetrySchedule::MAX_RETRIES + 1) as usize,
                "NEW must be rejected MAX_RETRIES + 1 times. Counting the OLD 401 inside \
                 that four would stop after fewer NEW sends. got {new_sends}"
            );

            let rejection_count = AuthRetrySchedule::MAX_RETRIES + 1;
            let retry_cap = AuthRetrySchedule::MAX_RETRIES;
            let printed_rejections = format!(
                "{rejection_count} authenticated inference requests were still rejected (401)"
            );
            let printed_cap = format!("giving up after {retry_cap} retries");
            assert!(
                rendered.contains(&printed_rejections),
                "give-up must name NEW's own rejection count, got: {rendered}"
            );
            assert!(
                rendered.contains(&printed_cap),
                "give-up must keep the retry cap, got: {rendered}"
            );
            assert!(
                painted.contains(&printed_rejections),
                "the terminal notification must name the same rejection count, got: {painted}"
            );
            assert!(
                painted.contains(&printed_cap),
                "the terminal notification must keep the retry cap, got: {painted}"
            );
        });
    });
}

/// Refresh-outage refresher: every refresh fails transiently, counting `ServerRejected` and
/// `PreRequest` attempts so tests pin that parked cycles dispatch neither. Recovery arrives
/// out-of-band (hot_swap + notify), the way production recovers.
#[derive(Default)]
struct DeferredRefreshNeverLands {
    server_rejected_calls: Arc<AtomicU32>,
    pre_request_calls: Arc<AtomicU32>,
}

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for DeferredRefreshNeverLands {
    async fn refresh(
        &self,
        reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        match reason {
            xai_grok_login::refresh::RefreshReason::ServerRejected => {
                self.server_rejected_calls.fetch_add(1, Ordering::SeqCst);
            }
            xai_grok_login::refresh::RefreshReason::PreRequest => {
                self.pre_request_calls.fetch_add(1, Ordering::SeqCst);
            }
        }
        xai_grok_login::refresh::RefreshOutcome::TransientFailure {
            message: "refresh deferred: system sleep imminent".to_string(),
            suspected_consumed_rt: None,
        }
    }
}

/// Rule, end to end: a credential-less 401 with transiently-failing recovery parks and the
/// turn completes once a refresh lands. Deliberate exclusions (budgeted children,
/// compact-path 401s) stay terminal.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn deferred_recovery_credential_less_401_parks_and_survives() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let server_rejected_calls = refresher.server_rejected_calls.clone();
            let pre_request_calls = refresher.pre_request_calls.clone();
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            // Out-of-band driver: 30 virtual seconds in, a token lands and the notify fires.
            let waker = actor.auth_manager.clone().expect("actor has auth manager");
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                waker.hot_swap(GrokAuth {
                    key: FRESH_TOKEN.to_string(),
                    auth_mode: AuthMode::Oidc,
                    refresh_token: Some("rt-new".into()),
                    expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                    ..GrokAuth::test_default()
                });
                waker.refresh_notifier().notify_waiters();
            });

            let outcome = run_prompt_with_cap(&actor, "deferred-recovery-parks", 86_400).await;
            assert!(
                outcome.is_ok(),
                "credential-less 401 with deferred recovery must park and survive: {outcome:?}"
            );

            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .collect();
            // Send 1: credential-less, 401, one recovery dispatch fails → park.
            // Middle sends: parked resubmits, still credential-less, paced by the escalating schedule, no further dispatch.
            // Final send: authenticated once the out-of-band token lands.
            assert!(
                inference.len() >= 3,
                "expected credential-less send, parked resubmit(s), and an \
                 authenticated resubmit; got {}",
                inference.len()
            );
            let Some((_, prefix)) = inference.split_last() else {
                panic!("expected inference requests: {inference:?}");
            };
            for (i, req) in prefix.iter().enumerate() {
                assert_eq!(
                    req.authorization, None,
                    "send {i} precedes the token landing and must carry no \
                     Authorization header"
                );
            }
            assert_eq!(
                inference.last().unwrap().authorization.as_deref(),
                Some(&format!("Bearer {FRESH_TOKEN}") as &str),
                "final resubmit must carry the freshly landed bearer"
            );
            assert_eq!(
                server_rejected_calls.load(Ordering::SeqCst),
                2,
                "exactly one recovery dispatch (two attempts) — parked cycles \
                 must not dispatch"
            );
            // Exact by design: every preflight belongs to the pre-park iteration; a
            // regression letting parked cycles refresh shows up as extra dispatches.
            assert_eq!(
                pre_request_calls.load(Ordering::SeqCst),
                4,
                "parked cycles must not drive preflight refreshes"
            );
            assert!(
                terminal_failure(&updates).is_none(),
                "a surviving turn must not report a terminal retryState"
            );
            // Uncharged iterations must report the uncharged budget, not the charged one.
            assert_retrying(
                &updates,
                inference.len() - 1,
                AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS,
                &["Re-authenticating after 401", "carried no credential"],
            );
        })
        .await;
}

/// Rule: budgeted workflow children are excluded from the park — the output-budget gate
/// fails the turn closed before the auth arms run.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn budgeted_workflow_child_credential_less_401_stays_terminal() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let server_rejected_calls = refresher.server_rejected_calls.clone();
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, _updates) = session_token_actor(
                &server,
                am,
                ActorShape {
                    task_output_budget: Some(100_000),
                    ..Default::default()
                },
            )
            .await;

            let outcome = run_prompt_with_cap(&actor, "budgeted-child-terminal", 86_400).await;
            let err = outcome.expect_err("a budgeted child's credential-less 401 must be terminal");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            assert!(
                rendered.contains("budgeted workflow child model request failed"),
                "failure must classify via the output-budget gate, got: {rendered}"
            );

            let inference: Vec<_> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .collect();
            assert_eq!(
                inference.len(),
                1,
                "budgeted children fail on the first 401: no parked resubmits"
            );
            assert_eq!(
                server_rejected_calls.load(Ordering::SeqCst),
                0,
                "the output-budget gate runs before any recovery dispatch"
            );
        })
        .await;
}

/// Rule: a transient Api 5xx mid-park proves nothing about the credential — the next
/// credential-less 401 re-parks without a fresh recovery dispatch.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn api_5xx_during_park_does_not_unpark_or_redispatch() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");
            // Scripts outrank the auth gate, so rungs are positional: send 1 parks (401), the first parked resubmit burns an edge-502 streak (every sampler-internal retry must 5xx for the.
            // Api error to surface), and later sends fall back to the gate.
            server.enqueue_response(
                "/v1/responses",
                ScriptedResponse::json(401, serde_json::json!({ "error": "missing API key" })),
            );
            for _ in 0..4 {
                server.enqueue_response(
                    "/v1/responses",
                    ScriptedResponse::json(502, serde_json::json!({ "error": "bad gateway" })),
                );
            }

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let server_rejected_calls = refresher.server_rejected_calls.clone();
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let waker = actor.auth_manager.clone().expect("actor has auth manager");
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                waker.hot_swap(GrokAuth {
                    key: FRESH_TOKEN.to_string(),
                    auth_mode: AuthMode::Oidc,
                    refresh_token: Some("rt-new".into()),
                    expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                    ..GrokAuth::test_default()
                });
                waker.refresh_notifier().notify_waiters();
            });

            let outcome = run_prompt_with_cap(&actor, "park-survives-5xx", 86_400).await;
            assert!(
                outcome.is_ok(),
                "the park must ride out an interleaved 5xx: {outcome:?}"
            );
            assert_eq!(
                server_rejected_calls.load(Ordering::SeqCst),
                2,
                "the 5xx must not un-park the turn: only the pre-park recovery \
                 dispatch (two attempts) may run"
            );
            assert!(
                terminal_failure(&updates).is_none(),
                "a surviving turn must not report a terminal retryState"
            );
        })
        .await;
}

/// Rule: a parked resubmit's 429 waits never re-prepare — the mid-wait
/// re-prepare is park-gated, else each wait drives one refresh through the
/// shared budget. Subagent-shaped: only subagent turns get a wait budget.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn parked_429_wait_does_not_drive_refreshes() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            // One 429 rung, then the default 200: exactly one paced wait.
            server.enqueue_response(
                "/v1/responses",
                ScriptedResponse::json(429, serde_json::json!({ "error": "rate limited" })),
            );

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let pre_request_calls = refresher.pre_request_calls.clone();
            let server_rejected_calls = refresher.server_rejected_calls.clone();
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, _updates) = session_token_actor(
                &server,
                am,
                ActorShape {
                    is_subagent: true,
                    ..Default::default()
                },
            )
            .await;

            let request = super::rate_limit_backoff_tests::conversation_request(&actor).await;
            let mut budget = actor.rate_limit_wait_budget(None);
            let outcome = tokio::time::timeout(
                Duration::from_secs(300),
                actor.run_turn_via_sampler(
                    request,
                    &mut budget,
                    transient_state(0, true),
                    false,
                    TurnParkState::Parked,
                ),
            )
            .await
            .expect("turn must finish within timeout");
            assert!(
                matches!(outcome, Ok(SamplerTurnOutcome::Response(..))),
                "the parked resubmit must recover after the paced wait"
            );
            assert_eq!(budget.attempts_used(), 1, "the pacer must own the 429 wait");
            // The expired token makes every prepare observable: a re-prepare
            // during the wait would dispatch at least one preflight refresh.
            assert_eq!(
                pre_request_calls.load(Ordering::SeqCst),
                0,
                "a parked iteration's 429 waits must not drive preflight refreshes"
            );
            assert_eq!(
                server_rejected_calls.load(Ordering::SeqCst),
                0,
                "no recovery dispatch may run inside the rate-limit wait loop"
            );
        })
        .await;
}

/// Rule: two-pass prefire must not re-arm while parked — pass-1 drives auth, and each
/// spawn costs an extra credential-less send the runaway guard never counts.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn parked_turn_does_not_respawn_two_pass_prefire() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, _updates) = session_token_actor(&server, am, ActorShape::default()).await;

            // Two-pass on, usage in the prefire band: 77% of 100k vs the 85%
            // threshold (the band opens at threshold − 10).
            {
                let mut agent_slot = actor.agent.borrow_mut();
                let agent = &*agent_slot;
                let mut policy = agent.compaction_policy().clone();
                policy.two_pass_enabled = true;
                *agent_slot = xai_grok_agent::Agent::new(
                    agent.definition().clone(),
                    agent.prompt_context().clone(),
                    agent.system_prompt().to_string(),
                    std::sync::Arc::clone(agent.tool_bridge()),
                    agent.reminder_policy().clone(),
                    policy,
                    vec![],
                    false,
                );
            }
            let mut cfg = actor
                .chat_state_handle
                .get_sampling_config()
                .await
                .expect("test actor has sampling config");
            cfg.context_window = std::num::NonZeroU64::new(100_000).expect("non-zero");
            actor.chat_state_handle.update_sampling_config(cfg);
            // ≥4 items so pass-1 survives its too-small check and reaches the auth-driving stage.
            use xai_grok_sampling_types::ConversationItem;
            actor.chat_state_handle.replace_conversation(vec![
                ConversationItem::system("you are a coding agent"),
                ConversationItem::user("q1"),
                ConversationItem::assistant("a1"),
                ConversationItem::user("q2"),
                ConversationItem::assistant("a2"),
            ]);
            actor.chat_state_handle.record_token_usage(77_000);

            let waker = actor.auth_manager.clone().expect("actor has auth manager");
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                waker.hot_swap(GrokAuth {
                    key: FRESH_TOKEN.to_string(),
                    auth_mode: AuthMode::Oidc,
                    refresh_token: Some("rt-new".into()),
                    expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                    ..GrokAuth::test_default()
                });
                waker.refresh_notifier().notify_waiters();
            });

            let outcome = run_prompt_with_cap(&actor, "parked-prefire", 86_400).await;
            assert!(outcome.is_ok(), "parked turn must survive: {outcome:?}");

            // Pass-1 sends: /responses requests without the foreground turn header.
            let pass1_sends = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .filter(|r| r.header("x-grok-turn-idx").is_none())
                .count();
            assert_eq!(
                pass1_sends, 1,
                "parked cycles must not re-spawn prefire pass-1"
            );
        })
        .await;
}

/// Rule: parked turns must not fire the pre-sampling auto-compact — the
/// credential-less compact 401s into `surface_compact_auth_failure` and aborts
/// the very turn the park is keeping alive.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn parked_turn_past_compact_threshold_does_not_auto_compact() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                FRESH_TOKEN,
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(DeferredRefreshNeverLands::default());
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            // 100k window, 85% threshold (create_test_actor): the seeded 90k
            // usage puts every check past the auto-compact trigger.
            let mut cfg = actor
                .chat_state_handle
                .get_sampling_config()
                .await
                .expect("test actor has sampling config");
            cfg.context_window = std::num::NonZeroU64::new(100_000).expect("non-zero");
            actor.chat_state_handle.update_sampling_config(cfg);
            // Enough items that a leaked compact would really sample instead of
            // short-circuiting on a too-small conversation.
            use xai_grok_sampling_types::ConversationItem;
            actor.chat_state_handle.replace_conversation(vec![
                ConversationItem::system("you are a coding agent"),
                ConversationItem::user("q1"),
                ConversationItem::assistant("a1"),
                ConversationItem::user("q2"),
                ConversationItem::assistant("a2"),
            ]);

            // Usage crosses the threshold only after the first iteration's compact check (which runs un-parked at t=0): the first parked resubmit is paced ≥1s out, so a 500ms seed lands between the park and every parked.
            let usage_seeder = actor.chat_state_handle.clone();
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                usage_seeder.record_token_usage(90_000);
            });

            // Out-of-band recovery, 30 virtual seconds in.
            let waker = actor.auth_manager.clone().expect("actor has auth manager");
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                waker.hot_swap(GrokAuth {
                    key: FRESH_TOKEN.to_string(),
                    auth_mode: AuthMode::Oidc,
                    refresh_token: Some("rt-new".into()),
                    expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                    ..GrokAuth::test_default()
                });
                waker.refresh_notifier().notify_waiters();
            });

            let outcome = run_prompt_with_cap(&actor, "parked-no-auto-compact", 86_400).await;
            assert!(
                outcome.is_ok(),
                "a parked turn past the compact threshold must stay parked and \
                 survive: {outcome:?}"
            );
            assert!(
                terminal_failure(&updates).is_none(),
                "a surviving turn must not report a terminal retryState"
            );
            // Compact sends are the only /responses requests without the
            // foreground turn header (two-pass prefire stays off here).
            let compact_sends = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .filter(|r| r.header("x-grok-turn-idx").is_none())
                .count();
            assert_eq!(
                compact_sends, 0,
                "parked iterations must not send a credential-less compact"
            );
        })
        .await;
}

/// Fails transiently until `recovers` flips, then mints [`FRESH_TOKEN`]; counts
/// `ServerRejected` dispatches throughout.
#[derive(Default)]
struct DeferredThenRecovers {
    server_rejected_calls: Arc<AtomicU32>,
    recovers: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for DeferredThenRecovers {
    async fn refresh(
        &self,
        reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        if reason == xai_grok_login::refresh::RefreshReason::ServerRejected {
            self.server_rejected_calls.fetch_add(1, Ordering::SeqCst);
        }
        if !self.recovers.load(Ordering::SeqCst) {
            return xai_grok_login::refresh::RefreshOutcome::TransientFailure {
                message: "refresh deferred: system sleep imminent".to_string(),
                suspected_consumed_rt: None,
            };
        }
        xai_grok_login::refresh::RefreshOutcome::success(GrokAuth {
            key: FRESH_TOKEN.to_string(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-new".into()),
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        })
    }
}

/// Rule: a `Sent` rejection leaves the park path onto the charged budget (terminating
/// after `MAX_RETRIES`) — pins the `is_missing()` conjunct of the re-park arm.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn parked_turn_authenticated_rejection_dispatches_and_exhausts_charged() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            // The server accepts a token nobody mints: 401s before and after the landing.
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let refresher = Arc::new(DeferredThenRecovers::default());
            let server_rejected_calls = refresher.server_rejected_calls.clone();
            let recovers = refresher.recovers.clone();
            let (_dir, am) = expired_auth_manager(refresher);
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            // 30 virtual seconds in, a wire-valid token lands — the server keeps rejecting.
            let waker = actor.auth_manager.clone().expect("actor has auth manager");
            tokio::task::spawn_local(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                recovers.store(true, Ordering::SeqCst);
                waker.hot_swap(GrokAuth {
                    key: FRESH_TOKEN.to_string(),
                    auth_mode: AuthMode::Oidc,
                    refresh_token: Some("rt-new".into()),
                    expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
                    ..GrokAuth::test_default()
                });
                waker.refresh_notifier().notify_waiters();
            });

            let outcome = run_prompt_with_cap(&actor, "parked-then-sent-401", 86_400).await;
            let err =
                outcome.expect_err("authenticated rejections must exhaust the charged budget");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            assert!(
                rendered.contains("authenticated inference requests were still rejected"),
                "exhaustion must name authenticated rejections, got: {rendered}"
            );

            let authenticated = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .filter(|r| r.authorization.as_deref() == Some(&format!("Bearer {FRESH_TOKEN}")))
                .count();
            assert_eq!(
                authenticated,
                (AuthRetrySchedule::MAX_RETRIES + 1) as usize,
                "first authenticated resubmit plus MAX_RETRIES charged retries"
            );
            // Sent rejections dispatch recovery, but it short-circuits on the wire-valid
            // landed token — only the pre-park dispatch reaches the refresher.
            assert_eq!(
                server_rejected_calls.load(Ordering::SeqCst),
                2,
                "only the pre-park recovery dispatch may reach the refresher"
            );
            // The budget flips at the landing: exactly MAX_RETRIES charged backoffs after,
            // all uncharged before — a dropped `is_missing()` conjunct breaks both halves.
            let retrying = retrying_updates(&updates);
            let (parked, charged) =
                retrying.split_at(retrying.len() - AuthRetrySchedule::MAX_RETRIES as usize);
            assert!(
                !parked.is_empty()
                    && parked
                        .iter()
                        .all(|(_, max, _)| *max == AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS),
                "pre-landing rejections ride the uncharged budget: {retrying:?}"
            );
            for (i, (attempt, max, _)) in charged.iter().enumerate() {
                assert_eq!(*attempt, (i + 1) as u32, "charged attempts renumber from 1");
                assert_eq!(
                    *max,
                    AuthRetrySchedule::MAX_RETRIES,
                    "post-landing rejections ride the charged budget: {retrying:?}"
                );
            }

            let (error_type, message) = terminal_failure(&updates)
                .expect("an exhausted turn must report a terminal retryState");
            assert_eq!(error_type, "auth", "{message}");
        })
        .await;
}

/// Rule: with a refresh that never lands, the runaway guard fails the turn with a
/// client-visible terminal retryState — not an infinite loop.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[serial_test::serial]
async fn never_recovering_credential_less_401_hits_runaway_guard() {
    let _credentials = file_credentials();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                "never-issued-token",
            )
            .await
            .expect("mock inference server");

            let (_dir, am) = expired_auth_manager(Arc::new(DeferredRefreshNeverLands::default()));
            let (actor, updates) = session_token_actor(&server, am, ActorShape::default()).await;

            let outcome = run_prompt_with_cap(&actor, "runaway-guard-bounded", 86_400).await;

            let err = outcome.expect_err("a never-landing refresh must fail the turn bounded");
            let rendered = serde_json::to_string(&err.data).unwrap_or_default();
            assert!(
                rendered.contains("runaway guard"),
                "failure must name the runaway guard, got: {rendered}"
            );

            let unauthenticated = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .filter(|r| r.authorization.is_none())
                .count();
            assert_eq!(
                unauthenticated,
                (AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS + 1) as usize,
                "initial send plus MAX_UNCHARGED_RESUBMITS parked resubmits, all \
                 credential-less"
            );

            let (error_type, message) =
                terminal_failure(&updates).expect("bounded failure must reach the client");
            assert_eq!(
                error_type, "auth",
                "retries exhausted escalates SelfHealing to ManualLogin: {message}"
            );
            assert!(
                message.contains("runaway guard"),
                "the notification must carry the runaway-guard story: {message}"
            );
            // A charged `max_retries: 3` leaking in here renders "attempt 27/3" in the pager.
            assert_retrying(
                &updates,
                AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS as usize,
                AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS,
                &["Re-authenticating after 401", "carried no credential"],
            );
        })
        .await;
}

/// Rejects every refresh for good, like a main SuperGrok login whose refresh
/// token the identity provider no longer accepts.
struct RejectEveryRefresh;

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for RejectEveryRefresh {
    async fn refresh(
        &self,
        _reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        xai_grok_login::refresh::RefreshOutcome::permanent(
            xai_grok_login::error::RefreshTokenFailedReason::RefreshTokenRejected,
            None,
        )
    }
}

/// Runs one turn in pooled mode while the main SuperGrok login is dead: its
/// key was loaded at startup and the sampler was spawned with it, but every
/// refresh is rejected for good. The pool has two slots whose ids and keys
/// start with tag, so no two tests share a pool slot. The mock server
/// accepts only accepted_bearer. Returns the turn outcome and every bearer
/// the turn sent.
fn pooled_turn_with_dead_main_login(
    tag: &'static str,
    accepted_bearer: String,
) -> (bool, String, Vec<Option<String>>) {
    let _credentials = file_credentials();
    let home = tempfile::tempdir().expect("grok home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
    let pool = crate::auth::SuperGrokPool::open(home.path());
    for n in 1..=2 {
        let key = format!("{tag}-pool-slot-{n}-key");
        pool.add_account(
            &GrokAuth {
                key: key.clone(),
                auth_mode: AuthMode::Oidc,
                user_id: format!("{tag}-pool-user-{n}"),
                email: Some(format!("{tag}-pool{n}@example.com")),
                refresh_token: Some(format!("{key}-refresh")),
                ..GrokAuth::test_default()
            },
            &[],
        )
        .expect("seed pool slot");
    }
    let grok_home = home.path().to_path_buf();
    let result = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let out = result.clone();
    on_session_stack(move || {
        run_current_thread(true, || async move {
            let server = MockInferenceServer::start_with_required_auth(
                vec![MockModelEntry::new("test")],
                &accepted_bearer,
            )
            .await
            .expect("mock inference server");
            let am = Arc::new(AuthManager::new(&grok_home, GrokComConfig::default()));
            am.hot_swap(GrokAuth {
                key: format!("{tag}-dead-main-login-key"),
                auth_mode: AuthMode::Oidc,
                refresh_token: Some(format!("{tag}-dead-main-login-rt")),
                expires_at: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            });
            am.set_refresher(Arc::new(RejectEveryRefresh));
            let (actor, _updates) = session_token_actor(&server, am, ActorShape::default()).await;
            let outcome = run_prompt_with_cap(&actor, tag, 600).await;
            let rendered = match &outcome {
                Ok(_) => String::new(),
                Err(err) => serde_json::to_string(&err.data).unwrap_or_default(),
            };
            let sent: Vec<Option<String>> = server
                .requests()
                .into_iter()
                .filter(|r| r.path.contains("/responses"))
                .map(|r| r.authorization.clone())
                .collect();
            *out.lock() = Some((outcome.is_ok(), rendered, sent));
        });
    });
    let taken = result.lock().take();
    taken.expect("turn ran")
}

/// Pooled mode with a dead main login and a healthy pool slot: the turn must
/// send on the pool slot instead of failing with "run grok login". Field
/// case, Dec 17, 2026 on the operator's laptop: the relaunched planning
/// session had 4 pool slots on disk, its main login's secret was a test
/// fixture, and every send went out rejected with "reason=no auth context".
#[test]
#[serial_test::serial]
fn pooled_turn_uses_pool_slot_when_main_login_is_dead() {
    let tag = "pooled-dead-main-ok";
    let (ok, rendered, sent) =
        pooled_turn_with_dead_main_login(tag, format!("{tag}-pool-slot-1-key"));
    assert!(
        sent.iter()
            .any(|a| a.as_deref() == Some(&format!("Bearer {tag}-pool-slot-1-key"))),
        "a pooled turn must send on a pool slot when the main login is dead; sent: {sent:?}"
    );
    assert!(
        ok,
        "a healthy pool slot must carry the turn; sent: {sent:?}, error: {rendered}"
    );
}

/// Pooled mode with a dead main login, a rejected first slot and a healthy
/// second slot: the turn fails over to the second slot (#304).
#[test]
#[serial_test::serial]
fn pooled_turn_fails_over_to_next_slot_when_main_login_is_dead() {
    let tag = "pooled-dead-main-failover";
    let (ok, rendered, sent) =
        pooled_turn_with_dead_main_login(tag, format!("{tag}-pool-slot-2-key"));
    assert!(
        sent.iter()
            .any(|a| a.as_deref() == Some(&format!("Bearer {tag}-pool-slot-2-key"))),
        "the turn must fail over to the healthy second slot; sent: {sent:?}"
    );
    assert!(
        ok,
        "the healthy second slot must carry the turn; sent: {sent:?}, error: {rendered}"
    );
}

/// Pooled mode with a dead main login and every pool slot rejected: each slot
/// is tried, nothing goes out without a bearer or on the dead main login's
/// key, and the turn ends with the pooled every-slot-out message instead of
/// "run grok login".
#[test]
#[serial_test::serial]
fn pooled_turn_tries_every_slot_and_never_the_dead_main_login() {
    let tag = "pooled-dead-main-all-out";
    let (ok, rendered, sent) =
        pooled_turn_with_dead_main_login(tag, "never-issued-token".to_string());
    assert!(
        !ok,
        "no slot is accepted, so the turn fails; sent: {sent:?}"
    );
    for n in 1..=2 {
        assert!(
            sent.iter()
                .any(|a| a.as_deref() == Some(&format!("Bearer {tag}-pool-slot-{n}-key"))),
            "pool slot {n} must be tried; sent: {sent:?}"
        );
    }
    assert!(
        sent.iter()
            .all(|a| a.as_deref().is_some_and(|a| a.contains("-pool-slot-"))),
        "in pooled mode every send carries a pool slot key; sent: {sent:?}"
    );
    assert!(
        !rendered.contains("grok login"),
        "with pool slots on disk the error must not tell the operator to run grok login: {rendered}"
    );
}

/// Issue #323: under start_paused(true), a tokio::time::timeout hang guard
/// registers a virtual timer on the paused clock. While a turn awaits real
/// loopback TCP I/O (or any external OS-thread completion) under host load,
/// Tokio auto-advances virtual time straight to that timeout and aborts the
/// turn with Elapsed(()) even though real wall time was milliseconds.
#[test]
fn paused_clock_hang_guard_does_not_fire_while_awaiting_real_io() {
    on_session_stack(|| {
        run_current_thread(true, || async {
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                let _ = tx.send(());
            });
            await_with_hang_guard(600, async move {
                rx.await.expect("background I/O must complete");
            })
            .await;
        });
    });
}
