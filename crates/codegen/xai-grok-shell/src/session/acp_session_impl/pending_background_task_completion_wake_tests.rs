//! RED: a queued bash-task completion wake (exit 0) must still be admitted and
//! processed when the preceding main turn exits on idle-timeout or
//! transient_retry_exhausted. Idle with the completed task unprocessed is the fail.
//!
//! The completed result lives only on `pending_notifications` (the actor-side
//! notification bridge), not as a pre-queued `pending_inputs` wake. That is the
//! live miss: a `<system-reminder> Background task ... completed (exit code: 0)`
//! rendered as the stalled turn failed, then empty idle.

use super::support::{completion_identity, create_test_actor, running_task_stub};
use super::*;
use crate::sampling::SamplingError;
use crate::sampling::error::map_sampling_err_to_acp;
use crate::session::persistence::PersistenceMsg;
use agent_client_protocol::v1::schema as acp;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

const TASK_ID: &str = "bg-watchdog-addendum";
const MAIN_PROMPT_ID: &str = "main-1";

fn completion_reminder() -> String {
    format!(
        "<system-reminder>\nBackground task {TASK_ID} completed (exit code: 0).\necho done\n</system-reminder>"
    )
}

fn bash_completed_on_bridge() -> PendingNotification {
    PendingNotification {
        prompt_id: format!("bash-completed-{TASK_ID}"),
        prompt_blocks: vec![acp::ContentBlock::Text(acp::TextContent::new(
            completion_reminder(),
        ))],
        priority: NotificationPriority::Later,
        source: NotificationSource::BashTaskCompleted {
            task_id: TASK_ID.to_string(),
        },
    }
}

fn text_blocks(text: &str) -> Vec<acp::ContentBlock> {
    vec![acp::ContentBlock::Text(acp::TextContent::new(text))]
}

fn main_turn_input(respond_to: oneshot::Sender<PromptTurnResult>) -> InputItem {
    InputItem {
        prompt_id: MAIN_PROMPT_ID.to_string(),
        prompt_blocks: text_blocks("main turn"),
        prompt_mode: PromptMode::Agent,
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

fn idle_timeout_turn_error() -> PromptTurnResult {
    Err(map_sampling_err_to_acp(SamplingError::IdleTimeout {
        elapsed_secs: 246,
    }))
}

fn transient_retry_exhausted_turn_error() -> PromptTurnResult {
    Err(acp::Error::internal_error().data(serde_json::json!({
        "message": "Stopped after 3 retries (error.kind idle_timeout).",
        "error_kind": "idle_timeout",
    })))
}

fn wake_is_queued_or_running(state: &State) -> bool {
    let reminder = completion_reminder();
    let in_pending_inputs = state.pending_inputs.iter().any(|item| {
        item.prompt_id.contains(TASK_ID)
            || item.prompt_id.contains("notifications")
            || item.prompt_blocks.iter().any(|block| match block {
                acp::ContentBlock::Text(text) => {
                    text.text.contains(&reminder) || text.text.contains("exit code: 0")
                }
                _ => false,
            })
    });
    let running = state.running_task.as_ref().is_some_and(|task| {
        task.prompt_id.contains(TASK_ID) || task.prompt_id.contains("notifications")
    });
    in_pending_inputs || running
}

fn wake_stranded_while_idle(state: &State) -> bool {
    let still_on_bridge = state.pending_notifications.iter().any(|n| match &n.source {
        NotificationSource::BashTaskCompleted { task_id } => task_id == TASK_ID,
        _ => n.prompt_id.contains(TASK_ID),
    });
    still_on_bridge && !state_is_busy(state) && !wake_is_queued_or_running(state)
}

async fn assert_queued_wake_survives_main_turn_error(result: PromptTurnResult) {
    let (gateway_tx, _) = tokio::sync::mpsc::unbounded_channel::<xai_acp_lib::AcpClientMessage>();
    let (persistence_tx, _) = tokio::sync::mpsc::unbounded_channel::<PersistenceMsg>();
    let actor = Arc::new(create_test_actor(0, 256_000, 85, gateway_tx, persistence_tx).await);

    let (main_tx, _main_rx) = oneshot::channel();
    let (completion_tx, _completion_rx) =
        mpsc::unbounded_channel::<super::turn_task::TurnCompletionMsg>();
    {
        let mut state = actor.state.lock().await;
        state.pending_inputs.push_back(main_turn_input(main_tx));
        state.running_task = Some(running_task_stub(MAIN_PROMPT_ID));
        SessionActor::push_pending_notification(&mut state, bash_completed_on_bridge());
        // Consecutive CoT reasoning-loop watchdog interrupts arm the
        // cancel wake barrier. Idle recovery still paints idle.
        state.notifications_suppressed = true;
    }
    if let Some(gate) = &actor.tool_context.task_wake_suppressed {
        gate.set(true);
    }
    actor
        .session_turn_active
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let identity = completion_identity(&actor);
    let (turn_succeeded, suppress_goal_continuation, infra_pause_message) =
        SessionActor::post_turn_goal_degradation_plan(&result);

    let owned = actor
        .handle_completion(
            MAIN_PROMPT_ID.to_string(),
            TurnEpoch::default(),
            &identity,
            result,
            Some(246_000),
        )
        .await;
    assert!(
        owned,
        "the dying main turn must own its idle-timeout / retry-exhausted completion"
    );

    actor.drain_monitor_buffer_to_pending().await;
    actor
        .apply_goal_turn_infra_then_maybe_turn_end(
            infra_pause_message,
            turn_succeeded,
            suppress_goal_continuation,
        )
        .await;
    actor.flush_stranded_interjections().await;
    SessionActor::maybe_start_running_task(actor.clone(), completion_tx.clone()).await;
    Arc::clone(&actor)
        .maybe_drain_notifications(completion_tx)
        .await;
    actor.emit_session_idle_if_idle().await;

    let mut state = actor.state.lock().await;
    let pending_ids: Vec<String> = state
        .pending_inputs
        .iter()
        .map(|item| item.prompt_id.clone())
        .collect();
    let running_id = state
        .running_task
        .as_ref()
        .map(|task| task.prompt_id.clone());
    let notification_sources: Vec<String> = state
        .pending_notifications
        .iter()
        .map(|n| format!("{:?}", n.source))
        .collect();
    assert!(
        wake_is_queued_or_running(&state) && !wake_stranded_while_idle(&state),
        "queued background-task completion wake (exit 0) must still be admitted and processed after the preceding main turn error; dropping to idle with the completed task unprocessed is the fail. pending_inputs={pending_ids:?} running={running_id:?} pending_notifications={notification_sources:?} busy={}",
        state_is_busy(&state),
    );
    if let Some(task) = state.running_task.take() {
        task.handle.abort();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn pending_background_task_completion_wake_is_not_dropped_when_turn_exits_on_idle_timeout() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(assert_queued_wake_survives_main_turn_error(
            idle_timeout_turn_error(),
        ))
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn pending_background_task_completion_wake_is_not_dropped_when_turn_exits_on_transient_retry_exhausted()
 {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(assert_queued_wake_survives_main_turn_error(
            transient_retry_exhausted_turn_error(),
        ))
        .await;
}
