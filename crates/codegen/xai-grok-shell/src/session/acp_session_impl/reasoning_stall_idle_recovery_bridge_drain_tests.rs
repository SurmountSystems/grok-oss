//! Original HB-14 strand: a completed background subagent/task already on
//! the notification bridge must still drain after reasoning-stall idle recovery.
//!
//! Distinct from `pending_background_task_completion_wake_tests.rs`: the
//! result lives only on `pending_notifications` (the actor-side bridge), not
//! as a pre-queued `pending_inputs` wake. Session 067245c9-2389-4bb4-b584-847d3064bd55 class.

use super::support::{completion_identity, create_test_actor, running_task_stub, subagent_summary};
use super::*;
use crate::sampling::SamplingError;
use crate::sampling::error::map_sampling_err_to_acp;
use crate::session::persistence::PersistenceMsg;
use agent_client_protocol::v1::schema as acp;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use xai_grok_tools::reminders::task_completion::format_subagent_completion;
use xai_grok_tools::reminders::wrap_reminder;

const MAIN_PROMPT_ID: &str = "main-1";
const SUBAGENT_ID: &str = "sa-watchdog-original";

fn main_turn_input(respond_to: oneshot::Sender<PromptTurnResult>) -> InputItem {
    InputItem {
        prompt_id: MAIN_PROMPT_ID.to_string(),
        prompt_blocks: vec![acp::ContentBlock::Text(acp::TextContent::new("hello"))],
        prompt_mode: PromptMode::default(),
        trace_gcs_config: None,
        artifact_tracker: None,
        client_identifier: None,
        screen_mode: None,
        verbatim: false,
        json_schema: None,
        input_origin: InputOrigin::from_prompt_id(MAIN_PROMPT_ID),
        task_wake_fallback: None,
        tool_overrides_update: None,
        respond_to,
        persist_ack: None,
        parsed_prompt_tx: None,
        initial_child_prompt_ready: None,
        queue_meta: None,
        queue_mutation_policy: QueueMutationPolicy::hidden(),
        send_now: false,
        unstick_retry: false,
        traceparent: None,
    }
}

fn subagent_completed_on_bridge() -> PendingNotification {
    let reminder = wrap_reminder(&format_subagent_completion(
        &subagent_summary(SUBAGENT_ID),
        Some("task_output"),
        None,
        None,
    ));
    PendingNotification {
        prompt_id: format!("subagent-completed-{SUBAGENT_ID}"),
        prompt_blocks: vec![acp::ContentBlock::Text(acp::TextContent::new(reminder))],
        priority: NotificationPriority::Later,
        source: NotificationSource::BashTaskCompleted {
            task_id: SUBAGENT_ID.to_string(),
        },
    }
}

fn result_is_processed(state: &State) -> bool {
    let in_pending = state.pending_inputs.iter().any(|item| {
        item.prompt_id.contains(SUBAGENT_ID)
            || item.prompt_id.contains("notifications")
            || item.prompt_blocks.iter().any(|block| match block {
                acp::ContentBlock::Text(text) => {
                    text.text.contains(SUBAGENT_ID) || text.text.contains("Background subagent")
                }
                _ => false,
            })
    });
    let running = state.running_task.as_ref().is_some_and(|task| {
        task.prompt_id.contains(SUBAGENT_ID) || task.prompt_id.contains("notifications")
    });
    in_pending || running
}

fn result_stranded_while_idle(state: &State) -> bool {
    let still_on_bridge = state.pending_notifications.iter().any(|n| match &n.source {
        NotificationSource::BashTaskCompleted { task_id } => task_id == SUBAGENT_ID,
        _ => n.prompt_id.contains(SUBAGENT_ID),
    });
    still_on_bridge && !state_is_busy(state) && !result_is_processed(state)
}

fn idle_timeout_turn_error() -> PromptTurnResult {
    Err(map_sampling_err_to_acp(SamplingError::IdleTimeout {
        elapsed_secs: 300,
    }))
}

/// After a main-turn reasoning-stall / idle-timeout recovery to idle, a
/// completed background subagent result already on the notification bridge
/// must still be processed (not stranded while the session paints idle).
#[tokio::test(flavor = "current_thread")]
async fn completed_background_subagent_result_is_not_stranded_after_reasoning_stall_idle_recovery()
{
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel::<
                xai_acp_lib::AcpClientMessage,
            >();
            let (persistence_tx, _) = tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
            let session = Arc::new(
                create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await,
            );
            let (main_tx, _main_rx) = oneshot::channel();
            let (completion_tx, _completion_rx) =
                mpsc::unbounded_channel::<super::turn_task::TurnCompletionMsg>();
            {
                let mut state = session.state.lock().await;
                state.pending_inputs.push_back(main_turn_input(main_tx));
                state.running_task = Some(running_task_stub(MAIN_PROMPT_ID));
                state
                    .pending_notifications
                    .push(subagent_completed_on_bridge());
                // Consecutive CoT reasoning-loop watchdog interrupts arm the
                // cancel wake barrier. Idle recovery still paints idle.
                state.notifications_suppressed = true;
            }
            if let Some(gate) = &session.tool_context.task_wake_suppressed {
                gate.set(true);
            }
            session
                .session_turn_active
                .store(true, std::sync::atomic::Ordering::SeqCst);

            let identity = completion_identity(&session);
            let result = idle_timeout_turn_error();
            let (turn_succeeded, suppress_goal_continuation, infra_pause_message) =
                SessionActor::post_turn_goal_degradation_plan(&result);
            let handled = session
                .handle_completion(
                    MAIN_PROMPT_ID.to_string(),
                    TurnEpoch::default(),
                    &identity,
                    result,
                    Some(300_000),
                )
                .await;
            assert!(handled, "main-turn idle-timeout completion must be accepted");
            session.drain_monitor_buffer_to_pending().await;
            session
                .apply_goal_turn_infra_then_maybe_turn_end(
                    infra_pause_message,
                    turn_succeeded,
                    suppress_goal_continuation,
                )
                .await;
            session.flush_stranded_interjections().await;
            SessionActor::maybe_start_running_task(session.clone(), completion_tx.clone()).await;
            Arc::clone(&session)
                .maybe_drain_notifications(completion_tx.clone())
                .await;
            session.emit_session_idle_if_idle().await;

            let mut state = session.state.lock().await;
            let pending_ids: Vec<&str> = state
                .pending_inputs
                .iter()
                .map(|item| item.prompt_id.as_str())
                .collect();
            let running_id = state
                .running_task
                .as_ref()
                .map(|task| task.prompt_id.as_str());
            let notification_sources: Vec<String> = state
                .pending_notifications
                .iter()
                .map(|n| format!("{:?}", n.source))
                .collect();
            assert!(
                result_is_processed(&state) && !result_stranded_while_idle(&state),
                "completed background subagent on the notification bridge must still drain after reasoning-stall idle recovery; pending={pending_ids:?} running={running_id:?} notifications={notification_sources:?} busy={}",
                state_is_busy(&state),
            );
            if let Some(task) = state.running_task.take() {
                task.handle.abort();
            }
        })
        .await;
}
