use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::super::length_salvage::LengthSalvage;
use super::super::rate_limit_backoff_tests::{
    CapturedRetries, SessionKind, actor_under_test, pump_local_tasks,
};
use super::super::support::*;
use super::*;
use crate::extensions::notification::RetryState;
use agent_client_protocol::v1::schema as acp;
use serde_json::json;
use xai_grok_test_support::sse::responses_api_script_exact;
use xai_grok_test_support::{MockInferenceServer, MockModelEntry, ScriptedResponse, SseEvent};
use xai_grok_tools::implementations::grok_build::read_file::ReadFileTool;
use xai_grok_tools::implementations::grok_build::search_replace::SearchReplaceTool;
use xai_grok_tools::registry::types::ToolConfig;

fn on_session_stack<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .name("nested-http-500-session-stack".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(f)
        .expect("spawn session stack")
        .join()
        .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
}

fn run_current_thread<F>(fut: F)
where
    F: std::future::Future<Output = ()>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    let local = tokio::task::LocalSet::new();
    rt.block_on(local.run_until(fut));
}

fn scripted_sequence(
    server: &MockInferenceServer,
    responses: impl IntoIterator<Item = ScriptedResponse>,
) {
    for response in responses {
        server.enqueue_response("/v1/responses", response);
    }
}

fn http_status(status: u16, body: &str) -> ScriptedResponse {
    ScriptedResponse::text(status, body)
}

fn search_replace_sse(call_id: &str, file_path: &str, new_string: &str) -> ScriptedResponse {
    let arguments = json!({
        "file_path": file_path,
        "old_string": "",
        "new_string": new_string,
    })
    .to_string();
    ScriptedResponse::sse(responses_api_tool_call_events(
        call_id,
        "search_replace",
        &arguments,
        "test",
    ))
}

fn success_sse(text: &str) -> ScriptedResponse {
    ScriptedResponse::sse(responses_api_script_exact(text, "test"))
}

fn responses_api_tool_call_events(
    call_id: &str,
    name: &str,
    arguments: &str,
    model: &str,
) -> Vec<SseEvent> {
    vec![
        SseEvent::data(
            json!({
                "type": "response.created",
                "sequence_number": 0,
                "response": {
                    "id": "resp_test",
                    "object": "response",
                    "created_at": 1234567890,
                    "model": model,
                    "status": "in_progress",
                    "output": []
                }
            })
            .to_string(),
        ),
        SseEvent::data(
            json!({
                "type": "response.output_item.added",
                "sequence_number": 1,
                "output_index": 0,
                "item": {
                    "id": call_id,
                    "type": "function_call",
                    "status": "in_progress",
                    "name": name,
                    "call_id": call_id,
                    "arguments": ""
                }
            })
            .to_string(),
        ),
        SseEvent::data(
            json!({
                "type": "response.function_call_arguments.delta",
                "sequence_number": 2,
                "output_index": 0,
                "item_id": call_id,
                "delta": arguments
            })
            .to_string(),
        ),
        SseEvent::data(
            json!({
                "type": "response.function_call_arguments.done",
                "sequence_number": 3,
                "output_index": 0,
                "item_id": call_id,
                "arguments": arguments
            })
            .to_string(),
        ),
        SseEvent::data(
            json!({
                "type": "response.output_item.done",
                "sequence_number": 4,
                "output_index": 0,
                "item": {
                    "id": call_id,
                    "type": "function_call",
                    "status": "completed",
                    "name": name,
                    "call_id": call_id,
                    "arguments": arguments
                }
            })
            .to_string(),
        ),
        SseEvent::data(
            json!({
                "type": "response.completed",
                "sequence_number": 5,
                "response": {
                    "id": "resp_test",
                    "object": "response",
                    "created_at": 1234567890,
                    "model": model,
                    "status": "completed",
                    "output": [{
                        "id": call_id,
                        "type": "function_call",
                        "status": "completed",
                        "name": name,
                        "call_id": call_id,
                        "arguments": arguments
                    }]
                }
            })
            .to_string(),
        ),
        SseEvent::data("[DONE]"),
    ]
}

fn retrying_events(retries: &CapturedRetries) -> Vec<RetryState> {
    retries
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter(|state| matches!(state, RetryState::Retrying { .. }))
        .cloned()
        .collect()
}

fn failed_messages(retries: &CapturedRetries) -> Vec<String> {
    retries
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter_map(|state| match state {
            RetryState::Failed { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn scratch_file(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "nested-http-500-{label}-{}-{}.txt",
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

async fn run_nested_turn(
    actor: &Arc<SessionActor>,
    request_id: &str,
) -> Result<TurnOutcome, acp::Error> {
    tokio::time::timeout(
        Duration::from_secs(300),
        actor.process_conversation_turn_with_recovery(
            request_id,
            None,
            None,
            None,
            &mut LengthSalvage::new(None),
            &mut Default::default(),
        ),
    )
    .await
    .expect("nested HTTP 5xx turn timed out")
}

async fn tool_result_text(actor: &SessionActor, call_id: &str) -> String {
    let conv = actor.chat_state_handle.get_conversation().await;
    conv.iter()
        .rev()
        .find_map(|item| match item {
            xai_grok_sampling_types::ConversationItem::ToolResult(result)
                if result.tool_call_id == call_id =>
            {
                Some(result.content.to_string())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no tool_result for {call_id}"))
}

fn sampler_no_retries() -> xai_grok_sampler::RetryPolicy {
    xai_grok_sampler::RetryPolicy {
        max_retries: 0,
        ..Default::default()
    }
}

/// Nested spawn uses configuration only. It does not AND `!is_subagent`.
#[test]
fn nested_specialist_spawn_sets_transient_retry_from_configuration() {
    assert!(
        spawn_transient_retry_enabled(Some(true)),
        "Some(true) must enable nested HTTP 500 retries"
    );
    assert!(
        !spawn_transient_retry_enabled(Some(false)),
        "Some(false) must disable nested HTTP 500 retries"
    );
    assert_eq!(
        spawn_transient_retry_enabled(None),
        crate::util::config::resolve_turn_transient_retry(None),
        "None follows configuration; nested spawn must not AND !is_subagent"
    );

    on_session_stack(|| {
        run_current_thread(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let enabled = spawn_transient_retry_enabled(Some(true));
            let (actor, _) = actor_under_test(
                &server,
                SessionKind::Subagent,
                sampler_no_retries(),
                enabled,
            )
            .await;
            assert!(
                actor.startup_hints.is_subagent,
                "nested specialist is a subagent"
            );
            assert_eq!(actor.transient_retry_enabled, enabled);
            pump_local_tasks().await;

            let disabled = spawn_transient_retry_enabled(Some(false));
            let (actor, _) = actor_under_test(
                &server,
                SessionKind::Subagent,
                sampler_no_retries(),
                disabled,
            )
            .await;
            assert!(actor.startup_hints.is_subagent);
            assert!(!actor.transient_retry_enabled);
            pump_local_tasks().await;
        });
    });
}

/// HTTP 500 after an earlier nested edit retries; the edit stays on disk.
#[test]
fn nested_specialist_http_500_after_an_earlier_tool_call_retries_and_the_nested_edit_lands() {
    on_session_stack(|| {
        run_current_thread(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let path = scratch_file("lands");
            let contents = "nested-edit-landed\n";
            scripted_sequence(
                &server,
                [
                    search_replace_sse("call_edit_lands", &path.to_string_lossy(), contents),
                    http_status(500, "internal server error"),
                    success_sse("nested-edit-done"),
                ],
            );

            let (actor, retries) =
                actor_under_test(&server, SessionKind::Subagent, sampler_no_retries(), true).await;
            with_search_replace(&actor).await;
            let submissions = server.request_count();

            let outcome = run_nested_turn(&actor, "req-nested-http-500-lands").await;
            if let Err(err) = outcome {
                panic!("nested HTTP 500 after an edit must retry, got {err:?}");
            }
            pump_local_tasks().await;

            let retrying = retrying_events(&retries);
            assert_eq!(
                retrying.len(),
                1,
                "one Retrying for the resubmit, none for the successful attempt: {retrying:?}"
            );
            assert!(
                failed_messages(&retries).is_empty(),
                "must not send Failed while retrying"
            );
            assert_eq!(
                server.request_count(),
                submissions + 3,
                "edit sample, HTTP 500, then the successful retry"
            );
            let result = tool_result_text(&actor, "call_edit_lands").await;
            assert!(
                !result.to_ascii_lowercase().contains("error"),
                "nested edit must complete: {result}"
            );
            let landed = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                landed.contains("nested-edit-landed"),
                "nested edit must land on disk, got {landed:?}"
            );
            let _ = std::fs::remove_file(&path);
            pump_local_tasks().await;
        });
    });
}

/// Persistent nested HTTP 500 stops after the bounded retries and surfaces the real failure.
#[test]
fn nested_specialist_persistent_http_500_stops_after_bounded_retries_and_shows_the_real_failure() {
    on_session_stack(|| {
        run_current_thread(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let path = scratch_file("exhaust");
            let mut responses = vec![search_replace_sse(
                "call_edit_exhaust",
                &path.to_string_lossy(),
                "nested-edit-before-exhaust\n",
            )];
            for _ in 0..(MAX_TRANSIENT_TURN_RETRIES + 1) {
                responses.push(http_status(500, "internal server error"));
            }
            scripted_sequence(&server, responses);

            let (actor, retries) =
                actor_under_test(&server, SessionKind::Subagent, sampler_no_retries(), true).await;
            with_search_replace(&actor).await;
            let submissions = server.request_count();

            let outcome = run_nested_turn(&actor, "req-nested-http-500-exhaust").await;
            let err = match outcome {
                Err(err) => err,
                Ok(_) => panic!("persistent nested HTTP 500 must fail"),
            };
            pump_local_tasks().await;
            assert_eq!(err.code, acp::Error::internal_error().code);
            let data = err.data.map(|value| value.to_string()).unwrap_or_default();
            assert!(
                data.contains("500")
                    || err.message.contains("500")
                    || err.message.to_ascii_lowercase().contains("internal"),
                "terminal error must show the HTTP 500, got message={} data={data}",
                err.message
            );

            let retrying = retrying_events(&retries);
            assert_eq!(
                retrying.len(),
                MAX_TRANSIENT_TURN_RETRIES as usize,
                "exactly one Retrying per resubmit, none for the terminal attempt: {retrying:?}"
            );
            let failed = failed_messages(&retries);
            assert_eq!(
                failed.len(),
                1,
                "one Failed after exhaustion: {failed:?} all={:?}",
                retries
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            );
            let failed_text = failed.first().cloned().unwrap_or_default();
            assert!(
                failed_text.contains("500")
                    || failed_text.to_ascii_lowercase().contains("internal")
                    || failed_text.to_ascii_lowercase().contains("server"),
                "Failed must show the real HTTP 500: {failed_text}"
            );
            assert_eq!(
                server.request_count(),
                submissions + 1 + MAX_TRANSIENT_TURN_RETRIES + 1,
                "edit sample plus the original HTTP 500 plus {MAX_TRANSIENT_TURN_RETRIES} retries"
            );
            let _ = std::fs::remove_file(&path);
            pump_local_tasks().await;
        });
    });
}

/// Nested HTTP 500 is terminal when configuration disables retries.
#[test]
fn nested_specialist_http_500_is_not_retried_when_configuration_disables_retries() {
    on_session_stack(|| {
        run_current_thread(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let path = scratch_file("disabled");
            scripted_sequence(
                &server,
                [
                    search_replace_sse(
                        "call_edit_disabled",
                        &path.to_string_lossy(),
                        "nested-edit-disabled\n",
                    ),
                    http_status(500, "internal server error"),
                    success_sse("must-not-run"),
                ],
            );

            let (actor, retries) = actor_under_test(
                &server,
                SessionKind::Subagent,
                sampler_no_retries(),
                spawn_transient_retry_enabled(Some(false)),
            )
            .await;
            with_search_replace(&actor).await;
            let submissions = server.request_count();

            let outcome = run_nested_turn(&actor, "req-nested-http-500-disabled").await;
            match outcome {
                Err(err) => assert_eq!(err.code, acp::Error::internal_error().code),
                Ok(_) => panic!("disabled nested HTTP 500 retries must stay terminal"),
            }
            pump_local_tasks().await;
            assert!(
                retrying_events(&retries).is_empty(),
                "disabled configuration must not Retrying: {:?}",
                retrying_events(&retries)
            );
            assert_eq!(
                failed_messages(&retries).len(),
                1,
                "terminal Failed without a retry"
            );
            assert_eq!(
                server.request_count(),
                submissions + 2,
                "edit sample plus one terminal HTTP 500"
            );
            let _ = std::fs::remove_file(&path);
            pump_local_tasks().await;
        });
    });
}

/// Nested HTTP 502 after an earlier tool call stays terminal. Nested 502 is not retried.
#[test]
fn nested_specialist_http_502_after_an_earlier_tool_call_does_not_retry() {
    on_session_stack(|| {
        run_current_thread(async {
            let server = MockInferenceServer::start_with_models(vec![MockModelEntry::new("test")])
                .await
                .expect("mock inference server");
            let path = scratch_file("502");
            scripted_sequence(
                &server,
                [
                    search_replace_sse(
                        "call_edit_502",
                        &path.to_string_lossy(),
                        "nested-edit-502\n",
                    ),
                    http_status(502, "bad gateway"),
                    success_sse("must-not-run"),
                ],
            );

            let (actor, retries) =
                actor_under_test(&server, SessionKind::Subagent, sampler_no_retries(), true).await;
            with_search_replace(&actor).await;
            let submissions = server.request_count();

            let outcome = run_nested_turn(&actor, "req-nested-http-502").await;
            let err = match outcome {
                Err(err) => err,
                Ok(_) => panic!("nested HTTP 502 must stay terminal"),
            };
            pump_local_tasks().await;
            assert_eq!(err.code, acp::Error::internal_error().code);
            let data = err.data.map(|value| value.to_string()).unwrap_or_default();
            assert!(
                data.contains("502")
                    || err.message.contains("502")
                    || err.message.to_ascii_lowercase().contains("bad gateway"),
                "terminal error must show the HTTP 502, got message={} data={data}",
                err.message
            );
            assert!(
                retrying_events(&retries).is_empty(),
                "nested HTTP 502 must not Retrying: {:?}",
                retrying_events(&retries)
            );
            let failed = failed_messages(&retries);
            assert_eq!(
                failed.len(),
                1,
                "one Failed for nested HTTP 502: {failed:?}"
            );
            assert_eq!(
                server.request_count(),
                submissions + 2,
                "edit sample plus one terminal HTTP 502"
            );
            let _ = std::fs::remove_file(&path);
            pump_local_tasks().await;
        });
    });
}
