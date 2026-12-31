use super::attempt_runner::{
    InitialChildPromptReadiness, OneTurnAttemptInput, OneTurnAttemptOutcome, OneTurnTraceCapture,
    OneTurnUsageInput, capture_and_fold_one_turn_usage, run_one_turn_attempt,
    wait_initial_child_prompt_readiness,
};
use super::prompt_turn_receipt::{
    ACTIVE_MESSAGE_RECEIPT_CAPACITY, AdmissionSettlement, FinalPromptTurnReceipt,
    PromptTurnReceiptDrain, PromptTurnReceiptOutcome, PromptTurnSettlementInput,
    reduce_prompt_turn_settlement,
};
use super::start_artifact_publication::{
    PreparedStartArtifacts, PublicationBoundary, StartArtifactPublication,
};
use super::*;
use crate::agent::remote_config::task_model_policy::{
    TaskModelSelection, selection_telemetry_kind,
};
use crate::upload::trace::PromptMetadataParams;
use xai_grok_sampling_types::ReasoningEffort;
use xai_grok_telemetry::events::{SubagentModelOverrideRejected, SubagentModelRejectionReason};
use xai_grok_telemetry::region;
use xai_grok_telemetry::region::Parent;
use xai_grok_telemetry::subagent_spawn::{SubagentSpawnPhase, phase_region};
use xai_grok_tools::implementations::grok_build::task::model_policy;
use xai_grok_tools::implementations::grok_build::task::types::ActiveAgentMessageSource;
use xai_grok_tools::implementations::grok_build::task::types::SubagentCapabilityModeExt;
use xai_grok_tools::implementations::{grok_build, opencode};
use xai_grok_tools::types::tool::ToolKind;
static SUBAGENTS_ACTIVE: xai_grok_telemetry::activity::ActivityGauge =
    xai_grok_telemetry::activity::ActivityGauge::work(
        xai_grok_telemetry::activity::SUBAGENTS_ACTIVE_KEY,
    );
/// Bounds each parent-side await in the child completion path. The parent's biased select polls its event channels ahead of `cmd_rx`, so a busy turn can starve `cmd_rx` and park a completed child (leaking its session thread, fs watchers, and fds) forever.
/// Test builds use a shorter bound. Four sequential sites at 30s cannot finish inside the wake tests' 45s watchdog when the parent does not answer.
#[cfg(not(test))]
pub(super) const PARENT_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(test)]
pub(super) const PARENT_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// `PARENT_ACK_TIMEOUT`-bounded acks in the completion path: usage fold,
/// not-applied mark, list_tasks snapshot, notification reparent.
const PARENT_ACK_SITES: u128 = 4;
pub(super) fn agent_memory_scope_for_mode(
    scope: Option<xai_grok_agent::config::MemoryScope>,
    mode: crate::config::MemoryMode,
) -> Option<xai_grok_agent::config::MemoryScope> {
    scope.filter(|_| !mode.is_v2())
}
const _: () = assert!(
    PARENT_ACK_SITES * PARENT_ACK_TIMEOUT.as_millis()
        <= crate::session::acp_session::SUBAGENT_USAGE_DRAIN.as_millis(),
    "sequential parent acks must fit the turn-freeze usage drain; a new \
     PARENT_ACK_TIMEOUT-bounded await must bump PARENT_ACK_SITES"
);
/// Bounds each read of the child session's own actors (chat state, signals) in the completion path. They are spawned on the child session's current-thread runtime, so a tool synchronously blocking that thread freezes them together with the session actor; teardown must still reach
/// Shutdown on the cheap fallbacks.
#[cfg(not(test))]
pub(super) const CHILD_ACTOR_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Several child-actor misses at 10s each overrun the wake tests' 45s watchdog.
#[cfg(test)]
pub(super) const CHILD_ACTOR_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// One bounded query against a child-session actor, degrading to `fallback`
/// when the actor never answers.
pub(super) async fn child_actor_query<T>(
    what: &'static str,
    query: impl std::future::Future<Output = T>,
    fallback: T,
) -> T {
    match tokio::time::timeout(CHILD_ACTOR_ACK_TIMEOUT, query).await {
        Ok(value) => value,
        Err(_) => {
            tracing::warn!(
                query = what,
                "child actor did not answer in time; using fallback"
            );
            fallback
        }
    }
}
/// Fallback when the usage fold missed: ask the parent session to mark the bill incomplete (sticky + pin-aware ledger marks); if the parent doesn't ack, mark the shared coordinator's report-level sticky directly.
/// A merely-slow parent can later apply both the queued fold and this mark; both are idempotent, so the worst case is a conservative incomplete flag, never a double-count.
/// (Distinct from `SessionActor::mark_subagent_usage_not_applied`, which is the parent-side coordinator-only mark.)
pub(super) async fn mark_child_usage_not_applied_with_fallback(
    parent_cmd_tx: Option<&mpsc::UnboundedSender<SessionCommand>>,
    subagent_event_tx: &mpsc::UnboundedSender<SubagentEvent>,
    parent_session_id: &str,
    parent_prompt_id: Option<String>,
) {
    // One site in `PARENT_ACK_SITES`: the parent mark and the coordinator
    // fallback share this deadline. The coordinator ack used to be a bare
    // `ack.await`, so a reply that never came parked the child forever.
    let ack_deadline = tokio::time::Instant::now() + PARENT_ACK_TIMEOUT;
    let marked_by_parent = if let Some(cmd_tx) = parent_cmd_tx {
        let (respond_to, ack) = oneshot::channel();
        if cmd_tx
            .send(SessionCommand::MarkSubagentUsageNotApplied {
                parent_prompt_id: parent_prompt_id.clone(),
                respond_to,
            })
            .is_ok()
        {
            matches!(tokio::time::timeout_at(ack_deadline, ack).await, Ok(Ok(())))
        } else {
            false
        }
    } else {
        false
    };
    if !marked_by_parent && let Some(pid) = parent_prompt_id {
        let (respond_to, ack) = oneshot::channel();
        if subagent_event_tx
            .send(SubagentEvent::MarkUsageNotApplied(
                SubagentMarkUsageNotAppliedRequest {
                    parent_session_id: parent_session_id.to_string(),
                    prompt_id: pid,
                    respond_to,
                },
            ))
            .is_ok()
        {
            let _ = tokio::time::timeout_at(ack_deadline, ack).await;
        }
    }
}
/// Bounded turn-message take from the child's chat state. A take the actor never answers — wedged (timeout) or gone (dropped channel) — is a recorded miss; `complete_prompt_trace` must not mistake it for a genuinely empty turn.
pub(super) async fn take_child_turn_messages(
    cmd_tx: &mpsc::UnboundedSender<SessionCommand>,
    upload_deadline: tokio::time::Instant,
) -> crate::upload::turn::TurnMessages {
    use crate::upload::turn::{MissingTurnMessages, TurnMessages};
    let (tx, rx) = tokio::sync::oneshot::channel();
    if cmd_tx
        .send(SessionCommand::TakeTurnMessages { respond_to: tx })
        .is_err()
    {
        return TurnMessages::Missing(MissingTurnMessages::ChannelDropped);
    }
    match tokio::time::timeout(
        crate::upload::trace::blocking_attempt_budget(upload_deadline),
        rx,
    )
    .await
    {
        Ok(Ok(taken)) => taken.into(),
        Ok(Err(_)) => {
            tracing::warn!("TakeTurnMessages responder dropped; recording the miss");
            TurnMessages::Missing(MissingTurnMessages::ChannelDropped)
        }
        Err(_) => {
            tracing::warn!("TakeTurnMessages not answered in time; recording the miss");
            TurnMessages::Missing(MissingTurnMessages::TakeTimedOut)
        }
    }
}
/// Bounded out-of-band streaming-capture take: a wedged child actor skips the
/// capture instead of parking teardown.
pub(super) async fn take_child_streaming_partial(
    cmd_tx: &mpsc::UnboundedSender<SessionCommand>,
    upload_deadline: tokio::time::Instant,
    prompt_id: String,
    committed: bool,
    model_id: Option<String>,
) -> Option<crate::session::acp_session::StreamingTurnCapture> {
    tokio::time::timeout(
        crate::upload::trace::blocking_attempt_budget(upload_deadline),
        crate::upload::turn::take_streaming_partial(cmd_tx, prompt_id, committed, model_id),
    )
    .await
    .unwrap_or_else(|_| {
        tracing::warn!("TakeStreamingCapture not answered in time; skipping capture");
        None
    })
}
/// Bounded conversation-global resolved-model read for `turn_result.json`,
/// falling back to `configured` when the child actor is wedged or has served
/// no assistant turn.
pub(super) async fn resolve_child_model(
    cmd_tx: &mpsc::UnboundedSender<SessionCommand>,
    upload_deadline: tokio::time::Instant,
    configured: Option<String>,
) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let resolved = if cmd_tx
        .send(SessionCommand::GetModelMetadata { responds_to: tx })
        .is_ok()
    {
        match tokio::time::timeout(
            crate::upload::trace::blocking_attempt_budget(upload_deadline),
            rx,
        )
        .await
        {
            Ok(meta) => meta.unwrap_or_default().resolved_model_id,
            Err(_) => {
                tracing::warn!("GetModelMetadata not answered in time; using configured model");
                None
            }
        }
    } else {
        None
    };
    resolved.or(configured)
}
/// Snapshot goal-internal task ids, tag them goal-turn origin, then reparent surviving background tasks (monitors, bg commands) from the child to the parent's notification bridge. Both awaits ride the parent terminal actor's channel and are bounded so the child Shutdown stays reachable behind a starved actor.
pub(super) async fn reparent_surviving_child_tasks(
    parent_tb: &std::sync::Arc<dyn xai_grok_tools::computer::types::TerminalBackend>,
    parent_notif_handle: &xai_grok_tools::notification::types::ToolNotificationHandle,
    parent_cmd_tx: Option<&mpsc::UnboundedSender<SessionCommand>>,
    child_session_id: &str,
    parent_session_id: &str,
    surface_completion: bool,
) {
    if !surface_completion {
        match tokio::time::timeout(PARENT_ACK_TIMEOUT, parent_tb.list_tasks()).await {
            Ok(tasks) => {
                let reparented_task_ids: Vec<String> = tasks
                    .into_iter()
                    .filter(|t| {
                        !t.completed && t.owner_session_id.as_deref() == Some(child_session_id)
                    })
                    .map(|t| t.task_id)
                    .collect();
                if !reparented_task_ids.is_empty()
                    && let Some(cmd_tx) = parent_cmd_tx
                {
                    let _ = cmd_tx.send(SessionCommand::RecordGoalTurnTaskIds {
                        task_ids: reparented_task_ids,
                    });
                }
            }
            Err(_) => {
                tracing::warn!(
                    child_session_id = %child_session_id,
                    parent_session_id = %parent_session_id,
                    "list_tasks not answered in time; skipping goal-turn task-id recording"
                );
            }
        }
    }
    let parent_backend_weak = std::sync::Arc::downgrade(parent_tb);
    if tokio::time::timeout(
        PARENT_ACK_TIMEOUT,
        parent_tb.reparent_notifications(
            child_session_id,
            parent_session_id,
            parent_notif_handle.clone(),
            parent_backend_weak,
        ),
    )
    .await
    .is_err()
    {
        tracing::warn!(
            child_session_id = %child_session_id,
            parent_session_id = %parent_session_id,
            "reparent_notifications not acked in time; proceeding to child shutdown"
        );
    }
}
#[cfg(not(test))]
const INITIAL_PROMPT_ADMISSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Wake tests admit on a mock server. A 30s miss plus later parent acks overruns the 45s watchdog.
#[cfg(test)]
const INITIAL_PROMPT_ADMISSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
const CHILD_COMPLETION_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const WAKE_START_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const WAKE_START_HOLD_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
fn wake_flush_timeout(hold_ack: bool) -> std::time::Duration {
    if hold_ack {
        WAKE_START_HOLD_ACK_TIMEOUT
    } else {
        WAKE_START_FLUSH_TIMEOUT
    }
}
#[derive(Clone)]
enum WakePersistenceContext {
    Ordinary,
    Wake {
        prior: crate::session::persistence::WakeSummaryState,
    },
}
impl WakePersistenceContext {
    fn turn_number(&self, ordinary: Option<u64>) -> u64 {
        match self {
            Self::Ordinary => ordinary.unwrap_or(0),
            Self::Wake { prior } => prior.next_trace_turn,
        }
    }
    async fn persist_start(
        &self,
        persistence_tx: &mpsc::UnboundedSender<crate::session::persistence::PersistenceMsg>,
        start: crate::session::persistence::WakeStart,
        abort: tokio_util::sync::CancellationToken,
        hold_ack: bool,
    ) -> bool {
        let Self::Wake { .. } = self else {
            return true;
        };
        let (respond_to, response_rx) = oneshot::channel();
        if persistence_tx
            .send(crate::session::persistence::PersistenceMsg::WakeStart {
                start,
                abort,
                respond_to,
            })
            .is_err()
        {
            return false;
        }
        let response = async move {
            if hold_ack {
                std::future::pending().await
            } else {
                response_rx.await
            }
        };
        matches!(
            tokio::time::timeout(wake_flush_timeout(hold_ack), response).await,
            Ok(Ok(Ok(())))
        )
    }
    async fn abort(
        &self,
        persistence_tx: &mpsc::UnboundedSender<crate::session::persistence::PersistenceMsg>,
        hold_ack: bool,
        subagent_id: &str,
        turn_number: u64,
    ) {
        let Self::Wake { prior } = self else {
            return;
        };
        let (respond_to, response_rx) = oneshot::channel();
        if persistence_tx
            .send(crate::session::persistence::PersistenceMsg::WakeAbort {
                prior: prior.clone(),
                respond_to,
            })
            .is_err()
        {
            return;
        }
        let response = async move {
            if hold_ack {
                std::future::pending().await
            } else {
                response_rx.await
            }
        };
        if tokio::time::timeout(wake_flush_timeout(hold_ack), response)
            .await
            .is_err()
        {
            tracing::warn!(
                subagent_id,
                turn_number,
                "wake abort did not persist before the deadline"
            );
        }
    }
}
/// `None` on resume: the source model stays pinned.
pub(super) fn explicit_tool_model(
    overrides: &SubagentRuntimeOverrides,
    is_resume: bool,
) -> Option<(String, TaskModelSelection)> {
    let ModelOverrideProvenance::Tool { selection } = overrides.model_override_provenance else {
        return None;
    };
    if is_resume {
        return None;
    }
    overrides.model.clone().map(|model| (model, selection))
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TaskModelAdmissionError {
    HiddenSelection,
    Unavailable(String),
}
/// The originating mode is enforced before availability, whatever the catalog says now.
pub(super) fn admit_explicit_tool_model(
    requested: &str,
    selection: TaskModelSelection,
    available: &indexmap::IndexMap<String, crate::agent::config::ModelEntry>,
    is_session_auth: bool,
) -> Result<(), TaskModelAdmissionError> {
    match selection {
        TaskModelSelection::Inherited => Err(TaskModelAdmissionError::HiddenSelection),
        TaskModelSelection::Selectable => {
            crate::agent::remote_config::task_model_error_for_catalog(
                requested,
                available,
                is_session_auth,
            )
            .map_or(Ok(()), |message| {
                Err(TaskModelAdmissionError::Unavailable(message))
            })
        }
    }
}
/// Inputs for the turn-end decision inside `run_shell_child_body`.
pub(crate) struct HandleRequestTurnEnd<'a> {
    pub cmd_tx: &'a tokio::sync::mpsc::UnboundedSender<crate::session::SessionCommand>,
    pub events: &'a tokio::sync::mpsc::UnboundedSender<
        xai_grok_tools::implementations::grok_build::task::types::SubagentEvent,
    >,
    pub subagent_id: &'a str,
    pub parent_depth: u32,
    pub child_depth: u32,
    pub output: &'a str,
    pub cancelled: bool,
    pub spawned_child_still_running: bool,
}

/// Returns true when this turn sent Shutdown.
/// `run_shell_child_body` calls this before `end_local_session`.
/// An L2 that is not cancelled, and whose output does not name `.agents/reports/`,
/// returns false and does not shut down.
/// An L2 that names that path records `RecordOwnReport`, then shuts down.
/// An L3 still shuts down. A cancelled L2 still shuts down.
/// A still-running nested agent also stays, without Shutdown.
pub(crate) fn apply_handle_request_turn_end(end: HandleRequestTurnEnd<'_>) -> bool {
    if end.spawned_child_still_running {
        return false;
    }
    let is_l2 = end.parent_depth == 0 && end.child_depth <= 1;
    // Stay: L2, not cancelled, output does not name `.agents/reports/`.
    if is_l2 && !end.cancelled && !end.output.contains(".agents/reports/") {
        return false;
    }
    if is_l2 && end.output.contains(".agents/reports/") {
        let (respond_to, _ack) = tokio::sync::oneshot::channel();
        let event =
            xai_grok_tools::implementations::grok_build::task::types::SubagentEvent::RecordOwnReport {
                subagent_id: end.subagent_id.to_owned(),
                respond_to,
            };
        let _ = end.events.send(event);
    }
    super::child_runtime::shutdown_child_session_on_turn_end(end.cmd_tx, false)
}

fn shell_child_thread_failed(reason: &str) -> ChildRunOutput<ShellCompletionData> {
    ChildRunOutput {
        result: SubagentResult {
            success: false,
            error: Some(reason.to_owned()),
            ..Default::default()
        },
        completion_data: ShellCompletionData::default(),
        snapshot_ref: None,
    }
}

#[tracing::instrument(
    name = "subagent.handle_request",
    skip_all,
    fields(
        subagent_id = %run.request.id,
        parent_session_id = %ctx.parent_session_id,
        subagent_type = %run.request.subagent_type,
    )
)]
pub(crate) async fn run_shell_child(
    run: grok_build::task::coordinator::ChildRunRequest<ShellChildRuntime>,
    ctx: SubagentSpawnContext,
    completion_data: ShellCompletionData,
    gateway: GatewaySender,
    spawn_root: Option<tracing::Span>,
) -> ChildRunOutput<ShellCompletionData> {
    // The shell-child poll frame overflows the 2 MiB test-thread stack (the
    // wake ABRTs) and, on that same current_thread runtime, keeps the
    // coordinator from finishing spawn inside 45s. Drive the body on a worker
    // stack. This task only awaits the oneshot, so the test runtime can poll.
    const SHELL_CHILD_STACK: usize = 16 * 1024 * 1024;
    let (tx, rx) = tokio::sync::oneshot::channel();
    // A test's per-thread grok home must follow the child onto its worker thread, or the
    // child resolves the process-wide GROK_HOME that other tests repoint and delete. It is
    // always None in production.
    let test_grok_home = xai_dirs::thread_grok_home_for_tests();
    let spawned = std::thread::Builder::new()
        .name("shell-child-run".into())
        .stack_size(SHELL_CHILD_STACK)
        .spawn(move || {
            let _test_grok_home = test_grok_home
                .as_deref()
                .map(xai_dirs::set_thread_grok_home_for_tests);
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => return,
            };
            let local = tokio::task::LocalSet::new();
            let output = local.block_on(
                &runtime,
                run_shell_child_body(run, ctx, completion_data, gateway, spawn_root),
            );
            let _ = tx.send(output);
        });
    if spawned.is_err() {
        return shell_child_thread_failed("shell child run thread did not start");
    }
    // Do not join the worker here. A join on this current_thread runtime would
    // block the scheduler the same way an unbounded recv would.
    match rx.await {
        Ok(output) => output,
        Err(_) => shell_child_thread_failed("shell child run thread exited before returning"),
    }
}

async fn run_shell_child_body(
    run: grok_build::task::coordinator::ChildRunRequest<ShellChildRuntime>,
    mut ctx: SubagentSpawnContext,
    mut completion_data: ShellCompletionData,
    gateway: GatewaySender,
    mut spawn_root: Option<tracing::Span>,
) -> ChildRunOutput<ShellCompletionData> {
    if let Some(tp) = run.request.spawn_root.traceparent() {
        xai_grok_otel::link_current_span_to_meta(&serde_json::json!({ "traceparent": tp }));
    }
    let grok_build::task::coordinator::ChildRunRequest {
        mut request,
        cancellation: cancel_token,
        reporter,
        attempt_id: attempt_identity,
        generation: target_generation,
        mut agent_message_sender,
        wake_origin,
        queued_for,
        session_running,
        agent_address,
        spawner_session_id: _,
    } = run;
    let is_wake = wake_origin.is_some();
    let (wake_message_source, wake_message_id) = match wake_origin {
        Some(origin) => (Some(origin.source), Some(origin.message_id)),
        None => (None, None),
    };
    // The parked continue is already on the coordinator. Answer it before
    // setup can reject the oneshot. A later note is a no-op if this one
    // already admitted the same id.
    #[cfg(test)]
    if is_wake && ctx.fail_start_metadata_write {
        reporter.note_skipped_metadata_wake().await;
    }
    let Some(agent_id) = xai_message_delivery_core::AgentId::from_uuid_v7(request.id.clone())
    else {
        let completion_data = ShellCompletionData {
            attempt_id: None,
            turn_number: None,
            ..completion_data
        };
        return child_run_output(
            failure_result(&request, "Subagent id must be a UUIDv7"),
            completion_data,
            None,
        );
    };
    request.id = agent_id.to_string();
    let start = std::time::Instant::now();
    let spawn_timer = xai_grok_telemetry::subagent_spawn::SubagentSpawnTimer::new_shared();
    if let Some(queued) = queued_for {
        spawn_timer.record(SubagentSpawnPhase::QueueWait, queued);
    }
    let spawn_prepare_span = phase_region(SubagentSpawnPhase::SpawnPrepare);
    crate::waterfall::mark(&request.id, crate::waterfall::stage::CHILD_ENTER);
    let attempt_id = Some(attempt_identity.to_string());
    if request.owner.is_workflow() && cancel_token.is_cancelled() {
        return child_run_output(
            cancelled_result(&request, "Subagent was cancelled"),
            completion_data,
            None,
        );
    }
    let resume_source = if is_wake {
        #[cfg(test)]
        {
            ctx.run_shell_child_harness
                .as_ref()
                .map(|harness| harness.meta_dir.as_path())
                .or_else(|| {
                    ctx.setup_failure
                        .as_ref()
                        .map(SubagentSetupFailure::meta_dir)
                })
                .and_then(|meta_dir| {
                    durable_resume_source_from_meta(
                        &meta_dir.join("meta.json"),
                        &ctx.parent_session_id,
                    )
                })
                .or_else(|| {
                    durable_resume_source_for(&request.id, &ctx.parent_session_id, &ctx.parent_cwd)
                })
        }
        #[cfg(not(test))]
        {
            durable_resume_source_for(&request.id, &ctx.parent_session_id, &ctx.parent_cwd)
        }
    } else if let Some(resume_id) = request
        .resume_from
        .as_deref()
        .filter(|s| xai_tool_types::is_not_sentinel(s))
    {
        match reporter
            .resume_source(resume_id, &ctx.parent_session_id)
            .await
        {
            SubagentResumeLookup::Active => {
                let error = format!(
                    "Cannot resume from subagent '{resume_id}': it is still running. \
                     Wait for it to complete before resuming."
                );
                return child_run_output(failure_result(&request, &error), completion_data, None);
            }
            SubagentResumeLookup::Completed(info) => Some(ResumeSourceData::from(*info)),
            SubagentResumeLookup::Missing => {
                match durable_resume_source_for(resume_id, &ctx.parent_session_id, &ctx.parent_cwd)
                {
                    Some(info) => Some(info),
                    None => {
                        let error = format!(
                            "Cannot resume from subagent '{resume_id}': not found. \
                             The subagent may have been evicted or the ID is invalid."
                        );
                        return child_run_output(
                            failure_result(&request, &error),
                            completion_data,
                            None,
                        );
                    }
                }
            }
        }
    } else {
        None
    };
    if is_wake && resume_source.is_none() {
        let error = format!(
            "Cannot reactivate subagent '{}': persisted session state is unavailable.",
            request.id
        );
        return child_run_output(failure_result(&request, &error), completion_data, None);
    }
    if let Some(source) = resume_source.as_ref() {
        request.subagent_type = source.subagent_type.clone();
        let _ = reporter
            .set_resolved_subagent_type(source.subagent_type.clone())
            .await;
    }
    let Some(mut definition) = resolve_agent_definition(&request.subagent_type, &ctx) else {
        let msg = format!("Unknown subagent type: {}", request.subagent_type);
        return child_run_output(failure_result(&request, &msg), completion_data, None);
    };
    match gate_subagent_type(&request.subagent_type, &ctx) {
        SubagentValidateTypeOutcome::Disabled => {
            let msg = format!(
                "Subagent '{}' is disabled via [subagents.toggle] in config.toml",
                request.subagent_type
            );
            return child_run_output(failure_result(&request, &msg), completion_data, None);
        }
        SubagentValidateTypeOutcome::NotAllowed { allowed } => {
            let msg = format!(
                "agent can only spawn: {}; '{}' not allowed",
                allowed.join(", "),
                request.subagent_type
            );
            return child_run_output(failure_result(&request, &msg), completion_data, None);
        }
        SubagentValidateTypeOutcome::Ok => {}
        _ => {
            let msg = format!("Cannot validate subagent '{}'", request.subagent_type);
            return child_run_output(failure_result(&request, &msg), completion_data, None);
        }
    }
    resolve_subagent_toolset(
        &request.subagent_type,
        request.runtime_overrides.harness_agent_type.as_deref(),
        &ctx,
        &mut definition,
    );
    let cwd = ctx
        .parent_session_info
        .as_ref()
        .map(|i| std::path::Path::new(&i.cwd));
    let mut effective_runtime = xai_grok_subagent_resolution::resolve_runtime_config(
        &request.subagent_type,
        &request.runtime_overrides,
        &ctx.subagent_roles,
        &ctx.subagent_personas,
        cwd,
        &definition,
    );
    let prompt = request.prompt.clone();
    if let Some(ref err) = effective_runtime.persona_error {
        tracing::error!(
            subagent_id = %request.id,
            error = err,
            "Persona resolution failed, aborting subagent spawn"
        );
        return child_run_output(failure_result(&request, err), completion_data, None);
    }
    if let Some(ref warn) = effective_runtime.role_prompt_warning {
        tracing::warn!(
            subagent_id = %request.id,
            warning = warn,
            "Role prompt_file degraded, continuing without role prompt"
        );
    }
    if let Some(ref source) = resume_source {
        if request.runtime_overrides.model.is_some() {
            tracing::debug!(
                subagent_id = %request.id,
                "Ignoring caller model override on resume; source model will be pinned"
            );
        }
        effective_runtime.model = None;
        if let Err(e) = xai_grok_subagent_resolution::validate_resume_identity(
            &request.subagent_type,
            request.runtime_overrides.persona.as_deref(),
            source,
        ) {
            return child_run_output(
                failure_result(&request, &e.to_string()),
                completion_data,
                None,
            );
        }
    }
    if let Some((requested, selection)) =
        explicit_tool_model(&request.runtime_overrides, resume_source.is_some())
        && let Err(error) = admit_explicit_tool_model(
            &requested,
            selection,
            &ctx.available_models,
            ctx.auth_manager
                .current_or_expired()
                .is_some_and(|a| a.is_session_auth()),
        )
    {
        let message = match error {
            TaskModelAdmissionError::HiddenSelection => {
                xai_grok_telemetry::session_ctx::log_event(SubagentModelOverrideRejected {
                    parent_session_id: request.parent_session_id.clone(),
                    owner: telemetry_owner_kind(&request),
                    reason: SubagentModelRejectionReason::HiddenSelection,
                });
                model_policy::hidden_selection_message(model_policy::MODEL_PARAM)
            }
            TaskModelAdmissionError::Unavailable(message) => message,
        };
        return child_run_output(failure_result(&request, &message), completion_data, None);
    }
    let worktree_path = if let Some(ref source) = resume_source {
        if effective_runtime.isolation != xai_tool_types::SubagentIsolationMode::None
            && source.worktree_path.is_none()
        {
            tracing::info!(
                subagent_id = %request.id,
                "Ignoring isolation=worktree override: resumed source had no worktree"
            );
        }
        match source.worktree_path.as_deref() {
            None => None,
            Some(dest) => {
                match resume_worktree_action(dest.is_dir(), source.snapshot_ref.as_deref()) {
                    ResumeWorktreeAction::Reuse => Some(dest.to_path_buf()),
                    ResumeWorktreeAction::Rehydrate => {
                        let snapshot_ref = source.snapshot_ref.clone().unwrap_or_default();
                        let source_repo = resolve_subagent_source_repo(&ctx);
                        match crate::session::worktree::rehydrate_subagent_worktree(
                            dest,
                            &source_repo,
                            &snapshot_ref,
                            Some(source.subagent_id.as_str()),
                        )
                        .await
                        {
                            Ok(path) => {
                                tracing::info!(
                                    subagent_id = %request.id,
                                    worktree_path = %path.display(),
                                    snapshot_ref = %snapshot_ref,
                                    "Rehydrated subagent worktree from snapshot for resume"
                                );
                                Some(path)
                            }
                            Err(e) => {
                                tracing::warn!(
                                    subagent_id = %request.id,
                                    error = %e,
                                    "Failed to rehydrate subagent worktree, falling back to shared workspace"
                                );
                                None
                            }
                        }
                    }
                    ResumeWorktreeAction::Shared => {
                        tracing::warn!(
                            subagent_id = %request.id,
                            worktree = %dest.display(),
                            "Resumed subagent worktree dir missing with no snapshot; using shared workspace"
                        );
                        None
                    }
                }
            }
        }
    } else if effective_runtime.isolation != xai_tool_types::SubagentIsolationMode::None {
        let source_cwd = parent_source_cwd(&ctx);
        let dest = match crate::session::worktree::worktree_base_dir_for_source(&source_cwd) {
            Ok(base) => base.join(format!("subagent-{}", request.id)),
            Err(e) => {
                tracing::warn!(
                    subagent_id = %request.id,
                    error = %e,
                    "Could not resolve worktree base dir, using temp dir for subagent worktree"
                );
                std::env::temp_dir()
                    .join("grok-subagent-worktrees")
                    .join(&request.id)
            }
        };
        let source_clone = source_cwd;
        let subagent_id = request.id.clone();
        let creation_mode: xai_fast_worktree::CreationMode = ctx.worktree_type.into();
        let btrfs_delegate = crate::session::worktree::btrfs_delegate_from_env();
        let (grove_enabled, grove_gate_source) =
            crate::util::config::grove_worktree_gate(ctx.remote_settings.as_ref());
        let worktree_create_span = region!(
            "subagent_spawn.worktree_create",
            Parent::Explicit(spawn_prepare_span.span())
        );
        let create_span = worktree_create_span.span().clone();
        let created = match tokio::task::spawn_blocking(move || {
            create_span.in_scope(|| {
                let mut builder = xai_fast_worktree::WorktreeBuilder::new(&source_clone, &dest)
                    .working_tree_mode(xai_fast_worktree::WorkingTreeMode::PreserveWorkingTree)
                    .creation_mode(creation_mode)
                    .worktree_kind(xai_fast_worktree::WorktreeKind::Subagent)
                    .session_id(subagent_id);
                if let Some(opts) =
                    crate::util::config::grove_worktree_opts_if_enabled(grove_enabled)
                {
                    builder = builder.grove_worktree(opts);
                }
                if let Some(delegate) = btrfs_delegate {
                    builder = builder.btrfs_delegate(delegate);
                }
                builder.create()
            })
        })
        .await
        {
            Ok(Ok(report)) => {
                tracing::info!(
                    subagent_id = %request.id,
                    worktree_path = %report.worktree_path.display(),
                    commit = %report.commit,
                    resolved_strategy = report.resolved_strategy,
                    skipped = %xai_fast_worktree::render_arm_skips(&report.skipped),
                    grove_worktree = grove_enabled,
                    grove_gate_source,
                    "Created isolated worktree for subagent"
                );
                Some(report.worktree_path)
            }
            Ok(Err(e)) => {
                tracing::warn!(
                    subagent_id = %request.id,
                    error = %e,
                    resolved_strategy = "none",
                    skipped = "",
                    grove_worktree = grove_enabled,
                    grove_gate_source,
                    "Failed to create worktree (grove gate {grove_gate_source}), falling back to shared workspace"
                );
                None
            }
            Err(e) => {
                tracing::warn!(
                    subagent_id = %request.id,
                    error = %e,
                    resolved_strategy = "none",
                    skipped = "",
                    grove_worktree = grove_enabled,
                    grove_gate_source,
                    "Worktree creation task panicked (grove gate {grove_gate_source}), falling back to shared workspace"
                );
                None
            }
        };
        worktree_create_span.close();
        created
    } else {
        None
    };
    let worktree_freshly_created = resume_source.is_none() && worktree_path.is_some();
    if let Some(root) = &spawn_root {
        let isolation = if worktree_path.is_some() {
            "worktree"
        } else {
            "shared"
        };
        root.record("isolation", isolation);
    }
    if let Some(raw_cwd) = request.cwd.as_deref() {
        match sanitize_cwd_value(raw_cwd) {
            Some(cwd_path) => {
                if worktree_path.is_none() && resume_source.is_none() {
                    let p = Path::new(&cwd_path);
                    if !p.is_dir() {
                        let msg = if p.exists() {
                            format!("cwd \"{cwd_path}\" exists but is not a directory")
                        } else {
                            format!("cwd \"{cwd_path}\" does not exist")
                        };
                        return child_run_output(
                            failure_result(&request, &msg),
                            completion_data,
                            None,
                        );
                    }
                }
                request.cwd = Some(cwd_path);
            }
            None => request.cwd = None,
        }
    }
    if effective_runtime.reasoning_effort.is_some() || effective_runtime.capability_mode.is_some() {
        tracing::info!(
            subagent_id = %request.id,
            reasoning_effort = ?effective_runtime.reasoning_effort,
            capability_mode = ?effective_runtime.capability_mode,
            "Resolved runtime overrides for subagent"
        );
    }
    effective_runtime.capability_mode = xai_grok_subagent_resolution::intersect_capability_modes(
        effective_runtime.capability_mode,
        definition.capability_mode,
    );
    definition.capability_mode = effective_runtime.capability_mode;
    // Heap-build the next piece so this frame does not store it.
    Box::pin(async move {
    let child_depth = request
        .runtime_overrides
        .spawn_depth
        .unwrap_or(ctx.parent_depth + 1);
    let tools_before_policy = definition.tool_config.tools.len();
    // Only L1 grants spawn_subagent. An L2 spawn is an L3 specialist even
    // when the numeric depth is still under max (a coordinator request).
    let allow_nested_subagents = xai_grok_subagent_resolution::spawned_agent_may_spawn(
        ctx.parent_depth,
        child_depth,
        ctx.subagents_max_depth,
    );
    // 0016 4.5: L2 coordinators, including general-purpose, drop grep/read/edit/write
    // unless capability_mode is All. L3 (allow_nested_subagents false) keeps implement tools.
    xai_grok_subagent_resolution::apply_child_tool_policy(
        &mut definition,
        effective_runtime.capability_mode,
        allow_nested_subagents,
    );
    if let Some(mode) = effective_runtime.capability_mode {
        tracing::info!(
            subagent_id = %request.id,
            capability_mode = ?mode,
            tools_remaining = definition.tool_config.tools.len(),
            "Applied capability mode filter to agent tool config"
        );
    }
    if !allow_nested_subagents && definition.tool_config.tools.len() < tools_before_policy {
        tracing::info!(
            subagent_id = %request.id,
            child_depth,
            "Stripped task tool from child at max depth"
        );
    }
    if request.owner.is_workflow() {
        definition.tool_config.tools.retain(|tool| {
            !matches!(
                tool.id.rsplit(':').next(),
                Some("scheduler_create" | "scheduler_list" | "scheduler_delete")
            )
        });
    }
    if request.fork_context {
        effective_runtime.model = Some(ctx.model_id.0.to_string());
    }
    let (mut effective_sampling_config, mut effective_model_id) =
        match resolve_effective_model_config_for_send(
            effective_runtime.model.as_deref(),
            &request.subagent_type,
            &definition.model,
            &ctx,
        )
        .await
        {
            Ok(resolved) => resolved,
            Err(err) => {
                return child_run_output(
                    failure_result(&request, &err.to_string()),
                    completion_data,
                    None,
                );
            }
        };
    let subagent_max_turns = resolve_subagent_max_turns(definition.max_turns, ctx.parent_max_turns);
    {
        let model_str = &effective_sampling_config.model;
        let model_unknown = !model_str.is_empty()
            && !ctx.available_models.is_empty()
            && !ctx.available_models.contains_key(model_str)
            && !ctx
                .available_models
                .values()
                .any(|e| e.info().has_model_id(model_str));
        if model_unknown {
            if let Some(reason) =
                crate::agent::remote_config::refused_grok_4_7_substitution(model_str)
            {
                return child_run_output(failure_result(&request, &reason), completion_data, None);
            }
            let (parent_config, parent_mid) = read_parent_sampling_config(&ctx).await;
            if let Err(err) =
                crate::agent::config::resolve_subagent_model_id_for_send(None, &parent_config.model)
            {
                return child_run_output(
                    failure_result(&request, &err.to_string()),
                    completion_data,
                    None,
                );
            }
            tracing::warn!(
                subagent_id = %request.id,
                resolved_model = %model_str,
                parent_model = %parent_config.model,
                "Resolved subagent model not found in available models — \
                 falling back to parent model"
            );
            effective_sampling_config = parent_config;
            effective_model_id = parent_mid;
        }
    }
    if let Some(ref source) = resume_source
        && let Some(ref source_model) = source.model_id
        && effective_model_id.0.as_ref() != source_model.as_str()
    {
        if let Err(err) = crate::agent::config::resolve_subagent_model_id_for_send(
            Some(source_model.as_str()),
            inherited_parent_model_id(&ctx),
        ) {
            return child_run_output(
                failure_result(&request, &err.to_string()),
                completion_data,
                None,
            );
        }
        match resolve_model_override_to_config_for_send(source_model, &ctx).await {
            Ok(Some(resolved)) => {
                tracing::info!(
                    subagent_id = %request.id,
                    resolved_model = %effective_model_id.0,
                    source_model = source_model,
                    "Pinning resumed child to source model"
                );
                effective_sampling_config = resolved.0;
                effective_model_id = resolved.1;
            }
            Ok(None) => {
                let msg = format!(
                    "Cannot resume from subagent '{}': source model '{source_model}' \
                     is no longer available in the model catalogue.",
                    source.subagent_id,
                );
                return child_run_output(failure_result(&request, &msg), completion_data, None);
            }
            Err(err) => {
                return child_run_output(
                    failure_result(&request, &err.to_string()),
                    completion_data,
                    None,
                );
            }
        }
    }
    if let Some(raw) = effective_runtime.reasoning_effort.as_deref()
        && ctx
            .models_manager
            .model_supports_reasoning_effort(effective_model_id.0.as_ref())
    {
        match raw.parse::<ReasoningEffort>() {
            Ok(eff) => ctx.models_manager.apply_supported_effort(
                &mut effective_sampling_config,
                Some(eff),
                &acp::SessionId::new(request.id.clone()),
                crate::sampling::EffortTarget::NewSession,
            ),
            Err(err) => {
                tracing::warn!(
                    value = raw,
                    error = %err,
                    "subagent reasoning_effort: parse failed, ignoring override"
                )
            }
        }
    }
    if effective_sampling_config.conversation_group_id.is_none() {
        let inherited_group_id = if let Some(parent_chat_state) = ctx.parent_chat_state.as_ref() {
            parent_chat_state
                .get_sampling_config()
                .await
                .and_then(|config| config.conversation_group_id)
        } else {
            ctx.sampling_config.conversation_group_id.clone()
        };
        effective_sampling_config.conversation_group_id =
            Some(inherited_group_id.unwrap_or_else(|| {
                crate::sampling::derive_conversation_group_id(&ctx.parent_session_id)
            }));
    }
    let subagent_model_id = effective_sampling_config.model.clone();
    let auto_compact_threshold_percent =
        ctx.resolve_auto_compact_threshold_percent(&subagent_model_id);
    let subagent_id = request.id.clone();
    let child_session_id = acp::SessionId::new(subagent_id.clone());
    // Own the override now. The next box moves `request`, and this value must not keep that borrow.
    let override_cwd = select_override_cwd(resume_source.as_ref(), request.cwd.as_deref())
        .map(str::to_owned);
    let effective_cwd = resolve_child_cwd(
        worktree_path.as_deref(),
        override_cwd.as_deref(),
        &ctx.parent_cwd,
    )
    .to_string_lossy()
    .into_owned();
    let child_session_info = SessionInfo {
        id: child_session_id.clone(),
        cwd: effective_cwd,
    };
    let child_session_dir = session::persistence::session_dir(&child_session_info);
    if let Err(e) = crate::util::grok_home::ensure_sessions_cwd_dir(&child_session_info.cwd) {
        tracing::warn!(?e, "failed to ensure sessions cwd dir for subagent session");
    }
    let parent_session_dir = session::persistence::session_dir(&SessionInfo {
        id: acp::SessionId::new(ctx.parent_session_id.clone()),
        cwd: ctx.parent_cwd.to_string_lossy().to_string(),
    });
    #[cfg(test)]
    let subagent_meta_dir = ctx
        .run_shell_child_harness
        .as_ref()
        .map(|harness| harness.meta_dir.clone())
        .or_else(|| {
            ctx.setup_failure
                .as_ref()
                .map(|failure| failure.meta_dir().to_path_buf())
        })
        .unwrap_or_else(|| parent_session_dir.join("subagents").join(&subagent_id));
    #[cfg(not(test))]
    let subagent_meta_dir = parent_session_dir.join("subagents").join(&subagent_id);
    let context_bootstrap_span = region!(
        "subagent_spawn.context_bootstrap",
        Parent::Explicit(spawn_prepare_span.span())
    );
    let InitialContext {
        source: context_source,
        copy_error: fork_copy_error,
        prefix_len: inherited_prefix_len,
        conversation: forked_conversation,
        force_compact: force_compact_on_first_turn,
        verbatim_fork: context_verbatim_fork,
    } = match bootstrap_initial_context(
        &request,
        resume_source.as_ref(),
        &ctx,
        &child_session_info,
        &child_session_dir,
        effective_model_id.0.as_ref(),
        super::resume_window::ResumeWindowPolicy {
            context_window: effective_sampling_config.context_window,
            auto_compact_threshold_percent,
        },
    )
    .await
    {
        BootstrapInitialContext::Ready(ctx) => ctx,
        BootstrapInitialContext::ResumeAbort(msg) => {
            tracing::error!(
                subagent_id = %request.id,
                error = %msg,
                "Resume-copy failed, aborting subagent spawn"
            );
            return child_run_output(failure_result(&request, &msg), completion_data, None);
        }
    };
    context_bootstrap_span.close();
    let verbatim_mirror_fork =
        context_source == InitialContextSource::Forked && context_verbatim_fork;
    let task_prompt_text = prompt.clone();
    let (mut forked_conversation, mut inherited_prefix_len) =
        (forked_conversation, inherited_prefix_len.unwrap_or(0));
    if verbatim_mirror_fork {
        super::nested_spawn_prompt::drop_parent_image_parts_for_spawn_fork(
            &mut forked_conversation,
        );
    }
    if context_source != InitialContextSource::Resumed
        && !verbatim_mirror_fork
        && let Some(ref pi) = effective_runtime.persona_instructions
    {
        let reminder = xai_grok_sampling_types::conversation::ConversationItem::system_reminder(
            format!("<system-reminder>\n{pi}\n</system-reminder>"),
        );
        let insert_at = inherited_prefix_len.min(forked_conversation.len());
        forked_conversation.insert(insert_at, reminder);
        inherited_prefix_len += 1;
    }
    let effective_source_str = match &context_source {
        InitialContextSource::New => "new",
        InitialContextSource::Forked => "forked",
        InitialContextSource::Resumed => "resumed",
    };
    let subagent_meta = SubagentMeta {
        subagent_id: subagent_id.clone(),
        attempt_id: attempt_id.clone(),
        parent_session_id: ctx.parent_session_id.clone(),
        child_session_id: child_session_id.0.to_string(),
        subagent_type: request.subagent_type.clone(),
        description: request.description.clone(),
        prompt: request.prompt.clone(),
        status: "running".to_string(),
        started_at: jiff::Timestamp::now(),
        completed_at: None,
        duration_ms: None,
        tool_calls: None,
        turns: None,
        error: None,
        effective_context_source: Some(effective_source_str.to_string()),
        context_normalized: fork_context_normalized(&context_source, context_verbatim_fork),
        fork_copy_error: fork_copy_error.clone(),
        persona: effective_runtime.persona.clone(),
        resumed_from: request.resume_from.clone(),
        child_cwd: Some(child_session_info.cwd.clone()),
        worktree_path: worktree_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        snapshot_ref: None,
        effective_model_id: Some(effective_model_id.0.to_string()),
    };
    let gcs_upload_ctx = GcsUploadContext {
        bucket_url: ctx.gcs_bucket_url.clone(),
        upload_method: ctx.gcs_upload_method.clone(),
        model_id: Some(effective_model_id.0.to_string()),
        cwd: Some(child_session_info.cwd.clone()),
        reasoning_effort: effective_runtime.reasoning_effort.clone(),
        role_name: effective_runtime.role_name.clone(),
        parent_prompt_id: request.parent_prompt_id.clone(),
        auth_manager: ctx.auth_manager.clone(),
        isolation_mode: Some(format!("{:?}", effective_runtime.isolation)),
        capability_mode: effective_runtime
            .capability_mode
            .as_ref()
            .map(|m| format!("{m:?}")),
        depth: child_depth,
    };
    let advertised_address = xai_message_delivery_core::advertised_address(
        agent_address.as_ref().map(|address| address.as_str()),
        request.owner.is_workflow(),
    )
    .map(str::to_owned);
    let child_key = child_session_id.0.to_string();
    crate::session::nested_output::note_descendant_if_parent_nested(
        &ctx.parent_session_id,
        &child_key,
    );
    crate::session::nested_output::mark_nested_session(&child_key);
    let spawned = SessionUpdate::SubagentSpawned {
        subagent_id: subagent_id.clone(),
        attempt_id: attempt_id.clone(),
        child_session_id: child_session_id.0.to_string(),
        parent_session_id: spawned_update_parent_session_id(&ctx.parent_session_id, &request),
        parent_prompt_id: request.parent_prompt_id.clone(),
        subagent_type: request.subagent_type.clone(),
        description: request.description.clone(),
        effective_context_source: Some(effective_source_str.to_string()),
        context_normalized: fork_context_normalized(&context_source, context_verbatim_fork),
        capability_mode: effective_runtime
            .capability_mode
            .and_then(|m| serde_json::to_value(m).ok())
            .and_then(|v| v.as_str().map(String::from)),
        persona: effective_runtime.persona.clone(),
        role: effective_runtime.role_name.clone(),
        model: Some(effective_model_id.0.to_string()),
        resumed_from: request.resume_from.clone(),
        workflow_run_id: request.owner.workflow_run_id().map(str::to_string),
        agent_address: advertised_address.clone(),
    };
    let publication_boundary = if is_wake {
        PublicationBoundary::Started
    } else {
        PublicationBoundary::Prepared
    };
    let metadata_parent = (!is_wake).then(|| spawn_prepare_span.span().clone());
    let mut start_artifacts = StartArtifactPublication::new(
        publication_boundary,
        metadata_parent,
        PreparedStartArtifacts {
            meta_dir: subagent_meta_dir.clone(),
            meta: subagent_meta,
            spawned,
            advertised_address,
            reasoning_effort: effective_runtime.reasoning_effort.clone(),
            role_name: effective_runtime.role_name.clone(),
            parent_prompt_id: request.parent_prompt_id.clone(),
        },
        gateway.clone(),
        reporter.clone(),
        &ctx,
    );
    if is_wake && start_artifacts.metadata_write_skipped() {
        reporter.note_skipped_metadata_wake().await;
    }
    start_artifacts.publish_at(PublicationBoundary::Prepared);
    if !is_wake {
        completion_data.mark_spawned_notification_emitted();
    }
    Box::pin(async move {
    let early_gcs_ctx = GcsUploadContext {
        bucket_url: ctx.gcs_bucket_url.clone(),
        upload_method: ctx.gcs_upload_method.clone(),
        model_id: None,
        cwd: None,
        isolation_mode: None,
        capability_mode: None,
        reasoning_effort: effective_runtime.reasoning_effort.clone(),
        role_name: effective_runtime.role_name.clone(),
        parent_prompt_id: request.parent_prompt_id.clone(),
        depth: 0,
        auth_manager: ctx.auth_manager.clone(),
    };
    #[cfg(test)]
    if matches!(
        ctx.setup_failure,
        Some(SubagentSetupFailure::SamplingClient { .. })
    ) {
        return setup_failure_output(
            "Sampling client error: injected test failure",
            &request,
            &child_session_id,
            &subagent_meta_dir,
            &early_gcs_ctx,
            start_artifacts.terminal_persistence_allowed(),
            completion_data,
        );
    }
    let sampling_client = match crate::sampling::Client::new(effective_sampling_config.clone()) {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("Sampling client error: {e}");
            return setup_failure_output(
                &msg,
                &request,
                &child_session_id,
                &subagent_meta_dir,
                &early_gcs_ctx,
                start_artifacts.terminal_persistence_allowed(),
                completion_data,
            );
        }
    };
    #[cfg(test)]
    let persistence_dir = ctx
        .setup_failure
        .as_ref()
        .and_then(SubagentSetupFailure::persistence_dir)
        .map_or_else(|| child_session_dir.clone(), Path::to_path_buf);
    #[cfg(not(test))]
    let persistence_dir = child_session_dir.clone();
    let wake_persistence = if is_wake {
        match session::persistence::read_wake_summary_state_from_dir(persistence_dir.clone()).await
        {
            Ok(prior) => WakePersistenceContext::Wake { prior },
            Err(error) => {
                let msg = format!("Persistence error: {error}");
                return setup_failure_output(
                    &msg,
                    &request,
                    &child_session_id,
                    &subagent_meta_dir,
                    &early_gcs_ctx,
                    start_artifacts.terminal_persistence_allowed(),
                    completion_data,
                );
            }
        }
    } else {
        WakePersistenceContext::Ordinary
    };
    let turn_number = wake_persistence.turn_number(completion_data.turn_number);
    completion_data.turn_number = Some(turn_number);
    let persistence = match session::persistence::new_with_explicit_dir(
        &child_session_info,
        persistence_dir,
        effective_model_id.clone(),
        sampling_client,
        effective_sampling_config.model.clone(),
        if is_wake {
            crate::session::persistence::ExplicitSessionOpen::Wake
        } else {
            crate::session::persistence::ExplicitSessionOpen::New {
                identity: Some(crate::session::persistence::ExplicitSessionIdentity {
                    agent_id: agent_id.clone(),
                    attempt_id: attempt_identity.clone(),
                }),
                next_trace_turn: Some(turn_number.saturating_add(1)),
            }
        },
    )
    .await
    {
        Ok(result) => result,
        Err(e) => {
            let msg = format!("Persistence error: {e}");
            return setup_failure_output(
                &msg,
                &request,
                &child_session_id,
                &subagent_meta_dir,
                &early_gcs_ctx,
                start_artifacts.terminal_persistence_allowed(),
                completion_data,
            );
        }
    };
    let wake_persistence_tx = is_wake.then(|| persistence.tx.clone());
    let wake_start_abort = tokio_util::sync::CancellationToken::new();
    #[cfg(test)]
    let hold_wake_start_flush_ack = ctx
        .run_shell_child_harness
        .as_ref()
        .is_some_and(|harness| harness.hold_wake_start_flush_ack);
    #[cfg(not(test))]
    let hold_wake_start_flush_ack = false;
    #[cfg(test)]
    let hold_wake_abort_flush_ack = ctx
        .run_shell_child_harness
        .as_ref()
        .is_some_and(|harness| harness.hold_wake_abort_flush_ack);
    #[cfg(not(test))]
    let hold_wake_abort_flush_ack = false;
    let mut restore_wake_after_teardown = false;
    if is_wake {
        let persisted = match (wake_persistence_tx.as_ref(), &wake_persistence) {
            (Some(wake_persistence_tx), WakePersistenceContext::Wake { prior }) => {
                wake_persistence
                    .persist_start(
                        wake_persistence_tx,
                        crate::session::persistence::WakeStart {
                            prior: prior.clone(),
                            attempt_id: attempt_identity.to_string(),
                            next_trace_turn: turn_number.saturating_add(1),
                            model_id: effective_model_id.clone(),
                            agent_name: Some(definition.name.clone()),
                            reasoning_effort: Some(effective_sampling_config.reasoning_effort),
                        },
                        wake_start_abort.clone(),
                        hold_wake_start_flush_ack,
                    )
                    .await
            }
            (None, WakePersistenceContext::Ordinary) => true,
            _ => false,
        };
        if !persisted {
            tracing::warn!(
                subagent_id = %request.id,
                turn_number,
                "accepted wake trace turn did not persist before the deadline"
            );
            wake_start_abort.cancel();
            if let Some(wake_persistence_tx) = wake_persistence_tx.as_ref() {
                wake_persistence
                    .abort(
                        wake_persistence_tx,
                        hold_wake_abort_flush_ack,
                        &request.id,
                        turn_number,
                    )
                    .await;
            }
            let _ = reporter.settle_deferred_start(false).await;
            return setup_failure_output(
                "accepted wake trace turn did not persist before the deadline",
                &request,
                &child_session_id,
                &subagent_meta_dir,
                &early_gcs_ctx,
                start_artifacts.terminal_persistence_allowed(),
                completion_data,
            );
        }
        restore_wake_after_teardown = true;
    }
    let child_cwd = resolve_child_cwd(
        worktree_path.as_deref(),
        override_cwd.as_deref(),
        &ctx.parent_cwd,
    );
    let covered_by_parent = xai_fsnotify::watch_root_covers(&ctx.parent_cwd, &child_cwd);
    let subagent_fs_watch = FsWatchCapabilities {
        hunk_tracking: ctx.hunk_tracking_enabled && !covered_by_parent,
        ..FsWatchCapabilities::none()
    };
    let child_cwd_abs = xai_grok_paths::AbsPathBuf::new(child_cwd).unwrap_or_else(|_| {
        xai_grok_paths::AbsPathBuf::new(std::env::current_dir().unwrap_or_default())
            .expect("current_dir should be absolute")
    });
    let mut tool_ctx = ToolContext::with_preloaded_env(
        child_cwd_abs,
        Some(gateway.clone()),
        Some(child_session_id.clone()),
        ctx.fs.clone(),
        ctx.terminal.clone(),
        ctx.hunk_tracker_handle.clone(),
        (*ctx.session_env).clone(),
    )
    .with_hunk_tracking_enabled(ctx.hunk_tracking_enabled);
    tool_ctx.subagent_event_tx = Some(ctx.subagent_event_tx.clone());
    let active_agent_messages_enabled = ctx.active_agent_messages_enabled
        && agent_message_sender.is_some()
        && definition
            .capability_mode
            .is_none_or(|mode| mode.allows_tool_kind(ToolKind::ActiveAgentMessage));
    if !active_agent_messages_enabled {
        drop(agent_message_sender.take());
    }
    let task_output_budget = request
        .runtime_overrides
        .output_token_budget
        .map(crate::tools::tool_context::TaskOutputTokenBudget::limited);
    tool_ctx.task_output_token_budget = task_output_budget.clone();
    tool_ctx.sampler_retry_only_before_output = task_output_budget.is_some();
    tool_ctx.monitor_event_buffer = Some(MonitorEventBuffer::default());
    tool_ctx.subagent_depth = child_depth;
    tool_ctx.lsp = ctx.lsp.clone();
    tool_ctx.process_scope = ctx.process_scope.clone();
    let parent_traceparent = xai_grok_otel::current_traceparent();
    let tracker_child_cwd = child_session_info.cwd.clone();
    let tracker_model_id = effective_model_id.0.to_string();
    let initial_child_tokens = xai_chat_state::estimate_conversation_tokens(&forked_conversation);
    let model_entry = crate::agent::config::find_model_by_id(
        &ctx.available_models,
        effective_model_id.0.as_ref(),
    );
    let model_has_own_creds = model_entry.is_some_and(|entry| entry.has_own_credentials());
    let inherited_auth_type = subagent_auth_type(model_entry, &ctx.auth_method_id, ctx.spawn_live_session());
    bind_nested_session_to_live_auth_manager(
        &mut effective_sampling_config,
        &ctx.auth_manager,
        inherited_auth_type == xai_chat_state::AuthType::SessionToken,
    );
    let credentials = xai_chat_state::Credentials {
        api_key: effective_sampling_config.api_key.clone(),
        auth_type: inherited_auth_type,
        alpha_test_key: ctx.alpha_test_key.clone(),
        client_version: effective_sampling_config.client_version.clone(),
        failover_api_keys: effective_sampling_config.failover_api_keys.clone(),
        failover_base_url: effective_sampling_config.failover_base_url.clone(),
        session_base_url: effective_sampling_config.session_base_url.clone(),
        session_identity_key: effective_sampling_config.session_identity_key.clone(),
    };
    xai_grok_telemetry::unified_log::info(
        "subagent spawn credentials",
        None,
        Some(serde_json::json!({
            "subagent_id": &request.id,
            "subagent_type": &request.subagent_type,
            "effective_model": effective_model_id.0.as_ref(),
            "effective_model_raw": &effective_sampling_config.model,
            "base_url": &effective_sampling_config.base_url,
            "key_suffix": key_suffix(&effective_sampling_config.api_key),
            "auth_type": format!("{:?}", inherited_auth_type),
            "model_has_own_creds": model_has_own_creds,
            "auth_method_id": ctx.auth_method_id.0.as_ref(),
            "parent_model": ctx.model_id.0.as_ref(),
            "parent_key_suffix": key_suffix(&ctx.sampling_config.api_key),
            "context_window": effective_sampling_config.context_window,
        })),
    );
    let attribution_callback: Option<xai_grok_sampler::SharedAttributionCallback> =
        effective_sampling_config.attribution_callback.clone();
    let agent_memory_scope = agent_memory_scope_for_mode(definition.memory, ctx.memory_mode);
    let agent_name_for_memory = definition.name.clone();
    let is_plugin_agent = definition.plugin_name.is_some();
    let yolo_policy_block = xai_grok_workspace::permission::resolution::yolo_disabled_by_policy();
    let agent_permission_mode = resolve_subagent_permission_mode(
        definition.permission_mode.clone(),
        is_plugin_agent,
        yolo_policy_block,
    );
    if agent_permission_mode != definition.permission_mode {
        if is_plugin_agent {
            tracing::warn!(
                agent = %definition.name,
                plugin = ?definition.plugin_name,
                "ignoring permissionMode on plugin agent (not supported for security)"
            );
        } else {
            tracing::warn!(
                agent = %definition.name,
                "ignoring subagent permissionMode=bypassPermissions: always-approve disabled by managed policy"
            );
        }
    }
    if let Some(scope) = agent_memory_scope {
        let memory_tools: Vec<xai_grok_tools::registry::types::ToolConfig> = vec![
            (&grok_build::ReadFileTool).into(),
            (&grok_build::SearchReplaceTool).into(),
            (&opencode::OpenCodeWriteTool).into(),
        ];
        for tc in memory_tools {
            if !definition.tool_config.tools.iter().any(|t| t.id == tc.id) {
                definition.tool_config.tools.push(tc);
            }
        }
        let resolved_mem = scope.resolve_dir(&agent_name_for_memory, &ctx.parent_cwd);
        let memory_dir = &resolved_mem.path;
        let memory_md = memory_dir.join("MEMORY.md");
        if memory_md.is_file()
            && let Ok(content) = std::fs::read_to_string(&memory_md)
        {
            const MAX_LINES: usize = 200;
            const MAX_BYTES: usize = 25 * 1024;
            let truncated: String = content
                .lines()
                .take(MAX_LINES)
                .collect::<Vec<_>>()
                .join("\n");
            let truncated =
                xai_grok_tools::util::truncate::truncate_str(&truncated, MAX_BYTES).to_string();
            if !truncated.is_empty() {
                let injection = format!(
                    "\n\n<agent-memory>\nMemory directory: {}\n\n{truncated}\n</agent-memory>",
                    memory_dir.display()
                );
                definition.prompt_body =
                    Some(definition.prompt_body.unwrap_or_default() + injection.as_str());
            }
        }
    }
    let is_plugin_agent = definition.plugin_name.is_some();
    if let Some(ref hooks_config) = definition.hooks {
        if is_plugin_agent {
            tracing::warn!(
                agent = %definition.name,
                plugin = ?definition.plugin_name,
                "ignoring hooks on plugin agent (not supported for security)"
            );
        } else if !crate::agent::folder_trust::agent_inline_hooks_allowed(definition.scope, || {
            crate::agent::folder_trust::project_scope_allowed(&ctx.parent_cwd)
        }) {
            tracing::warn!(
                agent = %definition.name,
                "ignoring hooks on untrusted project agent (folder not trusted; re-run with --trust)"
            );
        } else {
            let hooks_val = hooks_config.as_value();
            let (specs, errors) = xai_grok_hooks::config::parse_hooks_from_value_with_dir(
                &hooks_val,
                &format!(
                    "{}{}",
                    xai_grok_hooks::config::AGENT_HOOK_PREFIX,
                    definition.name
                ),
                &ctx.parent_cwd,
            );
            for e in &errors {
                tracing::warn!(agent = %definition.name, error = ?e, "agent hook parse error");
            }
            if !specs.is_empty() {
                let specs: Vec<_> = specs
                    .into_iter()
                    .map(|mut s| {
                        if s.event == xai_grok_hooks::event::HookEventName::Stop {
                            s.event = xai_grok_hooks::event::HookEventName::SubagentStop;
                        }
                        s
                    })
                    .collect();
                let mut registry = ctx
                    .hook_registry
                    .as_ref()
                    .map(|r| (**r).clone())
                    .unwrap_or_default();
                registry.append_specs(specs);
                ctx.hook_registry = Some(std::sync::Arc::new(registry));
            }
        }
    }
    let agent_mcp_servers = crate::session::agent_mcp::materialize_agent_mcp_servers(
        &definition,
        &ctx.parent_mcp_configs,
        &ctx.parent_cwd,
    );
    let parent_mcp_pool =
        resolve_inherited_mcp_pool(ctx.parent_mcp_pool.take(), &definition.mcp_inheritance);
    let mcp_inherited_count = parent_mcp_pool
        .as_ref()
        .map(|p| p.len() as u32)
        .unwrap_or(0);
    if mcp_inherited_count > 0 {
        tracing::info!(
            subagent_id = %request.id,
            mcp_count = mcp_inherited_count,
            "Subagent inherited MCP servers from parent pool"
        );
    }
    let inherit_skills = definition.inherit_skills;
    let definition_background = definition.background.unwrap_or(false);
    if inherit_skills && ctx.parent_skills.is_none() {
        let parent_cwd_str = ctx.parent_cwd.to_string_lossy().to_string();
        ctx.parent_skills = Some(
            xai_grok_agent::prompt::skills::list_skills_with_plugins(
                Some(&parent_cwd_str),
                &ctx.parent_skills_config,
                ctx.plugin_registry.as_deref(),
                ctx.parent_compat,
                crate::agent::folder_trust::project_scope_allowed(&ctx.parent_cwd),
            )
            .await,
        );
    }
    let skills_inherited_count = if inherit_skills {
        ctx.parent_skills
            .as_ref()
            .map(|s| s.len() as u32)
            .unwrap_or(0)
    } else {
        0
    };
    if skills_inherited_count > 0 {
        tracing::info!(
            subagent_id = %request.id,
            skills_count = skills_inherited_count,
            "Subagent inherited skills from parent"
        );
    }
    let mcp_owned_count = agent_mcp_servers.len() as u32;
    let _active = SUBAGENTS_ACTIVE.enter();
    debug_assert!(
        SUBAGENTS_ACTIVE.get() >= 1,
        "SubagentLaunched must stamp a self-inclusive count"
    );
    xai_grok_telemetry::session_ctx::log_event(xai_grok_telemetry::events::SubagentLaunched {
        subagent_id: request.id.clone(),
        parent_session_id: request.parent_session_id.clone(),
        subagent_type: request.subagent_type.clone(),
        owner: telemetry_owner_kind(&request),
        model_selection: match request.runtime_overrides.model_override_provenance {
            ModelOverrideProvenance::Tool { selection } => {
                Some(selection_telemetry_kind(selection))
            }
            ModelOverrideProvenance::Harness => None,
        },
        workflow_run_id: request.owner.workflow_run_id().map(str::to_string),
        queued_ms: queued_for.map(|queued| u64::try_from(queued.as_millis()).unwrap_or(u64::MAX)),
        session_running: u32::try_from(session_running).unwrap_or(u32::MAX),
        persona: request.runtime_overrides.persona.clone(),
        fork_context: matches!(context_source, InitialContextSource::Forked),
        resume_from: request.resume_from.clone(),
        isolated_worktree: worktree_path.is_some(),
        mcp_inherited_count,
        mcp_owned_count,
        skills_inherited_count,
    });
    let subagent_session_default_agent_profile = Some(definition.name.clone());
    if !is_wake {
        let _ = persistence
            .tx
            .send(crate::session::persistence::PersistenceMsg::CurrentModel {
                model_id: effective_model_id.clone(),
                agent: crate::session::persistence::PersistedAgent::from(&definition),
                reasoning_effort: Some(effective_sampling_config.reasoning_effort),
                context_window: None,
            });
    }
    crate::waterfall::mark(&request.id, crate::waterfall::stage::SESSION_SPAWN);
    spawn_timer.record(SubagentSpawnPhase::SpawnPrepare, start.elapsed());
    spawn_prepare_span.close();
    let session_bootstrap_span = phase_region(SubagentSpawnPhase::SessionBootstrap);
    let spawn_phase_parent = session_bootstrap_span.span().clone();
    let bootstrap_started_at = std::time::Instant::now();
    let pins = ctx.compaction_pins_for_child(&definition.user_message_template);
    let spawn_result = Box::pin(session::spawn_session_on_thread(
        child_session_info,
        gateway.clone(),
        effective_sampling_config,
        credentials,
        crate::agent::auth_method::new_shared_auth_method_id(Some(ctx.auth_method_id.clone())),
        Some(ctx.auth_manager.clone()),
        attribution_callback,
        tool_ctx,
        agent_mcp_servers,
        vec![],
        Default::default(),
        parent_mcp_pool,
        Vec::new(),
        true,
        false,
        None,
        persistence,
        forked_conversation,
        None,
        None,
        initial_child_tokens,
        crate::session::StartupHints {
            inherited_prefix_len: Some(inherited_prefix_len),
            is_subagent: true,
            non_interactive: ctx.parent_non_interactive,
            parent_session_id: Some(ctx.parent_session_id.clone()),
            subagent_type: Some(request.subagent_type.clone()),
            preserve_inherited_system: verbatim_mirror_fork,
            parent_cwd: Some(ctx.parent_cwd.clone()),
            ..Default::default()
        },
        xai_grok_workspace::permission::ClientType::Generic,
        auto_compact_threshold_percent,
        xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL.to_string(),
        pins.mode,
        ctx.resolve_compaction_verbatim_input(),
        ctx.resolve_long_reasoning_reminder(),
        ctx.resolve_compaction_tool_choice(),
        pins.two_pass,
        None,
        None,
        std::sync::Arc::new(parking_lot::Mutex::new(
            xai_grok_workspace::file_system::CodebaseIndexManager::new(),
        )),
        false,
        subagent_fs_watch,
        crate::session::notifications::SessionClientCaps::new(false, true),
        None,
        None,
        None,
        None,
        false,
        false,
        ctx.agent_config
            .as_ref()
            .map(crate::session::file_acceleration::settings)
            .unwrap_or_default(),
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        definition,
        subagent_session_default_agent_profile,
        if inherit_skills {
            ctx.parent_skills_config.clone()
        } else {
            xai_grok_agent::prompt::skills::SkillsConfig::default()
        },
        if inherit_skills {
            ctx.parent_skills.take()
        } else {
            None
        },
        ctx.parent_compat,
        ctx.parent_paths_config.clone(),
        false,
        None,
        None,
        None,
        Vec::new(),
        None,
        if verbatim_mirror_fork {
            None
        } else if let Some(scope) = agent_memory_scope {
            ctx.memory_config.as_ref().map(|mc| {
                let mut c = mc.clone();
                let resolved = scope.resolve_dir(&agent_name_for_memory, &ctx.parent_cwd);
                c.enabled = true;
                c.root_dir_override = Some(resolved.path);
                c.flat_memory_root = resolved.is_project_scoped;
                c
            })
        } else {
            ctx.memory_config.clone()
        },
        false,
        Default::default(),
        ctx.managed_mcp_state.clone(),
        ctx.managed_mcp_proxy_base_url.clone(),
        effective_model_id,
        ctx.yolo_mode
            || matches!(
                agent_permission_mode,
                xai_grok_agent::config::PermissionMode::BypassPermissions
            ),
        false,
        false,
        None,
        ctx.inference_idle_timeout_secs,
        None,
        ctx.resolve_subagent_rate_limit_max_attempts(&subagent_model_id),
        ctx.web_search_sampling_config.clone(),
        ctx.web_fetch_config.clone(),
        ctx.image_gen_config.clone(),
        ctx.video_gen_config.clone(),
        ctx.app_builder_deployer_config.clone(),
        ctx.write_file_enabled,
        active_agent_messages_enabled,
        agent_message_sender,
        ctx.goal_enabled,
        ctx.background_workflows_enabled,
        // GitHub #236: L2 advertises native spawn_subagent. L3 does not.
        // Passing true for every nested session would re-inject spawn on L3.
        allow_nested_subagents,
        ctx.subagents_max_depth,
        ctx.workflow_max_concurrent_agents,
        ctx.media_gen_batch_limits,
        ctx.ask_user_question_enabled,
        ctx.client_hooks.clone(),
        None,
        std::collections::HashMap::new(),
        Vec::new(),
        xai_grok_agent::prompt::context::PromptAudience::Subagent,
        effective_runtime.role_prompt.clone(),
        None,
        ctx.disable_web_search,
        ctx.backend_tools_enabled,
        ctx.respect_gitignore,
        ctx.path_not_found_hints,
        std::mem::take(&mut ctx.tool_params_json),
        crate::session::session_create_prefetch::SessionCreatePrefetch::ready(
            ctx.plugin_registry.clone(),
        ),
        None,
        ctx.models_manager.clone(),
        parent_traceparent,
        ctx.permission_handle.clone(),
        ctx.api_key_provider.clone(),
        ctx.image_description_model.clone(),
        ctx.hook_registry.clone(),
        ctx.workspace_ops.clone(),
        vec![],
        ctx.todo_gate,
        ctx.remote_settings.clone(),
        std::mem::take(&mut ctx.laziness_debug_log),
        ctx.parent_terminal_backend.clone(),
        if request.owner.is_workflow() {
            None
        } else {
            ctx.parent_scheduler_handle.clone()
        },
        subagent_max_turns,
        if verbatim_mirror_fork && !request.owner.is_workflow() {
            std::mem::take(&mut ctx.parent_tool_definitions)
        } else {
            None
        },
        ctx.feature(crate::agent::config::Feature::SubagentModelInheritance),
        false,
        Some(xai_grok_telemetry::subagent_spawn::SpawnPhaseContext {
            timer: spawn_timer.clone(),
            parent: spawn_phase_parent,
        }),
        Some(ctx.subagent_sampling_semaphore.clone()),
        None,
        request.write_paths.clone(),
        request.read_only,
    ))
    .await;
    Box::pin(async move {
    crate::waterfall::mark(&request.id, crate::waterfall::stage::SESSION_UP);
    spawn_timer.record(
        SubagentSpawnPhase::SessionBootstrap,
        bootstrap_started_at.elapsed(),
    );
    session_bootstrap_span.close();
    let session_ready_at = std::time::Instant::now();
    let (child_init, child_thread) = match spawn_result {
        Ok(r) => r,
        Err(e) => {
            // A skipped metadata write already persisted the new attempt.
            // Aborting here puts the prior summary back and the continue is
            // not a failed start.
            if restore_wake_after_teardown && !start_artifacts.metadata_write_skipped() {
                if let Some(wake_persistence_tx) = wake_persistence_tx.as_ref() {
                    wake_persistence
                        .abort(
                            wake_persistence_tx,
                            hold_wake_abort_flush_ack,
                            &request.id,
                            turn_number,
                        )
                        .await;
                }
            }
            let msg = format!("Failed to spawn child session: {e}");
            let result = if completion_data.has_emitted_spawned_notification() {
                fail_subagent(
                    &msg,
                    &subagent_id,
                    &child_session_id,
                    &subagent_meta_dir,
                    start.elapsed().as_millis() as u64,
                    &gcs_upload_ctx,
                )
            } else {
                failure_result(&request, &msg)
            };
            return child_run_output(result, completion_data, None);
        }
    };
    let session::SessionInitResult {
        handle: child_handle,
        permission_events_rx: mut permission_rx,
        toolset: child_toolset,
        ..
    } = child_init;
    session::bind_installed_toolset(
        &ctx.workspace_ops,
        &child_handle.info.id,
        child_handle.tool_context.cwd.as_path(),
        &child_handle.hunk_tracker_handle,
        &child_toolset,
    );
    let mut ready_to_first_turn_span = Some(phase_region(SubagentSpawnPhase::ReadyToFirstTurn));
    let (receipt_sink, receipt_stream) = mpsc::channel(ACTIVE_MESSAGE_RECEIPT_CAPACITY);
    let receipt_drain = PromptTurnReceiptDrain::start(
        receipt_stream,
        child_handle.cmd_tx.clone(),
        cancel_token.clone(),
    );
    let (prompt_admitted, prompt_admitted_rx) = oneshot::channel();
    super::resume_window::arm_force_compact(
        &child_handle.force_compact,
        force_compact_on_first_turn,
    );
    // A first task prompt is the spawning agent's words. A bare id is
    // PromptOrigin::User, so the child paints a permanent Operator green rail.
    // parent-agent-message- is the existing agent-authored id. A human
    // follow-up still arrives as parent-message- on the wake path.
    let child_prompt_id = wake_message_id.unwrap_or_else(|| match wake_message_source {
        Some(ActiveAgentMessageSource::Agent) | None => {
            format!("parent-agent-message-{}", uuid::Uuid::now_v7())
        }
        Some(ActiveAgentMessageSource::Human) => {
            format!("parent-message-{}", uuid::Uuid::now_v7())
        }
    });
    // The next box moves the originals. This attempt borrows these copies instead.
    let attempt_child_handle = child_handle.clone();
    let attempt_request = request.clone();
    let attempt_worktree_path = worktree_path.clone();
    let attempt_gcs_bucket_url = ctx.gcs_bucket_url.clone();
    let attempt_gcs_upload_method = ctx.gcs_upload_method.clone();
    let mut attempt = Box::pin(run_one_turn_attempt(OneTurnAttemptInput {
        child_handle: &attempt_child_handle,
        request: &attempt_request,
        worktree_path: attempt_worktree_path.as_deref(),
        task_prompt_text: &task_prompt_text,
        prompt_id: child_prompt_id,
        inherited_tool_overrides: ctx.inherited_tool_overrides.clone(),
        gcs_bucket_url: attempt_gcs_bucket_url.as_deref(),
        gcs_upload_method: attempt_gcs_upload_method.as_ref(),
        turn_number,
        cancel_token: cancel_token.clone(),
        child_run_started_at: start,
        prompt_admitted,
        #[cfg(test)]
        initial_attempt_behavior: ctx
            .run_shell_child_harness
            .as_ref()
            .map_or(InitialAttemptBehavior::Normal, |harness| {
                harness.initial_attempt_behavior
            }),
    }));
    let readiness = wait_initial_child_prompt_readiness(
        cancel_token.cancelled(),
        prompt_admitted_rx,
        &mut attempt,
        INITIAL_PROMPT_ADMISSION_TIMEOUT,
    )
    .await;
    let unpromoted_disposition = readiness.unpromoted_disposition();
    let mut completed_before_ack = None;
    let mut skipped_metadata_admitted = false;
    let promoted = match readiness {
        InitialChildPromptReadiness::Admitted(release) => {
            let child = StartedChild {
                child_session_id: child_session_id.0.to_string(),
                persona: effective_runtime.persona.clone(),
                resumed_from: request.resume_from.clone(),
                child_cwd: tracker_child_cwd,
                worktree_path: worktree_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
                effective_model_id: tracker_model_id.clone(),
                definition_background,
                control: ShellChildRuntime {
                    child_cmd_tx: child_handle.cmd_tx.clone(),
                    message_delivery: child_handle.message_delivery(),
                    active_message_target_session_id: child_session_id.0.to_string(),
                    active_message_target_agent_id: agent_id.clone(),
                    active_message_target_generation: target_generation,
                    child_signals: child_handle.signals_handle.clone(),
                    _child_thread: None,
                    receipt_sink,
                    #[cfg(test)]
                    force_queue_envelope: false,
                    active_message_parent_session_id: ctx.parent_session_id.clone(),
                    active_message_parent_prompt_index: ctx
                        .active_message_parent_prompt_index
                        .clone(),
                },
            };
            // A skipped metadata write must admit the parked continue now.
            // Deferred settle returns false when there is no parked wake record,
            // and the following settle(false) rejects the continue.
            let promoted = if is_wake && start_artifacts.metadata_write_skipped() {
                let admitted = reporter.started_admit_skipped_metadata(child).await;
                if admitted {
                    skipped_metadata_admitted = true;
                }
                admitted
            } else if is_wake {
                reporter.started_deferred(child).await
            } else {
                reporter.started(child).await
            };
            if !promoted {
                drop(release);
                false
            } else {
                #[cfg(test)]
                let reject_deferred_start_commit = ctx
                    .run_shell_child_harness
                    .as_ref()
                    .is_some_and(|harness| harness.reject_deferred_start_commit);
                #[cfg(not(test))]
                let reject_deferred_start_commit = false;
                // Rejected settle must not publish. A committed wake publishes
                // first, then admits the parked continue. A skipped metadata
                // write still counts as published so the continue is Accepted
                // and the prior meta.json bytes stay.
                if is_wake && reject_deferred_start_commit {
                    drop(release);
                    wake_start_abort.cancel();
                    let _ = reporter.settle_deferred_start(false).await;
                    start_artifacts.forbid_terminal_persistence();
                    false
                } else if is_wake {
                    let published = start_artifacts.publish_at(PublicationBoundary::Started);
                    if !published && !start_artifacts.metadata_write_skipped() {
                        drop(release);
                        wake_start_abort.cancel();
                        let _ = reporter.settle_deferred_start(false).await;
                        start_artifacts.forbid_terminal_persistence();
                        false
                    } else {
                        completion_data.mark_spawned_notification_emitted();
                        let settled = reporter.settle_deferred_start(true).await;
                        if !settled && !start_artifacts.metadata_write_skipped() {
                            drop(release);
                            wake_start_abort.cancel();
                            let _ = reporter.settle_deferred_start(false).await;
                            start_artifacts.forbid_terminal_persistence();
                            false
                        } else {
                            let _ = release.send(());
                            true
                        }
                    }
                } else {
                    let _ = release.send(());
                    true
                }
            }
        }
        InitialChildPromptReadiness::AttemptCompleted(outcome) => {
            completed_before_ack = Some(outcome);
            // The turn finished before the readiness ack. A skipped metadata
            // write still has to admit the parked continue. finish_child
            // rejects that continue when this arm stays unpromoted.
            if is_wake && start_artifacts.metadata_write_skipped() {
                let child = StartedChild {
                    child_session_id: child_session_id.0.to_string(),
                    persona: effective_runtime.persona.clone(),
                    resumed_from: request.resume_from.clone(),
                    child_cwd: tracker_child_cwd.clone(),
                    worktree_path: worktree_path
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned()),
                    effective_model_id: tracker_model_id.clone(),
                    definition_background,
                    control: ShellChildRuntime {
                        child_cmd_tx: child_handle.cmd_tx.clone(),
                        message_delivery: child_handle.message_delivery(),
                        active_message_target_session_id: child_session_id.0.to_string(),
                        active_message_target_agent_id: agent_id.clone(),
                        active_message_target_generation: target_generation,
                        child_signals: child_handle.signals_handle.clone(),
                        _child_thread: None,
                        receipt_sink,
                        #[cfg(test)]
                        force_queue_envelope: false,
                        active_message_parent_session_id: ctx.parent_session_id.clone(),
                        active_message_parent_prompt_index: ctx
                            .active_message_parent_prompt_index
                            .clone(),
                    },
                };
                let admitted = reporter.started_admit_skipped_metadata(child).await;
                if admitted {
                    skipped_metadata_admitted = true;
                    let _ = start_artifacts.publish_at(PublicationBoundary::Started);
                    completion_data.mark_spawned_notification_emitted();
                    true
                } else {
                    false
                }
            } else {
                drop(receipt_sink);
                false
            }
        }
        InitialChildPromptReadiness::Cancelled | InitialChildPromptReadiness::TimedOut => {
            drop(receipt_sink);
            false
        }
    };
    let unpromoted_teardown = if !promoted && completed_before_ack.is_none() {
        if let Some(span) = ready_to_first_turn_span.take() {
            span.close();
        }
        drop(spawn_root.take());
        Some(
            cancel_pending_shell_child(
                &child_handle.cmd_tx,
                &child_thread,
                &ctx.workspace_ops,
                &subagent_id,
                &child_session_id,
                &subagent_meta_dir,
                worktree_path.as_deref(),
                worktree_freshly_created,
                start.elapsed().as_millis() as u64,
                &gcs_upload_ctx,
                UNPROMOTED_SESSION_THREAD_EXIT_TIMEOUT,
                unpromoted_disposition,
                start_artifacts.terminal_persistence_allowed(),
            )
            .await,
        )
    } else {
        None
    };
    if !promoted
        && restore_wake_after_teardown
        && !start_artifacts.metadata_write_skipped()
    {
        if let Some(wake_persistence_tx) = wake_persistence_tx.as_ref() {
            wake_persistence
                .abort(
                    wake_persistence_tx,
                    hold_wake_abort_flush_ack,
                    &request.id,
                    turn_number,
                )
                .await;
        }
        // An admitted skipped-metadata wake must not be rejected here.
        if !skipped_metadata_admitted {
            let _ = reporter.settle_deferred_start(false).await;
        }
    }
    if let Some(result) = unpromoted_teardown {
        return child_run_output(result, completion_data, None);
    }
    Box::pin(async move {
    let _progress_publisher = spawn_progress_publisher(
        child_handle.signals_handle.clone(),
        gateway.clone(),
        ctx.parent_session_id.clone(),
        request.id.clone(),
        attempt_id,
        child_session_id.0.to_string(),
        start,
        cancel_token.clone(),
        goal_tick_cmd_tx(ctx.goal_enabled, ctx.parent_cmd_tx.as_ref()),
    );
    spawn_timer.record(
        SubagentSpawnPhase::ReadyToFirstTurn,
        session_ready_at.elapsed(),
    );
    if let Some(span) = ready_to_first_turn_span.take() {
        span.close();
    }
    drop(spawn_root.take());
    let attempt_outcome = match completed_before_ack {
        Some(outcome) => outcome,
        None => attempt.as_mut().await,
    };
    drop(attempt);
    crate::waterfall::mark(&request.id, crate::waterfall::stage::TURN_DONE);
    let OneTurnAttemptOutcome {
        mut result,
        trace,
        mut cancellation_may_hide_usage,
    } = attempt_outcome;
    let OneTurnTraceCapture {
        before_copy_rx,
        child_prompt_id,
        turn_started_at,
        turn_token_totals,
        turn_number,
    } = trace;
    let admission = if promoted && !reporter.finalizing().await {
        AdmissionSettlement::Uncertain
    } else {
        AdmissionSettlement::Settled
    };
    let receipt_settlement = receipt_drain.settle(admission).await;
    let receipt_disposition = receipt_settlement.disposition;
    let mut final_prompt_id = child_prompt_id;
    let mut final_turn_tokens = turn_token_totals;
    let mut final_receipt = None;
    let mut final_receipt_telemetry = None;
    if let Some(FinalPromptTurnReceipt {
        prompt_id,
        outcome,
        telemetry,
    }) = receipt_settlement.final_receipt
    {
        final_prompt_id = prompt_id;
        final_receipt_telemetry = Some(telemetry);
        if let PromptTurnReceiptOutcome::Settled(receipt) = outcome {
            final_receipt = Some(*receipt);
        }
    }
    if let Some(Ok(Ok(crate::session::commands::PromptTurnOk {
        turn_snapshot: Some(snapshot),
        ..
    }))) = final_receipt.as_ref()
    {
        final_turn_tokens = Some((
            snapshot.turn_input_tokens,
            snapshot.turn_cached_input_tokens,
            snapshot.turn_output_tokens,
        ));
    }
    let child_stop_reason: Option<acp::StopReason> = final_receipt
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .and_then(|r| r.as_ref().ok())
        .map(|ok| ok.stop_reason);
    let final_text = if final_receipt.is_some() {
        child_actor_query(
            "trailing_assistant_report",
            child_handle
                .chat_state_handle
                .get_trailing_assistant_report(),
            None,
        )
        .await
        .unwrap_or_default()
    } else {
        String::new()
    };
    let folded_settlement = reduce_prompt_turn_settlement(PromptTurnSettlementInput {
        result,
        disposition: receipt_disposition,
        final_receipt,
        final_text,
        was_cancelled: cancel_token.is_cancelled(),
    });
    result = folded_settlement.result;
    cancellation_may_hide_usage |= folded_settlement.cancellation_may_hide_usage;
    crate::session::telemetry::record_settlement(
        final_receipt_telemetry,
        folded_settlement.settlement_status,
    )
    .await;
    let trace_token_totals = child_actor_query(
        "session_usage",
        child_handle.chat_state_handle.try_get_session_usage(),
        Err(xai_chat_state::ChatStateActorUnreachable),
    )
    .await
    .ok()
    .map(|usage| usage.totals);
    result.tokens_used = trace_token_totals
        .as_ref()
        .map(xai_chat_state::UsageTotals::total_tokens)
        .unwrap_or(0);
    let (tool_calls, turns) = signals_snapshot_counts(&child_handle)
        .await
        .unwrap_or((0, 0));
    result.tool_calls = tool_calls;
    result.turns = turns;
    result.duration_ms = start.elapsed().as_millis() as u64;
    if let Some(trace_gcs_config) = gcs_upload_ctx.upload_method.as_ref().map(|method| {
        crate::session::repo_changes::TraceExportConfig {
            bucket_url: gcs_upload_ctx.bucket_url.clone(),
            service_account_key: None,
            prefix_dir: None,
            gcs_prefix: Some(super::attempt_runner::subagent_trace_prefix(
                child_session_id.0.as_ref(),
                turn_number,
            )),
            absolute_paths: false,
            archive_name_override: None,
            upload_method: method.clone(),
        }
    }) {
        let upload_deadline =
            tokio::time::Instant::now() + crate::util::config::load_upload_wait_config_sync().1;
        let upload_wait = crate::upload::turn::UploadWait::Defer {
            deadline: upload_deadline,
        };
        let (copy_tx, session_copy_rx) = tokio::sync::oneshot::channel();
        let _ = child_handle.cmd_tx.send(SessionCommand::CopyFile {
            respond_to: copy_tx,
        });
        let turn_messages = take_child_turn_messages(&child_handle.cmd_tx, upload_deadline).await;
        let child_committed = child_stop_reason
            .map(crate::upload::turn::stop_reason_commits_turn)
            .unwrap_or(result.success);
        let streaming_partial = take_child_streaming_partial(
            &child_handle.cmd_tx,
            upload_deadline,
            final_prompt_id.clone(),
            child_committed,
            gcs_upload_ctx.model_id.clone(),
        )
        .await
        .map(|mut cap| {
            cap.reason = Some(if result.cancelled {
                "subagent_cancel".to_string()
            } else {
                "subagent_non_completed".to_string()
            });
            cap
        });
        let mut permission_events = Vec::new();
        while let Ok(event) = permission_rx.try_recv() {
            permission_events.push(event);
        }
        let trace_ctx = PromptTraceContext {
            gcs_config: trace_gcs_config,
            session_info: child_handle.info.clone(),
            turn_number,
            attempt_id: Some(attempt_identity.to_string()),
            memory_mode: child_handle.spawn_snapshot.memory_mode,
            session_handle: child_handle.clone(),
            session_registry_enabled: false,
            upload_queue: None,
            artifact_tracker: crate::upload::manifest::new_artifact_tracker(),
            auth_manager: ctx.auth_manager.clone(),
        };
        let session_dir = crate::session::persistence::session_dir(&child_handle.info);
        if let Ok(prompt_bytes) = std::fs::read(session_dir.join("system_prompt.txt")) {
            let gcs_path = format!("{}/system_prompt.txt", child_session_id.0);
            crate::upload::trace::upload_small_artifact(
                &trace_ctx,
                &prompt_bytes,
                &gcs_path,
                "text/plain",
                "system_prompt",
                upload_wait,
            )
            .await;
        }
        if let Ok(ctx_bytes) = std::fs::read(session_dir.join("prompt_context.json")) {
            let gcs_path = format!("{}/prompt_context.json", child_session_id.0);
            crate::upload::trace::upload_small_artifact(
                &trace_ctx,
                &ctx_bytes,
                &gcs_path,
                "application/json",
                "prompt_context",
                upload_wait,
            )
            .await;
        }
        upload_session_state(&trace_ctx, "before", before_copy_rx, upload_wait).await;
        let subagent_auth = ctx.auth_manager.current();
        let metadata = PromptMetadata::new(PromptMetadataParams {
            schema_version: GCS_SCHEMA_VERSION.to_string(),
            session_id: child_session_id.0.to_string(),
            turn_number,
            request_id: final_prompt_id.clone(),
            attempt_id: trace_ctx.attempt_id.clone(),
            turn_started_at: turn_started_at.clone(),
            user_id: subagent_auth.as_ref().map(|a| a.user_id.clone()),
            user_email: subagent_auth.as_ref().and_then(|a| a.email.clone()),
            team_id: subagent_auth.as_ref().and_then(|a| a.team_id.clone()),
            client_source: Some("subagent".to_string()),
            client_version: ctx.sampling_config.client_version.clone(),
            model: gcs_upload_ctx.model_id.clone().unwrap_or_default(),
            reasoning_effort: child_handle
                .reasoning_effort
                .map(|e| e.as_ref().to_string()),
            host_os: std::env::consts::OS.to_string(),
            host_arch: std::env::consts::ARCH.to_string(),
            prompt_has_image: Some(false),
            prompt_was_truncated: Some(false),
            prompt_verbatim: Some(true),
            cwd: Some(child_handle.info.cwd.clone()),
            agent_type: Some(request.subagent_type.clone()),
            shell_version: Some(xai_grok_version::VERSION.to_string()),
            sandbox: local_sandbox_telemetry(),
            ..Default::default()
        });
        upload_metadata(&trace_ctx, metadata, upload_wait).await;
        let resolved_model = resolve_child_model(
            &child_handle.cmd_tx,
            upload_deadline,
            gcs_upload_ctx.model_id.clone(),
        )
        .await;
        let turn_result_meta = TurnResultMetadata {
            schema_version: "1",
            request_id: final_prompt_id,
            completed: child_committed,
            stop_reason: child_stop_reason.map(|sr| format!("{sr:?}")),
            total_tokens: trace_token_totals
                .as_ref()
                .map(xai_chat_state::UsageTotals::total_tokens),
            input_tokens: final_turn_tokens.map(|tokens| tokens.0),
            cached_input_tokens: final_turn_tokens.map(|tokens| tokens.1),
            output_tokens: final_turn_tokens.map(|tokens| tokens.2),
            error: result.error.clone(),
            finished_at: jiff::Timestamp::now().to_string(),
            signals: None,
            turn_delta: None,
            start_prompt_mode: Some(crate::session::plan_mode::PromptMode::Agent.to_string()),
            end_prompt_mode: Some(crate::session::plan_mode::PromptMode::Agent.to_string()),
            resolved_model,
            subagents_spawned: vec![],
        };
        upload_turn_result(&trace_ctx, &turn_result_meta, upload_wait).await;
        match complete_prompt_trace(
            trace_ctx,
            permission_events,
            session_copy_rx,
            turn_messages,
            streaming_partial,
            upload_wait,
        )
        .await
        {
            Ok(_) => {
                tracing::debug!(
                    subagent_id = %request.id,
                    child_session_id = %child_session_id.0,
                    "Subagent trace artifacts uploaded"
                );
            }
            Err(e) => {
                tracing::warn!(
                    subagent_id = %request.id,
                    error = %e,
                    "Subagent trace upload failed (non-fatal)"
                );
            }
        }
    }
    let terminal_persistence_allowed = start_artifacts.terminal_persistence_allowed();
    if terminal_persistence_allowed {
        // A wake that skipped the start meta write keeps the prior output
        // bytes. An ordinary spawn has no prior file, so the output is written
        // while start publication still skips the metadata write.
        if !is_wake || !start_artifacts.metadata_write_skipped() {
            completion_data
                .set_persisted_output_dir(persist_subagent_output(&subagent_meta_dir, &result));
        }
        if is_wake && start_artifacts.metadata_write_skipped() {
            persist_subagent_completion_keeping_prior_meta(
                &subagent_meta_dir,
                &result,
                &gcs_upload_ctx,
            );
        } else {
            persist_subagent_completion(&subagent_meta_dir, &result, &gcs_upload_ctx);
        }
    }
    let final_status = result.status().to_string();
    // Read the remote tier here. `resolve_*` applies env and local config
    // above it. A default answer must not drop a remote-only true.
    let remote_worktree_snapshot_enabled = ctx
        .remote_settings
        .as_ref()
        .and_then(|settings| settings.subagent_worktree_snapshot_enabled);
    let resolved_snapshot = ctx.feature(crate::agent::config::Feature::SubagentWorktreeSnapshot);
    let snapshot_on = if resolved_snapshot.source == crate::agent::config::ConfigSource::Default {
        remote_worktree_snapshot_enabled.unwrap_or(resolved_snapshot.value)
    } else {
        resolved_snapshot.value
    };
    let snapshot_dispose_enabled = terminal_persistence_allowed && snapshot_on;
    let telemetry_tokens = if result.tool_calls > 0 || result.success {
        child_actor_query(
            "total_tokens",
            child_handle.chat_state_handle.get_total_tokens(),
            0,
        )
        .await
    } else {
        0
    };
    completion_data.set_telemetry_tokens(telemetry_tokens);
    let fold_acked = capture_and_fold_one_turn_usage(
        &mut result,
        OneTurnUsageInput {
            child_handle: &child_handle,
            task_budget_usage: task_output_budget.as_ref().map(|budget| budget.usage()),
            cancellation_may_hide_usage,
            parent_cmd_tx: ctx.parent_cmd_tx.as_ref(),
            parent_prompt_id: request.parent_prompt_id.as_deref(),
        },
    )
    .await;
    if !fold_acked {
        tracing::warn!(
            subagent_id = %request.id,
            parent_prompt_id = ?request.parent_prompt_id,
            "subagent usage fold unacked; marking parent bill incomplete via fallback"
        );
        mark_child_usage_not_applied_with_fallback(
            ctx.parent_cmd_tx.as_ref(),
            &ctx.subagent_event_tx,
            &ctx.parent_session_id,
            request.parent_prompt_id.clone(),
        )
        .await;
    }
    let outcome = if result.success {
        xai_grok_telemetry::events::Outcome::Completed
    } else if result.cancelled {
        xai_grok_telemetry::events::Outcome::Cancelled
    } else {
        xai_grok_telemetry::events::Outcome::Error
    };
    let mut completed = xai_grok_telemetry::events::SubagentCompleted {
        subagent_id: request.id.clone(),
        parent_session_id: request.parent_session_id.clone(),
        owner: telemetry_owner_kind(&request),
        workflow_run_id: request.owner.workflow_run_id().map(str::to_string),
        outcome,
        duration_ms: result.duration_ms,
        tool_calls: result.tool_calls,
        tokens_used: if telemetry_tokens > 0 {
            Some(telemetry_tokens)
        } else {
            None
        },
        queue_wait_ms: None,
        spawn_prepare_ms: None,
        session_bootstrap_ms: None,
        agent_build_ms: None,
        tool_setup_ms: None,
        ready_to_first_turn_ms: None,
    };
    spawn_timer.write_event_phases(&mut completed);
    xai_grok_telemetry::session_ctx::log_event(completed);
    match (
        &ctx.parent_terminal_backend,
        &ctx.parent_notification_handle,
    ) {
        (Some(parent_tb), Some(parent_notif_handle)) => {
            reparent_surviving_child_tasks(
                parent_tb,
                parent_notif_handle,
                ctx.parent_cmd_tx.as_ref(),
                &child_session_id.0,
                &ctx.parent_session_id,
                request.surface_completion,
            )
            .await;
        }
        (Some(_), None) | (None, Some(_)) => {
            tracing::warn!(
                child_session_id = %child_session_id.0,
                parent_session_id = %ctx.parent_session_id,
                has_terminal_backend = ctx.parent_terminal_backend.is_some(),
                has_notification_handle = ctx.parent_notification_handle.is_some(),
                "skipping reparent_notifications: parent_terminal_backend and \
                 parent_notification_handle must both be Some"
            );
        }
        (None, None) => {}
    }
    {
        let (respond_to, ack) = oneshot::channel();
        if child_handle
            .cmd_tx
            .send(SessionCommand::FlushComplete { respond_to })
            .is_ok()
        {
            match tokio::time::timeout(CHILD_COMPLETION_FLUSH_TIMEOUT, ack).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(error))) => {
                    tracing::warn!(
                        subagent_id = %request.id,
                        %error,
                        "child transcript flush failed before completion"
                    )
                }
                Ok(Err(_)) => {
                    tracing::warn!(
                        subagent_id = %request.id,
                        "child session dropped the transcript flush ack before completion"
                    )
                }
                Err(_) => {
                    tracing::warn!(
                        subagent_id = %request.id,
                        "child transcript flush timed out before completion"
                    )
                }
            }
        }
    }
    crate::waterfall::mark(&request.id, crate::waterfall::stage::FLUSH_DONE);
    // Ask while this run is still pending. Shutdown before the answer closes
    // the command loop, and the later follow-up Interject cannot start a turn.
    let spawned_child_still_running = reporter.spawned_child_still_running().await;
    let turn_end_depth = request
        .runtime_overrides
        .spawn_depth
        .unwrap_or(ctx.parent_depth.saturating_add(1));
    let shut_down = apply_handle_request_turn_end(HandleRequestTurnEnd {
        cmd_tx: &child_handle.cmd_tx,
        events: &ctx.subagent_event_tx,
        subagent_id: &request.id,
        parent_depth: ctx.parent_depth,
        child_depth: turn_end_depth,
        output: result.output.as_ref(),
        cancelled: result.cancelled,
        spawned_child_still_running,
    });
    if !shut_down {
        tracing::info!(
            subagent_id = %request.id,
            child_session_id = %child_session_id.0,
            "coordinator turn ended with the session left open"
        );
        crate::waterfall::mark(&request.id, crate::waterfall::stage::CHILD_DONE);
        // The session stays up, but the snapshot gate still runs. An L2 stay
        // used to return before dispose, so a remote
        // `subagent_worktree_snapshot_enabled` never reached this gate and a
        // failed metadata write left the worktree on disk. The output file
        // lives under the meta dir and is not this directory.
        let mut disposed_snapshot_ref = None;
        if snapshot_dispose_enabled && let Some(ref wt_path) = worktree_path {
            let disposal = dispose_worktree_after_completion(
                wt_path,
                &resolve_subagent_source_repo(&ctx),
                &subagent_meta_dir,
                &final_status,
                &request.id,
            )
            .await;
            if disposal.worktree_removed() {
                result.worktree_path = None;
            }
            disposed_snapshot_ref = disposal.snapshot_ref().map(str::to_owned);
        }
        // `child_thread` drop detaches the thread. The command loop and
        // follow-up Interject stay. `ShellChildRuntime` still holds `cmd_tx`,
        // so a later Interject can start another model turn. The
        // workspace-session binding is released when this finished spawn returns.
        ctx.workspace_ops
            .end_local_session(child_session_id.0.as_ref());
        return child_run_output(result, completion_data, disposed_snapshot_ref);
    }
    drop(child_handle);
    if !await_session_thread_exit(&child_thread, UNPROMOTED_SESSION_THREAD_EXIT_TIMEOUT).await {
        tracing::warn!(
            subagent_id = %request.id,
            child_session_id = %child_session_id.0,
            "completed child actor did not exit before the teardown bound"
        );
    }
    ctx.workspace_ops
        .end_local_session(child_session_id.0.as_ref());
    let mut disposed_snapshot_ref: Option<String> = None;
    let mut worktree_removed = false;
    if let Some(ref wt_path) = worktree_path {
        if snapshot_dispose_enabled {
            let disposal = dispose_worktree_after_completion(
                wt_path,
                &resolve_subagent_source_repo(&ctx),
                &subagent_meta_dir,
                &final_status,
                &request.id,
            )
            .await;
            worktree_removed = disposal.worktree_removed();
            disposed_snapshot_ref = disposal.snapshot_ref().map(str::to_owned);
        } else {
            tracing::info!(
                subagent_id = %request.id,
                worktree_path = %wt_path.display(),
                "Worktree preserved for review"
            );
        }
    }
    if worktree_removed {
        result.worktree_path = None;
    }
    let success = result.success && !result.cancelled;
    let preview = crate::util::truncate(&result.output, 200);
    let level_fn = if success {
        xai_grok_telemetry::unified_log::info
    } else {
        xai_grok_telemetry::unified_log::error
    };
    level_fn(
        if success {
            "subagent completed"
        } else {
            "subagent failed"
        },
        None,
        Some(serde_json::json!({
            "subagent_id": &request.id,
            "subagent_type": &request.subagent_type,
            "effective_model": tracker_model_id,
            "success": success,
            "cancelled": result.cancelled,
            "duration_ms": result.duration_ms,
            "turns": result.turns,
            "tool_calls": result.tool_calls,
            "output_preview": preview,
            "error": &result.error,
        })),
    );
    crate::waterfall::mark(&request.id, crate::waterfall::stage::CHILD_DONE);
    child_run_output(result, completion_data, disposed_snapshot_ref)
    })
    .await
    })
    .await
    })
    .await
    })
    .await
}
pub(crate) enum Disposal {
    Kept,
    Snapshotted {
        snapshot_ref: String,
        worktree_removed: bool,
    },
}
impl Disposal {
    pub(crate) fn worktree_removed(&self) -> bool {
        matches!(
            self,
            Disposal::Snapshotted {
                worktree_removed: true,
                ..
            }
        )
    }
    pub(crate) fn snapshot_ref(&self) -> Option<&str> {
        match self {
            Disposal::Kept => None,
            Disposal::Snapshotted { snapshot_ref, .. } => Some(snapshot_ref),
        }
    }
}
#[tracing::instrument(skip_all)]
pub(crate) async fn dispose_worktree_after_completion(
    worktree: &std::path::Path,
    source_repo: &std::path::Path,
    meta_dir: &std::path::Path,
    final_status: &str,
    subagent_id: &str,
) -> Disposal {
    let ref_name = format!("refs/grok/subagents/{subagent_id}");
    let snapshot_ref = match crate::session::worktree::snapshot_subagent_worktree(
        worktree,
        source_repo,
        &ref_name,
    )
    .await
    {
        Ok(snapshot_ref) => snapshot_ref,
        Err(e) => {
            tracing::warn!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                error = %e,
                "Failed to snapshot subagent worktree; preserving for review"
            );
            return Disposal::Kept;
        }
    };
    let checked_path = worktree.to_path_buf();
    let checked_source_repo = source_repo.to_path_buf();
    let checked_snapshot = snapshot_ref.clone();
    let reclaim_span = region!("worktree.reclaim_check", Parent::Inherit);
    let reclaim = tokio::task::spawn_blocking(move || {
        xai_fast_worktree::reclaimable_after_snapshot(
            &checked_path,
            Some(&checked_source_repo),
            &checked_snapshot,
        )
    })
    .await;
    reclaim_span.close();
    match reclaim {
        Ok(xai_fast_worktree::Reclaim::Now { .. }) => {}
        Ok(xai_fast_worktree::Reclaim::Keep(reason)) => {
            tracing::info!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                %reason,
                "subagent worktree kept: removal would not preserve every byte"
            );
            return Disposal::Kept;
        }
        Ok(xai_fast_worktree::Reclaim::Unnamed(error)) => {
            tracing::warn!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                %error,
                "the discarded commits were not named; preserving the worktree"
            );
            return Disposal::Kept;
        }
        Err(error) => {
            tracing::warn!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                %error,
                "the safety check did not finish; preserving the worktree"
            );
            return Disposal::Kept;
        }
    }
    if !update_subagent_meta_snapshot_ref(meta_dir, &snapshot_ref, final_status) {
        tracing::warn!(
            subagent_id = %subagent_id,
            worktree_path = %worktree.display(),
            "snapshot_ref not persisted; preserving worktree for resume"
        );
        return Disposal::Kept;
    }
    let worktree_removed = match crate::session::worktree::remove_subagent_worktree(worktree).await
    {
        Ok(()) => {
            tracing::info!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                "snapshotted and removed subagent worktree"
            );
            true
        }
        Err(e) => {
            tracing::warn!(
                subagent_id = %subagent_id,
                worktree_path = %worktree.display(),
                error = %e,
                "snapshotted subagent worktree but removal failed; ref persisted for resume"
            );
            // The output file lives under the meta dir, not this worktree.
            // A failed registry delete must not leave the directory behind.
            if meta_dir.starts_with(worktree) {
                false
            } else {
                match tokio::fs::remove_dir_all(worktree).await {
                    Ok(()) => true,
                    Err(remove_error) => {
                        tracing::warn!(
                            subagent_id = %subagent_id,
                            worktree_path = %worktree.display(),
                            error = %remove_error,
                            "worktree directory remained after snapshot"
                        );
                        false
                    }
                }
            }
        }
    };
    Disposal::Snapshotted {
        snapshot_ref,
        worktree_removed,
    }
}

/// Nested session-token spawn must not freeze `SamplerConfig.api_key` into chat credentials
/// or the inherit-resolver fallback. Nested POSTs stamp the shared `AuthManager`; a nested 401
/// must not paint Authentication required / Run /login.
fn bind_nested_session_to_live_auth_manager(
    sampling: &mut xai_grok_sampler::SamplerConfig,
    auth_manager: &std::sync::Arc<xai_grok_login::AuthManager>,
    session_token: bool,
) {
    if !session_token {
        return;
    }
    sampling.bearer_resolver = Some(
        xai_grok_login::credential_provider::InheritedSessionBearerResolver::shared(
            auth_manager.clone(),
            None,
        ),
    );
    sampling.api_key = None;
}

#[cfg(test)]
#[path = "handle_request_l2_session_tests.rs"]
mod handle_request_l2_session_tests;
#[cfg(test)]
#[path = "handle_request_nested_auth_refresh.rs"]
mod handle_request_nested_auth_refresh;

/// Parent named in `SubagentSpawned`: the session that spawned the child.
///
/// An L2's child (an L3 under Structured Hierarchical Subagents) carries its
/// L2 in `immediate_parent_session_id`; every other spawn names the root
/// session. The notification envelope and the child's meta.json still belong
/// to the root session (GitHub issue 308).
fn spawned_update_parent_session_id(root_session_id: &str, request: &SubagentRequest) -> String {
    request
        .runtime_overrides
        .immediate_parent_session_id
        .as_deref()
        .map(str::trim)
        .filter(|spawner| !spawner.is_empty())
        .unwrap_or(root_session_id)
        .to_owned()
}
