//! Nested specialist: after an earlier search_replace, a thought-only silent
//! stream must end before sixteen minutes. GitHub #66 sampler-side contract.
//! Hung nested Edit is pager `busy_with_work` and is not this test.

use super::super::length_salvage::LengthSalvage;
use super::super::rate_limit_backoff_tests::{
    SessionKind, actor_under_test_with_idle_timeout, pump_local_tasks, sampler_surfaces_429,
};
use super::super::support::*;
use super::super::transient_retry_loop_tests::{on_session_stack, run_paused};
use super::*;
use axum::response::IntoResponse;
use axum::response::sse::{Event, Sse};
use futures_util::StreamExt;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use xai_grok_test_support::{MockInferenceServer, MockModelEntry};
use xai_grok_tools::implementations::grok_build::read_file::ReadFileTool;
use xai_grok_tools::implementations::grok_build::search_replace::SearchReplaceTool;
use xai_grok_tools::registry::types::ToolConfig;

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
    async fn start(file_path: String, new_string: String) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let last_reasoning_delta = Arc::new(Mutex::new(None));
        let req = requests.clone();
        let sent = last_reasoning_delta.clone();
        let file_path = Arc::new(file_path);
        let new_string = Arc::new(new_string);
        let app = axum::Router::new().route(
            "/v1/responses",
            axum::routing::post(move |_body: axum::body::Bytes| {
                let req = req.clone();
                let sent = sent.clone();
                let file_path = file_path.clone();
                let new_string = new_string.clone();
                async move {
                    let n = req.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        let payloads = search_replace_sse_payloads(
                            "call_nested_edit",
                            &file_path,
                            &new_string,
                        );
                        let stream = futures_util::stream::iter(payloads.into_iter().map(|data| {
                            Ok::<_, std::convert::Infallible>(Event::default().data(data))
                        }));
                        return Sse::new(stream).into_response();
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

fn search_replace_sse_payloads(call_id: &str, file_path: &str, new_string: &str) -> Vec<String> {
    let arguments = json!({
        "file_path": file_path,
        "old_string": "",
        "new_string": new_string,
    })
    .to_string();
    vec![
        json!({
            "type": "response.created",
            "sequence_number": 0,
            "response": {
                "id": "resp_test",
                "object": "response",
                "created_at": 1234567890,
                "model": "test",
                "status": "in_progress",
                "output": []
            }
        })
        .to_string(),
        json!({
            "type": "response.output_item.added",
            "sequence_number": 1,
            "output_index": 0,
            "item": {
                "id": call_id,
                "type": "function_call",
                "status": "in_progress",
                "name": "search_replace",
                "call_id": call_id,
                "arguments": ""
            }
        })
        .to_string(),
        json!({
            "type": "response.function_call_arguments.delta",
            "sequence_number": 2,
            "output_index": 0,
            "item_id": call_id,
            "delta": arguments
        })
        .to_string(),
        json!({
            "type": "response.function_call_arguments.done",
            "sequence_number": 3,
            "output_index": 0,
            "item_id": call_id,
            "arguments": arguments
        })
        .to_string(),
        json!({
            "type": "response.output_item.done",
            "sequence_number": 4,
            "output_index": 0,
            "item": {
                "id": call_id,
                "type": "function_call",
                "status": "completed",
                "name": "search_replace",
                "call_id": call_id,
                "arguments": arguments
            }
        })
        .to_string(),
        json!({
            "type": "response.completed",
            "sequence_number": 5,
            "response": {
                "id": "resp_test",
                "object": "response",
                "created_at": 1234567890,
                "model": "test",
                "status": "completed",
                "output": [{
                    "id": call_id,
                    "type": "function_call",
                    "status": "completed",
                    "name": "search_replace",
                    "call_id": call_id,
                    "arguments": arguments
                }]
            }
        })
        .to_string(),
        "[DONE]".to_string(),
    ]
}

fn scratch_file() -> PathBuf {
    std::env::temp_dir().join(format!(
        "nested-edit-thought-only-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ))
}

async fn with_search_replace(actor: &SessionActor) {
    *actor.agent.borrow_mut() = test_agent_with_tools(vec![
        ToolConfig::for_tool::<SearchReplaceTool>(),
        ToolConfig::for_tool::<ReadFileTool>(),
    ])
    .await;
    let toolset = actor.agent.borrow().tool_bridge().toolset();
    actor
        .workspace_ops
        .bind_local_session(
            &actor.session_id_string(),
            actor.tool_context.cwd.as_path().to_path_buf(),
            actor.tool_context.hunk_tracker_handle.clone(),
            toolset,
            None,
        )
        .expect("bind_local_session");
}

fn assert_fifteen_minute_reasoning_idle_is_not_resubmitted() {
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    let mut info = xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: cap },
    );
    assert!(
        super::silent_reasoning_idle_timeout(&info),
        "silent mid-thinking idle must match the sampler cap"
    );
    info.should_retry = None;
    assert!(
        super::silent_reasoning_idle_timeout(&info),
        "message parse must still match when should_retry is unset"
    );
    assert!(
        super::transient_retry_eligible(&info),
        "silent mid-thinking idle is retry-eligible; nested 500-only still skips resubmit"
    );
    let hour = xai_grok_sampler::SamplingErrorInfo::from(
        &xai_grok_sampling_types::SamplingError::IdleTimeout { elapsed_secs: 3600 },
    );
    assert!(
        !super::silent_reasoning_idle_timeout(&hour),
        "a 3600s text-stream idle is not the silent mid-thinking cap"
    );
}

/// After a nested search_replace, a thought-only silent stream must not still
/// be thinking at sixteen minutes, and sampler_turn must not resubmit it.
#[test]
fn nested_edit_plus_l2_thought_only_turn_does_not_wedge() {
    assert_fifteen_minute_reasoning_idle_is_not_resubmitted();
    on_session_stack(|| {
        run_paused(|| async {
            let catalog = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let path = scratch_file();
            let contents = "nested-edit-before-thought\n";
            let server = StallServer::start(path.display().to_string(), contents.to_string()).await;
            let (actor, _retries) = actor_under_test_with_idle_timeout(
                &catalog,
                SessionKind::Subagent,
                sampler_surfaces_429(),
                true,
                Some(Duration::from_secs(3600)),
            )
            .await;
            assert!(
                actor.startup_hints.is_subagent,
                "nested specialist is a subagent"
            );
            with_search_replace(&actor).await;
            let mut cfg = actor.chat_state_handle.get_sampling_config().await.unwrap();
            cfg.base_url = format!("http://{}/v1", server.addr);
            actor.chat_state_handle.update_sampling_config(cfg);

            let turn_actor = actor.clone();
            let mut turn = tokio::task::spawn_local(async move {
                let mut salvage = LengthSalvage::new(None);
                let mut unused = Default::default();
                turn_actor
                    .process_conversation_turn_with_recovery(
                        "req-nested-edit-thought-only",
                        None,
                        None,
                        None,
                        &mut salvage,
                        &mut unused,
                    )
                    .await
            });

            let mut received = false;
            for _poll in 0..8000 {
                if server.last_reasoning_delta.lock().unwrap().is_some()
                    || actor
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
            }
            if !received {
                if turn.is_finished() {
                    let outcome = (&mut turn).await.unwrap();
                    match outcome {
                        Err(err) => panic!(
                            "nested turn ended before receiving reasoning after search_replace: {err:?}"
                        ),
                        Ok(_) => panic!(
                            "nested turn ended before receiving reasoning after search_replace without an error"
                        ),
                    }
                }
                panic!("nested session never received a reasoning delta after search_replace");
            }
            let last_delta = server
                .last_reasoning_delta
                .lock()
                .unwrap()
                .expect("server sent a reasoning delta");
            let requests_after_reasoning = server.requests.load(Ordering::SeqCst);
            assert!(
                requests_after_reasoning >= 2,
                "edit sample then the silent reasoning stream, got {requests_after_reasoning}"
            );
            let landed = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                landed.contains("nested-edit-before-thought"),
                "nested edit must land before the thought-only stall, got {landed:?}"
            );

            tokio::time::sleep_until(last_delta + SIXTEEN_MINUTES).await;
            pump_local_tasks().await;
            if !turn.is_finished() {
                let _ = tokio::time::timeout(Duration::from_secs(2), &mut turn).await;
            }
            assert!(
                turn.is_finished(),
                "nested turn must not still be thinking 16 minutes after the last reasoning delta"
            );
            let outcome = turn.await.unwrap();
            let Err(err) = outcome else {
                panic!("a nested silent reasoning stall must end the turn, got success");
            };
            assert_eq!(
                crate::sampling::error::error_kind_from_error(&err),
                Some(xai_grok_sampler::SamplingErrorKind::IdleTimeout),
                "nested thought-only stall must end as idle timeout, got {err:?}"
            );
            let elapsed = last_delta.elapsed();
            assert!(
                elapsed < SIXTEEN_MINUTES + Duration::from_secs(5),
                "stall must end before sixteen minutes after the last reasoning delta, elapsed {elapsed:?}: {err:?}"
            );
            let requests_after_stall = server.requests.load(Ordering::SeqCst);
            assert_eq!(
                requests_after_stall, requests_after_reasoning,
                "sampler_turn must not resubmit the 15-minute reasoning idle, got {requests_after_stall} after {requests_after_reasoning}"
            );
            let _ = std::fs::remove_file(&path);
            pump_local_tasks().await;
        });
    });
}
