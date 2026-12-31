//! The session's idle timeout must survive per-turn and rate-limit config refreshes.

use super::rate_limit_backoff_tests::{
    SessionKind, actor_under_test_with_idle_timeout, conversation_request, pump_local_tasks,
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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use xai_grok_test_support::{MockInferenceServer, MockModelEntry};

struct StallServer {
    addr: std::net::SocketAddr,
    requests: Arc<AtomicUsize>,
    chunk_sent: Arc<Mutex<Option<tokio::time::Instant>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StallServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl StallServer {
    async fn start(rate_limited_first: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let chunk_sent = Arc::new(Mutex::new(None));
        let req = requests.clone();
        let sent = chunk_sent.clone();
        let app = axum::Router::new().route(
            "/v1/responses",
            axum::routing::post(move |_body: axum::body::Bytes| {
                let req = req.clone();
                let sent = sent.clone();
                async move {
                    let n = req.fetch_add(1, Ordering::SeqCst);
                    if rate_limited_first && n == 0 {
                        return (
                            axum::http::StatusCode::TOO_MANY_REQUESTS,
                            [("retry-after", "1")],
                            "concurrent sampling cap exceeded",
                        )
                            .into_response();
                    }
                    let first = futures_util::stream::once(async move {
                        *sent.lock().unwrap() = Some(tokio::time::Instant::now());
                        let event = serde_json::json!({
                            "type": "response.output_text.delta",
                            "sequence_number": 1,
                            "item_id": "msg_test",
                            "output_index": 0,
                            "content_index": 0,
                            "delta": "partial answer"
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
            chunk_sent,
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

async fn stalled_turn(session: SessionKind, rate_limited_first: bool) {
    let catalog = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
        .await
        .expect("mock inference server");
    let server = StallServer::start(rate_limited_first).await;
    let (actor, _retries) = actor_under_test_with_idle_timeout(
        &catalog,
        session,
        sampler_surfaces_429(),
        false,
        Some(Duration::from_secs(3600)),
    )
    .await;
    let mut cfg = actor.chat_state_handle.get_sampling_config().await.unwrap();
    cfg.base_url = format!("http://{}/v1", server.addr);
    actor.chat_state_handle.update_sampling_config(cfg);

    let request = conversation_request(&actor).await;
    let turn_actor = actor.clone();
    let mut turn = tokio::task::spawn_local(async move {
        let mut budget = turn_actor.rate_limit_wait_budget(None);
        let outcome = turn_actor
            .run_turn_via_sampler(
                request,
                &mut budget,
                transient_state(0, false),
                false,
                TurnParkState::Fresh,
            )
            .await;
        (outcome, budget.attempts_used())
    });

    // Wait for the session to receive the first chunk without advancing the clock.
    let mut received = false;
    for poll in 0..2000 {
        if actor.streaming_turn_capture.lock().response_text == "partial answer" {
            received = true;
            break;
        }
        if turn.is_finished() {
            break;
        }
        tokio::task::yield_now().await;
        // Let the loopback server's I/O run in real time.
        std::thread::sleep(Duration::from_millis(1));
        // Advance the subagent's paced rate-limit wait until the retry arrives.
        if rate_limited_first && server.requests.load(Ordering::SeqCst) == 1 && poll % 10 == 9 {
            tokio::time::advance(Duration::from_secs(1)).await;
        }
    }
    if !received {
        if turn.is_finished() {
            let (outcome, _) = (&mut turn).await.unwrap();
            match outcome {
                Err(err) => panic!("turn ended before receiving the first chunk: {err:?}"),
                Ok(_) => panic!("turn ended before receiving the first chunk without an error"),
            }
        }
        panic!("session never received the streamed chunk");
    }
    let chunk_at = server
        .chunk_sent
        .lock()
        .unwrap()
        .expect("server sent the first chunk");
    assert_eq!(
        server.requests.load(Ordering::SeqCst),
        if rate_limited_first { 2 } else { 1 },
        "request count before the stall"
    );

    for checkpoint in [301u64, 3599] {
        tokio::time::sleep_until(chunk_at + Duration::from_secs(checkpoint)).await;
        pump_local_tasks().await;
        if turn.is_finished() {
            let (outcome, _) = (&mut turn).await.unwrap();
            match outcome {
                Err(err) => panic!(
                    "turn ended before its 3600s idle timeout (checked at {checkpoint}s): {err:?}"
                ),
                Ok(_) => panic!("turn must still be waiting {checkpoint}s after the last chunk"),
            }
        }
    }

    let (outcome, paced_attempts) = tokio::time::timeout(Duration::from_secs(10), &mut turn)
        .await
        .expect("turn must fail at the 3600s idle timeout")
        .unwrap();
    let elapsed = chunk_at.elapsed();
    let Err(err) = outcome else {
        panic!("a stalled stream must fail with an idle timeout");
    };
    assert!(
        elapsed >= Duration::from_secs(3600) && elapsed <= Duration::from_secs(3605),
        "idle timeout must fire 3600s after the last chunk, fired after {elapsed:?}: {err:?}"
    );
    assert_eq!(
        crate::sampling::error::error_kind_from_error(&err),
        Some(xai_grok_sampler::SamplingErrorKind::IdleTimeout),
        "{err:?}"
    );
    assert_eq!(
        error_message(&err),
        "The model stopped responding after 3600s."
    );
    if rate_limited_first && matches!(session, SessionKind::Subagent) {
        assert_eq!(
            paced_attempts, 1,
            "the subagent must retry through the pacer"
        );
    }
    assert_eq!(
        server.requests.load(Ordering::SeqCst),
        if rate_limited_first { 2 } else { 1 }
    );
}

macro_rules! stalled_turn_test {
    ($name:ident, $session:expr, $rate_limited:expr) => {
        #[test]
        fn $name() {
            on_session_stack(|| {
                run_paused(|| stalled_turn($session, $rate_limited));
            });
        }
    };
}

stalled_turn_test!(
    idle_timeout_main_session_waits_3600s_after_streamed_chunk,
    SessionKind::Main,
    false
);
stalled_turn_test!(
    idle_timeout_subagent_waits_3600s_after_streamed_chunk,
    SessionKind::Subagent,
    false
);
stalled_turn_test!(
    idle_timeout_main_session_waits_3600s_after_rate_limit_retry,
    SessionKind::Main,
    true
);
stalled_turn_test!(
    idle_timeout_subagent_waits_3600s_after_rate_limit_retry,
    SessionKind::Subagent,
    true
);

#[test]
fn idle_timeout_message_reports_the_timeout_carried_by_the_error() {
    on_session_stack(|| {
        run_paused(|| async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let (actor, retries) = actor_under_test_with_idle_timeout(
                &server,
                SessionKind::Main,
                sampler_surfaces_429(),
                false,
                Some(Duration::from_secs(3600)),
            )
            .await;
            let info = xai_grok_sampler::SamplingErrorInfo::from(
                &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: 300 },
            );
            let result = actor
                .handle_sampling_failure(
                    info,
                    0,
                    transient_state(0, false),
                    false,
                    TurnParkState::Fresh,
                )
                .await;
            let Err(err) = result else {
                panic!("idle timeout must be terminal when transient retries are disabled");
            };
            assert_eq!(
                crate::sampling::error::error_kind_from_error(&err),
                Some(xai_grok_sampler::SamplingErrorKind::IdleTimeout)
            );
            assert_eq!(
                error_message(&err),
                "The model stopped responding after 300s."
            );
            pump_local_tasks().await;
            let failed: Vec<String> = retries
                .lock()
                .unwrap()
                .iter()
                .filter_map(|retry| match retry {
                    crate::extensions::notification::RetryState::Failed { message, .. } => {
                        Some(message.clone())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                failed,
                vec!["The model stopped responding after 300s.".to_string()]
            );
        });
    });
}
