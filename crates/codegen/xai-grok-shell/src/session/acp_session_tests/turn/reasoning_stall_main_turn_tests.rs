//! Main L1 silent-reasoning stall ends before sixteen minutes (GitHub #360).
//! Text-stream idle still waits 3600s; those four tests live in idle_timeout_refresh_tests.

use super::rate_limit_backoff_tests::{
    SessionKind, conversation_request, drain_gateway, drain_persistence, pump_local_tasks,
    sampler_surfaces_429,
};
use super::support::*;
use super::transient_retry_loop_tests::{on_session_stack, run_paused};
use super::*;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use futures_util::StreamExt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;
use xai_grok_login::{AuthManager, AuthMode, GrokAuth, GrokComConfig};
use xai_grok_test_support::{MockInferenceServer, MockModelEntry};

const FRESH_TOKEN: &str = "refreshed-test-token";
const SIXTEEN_MINUTES: Duration = Duration::from_secs(16 * 60);

struct StallServer {
    addr: std::net::SocketAddr,
    requests: Arc<AtomicUsize>,
    last_reasoning_delta: Arc<Mutex<Option<tokio::time::Instant>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StallServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl StallServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let last_reasoning_delta = Arc::new(Mutex::new(None));
        let req = requests.clone();
        let sent = last_reasoning_delta.clone();
        let app = axum::Router::new().route(
            "/v1/responses",
            axum::routing::post(move |_body: axum::body::Bytes| {
                let req = req.clone();
                let sent = sent.clone();
                async move {
                    let n = req.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        return (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            "pool slot 1 server error",
                        )
                            .into_response();
                    }
                    if n == 1 {
                        return (axum::http::StatusCode::UNAUTHORIZED, "Unauthorized")
                            .into_response();
                    }
                    let first = futures_util::stream::once(async move {
                        *sent.lock().unwrap() = Some(tokio::time::Instant::now());
                        let event = serde_json::json!({
                            "type": "response.reasoning_summary_text.delta",
                            "sequence_number": 1,
                            "item_id": "reasoning_item_1",
                            "output_index": 0,
                            "summary_index": 0,
                            "delta": "weighing the next step"
                        });
                        Ok::<_, std::convert::Infallible>(Event::default().data(event.to_string()))
                    });
                    Sse::new(first.chain(futures_util::stream::pending())).into_response()
                }
            }),
        );
        let task = tokio::task::spawn_local(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            addr,
            requests,
            last_reasoning_delta,
            task,
        }
    }
}

fn error_message(err: &agent_client_protocol::v1::schema::Error) -> String {
    err.data
        .as_ref()
        .and_then(|data| data.get("message"))
        .and_then(|message| message.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{err:?}"))
}

struct AlwaysSucceedRefresher;

#[async_trait::async_trait]
impl xai_grok_login::refresh::TokenRefresher for AlwaysSucceedRefresher {
    async fn refresh(
        &self,
        _reason: xai_grok_login::refresh::RefreshReason,
    ) -> xai_grok_login::refresh::RefreshOutcome {
        xai_grok_login::refresh::RefreshOutcome::success(GrokAuth {
            key: FRESH_TOKEN.to_string(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-new".into()),
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        })
    }
}

fn expired_auth_manager() -> (tempfile::TempDir, Arc<AuthManager>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let am = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    am.hot_swap(GrokAuth {
        key: "initial-test-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    am.set_refresher(Arc::new(AlwaysSucceedRefresher));
    (dir, am)
}

fn file_credentials() -> xai_grok_test_support::EnvGuard {
    xai_grok_test_support::EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1")
}

/// Same sampler and idle-timeout wiring as `actor_under_test_with_idle_timeout`,
/// with session-token auth set before the actor is shared with the event drainer.
async fn actor_with_session_token_and_idle(
    catalog: &MockInferenceServer,
    auth_manager: Arc<AuthManager>,
    idle_timeout: Duration,
) -> Arc<SessionActor> {
    unsafe { std::env::set_var("GROK_DISABLE_SHARED_RATE_LIMIT", "1") };
    let retry_policy = sampler_surfaces_429();
    let sampler_max_retries = retry_policy.max_retries;
    static FIXTURE_HOME_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = FIXTURE_HOME_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let rate_limit_home = std::env::temp_dir()
        .join("grok-reasoning-stall-main-turn-tests")
        .join(std::process::id().to_string())
        .join(seq.to_string());
    let _ = std::fs::create_dir_all(&rate_limit_home);
    let sampling_cfg = xai_grok_sampler::SamplerConfig {
        base_url: catalog.url(),
        model: "test".to_string(),
        api_backend: xai_grok_sampler::ApiBackend::Responses,
        context_window: 256_000,
        max_retries: Some(sampler_max_retries),
        idle_timeout_secs: Some(30),
        rate_limit_home: Some(rate_limit_home),
        ..Default::default()
    };
    let (sampler_event_tx, sampler_event_rx) =
        tokio::sync::mpsc::unbounded_channel::<xai_grok_sampler::SamplingEvent>();
    let sampler_handle =
        xai_grok_sampler::SamplerActor::spawn(sampling_cfg, retry_policy, sampler_event_tx);

    let (gateway_tx, gateway_rx) = tokio::sync::mpsc::unbounded_channel();
    let _captured_retries = drain_gateway(gateway_rx);
    let (persistence_tx, persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    drain_persistence(persistence_rx);

    let mut actor = create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await;
    static ACTOR_SEQ: AtomicU32 = AtomicU32::new(0);
    actor.session_info.id = acp::SessionId::new(format!(
        "test-actor-reasoning-stall-{}",
        ACTOR_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    actor.sampler_handle = sampler_handle;
    actor.startup_hints.is_subagent = matches!(SessionKind::Main, SessionKind::Subagent);
    actor.transient_retry_enabled = true;
    actor.max_retries = sampler_max_retries;
    actor.inference_idle_timeout = idle_timeout;
    actor.uncharged_401_park_enabled = false;
    actor.auth_manager = Some(auth_manager);
    actor.auth_method_id = test_auth_method_id("cached_token");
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

    let mut cfg = actor
        .chat_state_handle
        .get_sampling_config()
        .await
        .expect("test actor has sampling config");
    cfg.base_url = catalog.url();
    cfg.api_backend = xai_grok_sampling_types::ApiBackend::Responses;
    cfg.model = "test".to_string();
    actor.chat_state_handle.update_sampling_config(cfg);
    let mut creds = actor.chat_state_handle.get_credentials().await;
    creds.api_key = None;
    creds.auth_type = xai_chat_state::AuthType::SessionToken;
    actor.chat_state_handle.update_credentials(creds);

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
    actor
}

#[test]
#[serial_test::serial]
fn main_turn_reasoning_stall_after_pool_server_errors_and_401_reauth_ends_before_sixteen_minutes() {
    let _credentials = file_credentials();
    on_session_stack(|| {
        run_paused(|| async {
            let catalog = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let server = StallServer::start().await;
            let (_auth_dir, auth_manager) = expired_auth_manager();
            let actor = actor_with_session_token_and_idle(
                &catalog,
                auth_manager,
                Duration::from_secs(3600),
            )
            .await;
            let mut cfg = actor.chat_state_handle.get_sampling_config().await.unwrap();
            cfg.base_url = format!("http://{}/v1", server.addr);
            actor.chat_state_handle.update_sampling_config(cfg);

            let request = conversation_request(&actor).await;
            let turn_actor = actor.clone();
            let mut turn = tokio::task::spawn_local(async move {
                let mut budget = turn_actor.rate_limit_wait_budget(None);
                let mut transient_attempts = 0u32;
                loop {
                    let outcome = turn_actor
                        .run_turn_via_sampler(
                            request.clone(),
                            &mut budget,
                            transient_state(transient_attempts, true),
                            false,
                            TurnParkState::Fresh,
                        )
                        .await;
                    match outcome {
                        Ok(SamplerTurnOutcome::RetryTransient { .. }) => {
                            transient_attempts = transient_attempts.saturating_add(1);
                            continue;
                        }
                        Ok(SamplerTurnOutcome::RefreshAuthAndResubmit { .. }) => {
                            continue;
                        }
                        other => return other,
                    }
                }
            });

            let mut received = false;
            for poll in 0..4000 {
                if actor
                    .streaming_turn_capture
                    .lock()
                    .reasoning_text
                    .contains("weighing the next step")
                {
                    received = true;
                    break;
                }
                if turn.is_finished() {
                    break;
                }
                tokio::task::yield_now().await;
                std::thread::sleep(Duration::from_millis(1));
                if server.requests.load(Ordering::SeqCst) < 3 && poll % 10 == 9 {
                    tokio::time::advance(Duration::from_secs(1)).await;
                }
            }
            if !received {
                if turn.is_finished() {
                    let outcome = (&mut turn).await.unwrap();
                    match outcome {
                        Err(err) => panic!(
                            "turn ended before receiving reasoning after pool-slot errors and 401 re-auth: {err:?}"
                        ),
                        Ok(_) => panic!(
                            "turn ended before receiving reasoning after pool-slot errors and 401 re-auth without an error"
                        ),
                    }
                }
                panic!("session never received a reasoning delta");
            }
            let last_delta = server
                .last_reasoning_delta
                .lock()
                .unwrap()
                .expect("server sent a reasoning delta");
            assert!(
                server.requests.load(Ordering::SeqCst) >= 3,
                "pool-slot server error, 401, then the reasoning stream, got {}",
                server.requests.load(Ordering::SeqCst)
            );

            tokio::time::sleep_until(last_delta + SIXTEEN_MINUTES).await;
            pump_local_tasks().await;
            if !turn.is_finished() {
                let _ = tokio::time::timeout(Duration::from_secs(2), &mut turn).await;
            }
            assert!(
                turn.is_finished(),
                "main turn must not still be thinking 16 minutes after the last reasoning delta"
            );
            let outcome = turn.await.unwrap();
            let Err(err) = outcome else {
                panic!("a silent reasoning stall must end the turn, got success");
            };
            assert_ne!(
                crate::sampling::error::error_kind_from_error(&err),
                Some(xai_grok_sampler::SamplingErrorKind::Auth),
                "401 re-auth must recover so the stall, not auth, ends the turn: {}",
                error_message(&err)
            );
            let elapsed = last_delta.elapsed();
            assert!(
                elapsed < SIXTEEN_MINUTES + Duration::from_secs(5),
                "stall must end before sixteen minutes after the last reasoning delta, elapsed {elapsed:?}: {err:?}"
            );
        });
    });
}
