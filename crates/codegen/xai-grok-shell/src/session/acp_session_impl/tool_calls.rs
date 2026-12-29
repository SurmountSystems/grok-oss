//! Tool-call execution for `SessionActor`: a `#[path]` child of `acp_session`.
use super::hooks::RewriteProblem;
use super::mcp_argument_coercion;
use super::*;
use agent_client_protocol::Error;
use futures::StreamExt;
use tracing::Instrument;
use xai_grok_hooks::result::HookDecision;
#[path = "wait_interrupt.rs"]
mod wait_interrupt;
use super::turn::soft_plan_draft;
use wait_interrupt::{
    InterruptedWaitFilter, WaitInterruptCause, apply_interrupted_wait_filter, finished_wait_ids,
    interrupted_wait_tool_result, record_interruptible_wait_outcome, wait_for_wait_interrupt,
    wait_task_ids_from_args,
};
#[derive(Default)]
struct PreToolUseGate {
    hook_ask: Option<HookAsk>,
    rewrite: Option<GateRewrite>,
    additional_context: Vec<xai_grok_hooks::dispatcher::AdditionalContext>,
}
struct GateRewrite {
    tool_input: ToolInput,
    raw_arguments: String,
    raw_input: serde_json::Value,
    hook_name: String,
}
struct ValidatedRewrite {
    rewritten: ToolInput,
    updated_json: serde_json::Value,
    hook_name: String,
}
/// Whether a tool name is an MCP `create_pull_request` (qualified `server__create_pull_request` or bare).
fn is_mcp_create_pull_request(tool_name: &str) -> bool {
    match crate::session::mcp_servers::parse_mcp_tool_name(tool_name) {
        Some((_, tool)) => tool == "create_pull_request",
        None => tool_name == "create_pull_request",
    }
}
/// An MCP tool that returned an error result routes to `PostToolUseFailure`
/// instead of `PostToolUse`. Built-in logical errors (a non-zero
/// `run_terminal_command` exit, a file-not-found) stay on `PostToolUse`.
fn is_mcp_error_result(output: &ToolsToolOutput) -> bool {
    matches!(output, ToolsToolOutput::MCP(_)) && output.is_error()
}
/// Maps a typed tool result onto the fixed span/log outcome set (`success` / `error` / `unconfirmed`).
/// A delivery the tool could not confirm still dispatched successfully, so it reports `unconfirmed`, never `error`.
pub(super) fn tool_output_span_outcome(
    result: &Result<ToolRunResult, xai_tool_runtime::ToolError>,
) -> &'static str {
    use xai_grok_tools::implementations::grok_build::send_subagent_message::SendSubagentMessageDisposition;
    match result {
        Ok(tool_result) => match &tool_result.output {
            ToolsToolOutput::SendSubagentMessage(output) => match output.disposition() {
                SendSubagentMessageDisposition::Accepted => "success",
                SendSubagentMessageDisposition::Rejected => "error",
                SendSubagentMessageDisposition::Unconfirmed => "unconfirmed",
            },
            output if output.is_error() => "error",
            _ => "success",
        },
        Err(_) => "error",
    }
}
/// Blocking wait tools that should abort when a mid-turn interjection is pending.
fn is_interruptible_wait_tool(tool_name: &str, args: &serde_json::Value) -> bool {
    match tool_name {
        "get_task_output"
        | "get_command_or_subagent_output"
        | "get_task_or_subagent_output"
        | "get_terminal_command_output" => xai_tool_types::task_output_waits_from_json(args),
        "wait_tasks" | "wait_commands_or_subagents" | "wait_tasks_or_subagents" => true,
        "Await" | "AwaitShell" => true,
        _ => false,
    }
}
fn should_flush_held_queue_before_wait(
    has_interruptible_wait: bool,
    steer: bool,
    goal_loop_active: bool,
) -> bool {
    has_interruptible_wait && steer && !goal_loop_active
}
use crate::tools::tool_context::BlockingWaitGuard;
/// Clears `awaiting_plan_approval` (and re-persists) when the [`SessionActor::request_plan_approval`] await resolves or is dropped.
/// Resolve means a decision came back; drop means the model turn was cancelled, so a cancelled in-session approval can never strand the bit `true`.
/// `PlanModeState` writes are immediate (no debounce), so writing `false` here would race the quit and lose the gate.
struct AwaitingApprovalGuard<'a>(&'a SessionActor);
impl AwaitingApprovalGuard<'_> {
    /// Keep `awaiting_plan_approval` set (skip the clear-on-drop).
    /// Used when the client disconnected without answering, so resume re-parks the approval.
    fn disarm(self) {
        std::mem::forget(self);
    }
}
impl Drop for AwaitingApprovalGuard<'_> {
    fn drop(&mut self) {
        self.0.plan_mode.lock().set_awaiting_plan_approval(false);
        self.0.persist_plan_mode_state();
    }
}
/// Outcome of reading the on-disk plan file for the exit-plan intercept path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PlanFileRead {
    Present(String),
    Absent,
    Unreadable,
}
pub(super) fn classify_plan_file_read(result: Result<String, std::io::Error>) -> PlanFileRead {
    match result {
        Ok(text) if xai_chat_state::contains_superseded_plan_placeholder(&text) => {
            PlanFileRead::Absent
        }
        Ok(text) if !text.trim().is_empty() => PlanFileRead::Present(text),
        Ok(_) => PlanFileRead::Absent,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PlanFileRead::Absent,
        Err(_) => PlanFileRead::Unreadable,
    }
}
/// Isolated Preview / present: SQL first, then an already-read disk body,
/// unless session `plan.md` was rewritten after that SQL row.
fn prefer_sql_plan_body_then_disk(
    session_id: &str,
    disk_plan_md: Option<&std::path::Path>,
    disk_body: Option<String>,
) -> Option<String> {
    crate::grok_oss::prefer_sql_plan_body_fail_open(session_id, disk_plan_md, disk_body)
}

/// Whether to intercept exit-plan tools for client-side plan approval.
/// A mode-switch back to agent with `PlanFileRead::Absent` skips intercept (leaving without approving is allowed).
/// `Present` / `Unreadable` still intercept (an unreadable plan fails closed to an empty approval UI rather than a silent exit).
pub(super) fn should_intercept_exit_plan_approval(
    is_exit_plan_mode: bool,
    is_cursor_switch_to_agent: bool,
    is_cursor_create_plan: bool,
    plan_read: &PlanFileRead,
) -> bool {
    if !is_exit_plan_mode && !is_cursor_switch_to_agent && !is_cursor_create_plan {
        return false;
    }
    if is_cursor_switch_to_agent && matches!(plan_read, PlanFileRead::Absent) {
        return false;
    }
    true
}
/// Whether this tool call exits file-backed plan mode (not inline plan creation).
pub(super) fn is_file_backed_exit_plan_input(tool_input: &ToolInput) -> bool {
    matches!(tool_input, ToolInput::ExitPlanMode(_))
}
pub(super) fn is_file_backed_exit_plan_kind(
    kind: Option<xai_grok_tools::types::tool::ToolKind>,
) -> bool {
    matches!(kind, Some(xai_grok_tools::types::tool::ToolKind::ExitPlan))
}
/// Split ExitPlan-kind calls into the tail so they run after the rest of the batch.
fn split_exit_plan_tail(
    calls: Vec<crate::sampling::types::ToolCallResponse>,
    kind_of: impl Fn(&str) -> Option<xai_grok_tools::types::tool::ToolKind>,
) -> (
    Vec<crate::sampling::types::ToolCallResponse>,
    Vec<crate::sampling::types::ToolCallResponse>,
) {
    calls
        .into_iter()
        .partition(|call| !is_file_backed_exit_plan_kind(kind_of(&call.function.name)))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanEditGate {
    /// Execute normally (plan mode inactive, not an edit, or allowed target).
    Allow,
    /// Grok-toolset edit outside the plan file (plan-file-only rule).
    RejectNonPlanFile,
    /// Nested explore or implement spawn while plan mode is writing or presenting.
    RejectExploreOrImplementUntilApprove,
    /// Session plan write whose content, or search_replace whose old_string
    /// or new_string, is the superseded-plan placeholder, not a real plan.
    RejectSupersededPlanPlaceholder,
}
/// Compat-toolset `Delete` is not on the markdown carve-out: it maps to `AccessKind::Edit` and is plan-file-only (same as grok edits).
/// `apply_patch` is `AccessKind::Tool` (its files are named inside the patch text) and is always rejected: it could touch anything.
/// `enter_plan_mode` / `exit_plan_mode` map to `AccessKind::Read` and are likewise never gated.
fn access_kind_for_resolved_tool(tool_name: &str, tool_input: &ToolInput) -> AccessKind {
    if tool_name == xai_grok_tools::implementations::grok_build::SEND_FEEDBACK_TOOL_NAME {
        return match tool_input {
            ToolInput::SendFeedback(_) | ToolInput::Dynamic(_) => {
                AccessKind::Tool("send_feedback".to_owned())
            }
            other => AccessKind::from(other),
        };
    }
    AccessKind::from(tool_input)
}
/// Gate edit-class tool calls while plan mode is writing or presenting.
///
/// Plan mode is read-only **in every permission mode, including
/// always-approve**: the permission manager's YOLO fast path deliberately
/// knows nothing about plan mode, so this gate, not the permission system,
/// is what enforces it. Two rules, matching the two toolsets' contracts:
///
/// - **Compat-toolset `Write`/`StrReplace`**: any markdown
///   file is editable in plan mode (plan docs are written with these
///   same tools); everything else is rejected. Pre-existing behavior.
/// - **Compat-toolset `Delete`** is **not** on the markdown carve-out: it maps to
///   `AccessKind::Edit` and is plan-file-only (same as grok edits). Deleting
///   an arbitrary `.md` in plan mode must not pass.
/// - **Every other edit tool** (`AccessKind::Edit`) uses the same predicate
///   that auto-approves those edits
///   ([`PlanModeTracker::should_auto_approve_edit`]) so the gate and the
///   permission bypass can never disagree. plan.md stays the main plan file.
///   Every file under the home `.agents/plans/` directory and every file
///   under the home `.agents/reports/` directory outside the workspace may
///   be written, even when the plan does not name that path. A path inside
///   the workspace stays refused. Rust source stays refused.
///
/// `apply_patch` maps to a placeholder `AccessKind::Edit("apply_patch")` and
/// therefore never matches the plan file: it is always rejected in plan mode
/// (conservative; per-file targets are only known after patch parsing).
/// Non-edit tools (bash, read, grep, MCP, web) are never gated here; they
/// flow to the normal permission path, where yolo may still auto-approve
/// them. `enter_plan_mode` / `exit_plan_mode` map to `AccessKind::Read` and
/// are likewise never gated. Nested explore and implement `task` /
/// `spawn_subagent` jobs are refused until Approve. Follow-up to a still
/// running L2 is not a start. A `plan` type is not explore or implement.
pub(super) fn plan_mode_edit_gate(
    tracker: &crate::session::plan_mode::PlanModeTracker,
    tool_input: &ToolInput,
    access_kind: &AccessKind,
) -> PlanEditGate {
    if !tracker.is_writing_or_presenting() {
        return PlanEditGate::Allow;
    }
    if let ToolInput::Task(task) = tool_input {
        if task_starts_nested_explore_or_implement(task) {
            return PlanEditGate::RejectExploreOrImplementUntilApprove;
        }
        return PlanEditGate::Allow;
    }
    if matches!(tool_input, ToolInput::ApplyPatch(_)) {
        return PlanEditGate::RejectNonPlanFile;
    }
    if session_plan_edit_is_placeholder(tool_input) {
        return PlanEditGate::RejectSupersededPlanPlaceholder;
    }
    match access_kind {
        AccessKind::Edit(path) if !tracker.should_auto_approve_edit(Path::new(path)) => {
            PlanEditGate::RejectNonPlanFile
        }
        _ => PlanEditGate::Allow,
    }
}

/// Write / search_replace targeting a session plan file whose body equals
/// or contains the superseded-plan placeholder. search_replace inspects
/// both old_string and new_string.
fn session_plan_edit_is_placeholder(tool_input: &ToolInput) -> bool {
    match tool_input {
        ToolInput::Write(write) => {
            xai_chat_state::is_session_plan_file(&write.file_path)
                && xai_chat_state::contains_superseded_plan_placeholder(&write.content)
        }
        ToolInput::SearchReplace(replace) => {
            xai_chat_state::is_session_plan_file(&replace.file_path)
                && (xai_chat_state::contains_superseded_plan_placeholder(&replace.old_string)
                    || xai_chat_state::contains_superseded_plan_placeholder(&replace.new_string))
        }
        _ => false,
    }
}

/// Explore, general-purpose (the default implement type), and implement.
fn is_explore_or_implement_subagent_type(subagent_type: &str) -> bool {
    matches!(
        subagent_type.trim().to_ascii_lowercase().as_str(),
        "explore" | "general-purpose" | "implement"
    )
}
/// Follow-up to a still-running nested L2 is not starting a job.
fn task_starts_nested_explore_or_implement(task: &xai_tool_types::TaskToolInput) -> bool {
    if task
        .follow_up
        .as_deref()
        .is_some_and(xai_tool_types::is_not_sentinel)
    {
        return false;
    }
    is_explore_or_implement_subagent_type(&task.subagent_type)
}
/// Model-facing refuse when nested explore or implement spawn is blocked.
pub(super) fn plan_mode_explore_implement_spawn_rejected_message() -> String {
    "Rejected: while plan_mode_active is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve. Write plan.md from Operator evidence, present, and wait for Approve. Hierarchical fast path: one already-named command, one already-named file read, the asked-for report, and one already-named one-line edit stay allowed.".to_string()
}

/// Tool error when a session plan write is the superseded placeholder.
/// Tells the model to write the full plan. EmptyPlan-style.
pub(super) fn plan_mode_placeholder_plan_write_rejected_message() -> String {
    "The session plan file still contains a superseded-plan placeholder, not a real plan. Write the full plan to the session plan file, then call exit_plan_mode. Do not copy the placeholder as the plan body.".to_string()
}

/// Tool error when search_replace arguments carry the elided-history marker
/// in old_string or new_string. Names the field.
pub(super) fn plan_mode_placeholder_search_replace_rejected_message(field: &str) -> String {
    format!("tool arguments contained the elided-history marker in {field}.")
}

fn search_replace_elided_history_marker_field(
    replace: &xai_grok_tools::implementations::grok_build::search_replace::SearchReplaceInput,
) -> &'static str {
    if xai_chat_state::contains_superseded_plan_placeholder(&replace.old_string) {
        "old_string"
    } else {
        "new_string"
    }
}

/// Typed view of an `exit_plan_mode` approval decision.
/// The wire type (`ExitPlanModeExtResponse`) carries `outcome` as a string.
/// Unknown / unrecognized outcomes map to [`Cancelled`](Self::Cancelled) so the session fails CLOSED (stays in plan mode) rather than auto-approving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanApprovalOutcome {
    Approved,
    Cancelled,
    Questions,
    Abandoned,
}
impl PlanApprovalOutcome {
    fn from_response(
        resp: &xai_grok_tools::implementations::grok_build::exit_plan_mode::ExitPlanModeExtResponse,
    ) -> Self {
        match resp.outcome.as_str() {
            "approved" => Self::Approved,
            "abandoned" => Self::Abandoned,
            "questions" => Self::Questions,
            _ => Self::Cancelled,
        }
    }
}
/// Classify an `ext_method` failure.
/// `true` only when the request was never enqueued (headless / no client wired).
/// RecvFailed is not this: the peer received the request, then dropped the
/// response channel. That is still a connected client until a later SendFailed.
/// Any other error defaults to `false` so the approval is kept pending and never auto-approved.
fn ext_method_no_client(err: &Error) -> bool {
    matches!(
        xai_acp_lib::acp_channel_failure(err),
        Some(xai_acp_lib::AcpChannelFailure::SendFailed)
    )
}

/// RecvFailed: send succeeded, then `response_tx` was dropped without a reply.
/// The ACP gateway is still open. Re-issue the reverse-request; do not treat this as disconnect.
fn ext_method_recv_failed(err: &Error) -> bool {
    matches!(
        xai_acp_lib::acp_channel_failure(err),
        Some(xai_acp_lib::AcpChannelFailure::RecvFailed)
    )
}

/// CONTENT-gated tool bodies for the external stream. Capture-time cap so
/// multi-MB bodies are not retained; emit still drops them when CONTENT is off.
fn external_tool_bodies(
    result: &Result<ToolRunResult, xai_tool_runtime::ToolError>,
) -> (Option<String>, Option<String>) {
    match result {
        Ok(tool_result) if tool_result.output.is_error() => {
            let body = tool_result.output.to_prompt_format();
            (
                Some(xai_grok_telemetry::external::truncate::cap_bytes(
                    &body,
                    xai_grok_telemetry::external::truncate::MAX_CONTENT_BYTES,
                )),
                Some(xai_grok_telemetry::external::truncate::cap_bytes(
                    &body,
                    xai_grok_telemetry::external::truncate::MAX_TOOL_INPUT_JSON_BYTES,
                )),
            )
        }
        Ok(tool_result) => (
            Some(xai_grok_telemetry::external::truncate::cap_bytes(
                &tool_result.output.to_prompt_format(),
                xai_grok_telemetry::external::truncate::MAX_CONTENT_BYTES,
            )),
            None,
        ),
        Err(e) => (
            None,
            Some(xai_grok_telemetry::external::truncate::cap_bytes(
                &e.to_string(),
                xai_grok_telemetry::external::truncate::MAX_TOOL_INPUT_JSON_BYTES,
            )),
        ),
    }
}
/// Model-facing turn injected after a resumed plan is approved.
const PLAN_APPROVED_IMPLEMENT_MESSAGE: &str =
    "The user approved the plan. Implement the plan in plan.md.";
/// Model-facing tool result after a live mid-turn Approve CTA.
///
/// Completes the parked `exit_plan_mode` call. Does not run the
/// present-only `ExitPlanModeTool` body. Non-empty feedback is this
/// Approve click's review comments, appended after the implement
/// sentence. Empty Approve stays that sentence alone. A prior Revise's
/// comment must not be passed in as feedback (inverse of Issue 260).
fn approved_implement_text(feedback: Option<&str>) -> String {
    let implement = PLAN_APPROVED_IMPLEMENT_MESSAGE;
    match feedback.map(str::trim).filter(|s| !s.is_empty()) {
        Some(notes) => format!("{implement}\n\n{notes}"),
        None => implement.to_string(),
    }
}

fn mid_turn_approved_tool_result() -> &'static str {
    PLAN_APPROVED_IMPLEMENT_MESSAGE
}

/// True when `state`'s running turn is the already-approved implement turn.
/// Resume queues that turn as `plan-resume-`. Pager Approve sends the same
/// sentence on the queued `InputItem` (the `TurnInputRequest` blocks).
/// A later turn that calls `exit_plan_mode` again is not this turn.
fn running_turn_is_approved_implement(state: &State) -> bool {
    let Some(task) = state.running_task.as_ref() else {
        return false;
    };
    if task.prompt_id.starts_with("plan-resume-") {
        return true;
    }
    state.pending_inputs.iter().any(|item| {
        item.prompt_id == task.prompt_id
            && prompt_blocks_contain_implement_sentence(&item.prompt_blocks)
    })
}

fn prompt_blocks_contain_implement_sentence(blocks: &[acp::ContentBlock]) -> bool {
    blocks.iter().any(|block| {
        matches!(
            block,
            acp::ContentBlock::Text(text) if text.text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
        )
    })
}

/// What the mid-turn `exit_plan_mode` intercept does with a panel decision.
///
/// Every outcome completes the parked tool. Approve must not fall through
/// to present-only [`ExitPlanModeTool`]. Approve leaves plan mode.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MidTurnDecision {
    message: String,
    leave_plan_mode: bool,
    completes_parked_tool: bool,
}

fn mid_turn_decision(
    outcome: PlanApprovalOutcome,
    feedback: Option<&str>,
    has_plan: bool,
    tool_name: &str,
) -> MidTurnDecision {
    match outcome {
        PlanApprovalOutcome::Abandoned => MidTurnDecision {
            message: format!(
                "The user chose to abandon the plan entirely (via the Abandon option in the plan approval dialog). Plan mode has been disabled. Do not call {tool_name} again unless the user explicitly asks to re-enter plan mode."
            ),
            leave_plan_mode: true,
            completes_parked_tool: true,
        },
        PlanApprovalOutcome::Cancelled => MidTurnDecision {
            message: if has_plan {
                revise_plan_message(feedback.unwrap_or(""))
            } else {
                "The user does not want to exit plan mode. \
                 Continue planning and ask the user what they would like to do."
                    .to_string()
            },
            leave_plan_mode: false,
            completes_parked_tool: true,
        },
        PlanApprovalOutcome::Questions => MidTurnDecision {
            message: questions_plan_message(feedback.unwrap_or("")),
            leave_plan_mode: false,
            completes_parked_tool: true,
        },
        PlanApprovalOutcome::Approved => MidTurnDecision {
            message: approved_implement_text(feedback),
            leave_plan_mode: true,
            completes_parked_tool: true,
        },
    }
}
/// Shared "revise the plan" message for the request-changes outcome, used by both the mid-turn intercept and the resume re-park.
fn revise_plan_message(feedback: &str) -> String {
    let feedback = feedback.trim();
    if feedback.is_empty() {
        "The user wants to revise the plan. \
         Ask the user what changes they would like to make."
            .to_string()
    } else {
        format!("The user wants to revise the plan. The user said:\n{feedback}")
    }
}
/// Shared clarifying-question message for the Questions outcome (not a rewrite).
/// Plan mode stays Active; the agent must answer read-only and call
/// `exit_plan_mode` again to re-present approval.
fn questions_plan_message(feedback: &str) -> String {
    let feedback = feedback.trim();
    let preamble = "The user has a clarifying question about the plan \
         (not requesting a rewrite). Answer read-only from the plan and \
         existing research. Do not rewrite plan.md unless the user explicitly \
         asks to change it. End by calling exit_plan_mode again to re-present \
         the plan for approval.";
    if feedback.is_empty() {
        format!("{preamble} Ask the user what they want to know about the plan.")
    } else {
        format!("{preamble}\n\nThe user asked:\n{feedback}")
    }
}
/// What the resume re-park does with the user's decision.
/// Extracted from `resume_plan_approval` so the branch logic is unit-testable without driving a real turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResumeAction {
    /// Approved: leave plan mode and start an implement turn (Agent mode).
    LeaveAndImplement(String),
    /// Request changes: stay in plan mode and start a revise turn (Plan mode).
    StayAndRevise(String),
    /// Questions: stay in plan mode and start an answer-only turn (Plan mode).
    StayAndAnswer(String),
    /// Abandoned: leave plan mode and wait for the user (no turn).
    LeaveOnly,
}
fn resume_action_for(outcome: PlanApprovalOutcome, feedback: Option<String>) -> ResumeAction {
    match outcome {
        PlanApprovalOutcome::Approved => {
            ResumeAction::LeaveAndImplement(approved_implement_text(feedback.as_deref()))
        }
        PlanApprovalOutcome::Cancelled => {
            ResumeAction::StayAndRevise(revise_plan_message(feedback.as_deref().unwrap_or("")))
        }
        PlanApprovalOutcome::Questions => {
            ResumeAction::StayAndAnswer(questions_plan_message(feedback.as_deref().unwrap_or("")))
        }
        PlanApprovalOutcome::Abandoned => ResumeAction::LeaveOnly,
    }
}
pub(super) struct BridgeToolSuccess<'a> {
    pub tool_call_id: &'a acp::ToolCallId,
    pub call_id: &'a str,
    pub requested_tool_name: &'a str,
    pub effective_tool_name: &'a str,
    pub drained: DrainedToolSuccess,
    pub concatenated_json_count: usize,
    pub coercion_note: Option<&'a str>,
    pub model_id: &'a str,
    pub tool_parsed_args: &'a serde_json::Value,
    pub model_output_override: Option<String>,
}
impl SessionActor {
    /// Merge the canonical `x.ai/tool` identity envelope into a tool-call event's `_meta`, resolving the tool from the live toolset by wire name.
    pub(super) fn stamp_tool_meta(
        &self,
        existing: Option<acp::Meta>,
        wire_name: &str,
        parsed: Option<&ToolInput>,
    ) -> Option<acp::Meta> {
        let toolset = self.agent.borrow().tool_bridge().toolset();
        xai_grok_tools::normalization::merge_tool_meta(
            &toolset,
            existing.map(serde_json::Value::Object),
            wire_name,
            parsed,
        )
        .and_then(|v| v.as_object().cloned())
    }
    #[tracing::instrument(
        name = "tools.execute",
        skip_all,
        fields(
            tool_count = tool_calls.len(),
            model_id,
            session_id = %self.session_info.id.0
        )
    )]
    pub(super) async fn execute_tool_calls(
        &self,
        tool_calls: Vec<crate::sampling::types::ToolCallResponse>,
        requested_model: Option<String>,
    ) -> Result<ToolLoop, acp::Error> {
        if let Some(model) = requested_model.as_deref() {
            tracing::Span::current().record("model_id", model);
        }
        if self.context_only.load(std::sync::atomic::Ordering::Relaxed) {
            for call in &tool_calls {
                let tool_call_id = acp::ToolCallId::new(std::sync::Arc::from(call.id.clone()));
                let message =
                    "Rejected: context-only mode advertises no tools and refuses this call.";
                self.handle_tool_not_executed(&call.id, &tool_call_id, message.to_string())
                    .await?;
            }
            return Ok(ToolLoop::Continue);
        }
        let tool_calls = if self.soft_plan_identity.borrow().is_some() {
            let mut allowed = Vec::new();
            for call in tool_calls {
                if soft_plan_draft::refuse_write_edit_or_shell_during_soft_plan_draft(
                    self.soft_plan_identity.borrow().as_deref(),
                    &call.function.name,
                ) {
                    let tool_call_id = acp::ToolCallId::new(std::sync::Arc::from(call.id.clone()));
                    let message =
                        "Rejected: Isolated Preview drafting refuses write, edit, and shell tools.";
                    self.handle_tool_not_executed(&call.id, &tool_call_id, message.to_string())
                        .await?;
                } else {
                    allowed.push(call);
                }
            }
            allowed
        } else {
            tool_calls
        };
        let mut final_result: Option<ToolLoop> = None;
        let mut deferred_followups: Vec<ConversationItem> = Vec::new();
        let tool_calls = self.reject_excess_media_gen_calls(tool_calls).await?;
        if !tool_calls.is_empty() {
            if tool_calls.len() > 1 {
                let kind_of = |name: &str| self.agent.borrow().tool_bridge().tool_kind(name);
                let (body, tail) = split_exit_plan_tail(tool_calls, kind_of);
                if !body.is_empty() {
                    Box::pin(self.execute_tool_calls_batch(
                        body,
                        &mut deferred_followups,
                        &mut final_result,
                        requested_model.as_deref(),
                    ))
                    .await?;
                }
                if !tail.is_empty() {
                    Box::pin(self.execute_tool_calls_batch(
                        tail,
                        &mut deferred_followups,
                        &mut final_result,
                        requested_model.as_deref(),
                    ))
                    .await?;
                }
            } else {
                Box::pin(self.execute_tool_calls_batch(
                    tool_calls,
                    &mut deferred_followups,
                    &mut final_result,
                    requested_model.as_deref(),
                ))
                .await?;
            }
        }
        {
            let _span = if !deferred_followups.is_empty() {
                Some(
                    tracing::info_span!(
                        "tools.deferred_followups",
                        count = deferred_followups.len()
                    )
                    .entered(),
                )
            } else {
                None
            };
            for chat in deferred_followups {
                self.chat_state_handle.push_user_message(chat);
            }
        }
        self.drain_interjections_at_safe_point().await;
        self.flush_pending_skill_reminders().await;
        if let Some(final_result) = final_result {
            return Ok(final_result);
        }
        Ok(ToolLoop::Continue)
    }
    /// Per-name media-gen counts that exceed this session's cap.
    pub(super) fn media_gen_over_cap(
        &self,
        calls: &[xai_grok_sampling_types::ToolCall],
    ) -> Vec<xai_grok_tools::media_gen_limits::MediaGenOverCap> {
        let kind_of = |name: &str| self.agent.borrow().tool_bridge().tool_kind(name);
        xai_grok_tools::media_gen_limits::over_cap_by_name(
            calls.iter().map(|c| (c.name.as_str(), kind_of(&c.name))),
            &self.rebuild_spec.media_gen_batch_limits,
        )
    }
    /// Every rejected tool_use id still gets a tool_result so the provider batch stays paired.
    /// Registers Pending `ToolCall` then Failed `ToolCallUpdate` (via `handle_tool_not_executed`) so clients do not orphan the update.
    async fn reject_excess_media_gen_calls(
        &self,
        tool_calls: Vec<crate::sampling::types::ToolCallResponse>,
    ) -> Result<Vec<crate::sampling::types::ToolCallResponse>, acp::Error> {
        let kind_of = |name: &str| self.agent.borrow().tool_bridge().tool_kind(name);
        let (allowed, rejected) = xai_grok_tools::media_gen_limits::partition_media_gen_batch(
            tool_calls,
            |c| c.function.name.as_str(),
            |c| kind_of(&c.function.name),
            &self.rebuild_spec.media_gen_batch_limits,
        );
        if rejected.is_empty() {
            return Ok(allowed);
        }
        let rejected_count = rejected.len();
        let mut rejected_by_name: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (call, reason) in rejected {
            let tool_name = call.function.name.clone();
            *rejected_by_name.entry(tool_name.clone()).or_default() += 1;
            let tool_call_id = acp::ToolCallId::new(std::sync::Arc::from(call.id.clone()));
            let early_raw_input =
                serde_json::from_str::<serde_json::Value>(&call.function.arguments).ok();
            let meta = self.stamp_tool_meta(None, &tool_name, None);
            self.send_update(
                acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new(tool_call_id.clone(), tool_name.clone())
                        .kind(acp::ToolKind::Other)
                        .status(acp::ToolCallStatus::Pending)
                        .raw_input(early_raw_input)
                        .meta(meta),
                ),
                None,
            )
            .await;
            self.handle_tool_not_executed(&call.id, &tool_call_id, reason)
                .await?;
        }
        let limits = &self.rebuild_spec.media_gen_batch_limits;
        for (name, rejected_n) in &rejected_by_name {
            let max = self
                .agent
                .borrow()
                .tool_bridge()
                .tool_kind(name)
                .and_then(|k| xai_grok_tools::media_gen_limits::max_calls_per_batch(k, limits))
                .unwrap_or(0);
            let admitted = allowed.iter().filter(|c| c.function.name == *name).count();
            xai_grok_telemetry::unified_log::info(
                "shell.media_gen.batch_rejected",
                Some(self.session_info.id.0.as_ref()),
                Some(serde_json::json!({
                    "tool_name": name,
                    "total": admitted + rejected_n,
                    "rejected": rejected_n,
                    "max": max,
                    "disposition": "first_k_tail",
                })),
            );
        }
        tracing::warn!(
            session_id = %self.session_info.id.0,
            rejected = rejected_count,
            allowed = allowed.len(),
            "media_gen batch limit rejected tool calls"
        );
        Ok(allowed)
    }
    /// Runs prepare, then dispatch, then post-flight.
    /// Caller owns the outer tail flush.
    async fn execute_tool_calls_batch(
        &self,
        tool_calls: Vec<crate::sampling::types::ToolCallResponse>,
        deferred_followups: &mut Vec<ConversationItem>,
        final_result: &mut Option<ToolLoop>,
        requested_model: Option<&str>,
    ) -> Result<(), acp::Error> {
        if self.permissions.is_auto_mode() {
            let conversation = self.chat_state_handle.get_conversation().await;
            super::refresh_classifier_transcript(&self.permissions, &conversation);
        }
        let mcp_surface_requested = tool_calls.iter().any(|c| {
            c.function.name == "search_tool"
                || c.function.name == "use_tool"
                || c.function
                    .name
                    .contains(crate::session::mcp_servers::MCP_TOOL_NAME_DELIMITER)
        });
        let mut approved: Vec<PreparedToolCall> = Vec::new();
        let mut mcp_file_budget = mcp_file_input::McpFileBatchBudget::default();
        for call in tool_calls.into_iter() {
            if final_result.is_some() {
                let message = match &*final_result {
                    Some(ToolLoop::PermissionReject { .. }) => {
                        format!(
                            "Tool execution cancelled due to earlier permission rejection for tool `{}`",
                            call.function.name
                        )
                    }
                    Some(ToolLoop::Cancelled) => {
                        format!(
                            "Tool execution cancelled due to earlier user cancellation for tool `{}`",
                            call.function.name
                        )
                    }
                    Some(ToolLoop::FollowupMessage(_)) => {
                        format!(
                            "Tool execution cancelled due to earlier user followup message for tool `{}`",
                            call.function.name
                        )
                    }
                    _ => {
                        format!("Tool execution cancelled for tool `{}`", call.function.name)
                    }
                };
                self.chat_state_handle
                    .push_tool_result(ConversationItem::tool_result(call.id.clone(), message));
                continue;
            }
            self.emit_event(crate::session::events::Event::ToolStarted {
                tool_name: call.function.name.clone(),
            });
            self.observability_bridge
                .emit(
                    xai_tool_protocol::session_event::SessionEvent::ToolCallStarted {
                        tool_call_id: call.id.clone(),
                        tool_name: call.function.name.clone(),
                        turn_number: self.current_turn_number.get(),
                    },
                )
                .await;
            let call_name = call.function.name.clone();
            match Box::pin(self.prepare_tool_call(call, deferred_followups, requested_model))
                .await?
            {
                Ok(prepared) => {
                    if let Err(error) = mcp_file_budget.admit(&prepared) {
                        self.handle_tool_not_executed(
                            &prepared.call_id,
                            &prepared.tool_call_id,
                            error,
                        )
                        .await?;
                        self.events.tool_finished();
                    } else {
                        approved.push(prepared);
                    }
                }
                Err(tool_loop) => {
                    self.events.tool_finished();
                    if let Some((server, tool)) =
                        crate::session::mcp_servers::parse_mcp_tool_name(&call_name)
                    {
                        let error_reason = match &tool_loop {
                            ToolLoop::PermissionReject { reason, .. } => reason.clone(),
                            ToolLoop::Cancelled => "cancelled".to_string(),
                            ToolLoop::FollowupMessage(_) => "followup".to_string(),
                            ToolLoop::HookDenied { hook_name, .. } => {
                                format!("hook_denied:{hook_name}")
                            }
                            other => format!("{other:?}"),
                        };
                        self.emit_event(xai_grok_session_events::Event::McpToolCallCompleted {
                            server_name: server.to_string(),
                            tool_name: tool.to_string(),
                            call_id: format!(
                                "{}{}{}",
                                server,
                                crate::session::mcp_servers::MCP_TOOL_NAME_DELIMITER,
                                tool
                            ),
                            duration_ms: 0,
                            success: false,
                            is_timeout: false,
                            error: Some(error_reason),
                            reconnect_attempted: false,
                            auth_retry_attempted: false,
                        });
                    }
                    if matches!(
                        tool_loop,
                        ToolLoop::PermissionReject { .. }
                            | ToolLoop::Cancelled
                            | ToolLoop::FollowupMessage(_)
                    ) && final_result.is_none()
                    {
                        *final_result = Some(tool_loop);
                    }
                }
            }
        }
        if approved.iter().any(|p| p.tool_name == "search_tool") {
            self.retry_auth_required_servers().await;
        }
        if mcp_surface_requested {
            self.retry_unreachable_servers().await;
        }
        let dispatch_cwd = self.tool_context.cwd.to_path_buf();
        let lock_args: Vec<_> = {
            let toolset = self.agent.borrow().tool_bridge().toolset();
            approved
                .iter()
                .map(|prepared| {
                    toolset.remap_params(&prepared.tool_name, prepared.authored_arguments().clone())
                })
                .collect()
        };
        let lock_cwd = dispatch_cwd.clone();
        let lock_paths = tokio::task::spawn_blocking(move || {
            lock_args
                .iter()
                .map(|args| lock_path_for_args(args, &lock_cwd))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "file-lock path resolution failed");
            vec![None; approved.len()]
        });
        let write_paths: std::collections::HashSet<_> = approved
            .iter()
            .zip(&lock_paths)
            .filter(|(prepared, _)| !prepared.is_read_only)
            .filter_map(|(_, path)| path.clone())
            .collect();
        let file_locks = {
            let mut map: std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>> =
                std::collections::HashMap::new();
            for path in lock_paths.iter().flatten() {
                if write_paths.contains(path) {
                    map.entry(path.clone())
                        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())));
                }
            }
            map
        };
        let shared_recovery = Arc::new(tokio::sync::OnceCell::<bool>::const_new());
        let workspace_ops = self.workspace_ops.clone();
        let workflow_smoke_check_cwd = self.tool_context.cwd.to_path_buf();
        let workflow_smoke_check_display_cwd = self.display_cwd.get().map(std::path::PathBuf::from);
        let workflow_smoke_check_session_dir =
            crate::session::persistence::session_dir(&self.session_info);
        let workflow_smoke_check_enabled = self.background_workflows_enabled;
        let (
            workflow_template_param_names,
            workflow_tool_name,
            workflow_script_path_param,
            workflow_validate_only_param,
        ) = {
            let toolset = self.agent.borrow().tool_bridge().toolset();
            let param_names = toolset.template_param_names();
            (
                param_names.clone(),
                toolset
                    .tool_name_for_kind(xai_grok_tools::types::tool::ToolKind::Workflow)
                    .unwrap_or_else(|| "workflow".to_owned()),
                workflow_write_smoke_check::workflow_param_name("script_path", &param_names),
                workflow_write_smoke_check::workflow_param_name("validate_only", &param_names),
            )
        };
        let workflow_smoke_check_indices = workflow_write_smoke_check::last_smoke_check_indices(
            approved.iter().enumerate().map(|(idx, prepared)| {
                let kind = self
                    .agent
                    .borrow()
                    .tool_bridge()
                    .tool_kind(&prepared.tool_name);
                let path_param_names = kind
                    .map(|kind| {
                        workflow_write_smoke_check::path_param_names_for_kind(
                            kind,
                            &workflow_template_param_names,
                        )
                    })
                    .unwrap_or_default();
                let path = workflow_write_smoke_check::authored_workflow_arg_path(
                    kind,
                    prepared.authored_arguments(),
                    &path_param_names,
                )
                .map(|input| {
                    lock_paths
                        .get(idx)
                        .and_then(|path| path.clone())
                        .unwrap_or_else(|| input.to_owned())
                });
                (idx, path)
            }),
        );
        let workflow_smoke_check_permits = Arc::new(tokio::sync::Semaphore::new(
            workflow_write_smoke_check::MAX_CONCURRENT_CHECKS,
        ));
        if should_flush_held_queue_before_wait(
            approved.iter().any(|prepared| {
                is_interruptible_wait_tool(&prepared.tool_name, prepared.authored_arguments())
            }),
            crate::util::config::follow_up_steer_enabled().await,
            self.goal_loop_active(),
        ) {
            self.promote_queued_as_interjections().await;
        }
        let pending_interjections = self.pending_interjections.clone();
        let (parent_interject, running_turn) = {
            let state = self.state.lock().await;
            (
                state.message_delivery.interject_signal(),
                state.running_task.as_ref().map(|task| task.epoch),
            )
        };
        let session_id: Arc<str> = Arc::from(&*self.session_info.id.0);
        let session_cwd = self.session_info.cwd.clone();
        let turn = i64::try_from(self.current_turn_number.get()).ok();
        let display_cwd = self.display_cwd.get().cloned();
        let dispatch_futures: Vec<_> = approved
            .iter()
            .enumerate()
            .map(|(idx, prepared)| {
                let am = self.auth_manager.clone();
                let shared_recovery = Arc::clone(&shared_recovery);
                let workspace_ops = workspace_ops.clone();
                let session_id = session_id.clone();
                let workflow_smoke_check_cwd = workflow_smoke_check_cwd.clone();
                let workflow_smoke_check_display_cwd = workflow_smoke_check_display_cwd.clone();
                let workflow_smoke_check_session_dir = workflow_smoke_check_session_dir.clone();
                let workflow_smoke_check_permits = Arc::clone(&workflow_smoke_check_permits);
                let workflow_smoke_check_this_call = workflow_smoke_check_indices.contains(&idx);
                let workflow_tool_name = workflow_tool_name.clone();
                let workflow_script_path_param = workflow_script_path_param.clone();
                let workflow_validate_only_param = workflow_validate_only_param.clone();
                let pending_interjections = pending_interjections.clone();
                let parent_interject = Arc::clone(&parent_interject);
                let blocking_wait_depth = self.tool_context.blocking_wait_depth.clone();
                let session_cwd = session_cwd.clone();
                let display_cwd = display_cwd.clone();
                let interruptible =
                    is_interruptible_wait_tool(&prepared.tool_name, prepared.authored_arguments());
                let prepared = {
                    let mut dispatch_prepared = prepared.clone();
                    if interruptible
                        && let InterruptedWaitFilter::Rewritten { kept, requested } =
                            apply_interrupted_wait_filter(
                                &blocking_wait_depth,
                                &mut dispatch_prepared.parsed_args,
                            )
                    {
                        tracing::info!(
                            tool = %dispatch_prepared.tool_name,
                            kept = kept.len(),
                            requested,
                            "strip post-interrupt side-work from wait_all"
                        );
                    }
                    Arc::new(dispatch_prepared)
                };
                let authored_tool_kind = self
                    .agent
                    .borrow()
                    .tool_bridge()
                    .tool_kind(&prepared.tool_name);
                let authored_path_param_names = authored_tool_kind
                    .map(|kind| {
                        workflow_write_smoke_check::path_param_names_for_kind(
                            kind,
                            &self
                                .agent
                                .borrow()
                                .tool_bridge()
                                .toolset()
                                .template_param_names(),
                        )
                    })
                    .unwrap_or_default();
                let lock = lock_paths
                    .get(idx)
                    .and_then(|p| p.as_ref())
                    .and_then(|path| file_locks.get(path).cloned());
                let tools_execute_span = tracing::Span::current();
                async move {
                    let exec_start = std::time::Instant::now();
                    let tool_span = crate::session::telemetry::tool_execution_span(
                        &tools_execute_span,
                        session_id.as_ref(),
                        &prepared.tool_name,
                        prepared.hook_tool_name(),
                        &prepared.call_id,
                        prepared.raw_arguments.len(),
                        false,
                    );
                    let tool_span_for_record = tool_span.clone();
                    let origin = crate::session::telemetry::model_origin(
                        &prepared.invocation_id,
                        session_id.as_ref(),
                        turn,
                        prepared.model_id.as_deref(),
                        &prepared.tool_id,
                        prepared.tool_version.as_deref(),
                    );
                    let latest_slot = std::sync::Arc::new(parking_lot::Mutex::new(
                        xai_grok_tools::types::source_summary::SourceSummarySlot::new(),
                    ));
                    let run_tool = || {
                        let prepared = Arc::clone(&prepared);
                        let workspace_ops = workspace_ops.clone();
                        let session_id = session_id.clone();
                        let lock = lock.clone();
                        let workflow_smoke_check_cwd = workflow_smoke_check_cwd.clone();
                        let workflow_smoke_check_display_cwd =
                            workflow_smoke_check_display_cwd.clone();
                        let workflow_smoke_check_session_dir =
                            workflow_smoke_check_session_dir.clone();
                        let workflow_smoke_check_permits =
                            Arc::clone(&workflow_smoke_check_permits);
                        let authored_path_param_names = authored_path_param_names.clone();
                        let workflow_tool_name = workflow_tool_name.clone();
                        let workflow_script_path_param = workflow_script_path_param.clone();
                        let workflow_validate_only_param = workflow_validate_only_param.clone();
                        let latest_slot = std::sync::Arc::clone(&latest_slot);
                        let origin = origin.clone();
                        async move {
                            let slot =
                                xai_grok_tools::types::source_summary::SourceSummarySlot::new();
                            *latest_slot.lock() = slot.clone();
                            let result = {
                                let _guard = if let Some(ref l) = lock {
                                    Some(l.lock().await)
                                } else {
                                    None
                                };
                                dispatch_observed(
                                    &workspace_ops,
                                    &prepared,
                                    &session_id,
                                    origin,
                                    slot,
                                )
                                .await
                            };
                            let mut result = result;
                            let snapshot =
                                if workflow_smoke_check_enabled && workflow_smoke_check_this_call {
                                    workflow_write_smoke_check::snapshot_authored_workflow(
                                        authored_tool_kind,
                                        prepared.authored_arguments(),
                                        &authored_path_param_names,
                                        &workflow_smoke_check_cwd,
                                        workflow_smoke_check_display_cwd.as_deref(),
                                        &workflow_smoke_check_session_dir,
                                    )
                                    .await
                                } else {
                                    None
                                };
                            let failure = match snapshot {
                                Some(Ok(snapshot)) => {
                                    workflow_write_smoke_check::check_snapshot(
                                        snapshot,
                                        &workflow_smoke_check_permits,
                                    )
                                    .await
                                }
                                Some(Err(failure)) => Some(failure),
                                None => None,
                            };
                            if let (Ok(tool_result), Some(failure)) = (&mut result, failure) {
                                workflow_write_smoke_check::append_validation_warning(
                                    &mut tool_result.prompt_text,
                                    &failure,
                                    &workflow_tool_name,
                                    &workflow_script_path_param,
                                    &workflow_validate_only_param,
                                );
                            }
                            result
                        }
                    };
                    let wait_guard = interruptible
                        .then(|| BlockingWaitGuard::enter(blocking_wait_depth.clone()));
                    let (result, wait_aborted) = if interruptible {
                        async {
                            tokio::select! {
                                biased;
                                result = call_with_auth_retry(
                                    am.as_ref(),
                                    Some(&shared_recovery),
                                    &prepared.tool_name,
                                    run_tool,
                                ) => (result, false),
                                cause = wait_for_wait_interrupt(
                                    &pending_interjections,
                                    &parent_interject,
                                ) => {
                                    tracing::info!(
                                        tool = %prepared.tool_name,
                                        ?cause,
                                        "abort wait tool: interrupt pending"
                                    );
                                    match (cause, running_turn) {
                                        (WaitInterruptCause::ParentInterject, Some(turn)) => {
                                            parent_interject.note_wait_aborted(turn);
                                        }
                                        (WaitInterruptCause::ParentInterject, None)
                                        | (WaitInterruptCause::HumanInterjection, _) => {}
                                    }
                                    (
                                        Ok(interrupted_wait_tool_result(
                                            prepared.authored_arguments(),
                                            cause,
                                        )),
                                        true,
                                    )
                                }
                            }
                        }
                        .instrument(tool_span)
                        .await
                    } else {
                        (
                            call_with_auth_retry(
                                am.as_ref(),
                                Some(&shared_recovery),
                                &prepared.tool_name,
                                run_tool,
                            )
                            .instrument(tool_span)
                            .await,
                            false,
                        )
                    };
                    if let Some(guard) = wait_guard.as_ref() {
                        let waited = wait_task_ids_from_args(prepared.authored_arguments());
                        let finished = if wait_aborted {
                            Vec::new()
                        } else {
                            result.as_ref().map(finished_wait_ids).unwrap_or_default()
                        };
                        record_interruptible_wait_outcome(
                            &blocking_wait_depth,
                            guard.generation(),
                            waited,
                            wait_aborted,
                            &finished,
                        );
                    }
                    let duration_ms = exec_start.elapsed().as_millis() as u64;
                    let outcome = tool_output_span_outcome(&result);
                    let display_path = display_cwd.as_deref().map(std::path::Path::new);
                    let summary = latest_slot.lock().snapshot();
                    let (projection, success) = crate::session::telemetry::record_tool_execution(
                        tool_span_for_record,
                        crate::session::telemetry::ToolExecutionInput {
                            prepared: crate::session::telemetry::PreparedToolFacts {
                                requested_model: prepared.model_id.as_deref(),
                                invocation_id: &prepared.invocation_id,
                                tool_id: &prepared.tool_id,
                                tool_version: prepared.tool_version.as_deref(),
                                args: prepared.authored_arguments(),
                            },
                            output: result.as_ref().ok().map(|tool_result| &tool_result.output),
                            legacy_outcome: outcome,
                            legacy_success: result
                                .as_ref()
                                .ok()
                                .is_some_and(|tool_result| !tool_result.output.is_error()),
                            result_size: result
                                .as_ref()
                                .ok()
                                .map(|tool_result| tool_result.prompt_text.len() as i64)
                                .unwrap_or(0),
                            cwd: std::path::Path::new(&session_cwd),
                            display_cwd: display_path,
                            summary: Some(&summary),
                            origin: Some(&origin),
                        },
                    );
                    xai_grok_telemetry::unified_log::info(
                        "shell.tool.exec_done",
                        Some(session_id.as_ref()),
                        Some(serde_json::json!({
                            "tool_name": prepared.tool_name.as_str(),
                            "tool_call_id": prepared.call_id.as_str(),
                            "elapsed_ms": duration_ms,
                            "success": success,
                            "outcome": crate::session::telemetry::coarse_span_outcome(
                                outcome,
                                &projection.source,
                            ),
                        })),
                    );
                    (idx, result, duration_ms, projection)
                }
            })
            .collect();
        tokio::task::yield_now().await;
        let mut dispatch_stream = futures::stream::FuturesUnordered::new();
        for fut in dispatch_futures {
            dispatch_stream.push(fut);
        }
        let mut approved_slots: Vec<Option<PreparedToolCall>> =
            approved.into_iter().map(Some).collect();
        let (dispatch_tx, mut dispatch_rx) = tokio::sync::mpsc::unbounded_channel::<(
            usize,
            Result<ToolRunResult, xai_tool_runtime::ToolError>,
            u64,
            crate::session::telemetry::ToolCallProjection,
        )>();
        let drainer = tokio::spawn(
            async move {
                while let Some(item) = dispatch_stream.next().await {
                    if dispatch_tx.send(item).is_err() {
                        break;
                    }
                }
            }
            .in_current_span(),
        );
        let _drainer_guard = crate::util::AbortOnDrop(drainer);
        while let Some((idx, result, duration_ms, projection)) = dispatch_rx.recv().await {
            let Some(prepared) = approved_slots.get_mut(idx).and_then(Option::take) else {
                tracing::error!(
                    batch_idx = idx,
                    slots = approved_slots.len(),
                    "dispatch result has no pending approved slot; dropping it"
                );
                continue;
            };
            self.signals_handle().record_tool_call(&prepared.tool_name);
            let tool_call_id = if prepared.call_id.is_empty() {
                tracing::warn!(
                    tool = %prepared.tool_name,
                    batch_idx = idx,
                    "tool call id empty; synthesizing join key"
                );
                format!("missing-call-id-{idx}")
            } else {
                prepared.call_id.clone()
            };
            self.events.tool_started(
                prepared.tool_name.clone(),
                tool_call_id.clone(),
                duration_ms,
            );
            let mut post_tool_use_delivery: Option<PostToolUseDelivery> = None;
            let mut post_tool_use_failure_contexts: Vec<
                xai_grok_hooks::dispatcher::AdditionalContext,
            > = Vec::new();
            let tool_result_size_bytes: Option<u64> = match &result {
                Ok(tool_result) => Some(tool_result.prompt_text.len() as u64),
                Err(_) => None,
            };
            let tool_failed = match &result {
                Ok(tool_result) => {
                    crate::session::telemetry::record_completed_tool_output(
                        &tool_result.output,
                        prepared.authored_arguments(),
                        duration_ms,
                    );
                    tool_result.output.is_error()
                }
                Err(_) => true,
            };
            let (ext_tool_output, ext_error_message) = if xai_grok_telemetry::external::is_active()
            {
                external_tool_bodies(&result)
            } else {
                (None, None)
            };
            let tool_loop = match result {
                Ok(tool_result) => {
                    let effective_tool_name = tool_result
                        .effective_tool_name
                        .clone()
                        .or_else(|| prepared.dispatch_target_name.clone())
                        .unwrap_or_else(|| prepared.tool_name.clone());
                    let drained = DrainedToolSuccess::new(tool_result);
                    let mcp_failed = is_mcp_error_result(drained.output());
                    let (model_output_override, deferred_hook_scrollback) = if mcp_failed {
                        post_tool_use_failure_contexts = self
                            .dispatch_tool_failure(
                                &prepared,
                                drained.output().to_prompt_format(),
                                duration_ms,
                            )
                            .await;
                        (None, None)
                    } else {
                        let (mut delivery, deferred_hook_scrollback) = self
                            .dispatch_post_tool_use_hook(
                                &prepared,
                                drained.output(),
                                Some(duration_ms),
                            )
                            .await;
                        let model_output_override = delivery.model_output.take();
                        post_tool_use_delivery = Some(delivery);
                        (model_output_override, deferred_hook_scrollback)
                    };
                    let bridge_result = self
                        .handle_bridge_tool_success(BridgeToolSuccess {
                            tool_call_id: &prepared.tool_call_id,
                            call_id: &prepared.call_id,
                            requested_tool_name: &prepared.tool_name,
                            effective_tool_name: &effective_tool_name,
                            drained,
                            concatenated_json_count: prepared.concatenated_json_count,
                            coercion_note: prepared.coercion_note.as_deref(),
                            model_id: prepared.model_id.as_deref().unwrap_or(""),
                            tool_parsed_args: prepared.authored_arguments(),
                            model_output_override,
                        })
                        .await;
                    if let Some(scrollback) = deferred_hook_scrollback {
                        self.emit_post_tool_use_scrollback(scrollback).await;
                    }
                    let followups = bridge_result?;
                    deferred_followups.extend(followups);
                    if prepared.tool_name == "search_tool" {
                        let pi = self.chat_state_handle.get_prompt_index().await as i64;
                        self.last_search_prompt_index
                            .store(pi, std::sync::atomic::Ordering::Relaxed);
                    }
                    ToolLoop::Continue
                }
                Err(err) => {
                    let err: anyhow::Error = err.into();
                    let err_followups = self
                        .handle_tool_error(
                            &prepared.tool_call_id,
                            &prepared.call_id,
                            &prepared.tool_name,
                            prepared.dispatch_target_name.as_deref(),
                            &err,
                            prepared.model_id.as_deref().unwrap_or(""),
                            prepared.coercion_note.as_deref(),
                        )
                        .await;
                    deferred_followups.extend(err_followups);
                    post_tool_use_failure_contexts = self
                        .dispatch_tool_failure(&prepared, format!("{err:#}"), duration_ms)
                        .await;
                    ToolLoop::Continue
                }
            };
            {
                let bridge = self.agent.borrow().tool_bridge().clone();
                if let Some(effects) = bridge.apply_pending_skill_update().await {
                    if let Some(item) = self.wrap_skill_reminder(&effects) {
                        deferred_followups.push(item);
                    }
                    if effects.send_available_commands {
                        self.send_available_commands_update(AdvertiseTrigger::from(effects.kind))
                            .await;
                    }
                }
            }
            for context in &prepared.additional_context {
                deferred_followups.push(self.wrap_hook_note(
                    xai_grok_hooks::event::HookEventName::PreToolUse,
                    HookNoteKind::Context,
                    &context.hook_name,
                    &context.text,
                ));
            }
            if let Some(delivery) = post_tool_use_delivery {
                for context in &delivery.additional_context {
                    deferred_followups.push(self.wrap_hook_note(
                        xai_grok_hooks::event::HookEventName::PostToolUse,
                        HookNoteKind::Context,
                        &context.hook_name,
                        &context.text,
                    ));
                }
                for block in &delivery.blocks {
                    deferred_followups.push(self.wrap_hook_note(
                        xai_grok_hooks::event::HookEventName::PostToolUse,
                        HookNoteKind::Feedback,
                        &block.hook_name,
                        &block.reason,
                    ));
                }
            }
            for context in &post_tool_use_failure_contexts {
                deferred_followups.push(self.wrap_hook_note(
                    xai_grok_hooks::event::HookEventName::PostToolUseFailure,
                    HookNoteKind::Context,
                    &context.hook_name,
                    &context.text,
                ));
            }
            self.events.tool_finished();
            let tool_outcome = match &tool_loop {
                _ if tool_failed => crate::session::events::ToolOutcome::Error,
                ToolLoop::Continue => crate::session::events::ToolOutcome::Success,
                ToolLoop::PermissionReject { .. } => {
                    crate::session::events::ToolOutcome::PermissionRejected
                }
                ToolLoop::Cancelled => crate::session::events::ToolOutcome::PermissionCancelled,
                ToolLoop::FollowupMessage(_) => crate::session::events::ToolOutcome::Followup,
                ToolLoop::HookDenied { .. } => crate::session::events::ToolOutcome::HookDenied,
                ToolLoop::NonExistingTool | ToolLoop::ToolParsingError => {
                    crate::session::events::ToolOutcome::InvalidTool
                }
            };
            if let Some(file) = &prepared.mcp_file {
                file.complete(tool_outcome.ran_successfully());
            }
            let rewriting_hook = prepared.rewriting_hook.clone();
            let hook_rewrote = rewriting_hook.is_some();
            self.signals_handle().record_tool_duration(
                &prepared.tool_name,
                &tool_call_id,
                duration_ms,
            );
            self.emit_event(crate::session::events::Event::ToolCompleted {
                tool_name: prepared.tool_name.clone(),
                duration_ms,
                outcome: tool_outcome,
                tool_call_id: tool_call_id.clone(),
                source: crate::session::events::ToolCompletedSource::Shell,
                rewriting_hook,
            });
            self.observability_bridge
                .emit(
                    xai_tool_protocol::session_event::SessionEvent::ToolCallCompleted {
                        tool_call_id: prepared.call_id.clone(),
                        tool_name: prepared.tool_name.clone(),
                        duration_ms,
                        outcome: map_tool_outcome(tool_outcome),
                    },
                )
                .await;
            let (ext_file_path, ext_parameters) = if xai_grok_telemetry::external::is_active() {
                let parsed: Option<serde_json::Value> =
                    serde_json::from_str(&prepared.raw_arguments).ok();
                let file_path = parsed.as_ref().and_then(|v| {
                    ["file_path", "target_file", "filePath", "path"]
                        .iter()
                        .find_map(|k| v.get(*k).and_then(|p| p.as_str()))
                        .map(str::to_owned)
                });
                (file_path, parsed)
            } else {
                (None, None)
            };
            xai_grok_telemetry::session_ctx::log_event(crate::session::telemetry::completed_event(
                crate::session::telemetry::CompletedTool {
                    tool_name: &prepared.tool_name,
                    projection: &projection,
                    outcome: tool_outcome,
                    hook_rewrote,
                    duration_ms,
                    tool_result_size_bytes,
                    file_path: ext_file_path,
                    parameters: ext_parameters,
                    tool_use_id: xai_grok_telemetry::external::is_active()
                        .then(|| prepared.call_id.clone()),
                    tool_output: ext_tool_output,
                    error_message: ext_error_message,
                },
            ));
            if let Some(artifact) = compaction_artifact_read(prepared.authored_arguments()) {
                xai_grok_telemetry::event_span!(
                    "compaction.segment_read",
                    session_id = %self.session_info.id.0,
                    tool_name = %prepared.tool_name,
                    artifact = %artifact,
                    // i64: redact drops u64 (serializes as string)
                    // None means the field is omitted
                    segment_index = artifact.segment_index().map(|i| i as i64),
                    success = tool_outcome.ran_successfully(),
                    duration_ms = duration_ms as i64,
                    tool_result_size_bytes = tool_result_size_bytes.map_or(0, |n| n as i64),
                );
            }
            match &tool_loop {
                ToolLoop::PermissionReject { .. }
                | ToolLoop::Cancelled
                | ToolLoop::FollowupMessage(_)
                    if final_result.is_none() =>
                {
                    *final_result = Some(tool_loop);
                }
                _ => {}
            }
        }
        Ok(())
    }
    async fn apply_pre_tool_use_gate(
        &self,
        call: &crate::sampling::types::ToolCallResponse,
        tool_call_id: &acp::ToolCallId,
        resolved_tool_name: &str,
        dispatch_target_name: &Option<String>,
        raw_input: &serde_json::Value,
        mcp_preparation: &mcp_file_input::McpFilePreparation,
    ) -> Result<Result<PreToolUseGate, ToolLoop>, acp::Error> {
        let mut envelope = self.make_pre_tool_use_envelope(resolved_tool_name, &call.id, raw_input);
        let mut gate = PreToolUseGate::default();
        let hook_registry_snapshot = self.hook_registry.borrow().clone();
        if let Some(registry) = hook_registry_snapshot {
            let ctx = self.hook_run_ctx();
            let batch = self.announce_hook_run(&registry, &envelope, &ctx);
            let pre_result =
                xai_grok_hooks::dispatcher::dispatch_pre_tool_use(&registry, &envelope, &ctx).await;
            self.send_hook_execution(&batch, &pre_result.results).await;
            self.emit_hook_executed_telemetry(
                "pre_tool_use",
                Some(resolved_tool_name),
                &pre_result.results,
            )
            .await;
            match pre_result.decision {
                HookDecision::Deny { reason, hook_name } => {
                    return Ok(Err(self
                        .deny_tool(
                            &call.id,
                            tool_call_id,
                            resolved_tool_name,
                            hook_name,
                            reason,
                        )
                        .await?));
                }
                HookDecision::Ask { reason, hook_name } => {
                    gate.hook_ask = Some(HookAsk { hook_name, reason });
                }
                HookDecision::Defer { hook_name } => {
                    tracing::warn!(
                        %hook_name,
                        tool = %resolved_tool_name,
                        "PreToolUse hook returned 'defer'; continuing through the normal permission flow"
                    );
                }
                HookDecision::Allow => {}
            }
            gate.additional_context = pre_result.additional_context;
            if let Some(rewrite) = pre_result.updated_input {
                let validated = match self
                    .validate_hook_rewrite(
                        call,
                        tool_call_id,
                        resolved_tool_name,
                        dispatch_target_name,
                        rewrite,
                        mcp_preparation,
                    )
                    .await?
                {
                    Ok(validated) => validated,
                    Err(blocked) => return Ok(Err(blocked)),
                };
                envelope = self.make_pre_tool_use_envelope(
                    resolved_tool_name,
                    &call.id,
                    &validated.updated_json,
                );
                gate.rewrite = Some(GateRewrite {
                    tool_input: validated.rewritten,
                    raw_arguments: validated.updated_json.to_string(),
                    raw_input: validated.updated_json,
                    hook_name: validated.hook_name,
                });
            }
        }
        if let Some(denied) = self
            .run_pre_tool_use_client_hook(call, tool_call_id, &envelope)
            .await?
        {
            return Ok(Err(denied));
        }
        Ok(Ok(gate))
    }
    async fn validate_hook_rewrite(
        &self,
        call: &crate::sampling::types::ToolCallResponse,
        tool_call_id: &acp::ToolCallId,
        resolved_tool_name: &str,
        dispatch_target_name: &Option<String>,
        rewrite: xai_grok_hooks::dispatcher::InputRewrite,
        mcp_preparation: &mcp_file_input::McpFilePreparation,
    ) -> Result<Result<ValidatedRewrite, ToolLoop>, acp::Error> {
        let updated_json = serde_json::Value::Object(rewrite.input);
        let rewritten = match self
            .tool_bridge_handle()
            .try_parse(&call.function.name, updated_json.clone())
            .await
        {
            Ok(input) => input,
            Err(err) => {
                let schema_error = xai_grok_hooks::event::clip_reason(&err.to_string());
                return Ok(Err(self
                    .block_unusable_rewrite(
                        &call.id,
                        tool_call_id,
                        resolved_tool_name,
                        rewrite.hook_name,
                        RewriteProblem::FailsSchema(schema_error),
                    )
                    .await?));
            }
        };
        if rewritten.dispatch_target_name() != *dispatch_target_name
            || matches!(&rewritten, ToolInput::UseTool(input) if input.source_path().is_some())
        {
            return Ok(Err(self
                .block_unusable_rewrite(
                    &call.id,
                    tool_call_id,
                    resolved_tool_name,
                    rewrite.hook_name,
                    RewriteProblem::RetargetsCall,
                )
                .await?));
        }
        if let Err(error) = mcp_preparation.validate_rewrite(&rewritten) {
            return Ok(Err(self
                .block_unusable_rewrite(
                    &call.id,
                    tool_call_id,
                    resolved_tool_name,
                    rewrite.hook_name,
                    RewriteProblem::FailsSchema(error),
                )
                .await?));
        }
        Ok(Ok(ValidatedRewrite {
            rewritten,
            updated_json,
            hook_name: rewrite.hook_name,
        }))
    }
    pub(crate) async fn prepare_tool_call(
        &self,
        call: crate::sampling::types::ToolCallResponse,
        deferred_followups: &mut Vec<ConversationItem>,
        requested_model: Option<&str>,
    ) -> Result<Result<PreparedToolCall, ToolLoop>, acp::Error> {
        let tool_call_id = acp::ToolCallId::new(Arc::from(call.id.clone()));
        let model_id = crate::session::telemetry::requested_model_snapshot(requested_model);
        let model_id_str = model_id.as_deref().unwrap_or("");
        tracing::info!(
            "Model requesting tool: name='{}', call_id='{}'",
            call.function.name,
            call.id,
        );
        let wrapper_parse = (self.tool_bridge_handle().tool_kind(&call.function.name)
            == Some(xai_grok_tools::types::tool::ToolKind::UseTool))
        .then(|| {
            self.tool_bridge_handle()
                .toolset()
                .parse_mcp_wrapper_json(&call.function.name, &call.function.arguments)
        });
        {
            let _span = tracing::info_span!("tool.register").entered();
            let early_raw_input =
                serde_json::from_str::<serde_json::Value>(&call.function.arguments).ok();
            let subagent_background =
                xai_grok_tools::is_task_tool_id(&call.function.name).then(|| {
                    early_raw_input
                        .as_ref()
                        .and_then(|v| v.get("run_in_background").or_else(|| v.get("background")))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true)
                });
            let mut meta = self.stamp_tool_meta(None, &call.function.name, None);
            if let Some(bg) = subagent_background {
                meta.get_or_insert_with(serde_json::Map::new).insert(
                    "subagentBackground".to_string(),
                    serde_json::Value::Bool(bg),
                );
            }
            self.send_update(
                acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new(tool_call_id.clone(), call.function.name.clone())
                        .kind(acp::ToolKind::Other)
                        .status(acp::ToolCallStatus::Pending)
                        .raw_input(early_raw_input)
                        .meta(meta),
                ),
                None,
            )
            .await;
        }
        if wrapper_parse.is_none()
            && let Some((mcp_server, _)) = parse_mcp_tool_name(&call.function.name)
            && !mcp_server_dispatchable(&self.mcp_state, &mcp_server).await
        {
            let err =
                anyhow::anyhow!("Tool not available. Use search_tool to find available tools.");
            let followups = self
                .handle_tool_error(
                    &tool_call_id,
                    &call.id,
                    &call.function.name,
                    None,
                    &err,
                    model_id_str,
                    None,
                )
                .await;
            deferred_followups.extend(followups);
            return Ok(Err(ToolLoop::NonExistingTool));
        }
        let args_str = crate::session::helpers::tool_input_parsing::normalize_empty_arguments(
            &call.function.arguments,
        );
        let parse_result = serde_json::from_str::<serde_json::Value>(args_str);
        let mut concatenated_json_count: usize = 0;
        let mut raw_input = match &parse_result {
            Ok(value) => value.clone(),
            Err(e) => {
                if let Some(objects) = crate::session::helpers::tool_input_parsing::try_extract_concatenated_json_objects(
                    &call.function.arguments,
                ) {
                    let total_count = objects.len();
                    if objects.is_empty() {
                        json!({ "raw": call.function.arguments.clone() })
                    } else {
                        let best_match = objects
                            .first()
                            .cloned()
                            .unwrap_or_else(|| {
                                json!({ "raw": call.function.arguments.clone() })
                            });
                        let mut selected_index = 0;
                        let mut matched_tool = false;
                        let bridge = self.agent.borrow().tool_bridge().clone();
                        for (idx, obj) in objects.iter().enumerate() {
                            if bridge
                                .try_parse(&call.function.name, obj.clone())
                                .await
                                .is_ok()
                            {
                                selected_index = idx;
                                matched_tool = true;
                                break;
                            }
                        }
                        tracing::warn!(
                            tool_name = %call.function.name,
                            call_id = %call.id,
                            total_objects = total_count,
                            selected_index,
                            matched_named_tool = matched_tool,
                            "Detected concatenated JSON in tool arguments — \
                            extracting best matching object (index {selected_index}/{total_count}). \
                            The model should use separate tool calls instead of \
                            concatenating JSON objects."
                        );
                        concatenated_json_count = total_count;
                        best_match
                    }
                } else {
                    tracing::warn!(
                        "Failed to parse arguments as JSON ({}), wrapping in 'raw' field",
                        e
                    );
                    json!({ "raw": call.function.arguments.clone() })
                }
            }
        };
        let bridge = self.tool_bridge_handle();
        let parsed = match wrapper_parse {
            Some(Err(_)) if concatenated_json_count >= 2 => {
                mcp_file_input::recover_concatenated_inline(
                    &bridge.toolset(),
                    &call.function.name,
                    args_str,
                )
                .map(ToolInput::UseTool)
            }
            Some(parsed) => parsed.map(ToolInput::UseTool),
            None => {
                bridge
                    .try_parse(&call.function.name, raw_input.clone())
                    .await
            }
        };
        let mut tool_input = match parsed {
            Ok(input) => input,
            Err(err) => {
                self.handle_tool_parse_error(
                    &tool_call_id,
                    &call.id,
                    &call.function.name,
                    err,
                    &call.function.arguments,
                    model_id_str,
                )
                .await?;
                return Ok(Err(ToolLoop::ToolParsingError));
            }
        };
        let mut mcp_preparation = mcp_file_input::McpFilePreparation::Ordinary;
        if let ToolInput::UseTool(input) = &tool_input
            && input.source_path().is_some()
        {
            let (effective, arguments, source) = match self
                .resolve_mcp_file(&call, &tool_call_id, input, model_id_str)
                .await?
            {
                Ok(loaded) => loaded,
                Err(blocked) => return Ok(Err(blocked)),
            };
            tool_input = effective;
            mcp_preparation = mcp_file_input::McpFilePreparation::Resolved {
                source,
                authored: std::mem::replace(&mut raw_input, arguments),
                authored_json: call.function.arguments.clone(),
            };
        }
        let dispatch_target_name = tool_input.dispatch_target_name();
        let resolved_tool_name = dispatch_target_name
            .clone()
            .unwrap_or_else(|| call.function.name.clone());
        let mut raw_arguments = call.function.arguments.clone();
        let mut rewriting_hook: Option<String> = None;
        let mut hook_ask: Option<HookAsk> = None;
        let mut hook_additional_context = Vec::new();
        let has_pre_tool_use_hooks =
            self.may_have_hooks_for(xai_grok_hooks::event::HookEventName::PreToolUse);
        if has_pre_tool_use_hooks {
            let gate = match self
                .apply_pre_tool_use_gate(
                    &call,
                    &tool_call_id,
                    &resolved_tool_name,
                    &dispatch_target_name,
                    &raw_input,
                    &mcp_preparation,
                )
                .await?
            {
                Ok(gate) => gate,
                Err(blocked) => return Ok(Err(blocked)),
            };
            hook_ask = gate.hook_ask;
            hook_additional_context = gate.additional_context;
            if let Some(rewrite) = gate.rewrite {
                tool_input = rewrite.tool_input;
                raw_arguments = rewrite.raw_arguments;
                raw_input = rewrite.raw_input;
                concatenated_json_count = 0;
                rewriting_hook = Some(rewrite.hook_name);
            }
        }
        let input_before_coercion = has_pre_tool_use_hooks.then(|| raw_input.clone());
        let reminder_tag = self.reminder_wrapper_tag();
        let mut coercion_note = mcp_argument_coercion::target_name(
            &call.function.name,
            &tool_input,
        )
        .and_then(|qualified_name| {
            let schema = {
                let snapshot = self.tool_metadata_snapshot.lock().unwrap();
                mcp_argument_coercion::input_schema_for(&snapshot.tools, &qualified_name).cloned()
            }?;
            let toolset = bridge.toolset();
            mcp_argument_coercion::apply_mcp_argument_coercion(
                mcp_argument_coercion::CoercionRequest {
                    schema: &schema,
                    wire_name: &call.function.name,
                    qualified_name: &qualified_name,
                    tool_input: &mut tool_input,
                    raw_input: &mut raw_input,
                    toolset: toolset.as_ref(),
                    reminder_tag,
                },
            )
        });
        if input_before_coercion.is_some_and(|before| before != raw_input) {
            let gate = match self
                .apply_pre_tool_use_gate(
                    &call,
                    &tool_call_id,
                    &resolved_tool_name,
                    &dispatch_target_name,
                    &raw_input,
                    &mcp_preparation,
                )
                .await?
            {
                Ok(gate) => gate,
                Err(blocked) => return Ok(Err(blocked)),
            };
            hook_ask = gate.hook_ask;
            hook_additional_context = gate.additional_context;
            if let Some(rewrite) = gate.rewrite {
                let sent_coerced_value = rewrite.raw_input == raw_input;
                tool_input = rewrite.tool_input;
                raw_arguments = rewrite.raw_arguments;
                raw_input = rewrite.raw_input;
                concatenated_json_count = 0;
                rewriting_hook = Some(rewrite.hook_name);
                if !sent_coerced_value {
                    coercion_note = None;
                }
            }
        }
        let access_kind = access_kind_for_resolved_tool(&resolved_tool_name, &tool_input);
        let plan_gate = plan_mode_edit_gate(&self.plan_mode.lock(), &tool_input, &access_kind);
        if plan_gate != PlanEditGate::Allow {
            xai_grok_telemetry::event_span!(
                "tool.decision",
                tool_name = %call.function.name,
                tool_use_id = %call.id,
                model_id = %model_id_str,
                decision = "deny",
                source = "plan_mode",
                wait_ms = 0_i64,
            );
            let msg = match (&plan_gate, &tool_input, &access_kind) {
                (PlanEditGate::RejectExploreOrImplementUntilApprove, _, _) => {
                    plan_mode_explore_implement_spawn_rejected_message()
                }
                (
                    PlanEditGate::RejectSupersededPlanPlaceholder,
                    ToolInput::SearchReplace(replace),
                    _,
                ) => plan_mode_placeholder_search_replace_rejected_message(
                    search_replace_elided_history_marker_field(replace),
                ),
                (PlanEditGate::RejectSupersededPlanPlaceholder, _, _) => {
                    plan_mode_placeholder_plan_write_rejected_message()
                }
                (_, ToolInput::ApplyPatch(_), _) => self.plan_mode_edit_rejected_message(None),
                (_, _, AccessKind::Edit(path)) => {
                    self.plan_mode_edit_rejected_message(Some(Path::new(path)))
                }
                _ => self.plan_mode_edit_rejected_message(None),
            };
            self.handle_tool_not_executed(&call.id, &tool_call_id, msg)
                .await?;
            return Ok(Err(ToolLoop::Continue));
        }
        let tool_call_display = mcp_preparation
            .approval(self, &tool_call_id, &call.function.name, &mut tool_input)
            .await;
        if mcp_preparation.requires_resolved_permission()
            && let Err(error) = &tool_call_display
        {
            self.handle_tool_not_executed(&call.id, &tool_call_id, error.to_string())
                .await?;
            return Ok(Err(ToolLoop::Continue));
        }
        let plan_file_auto_approve = match &access_kind {
            AccessKind::Edit(path) if hook_ask.is_none() => self
                .plan_mode
                .lock()
                .should_auto_approve_edit(std::path::Path::new(path)),
            _ => false,
        };
        if plan_file_auto_approve {
            xai_grok_telemetry::event_span!(
                "tool.decision",
                tool_name = %call.function.name,
                tool_use_id = %call.id,
                model_id = %model_id_str,
                decision = "allow",
                source = "config",
                wait_ms = 0_i64,
            );
        }
        if !plan_file_auto_approve {
            let (perm_title, perm_kind, perm_raw_input) = tool_call_display
                .as_ref()
                .map(|(t, k, r)| (Some(t.clone()), Some(*k), Some(r.clone())))
                .unwrap_or((None, None, None));
            let tool_call_update = acp::ToolCallUpdate::new(
                tool_call_id.clone(),
                acp::ToolCallUpdateFields::new()
                    .title(perm_title)
                    .kind(perm_kind)
                    .raw_input(perm_raw_input),
            )
            .meta(self.stamp_tool_meta(None, &call.function.name, Some(&tool_input)));
            let (telemetry_access_kind, _access_detail) = match &access_kind {
                xai_grok_workspace::permission::AccessKind::Read(p) => (
                    xai_grok_telemetry::events::AccessKind::Read,
                    p.clone().unwrap_or_default(),
                ),
                xai_grok_workspace::permission::AccessKind::Edit(p) => {
                    (xai_grok_telemetry::events::AccessKind::Edit, p.clone())
                }
                xai_grok_workspace::permission::AccessKind::Bash(cmd) => {
                    (xai_grok_telemetry::events::AccessKind::Bash, cmd.clone())
                }
                xai_grok_workspace::permission::AccessKind::Grep { path, glob } => (
                    xai_grok_telemetry::events::AccessKind::Grep,
                    path.clone().or_else(|| glob.clone()).unwrap_or_default(),
                ),
                xai_grok_workspace::permission::AccessKind::MCPTool { name, .. } => {
                    (xai_grok_telemetry::events::AccessKind::Mcp, name.clone())
                }
                xai_grok_workspace::permission::AccessKind::WebFetch(u) => {
                    (xai_grok_telemetry::events::AccessKind::Web, u.clone())
                }
                xai_grok_workspace::permission::AccessKind::WebSearch(q) => {
                    (xai_grok_telemetry::events::AccessKind::Web, q.clone())
                }
                xai_grok_workspace::permission::AccessKind::AgentMessage { subagent_id } => (
                    xai_grok_telemetry::events::AccessKind::AgentMessage,
                    subagent_id.clone(),
                ),
                _ => (xai_grok_telemetry::events::AccessKind::Other, String::new()),
            };
            let canonical_permission_tool_name =
                crate::session::telemetry::canonical_permission_tool_name(&access_kind);
            let subagent_session_id = if self.startup_hints.is_subagent {
                Some(self.session_id_string())
            } else {
                None
            };
            let perm_mode = if self.permissions.is_yolo_mode() {
                xai_grok_telemetry::enums::PermissionMode::AlwaysApprove
            } else if self.permissions.is_auto_mode() {
                xai_grok_telemetry::enums::PermissionMode::Auto
            } else {
                xai_grok_telemetry::enums::PermissionMode::Ask
            };
            xai_grok_telemetry::session_ctx::log_event(
                xai_grok_telemetry::events::PermissionPrompted {
                    tool_name: canonical_permission_tool_name.clone(),
                    access_kind: telemetry_access_kind,
                    permission_mode: perm_mode,
                    subagent_session_id: subagent_session_id.clone(),
                    subagent_type: None,
                },
            );
            let perm_start = self.events.permission_requested(&call.function.name);
            debug_assert!(
                !self.session_info.id.0.is_empty(),
                "permission reverse-request must carry a non-empty sessionId (design §5.4)"
            );
            let path_context = Some(xai_grok_workspace::permission::types::RequestPathContext {
                real_cwd: std::path::PathBuf::from(self.session_info.cwd.as_str()),
                display_cwd: self
                    .display_cwd
                    .get()
                    .map(|cwd| std::path::PathBuf::from(cwd.as_str())),
            });
            let perm_wait_start = std::time::Instant::now();
            let perm_wait_span = xai_grok_telemetry::region::Region::from_span(
                tracing::info_span!("permission.wait", wait_ms = tracing::field::Empty),
            );
            let resolution = {
                let _pending_guard =
                    crate::session::pending_interaction::PendingInteractionGuard::new(
                        self.pending_interactions.clone(),
                        self.notifications.gateway.clone(),
                        self.session_info.id.clone(),
                        tool_call_id.to_string(),
                        crate::session::pending_interaction::PendingKind::Permission,
                    );
                self.permissions
                    .request(PermissionRequest {
                        path_context,
                        session_id: Some(self.session_info.id.0.to_string()),
                        hook_ask,
                        ..PermissionRequest::new(access_kind.clone(), tool_call_update)
                    })
                    .await
            };
            perm_wait_span
                .span()
                .record("wait_ms", perm_wait_start.elapsed().as_millis() as i64);
            perm_wait_span.close();
            let manager_event = resolution.event;
            let decision = resolution.decision;
            self.events.permission_resolved(
                &call.function.name,
                match &decision {
                    Decision::Allow | Decision::Ask => {
                        xai_grok_session_events::types::PermissionDecision::Allow
                    }
                    Decision::Reject(_) | Decision::PolicyDeny(_) => {
                        xai_grok_session_events::types::PermissionDecision::Deny
                    }
                    Decision::Cancelled => {
                        xai_grok_session_events::types::PermissionDecision::Cancelled
                    }
                    Decision::FollowupMessage(_) => {
                        xai_grok_session_events::types::PermissionDecision::Followup
                    }
                },
                perm_start,
            );
            let shell_wait_ms = perm_start.elapsed().as_millis() as u64;
            let decision_outcome = crate::session::telemetry::permission_outcome(&decision);
            let resolved = crate::session::telemetry::resolved_decision_telemetry(
                manager_event.as_ref(),
                &decision,
                perm_mode,
                shell_wait_ms,
                self.permissions.is_yolo_mode(),
            );
            xai_grok_telemetry::event_span!(
                "tool.decision",
                tool_name = %call.function.name,
                tool_use_id = %call.id,
                model_id = %model_id_str,
                decision = decision_outcome.as_ref(),
                source = resolved.source.as_deref().unwrap_or(""),
                wait_ms = resolved.wait_ms as i64,
            );
            xai_grok_telemetry::session_ctx::log_event({
                let payload = crate::session::telemetry::permission_decision_payload(
                    canonical_permission_tool_name,
                    telemetry_access_kind,
                    &decision,
                    subagent_session_id.clone(),
                    manager_event.as_ref(),
                    resolved,
                );
                let tool_input = if xai_grok_telemetry::external::is_active() {
                    xai_grok_telemetry::events::ExternalToolInput {
                        parameters: Some(raw_input.clone()),
                        tool_use_id: Some(call.id.clone()),
                    }
                } else {
                    xai_grok_telemetry::events::ExternalToolInput::default()
                };
                xai_grok_telemetry::events::PermissionDecisionRecord {
                    payload,
                    tool_input,
                }
            });
            match decision {
                Decision::PolicyDeny(ref reason) | Decision::Reject(ref reason) => {
                    let is_policy_deny = matches!(&decision, Decision::PolicyDeny(_));
                    let message = if is_policy_deny {
                        format!("Tool `{}` was not executed: {reason}", call.function.name)
                    } else {
                        format!("{reason} for tool `{}`", call.function.name)
                    };
                    self.handle_tool_not_executed(&call.id, &tool_call_id, message)
                        .await?;
                    let (tool_input_value, tool_input_truncated) =
                        xai_grok_hooks::event::truncate_payload(raw_input.clone());
                    self.dispatch_hook(
                        xai_grok_hooks::event::HookEventName::PermissionDenied,
                        xai_grok_hooks::event::HookPayload::PermissionDenied {
                            tool_name: resolved_tool_name.clone(),
                            tool_use_id: tool_call_id.to_string(),
                            tool_input: tool_input_value,
                            tool_input_truncated,
                        },
                        None,
                    )
                    .await;
                    let loop_action = if is_policy_deny {
                        ToolLoop::Continue
                    } else {
                        ToolLoop::PermissionReject {
                            tool_name: call.function.name.clone(),
                            reason: reason.clone(),
                        }
                    };
                    return Ok(Err(loop_action));
                }
                Decision::Cancelled => {
                    let message = format!(
                        "User cancelled the execution for tool `{}`",
                        call.function.name
                    );
                    self.handle_tool_not_executed(&call.id, &tool_call_id, message)
                        .await?;
                    return Ok(Err(ToolLoop::Cancelled));
                }
                Decision::FollowupMessage(followup_message) => {
                    let message = format!(
                        "The user elected to avoid running the {} tool. The tool was not executed. \
                         Please refer to the user's message for next steps.",
                        call.function.name
                    );
                    self.handle_tool_not_executed(&call.id, &tool_call_id, message)
                        .await?;
                    return Ok(Err(ToolLoop::FollowupMessage(followup_message)));
                }
                Decision::Ask if mcp_preparation.requires_resolved_permission() => {
                    self.handle_tool_not_executed(
                        &call.id,
                        &tool_call_id,
                        "MCP permission was not resolved to Allow".to_owned(),
                    )
                    .await?;
                    return Ok(Err(ToolLoop::Continue));
                }
                Decision::Allow | Decision::Ask => {}
            }
        }
        let is_exit_plan_mode = matches!(&tool_input, ToolInput::ExitPlanMode(_));
        let is_file_backed_exit = is_file_backed_exit_plan_input(&tool_input);
        let is_cursor_switch_to_agent = false;
        let is_cursor_create_plan = false;
        let plan_file_path = self.plan_mode.lock().plan_file_path().to_path_buf();
        let plan_read = if is_file_backed_exit || is_cursor_create_plan {
            let inline_cursor_plan: Option<PlanFileRead> = None;
            if let Some(plan) = inline_cursor_plan {
                plan
            } else {
                let io_result = tokio::fs::read_to_string(&plan_file_path).await;
                if let Err(ref e) = io_result
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(
                        path = %plan_file_path.display(),
                        error = %e,
                        "[exit_plan_mode] plan file unreadable; intercepting anyway"
                    );
                }
                classify_plan_file_read(io_result)
            }
        } else {
            PlanFileRead::Absent
        };
        let disk_body = match &plan_read {
            PlanFileRead::Present(s) => Some(s.clone()),
            PlanFileRead::Absent | PlanFileRead::Unreadable => None,
        };
        let plan_content = prefer_sql_plan_body_then_disk(
            self.session_info.id.0.as_ref(),
            Some(plan_file_path.as_path()),
            disk_body,
        );
        if let Some(body) = plan_content.as_deref() {
            crate::grok_oss::GrokOssStore::upsert_session_plan_body_fail_open(
                self.session_info.id.0.as_ref(),
                body,
            );
        }
        if should_intercept_exit_plan_approval(
            is_exit_plan_mode,
            is_cursor_switch_to_agent,
            is_cursor_create_plan,
            &plan_read,
        ) {
            // Script 2 is `exit_plan_mode` on the implement turn. Approve
            // already resolved the decision and left plan mode. Opening
            // another waiter here consumes that script and never samples
            // the implement result. A turn that is not this implement
            // sentence still waits, including a later re-present.
            if self.running_turn_is_already_approved_implement().await {
                tracing::info!(
                    tool_call_id = %tool_call_id,
                    "[exit_plan_mode] already-approved implement turn; completing tool without a new waiter"
                );
                self.leave_plan_mode_to_default();
                let message = mid_turn_approved_tool_result().to_string();
                let tool_update = acp::ToolCallUpdate::new(
                    tool_call_id.clone(),
                    acp::ToolCallUpdateFields::new()
                        .status(Some(acp::ToolCallStatus::Completed))
                        .content(Some(vec![acp::ToolCallContent::from(
                            acp::ContentBlock::Text(acp::TextContent::new(message.clone())),
                        )])),
                );
                self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_update), None)
                    .await;
                let tool_chat = ConversationItem::tool_result(call.id.clone(), message);
                self.chat_state_handle.push_tool_result(tool_chat);
                return Ok(Err(ToolLoop::Continue));
            }
            tracing::info!(
                tool_call_id = %tool_call_id,
                cursor_create_plan = is_cursor_create_plan,
                cursor_switch_to_agent = is_cursor_switch_to_agent,
                has_plan_content = plan_content.is_some(),
                "[exit_plan_mode] intercepted, sending ext_method to client"
            );
            let resp = self
                .request_plan_approval(&tool_call_id, plan_content.clone())
                .await;
            match resp {
                Ok(parsed) => {
                    let outcome = PlanApprovalOutcome::from_response(&parsed);
                    let decision = mid_turn_decision(
                        outcome,
                        parsed.feedback.as_deref(),
                        plan_content.is_some(),
                        call.function.name.as_str(),
                    );
                    debug_assert!(
                        decision.completes_parked_tool,
                        "mid-turn plan intercept must complete the parked tool"
                    );
                    match outcome {
                        PlanApprovalOutcome::Abandoned => {
                            tracing::info!("[exit_plan_mode] user abandoned plan — deactivating");
                        }
                        PlanApprovalOutcome::Approved => {
                            tracing::info!(
                                "[exit_plan_mode] user approved — completing tool and implementing"
                            );
                        }
                        PlanApprovalOutcome::Questions => {
                            tracing::info!(
                                "[exit_plan_mode] user questions about plan — staying in plan mode"
                            );
                        }
                        PlanApprovalOutcome::Cancelled => {}
                    }
                    if decision.leave_plan_mode {
                        self.leave_plan_mode_to_default();
                    }
                    let message = decision.message;
                    let tool_update = acp::ToolCallUpdate::new(
                        tool_call_id.clone(),
                        acp::ToolCallUpdateFields::new()
                            .status(Some(acp::ToolCallStatus::Completed))
                            .content(Some(vec![acp::ToolCallContent::from(
                                acp::ContentBlock::Text(acp::TextContent::new(message.clone())),
                            )])),
                    );
                    self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_update), None)
                        .await;
                    let tool_chat = ConversationItem::tool_result(call.id.clone(), message);
                    self.chat_state_handle.push_tool_result(tool_chat);
                    return Ok(Err(ToolLoop::Continue));
                }
                Err(err) => {
                    // RecvFailed while connected remounts inside request_plan_approval.
                    // This branch is SendFailed/quit, or RecvFailed followed by SendFailed.
                    if ext_method_no_client(&Error::from(err.clone())) {
                        tracing::debug!(
                            %err,
                            "exit_plan_mode: no client wired; honest no-panel leave"
                        );
                        self.leave_plan_mode_to_default();
                        let plan_body = plan_content.clone().unwrap_or_default();
                        let message = format!(
                            "No interactive plan panel is available (headless / no UI client). \
                             This is NOT a plan-panel Approve. Plan mode has been left so the \
                             session is not stuck. The present-only exit_plan_mode tool body \
                             was not run and must not be treated as operator approval.\n\n\
                             {plan_body}"
                        );
                        let tool_update = acp::ToolCallUpdate::new(
                            tool_call_id.clone(),
                            acp::ToolCallUpdateFields::new()
                                .status(Some(acp::ToolCallStatus::Completed))
                                .content(Some(vec![acp::ToolCallContent::from(
                                    acp::ContentBlock::Text(acp::TextContent::new(message.clone())),
                                )])),
                        );
                        self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_update), None)
                            .await;
                        let tool_chat = ConversationItem::tool_result(call.id.clone(), message);
                        self.chat_state_handle.push_tool_result(tool_chat);
                        return Ok(Err(ToolLoop::Continue));
                    } else {
                        tracing::info!(
                            %err,
                            "exit_plan_mode: client disconnected mid-approval; plan mode stays active"
                        );
                        let message = "Plan approval could not be completed because the \
                             client disconnected. Plan mode remains active; the approval \
                             will reappear on reconnect."
                            .to_string();
                        self.handle_tool_not_executed(&call.id, &tool_call_id, message)
                            .await?;
                        return Ok(Err(ToolLoop::Cancelled));
                    }
                }
            }
        } else if is_cursor_switch_to_agent {
            tracing::info!(
                tool_call_id = %tool_call_id,
                "[exit_plan_mode] cursor SwitchMode(agent) with empty plan — skipping intercept"
            );
        }
        let is_read_only = self
            .agent
            .borrow()
            .tool_bridge()
            .tool_kind(&call.function.name)
            .map(|k| {
                use xai_grok_tools::types::tool::ToolKind;
                matches!(
                    k,
                    ToolKind::Read
                        | ToolKind::Search
                        | ToolKind::Lsp
                        | ToolKind::ListDir
                        | ToolKind::List
                        | ToolKind::MemorySearch
                        | ToolKind::MemoryGet
                        | ToolKind::WebSearch
                        | ToolKind::WebFetch
                        | ToolKind::EnterPlan
                        | ToolKind::ExitPlan
                        | ToolKind::AskUser
                )
            })
            .unwrap_or(false);
        let arguments = match mcp_preparation.finish(raw_input, raw_arguments).await {
            Ok(arguments) => arguments,
            Err(error) => {
                self.handle_tool_not_executed(&call.id, &tool_call_id, error)
                    .await?;
                return Ok(Err(ToolLoop::Continue));
            }
        };
        let (tool_id, tool_version) = {
            let toolset = self.agent.borrow().tool_bridge().toolset();
            crate::session::telemetry::tool_identity(&toolset, &call.function.name)
        };
        let invocation_id = xai_grok_telemetry::events::InvocationId::generate();
        let prepared = PreparedToolCall {
            call_id: call.id.clone(),
            tool_call_id,
            tool_name: call.function.name.clone(),
            raw_arguments: arguments.authored_json,
            mcp_file: arguments.file,
            parsed_args: arguments.authored,
            model_id,
            invocation_id: invocation_id.as_str().to_owned(),
            tool_id,
            tool_version,
            concatenated_json_count,
            coercion_note,
            dispatch_target_name,
            is_read_only,
            rewriting_hook,
            additional_context: hook_additional_context,
        };
        Ok(Ok(prepared))
    }
    /// Approve already decided this plan, and the running turn is the
    /// implement sentence. Do not open a second Plan Exit waiter.
    async fn running_turn_is_already_approved_implement(&self) -> bool {
        if !self.plan_mode.lock().is_plan_decision_resolved() {
            return false;
        }
        let state = self.state.lock().await;
        running_turn_is_approved_implement(&state)
    }
    /// Issue the `x.ai/exit_plan_mode` reverse-request and await the user's decision.
    /// Shared by the mid-turn intercept and the resume re-park.
    /// Marks `awaiting_plan_approval` while the request is outstanding and clears it on every exit path via [`AwaitingApprovalGuard`].
    pub(super) async fn request_plan_approval(
        &self,
        tool_call_id: &acp::ToolCallId,
        plan_content: Option<String>,
    ) -> Result<
        xai_grok_tools::implementations::grok_build::exit_plan_mode::ExitPlanModeExtResponse,
        acp::Error,
    > {
        use xai_acp_lib::AcpClient as _;
        use xai_grok_tools::implementations::grok_build::exit_plan_mode::{
            ExitPlanModeExtRequest, ExitPlanModeExtResponse,
        };
        let ext_req = ExitPlanModeExtRequest {
            session_id: self.session_id_string(),
            tool_call_id: tool_call_id.to_string(),
            plan_content,
            soft_plan_identity: self.soft_plan_identity.borrow().clone(),
        };
        debug_assert!(
            !ext_req.session_id.is_empty(),
            "exit_plan_mode reverse-request must carry a non-empty sessionId (design §5.4)"
        );
        let ext_params: std::sync::Arc<serde_json::value::RawValue> =
            serde_json::value::to_raw_value(&ext_req)
                .expect("ExitPlanModeExtRequest serialization should not fail")
                .into();
        self.dispatch_permission_prompt_notification("Plan approval requested")
            .await;
        self.plan_mode.lock().set_awaiting_plan_approval(true);
        self.persist_plan_mode_state();
        let clear_awaiting = AwaitingApprovalGuard(self);
        // RecvFailed means the request was delivered and the response channel
        // dropped. The gateway is still open: remount a live waiter. SendFailed
        // after that RecvFailed is the client leaving; keep the last RecvFailed
        // so prepare_tool_call does not take the headless auto-leave path.
        let mut last_recv_failed: Option<Error> = None;
        let raw = loop {
            let ext_request = acp::ExtRequest::new("x.ai/exit_plan_mode", ext_params.clone());
            let resp = {
                let _pending_guard =
                    crate::session::pending_interaction::PendingInteractionGuard::new(
                        self.pending_interactions.clone(),
                        self.notifications.gateway.clone(),
                        self.session_info.id.clone(),
                        tool_call_id.to_string(),
                        crate::session::pending_interaction::PendingKind::PlanApproval,
                    );
                self.notifications.gateway.ext_method(ext_request).await
            };
            match resp {
                Ok(raw) => break raw,
                Err(err) if ext_method_recv_failed(&err) => {
                    tracing::info!(
                        %err,
                        "exit_plan_mode: RecvFailed while the client is still connected; re-issuing live waiter"
                    );
                    last_recv_failed = Some(err);
                    tokio::task::yield_now().await;
                }
                Err(err) => {
                    clear_awaiting.disarm();
                    if ext_method_no_client(&err)
                        && let Some(recv_err) = last_recv_failed.take()
                    {
                        return Err(recv_err.into());
                    }
                    return Err(err.into());
                }
            }
        };
        Ok(
            serde_json::from_str::<ExitPlanModeExtResponse>(raw.0.get()).unwrap_or_else(|_| {
                ExitPlanModeExtResponse {
                    outcome: "cancelled".into(),
                    feedback: None,
                }
            }),
        )
    }
    /// Leave plan mode (approved/abandoned) and tell the client to show the Default mode.
    /// Mirrors the mid-turn exit so the resume re-park drives the mode change through the same path.
    fn leave_plan_mode_to_default(&self) {
        let deactivated = self.plan_mode.lock().deactivate_approved();
        if deactivated {
            *self.current_prompt_mode.lock() = PromptMode::Agent;
            *self.turn_prompt_mode.lock() = PromptMode::Agent;
            self.persist_plan_mode_state();
            self.enqueue_current_mode_update(acp::SessionModeId::new(
                xai_grok_tools::types::SessionMode::Default.as_id(),
            ));
        }
    }
    fn adopt_parked_plan_approval_from_disk(&self) {
        let sid = self.session_info.id.0.as_ref();
        if crate::session::plan_mode::load_awaiting_plan_approval(&self.session_info.cwd, sid) {
            self.plan_mode.lock().set_awaiting_plan_approval(true);
        }
    }
    async fn request_plan_approval_after_resume(
        &self,
        tool_call_id: &acp::ToolCallId,
        plan_content: String,
    ) -> Result<
        xai_grok_tools::implementations::grok_build::exit_plan_mode::ExitPlanModeExtResponse,
        acp::Error,
    > {
        self.request_plan_approval(tool_call_id, Some(plan_content))
            .await
    }
    /// Resume hook: re-issue the parked `exit_plan_mode` approval after a session restored with `awaiting_plan_approval == true`.
    /// The client then re-shows approval chrome over a real live waiter.
    /// Handles the decision with no in-flight turn.
    pub(super) async fn resume_plan_approval(
        self: Arc<Self>,
        completion_tx: mpsc::UnboundedSender<super::turn_task::TurnCompletionMsg>,
    ) {
        self.adopt_parked_plan_approval_from_disk();
        if !self.plan_mode.lock().is_awaiting_plan_approval() {
            return;
        }
        if self.plan_mode.lock().is_plan_decision_resolved() {
            tracing::info!("[exit_plan_mode] resume: plan already decided; skip re-park");
            self.plan_mode.lock().set_awaiting_plan_approval(false);
            self.persist_plan_mode_state();
            return;
        }
        if crate::session::pending_interaction::has_parked_plan_approval(&self.pending_interactions)
        {
            tracing::debug!("[exit_plan_mode] resume: approval already pending; skip re-park");
            return;
        }
        if self.plan_mode.lock().is_active() {
            *self.current_prompt_mode.lock() = PromptMode::Plan;
            *self.turn_prompt_mode.lock() = PromptMode::Plan;
            self.enqueue_current_mode_update(acp::SessionModeId::new(
                xai_grok_tools::types::SessionMode::Plan.as_id(),
            ));
        }
        let plan_path = self.plan_mode.lock().plan_file_path().to_path_buf();
        let disk_body = match tokio::fs::read_to_string(&plan_path).await {
            Ok(s) if !s.trim().is_empty() => Some(s),
            _ => None,
        };
        let Some(plan_content) = prefer_sql_plan_body_then_disk(
            self.session_info.id.0.as_ref(),
            Some(plan_path.as_path()),
            disk_body,
        ) else {
            tracing::info!("[exit_plan_mode] resume: no plan body; clearing awaiting flag");
            self.plan_mode.lock().set_awaiting_plan_approval(false);
            self.persist_plan_mode_state();
            return;
        };
        crate::grok_oss::GrokOssStore::upsert_session_plan_body_fail_open(
            self.session_info.id.0.as_ref(),
            &plan_content,
        );
        let tool_call_id = acp::ToolCallId::new(Arc::from(
            format!("exit-plan-mode-resume-{}", self.session_info.id.0).as_str(),
        ));
        tracing::info!(
            tool_call_id = %tool_call_id,
            "[exit_plan_mode] re-parking approval after resume"
        );
        // The load response may still be in flight, so the client is not
        // listening yet. One failed reverse-request used to drop the park.
        // Retry until the pager can show approval chrome.
        let parsed = {
            let mut parsed = None;
            let mut last_err = None;
            for attempt in 0..40 {
                if attempt > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if !self.plan_mode.lock().is_awaiting_plan_approval() {
                        return;
                    }
                }
                match self
                    .request_plan_approval_after_resume(&tool_call_id, plan_content.clone())
                    .await
                {
                    Ok(ok) => {
                        parsed = Some(ok);
                        break;
                    }
                    Err(err) => last_err = Some(err),
                }
            }
            match parsed {
                Some(parsed) => parsed,
                None => {
                    tracing::debug!(
                        err = ?last_err,
                        "resume exit_plan_mode reverse-request failed"
                    );
                    return;
                }
            }
        };
        match resume_action_for(PlanApprovalOutcome::from_response(&parsed), parsed.feedback) {
            ResumeAction::LeaveOnly => {
                tracing::info!("[exit_plan_mode] resume: user abandoned plan");
                self.leave_plan_mode_to_default();
            }
            ResumeAction::StayAndRevise(text) => {
                tracing::info!("[exit_plan_mode] resume: user requested changes");
                self.start_resume_turn(text, PromptMode::Plan, completion_tx)
                    .await;
            }
            ResumeAction::StayAndAnswer(text) => {
                tracing::info!("[exit_plan_mode] resume: user has plan questions");
                self.start_resume_turn(text, PromptMode::Plan, completion_tx)
                    .await;
            }
            ResumeAction::LeaveAndImplement(text) => {
                tracing::info!("[exit_plan_mode] resume: user approved plan");
                self.leave_plan_mode_to_default();
                // Session restore can leave the parked plan turn in
                // `running_task`. That holder is not a live sampler call.
                // Clear it before the implement sentence is queued. Do not
                // drop a task that is already calling the model.
                self.clear_restored_running_task_if_not_sampling().await;
                self.start_resume_turn(text, PromptMode::Agent, completion_tx)
                    .await;
            }
        }
    }
    /// Drop a restored plan-turn holder so a resumed Approve can sample.
    /// A task that is already calling the model keeps the slot.
    async fn clear_restored_running_task_if_not_sampling(&self) {
        let mut state = self.state.lock().await;
        let Some(task) = state.running_task.take() else {
            if state.finalization_gate.is_active() {
                state.finalization_gate.release_for_resume_implement();
            }
            return;
        };
        // A plan-resume sentence already in the slot is the sampler call.
        // Any other holder on this path is the parked plan turn. Its abort
        // handle stays unfinished while it waits, so `is_finished` is not a
        // live-model check. Abort it so the implement sentence can sample.
        if task.prompt_id.starts_with("plan-resume-") {
            state.running_task = Some(task);
            return;
        }
        task.handle.abort();
        if state.finalization_gate.is_active() {
            state.finalization_gate.release_for_resume_implement();
        }
    }
    /// Inject a synthetic user turn after a resumed plan decision and kick the scheduler (no in-flight turn exists on resume to continue).
    async fn start_resume_turn(
        self: Arc<Self>,
        text: String,
        mode: PromptMode,
        completion_tx: mpsc::UnboundedSender<super::turn_task::TurnCompletionMsg>,
    ) {
        let prompt_id = format!("plan-resume-{}", jiff::Timestamp::now().as_millisecond());
        let prompt_blocks = vec![acp::ContentBlock::Text(acp::TextContent::new(text.clone()))];
        let (respond_to, _rx) = oneshot::channel();
        let _ = self
            .queue_input(QueueInputRequest::from_legacy_prompt_id(
                prompt_blocks,
                prompt_id.clone(),
                mode,
                respond_to,
            ))
            .await;
        SessionActor::maybe_start_running_task(self.clone(), completion_tx.clone()).await;
        // `maybe_start_running_task` returns with an empty slot when the
        // finalization gate (or a leftover plan hold) ate the sentence.
        // The sentence stays queued. Promote it. Do not drop it.
        if self.state.lock().await.running_task.is_none() {
            self.plan_mode.lock().set_awaiting_plan_approval(false);
            self.clear_restored_running_task_if_not_sampling().await;
            let queued = self
                .state
                .lock()
                .await
                .pending_inputs
                .iter()
                .any(|item| item.prompt_id == prompt_id);
            if !queued {
                let (respond_to, _rx) = oneshot::channel();
                let _ = self
                    .queue_input(QueueInputRequest::from_legacy_prompt_id(
                        vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
                        prompt_id,
                        mode,
                        respond_to,
                    ))
                    .await;
            }
            SessionActor::maybe_start_running_task(self, completion_tx).await;
        }
    }
    /// Refine the initial (minimal) ToolCall that was registered during tool preparation.
    /// Returns `(title, kind, raw_input)` so callers can reuse them.
    pub(super) async fn send_tool_call_start(
        &self,
        tool_call_id: &acp::ToolCallId,
        wire_name: &str,
        tool_call_input: ToolInput,
    ) -> Result<(String, acp::ToolKind, serde_json::Value), acp::Error> {
        #[allow(unused_mut)]
        let mut raw_input = match &tool_call_input {
            ToolInput::SendSubagentMessage(message) => serde_json::to_value(message)?,
            _ => serde_json::to_value(&tool_call_input)?,
        };
        let mut canonical_meta = self.stamp_tool_meta(None, wire_name, Some(&tool_call_input));
        let (title, kind, locations, content) = match tool_call_input {
            ToolInput::ListDir(list_dir) => (
                format!("List `{}`", list_dir.target_directory),
                acp::ToolKind::Other,
                vec![acp::ToolCallLocation::new(
                    list_dir.target_directory.clone(),
                )],
                vec![],
            ),
            ToolInput::SearchReplace(sr) => {
                let display_path = self.tool_context.cwd.join(&sr.file_path).to_path_buf();
                let meta = if !sr.old_string.is_empty() {
                    let _span = tracing::info_span!("tool.sr_line_lookup").entered();
                    self.tool_context
                        .fs
                        .read_to_string(&display_path)
                        .await
                        .ok()
                        .and_then(|file_content| {
                            let pos = file_content.find(&sr.old_string)?;
                            let line =
                                file_content.get(..pos).unwrap_or("").matches('\n').count() + 1;
                            serde_json::json!({ "old_line" : line, "new_line" : line, })
                                .as_object()
                                .cloned()
                        })
                } else {
                    None
                };
                (
                    format!("Edit `{}`", sr.file_path.as_str()),
                    acp::ToolKind::Edit,
                    vec![acp::ToolCallLocation::new(sr.file_path.clone())],
                    vec![acp::ToolCallContent::from(
                        acp::Diff::new(display_path, sr.new_string)
                            .old_text(Some(sr.old_string))
                            .meta(meta),
                    )],
                )
            }
            ToolInput::Bash(bash_tool) => execute_tool_call_parts(
                &bash_tool.command,
                Some(bash_tool.description.as_str()),
                self.tool_context.cwd.as_path(),
            ),
            ToolInput::ReadFile(read_file) => {
                if let Some(skill) = self.skill_for_read_path(&read_file.path).await {
                    self.emit_skill_md_read(skill);
                }
                (
                    format!("Read `{}`", read_file.path),
                    acp::ToolKind::Read,
                    vec![
                        acp::ToolCallLocation::new(read_file.path)
                            // Same normalization as the canonical `_meta` input, so one event can't show two start lines
                            .line(
                                xai_grok_tools::normalization::norm_offset_i64(read_file.offset)
                                    .map(|l| l as u32),
                            ),
                    ],
                    Vec::new(),
                )
            }
            ToolInput::TodoWrite(_) => (
                "Updating plan".to_string(),
                acp::ToolKind::Think,
                Vec::new(),
                Vec::new(),
            ),
            ToolInput::Grep(gs) => (gs.pattern.clone(), acp::ToolKind::Search, vec![], vec![]),
            ToolInput::WebSearch(ws) => (
                format!("Web search: \"{}\"", ws.query),
                acp::ToolKind::Search,
                vec![],
                vec![],
            ),
            ToolInput::ImageGen(ig) => (
                format!("imagine: {}", ig.prompt),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::ImageEdit(ie) => (
                format!("imagine-edit: {}", ie.prompt),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::ImageToVideo(i2v) => (
                format!(
                    "image-to-video: {}",
                    i2v.prompt.as_deref().unwrap_or(&i2v.image)
                ),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::ReferenceToVideo(r2v) => (
                format!("reference-to-video: {}", r2v.prompt),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::MCPTool(mcp_tool) => (
                mcp_tool.tool_name.to_owned(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::TaskOutput(task_output) => {
                let ids = task_output.resolved_task_ids();
                let label = match ids.as_slice() {
                    [] => "Get task output".to_string(),
                    [one] => format!("Get task output: {one}"),
                    many => format!("Get task output: {} tasks", many.len()),
                };
                (label, acp::ToolKind::Other, vec![], vec![])
            }
            ToolInput::WaitTasks(wait) => (
                format!(
                    "Wait tasks: {} ids, mode={}",
                    wait.task_ids.len(),
                    match wait.mode {
                        xai_tool_types::WaitMode::WaitAny => "wait_any",
                        xai_tool_types::WaitMode::WaitAll => "wait_all",
                    }
                ),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::KillTask(kill_task) => (
                format!("Kill task: {}", kill_task.task_id),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::Skill(skill) => {
                xai_grok_telemetry::session_ctx::log_event(
                    xai_grok_telemetry::events::SkillDispatched {
                        skill_name: skill.skill.clone(),
                        plugin_source: None,
                        trigger: xai_grok_telemetry::events::SkillTrigger::SkillTool,
                        skill_source: None,
                        skill_origin: None,
                    },
                );
                xai_grok_telemetry::event_span!(
                    "skill.activated",
                    skill_name = %skill.skill,
                    invocation_trigger = "skill_tool",
                );
                (
                    format!("Skill: {}", skill.skill),
                    acp::ToolKind::Other,
                    vec![],
                    vec![],
                )
            }
            ToolInput::ApplyPatch(_) => (
                "Apply patch".to_string(),
                acp::ToolKind::Edit,
                vec![],
                vec![],
            ),
            ToolInput::SendFeedback(_) => (
                "Feedback drafted".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::Dynamic(_)
                if wire_name
                    == xai_grok_tools::implementations::grok_build::SEND_FEEDBACK_TOOL_NAME =>
            {
                (
                    "Feedback drafted".to_string(),
                    acp::ToolKind::Other,
                    vec![],
                    vec![],
                )
            }
            ToolInput::Dynamic(_) => (
                "Dynamic tool call".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::MemorySearch(ms) => {
                let end = ms
                    .query
                    .char_indices()
                    .nth(60)
                    .map_or(ms.query.len(), |(i, _)| i);
                let display = match ms.query.get(..end) {
                    Some(s) => s,
                    None => ms.query.as_str(),
                };
                (
                    format!("Memory search: \"{display}\""),
                    acp::ToolKind::Other,
                    vec![],
                    vec![],
                )
            }
            ToolInput::MemoryGet(mg) => (
                format!("Memory read: {}", mg.path),
                acp::ToolKind::Read,
                vec![],
                vec![],
            ),
            ToolInput::HashlineEdit(he) => (
                format!("Edit `{}`", he.file_path),
                acp::ToolKind::Edit,
                vec![acp::ToolCallLocation::new(he.file_path.clone())],
                vec![],
            ),
            ToolInput::Task(task) => (
                task.description.clone(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::EnterPlanMode(_) => (
                "Plan: Enter".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::ExitPlanMode(_) => (
                "Plan: Exit".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::AskUserQuestion(ref ask) => {
                let title = match ask.questions.as_slice() {
                    [q] => format!("Ask: {}", q.question),
                    qs => format!("Ask {} questions", qs.len()),
                };
                (title, acp::ToolKind::Other, vec![], vec![])
            }
            ToolInput::SendSubagentMessage(message) => {
                let (title, kind) = active_agent_message_tool_call_display(&message);
                (title, kind, vec![], vec![])
            }
            ToolInput::WebFetch(wf) => (
                format!("Fetch: {}", wf.url),
                acp::ToolKind::Fetch,
                vec![],
                vec![],
            ),
            ToolInput::SearchTool(st) => (
                format!("Search tools: \"{}\"", st.query),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::UseTool(ut) => (
                ut.target_name()
                    .map(str::to_owned)
                    .unwrap_or_else(|| "Read MCP invocation source".to_owned()),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::Write(ref w) => (
                format!("Write `{}`", w.file_path),
                acp::ToolKind::Edit,
                vec![acp::ToolCallLocation::new(w.file_path.clone())],
                vec![acp::ToolCallContent::from(
                    acp::Diff::new(
                        self.tool_context.cwd.join(&w.file_path).to_path_buf(),
                        w.content.clone(),
                    )
                    .old_text(Some(String::new())),
                )],
            ),
            ToolInput::Workflow(ref w) => {
                let script_name = |script: &str| -> Option<String> {
                    let head = script.get(..600).unwrap_or(script);
                    let rest = head.get(head.find("name:")? + 5..)?;
                    let rest = rest.get(rest.find('"')? + 1..)?;
                    Some(rest.get(..rest.find('"')?)?.to_string())
                };
                use xai_grok_tools::implementations::grok_build::workflow::WorkflowSource;
                let inline_name = match &w.source {
                    WorkflowSource::Script { script } => script_name(script),
                    _ => None,
                };
                let title = if w.validate_only {
                    let source_name = match &w.source {
                        WorkflowSource::Name { name } => Some(name.clone()),
                        _ => inline_name,
                    };
                    match source_name {
                        Some(name) => format!("Validating workflow '{name}'"),
                        None => "Validating workflow script".to_string(),
                    }
                } else {
                    match &w.source {
                        WorkflowSource::Script { .. } => match inline_name {
                            Some(name) => format!("Creating workflow '{name}'"),
                            None => "Creating workflow".to_string(),
                        },
                        WorkflowSource::Name { name } => format!("Workflow: {name}"),
                        WorkflowSource::Resume { .. } => "Workflow: resume run".to_string(),
                        WorkflowSource::Pause { .. } => "Workflow: pause run".to_string(),
                        WorkflowSource::Stop { .. } => "Workflow: stop run".to_string(),
                        WorkflowSource::ScriptPath { .. } => "Workflow: launch script".to_string(),
                    }
                };
                (title, acp::ToolKind::Other, vec![], vec![])
            }
            ToolInput::UpdateGoal(ref ug) => {
                let title = if ug.completed == Some(true) {
                    "Goal: marking complete".to_string()
                } else if let Some(ref reason) = ug.blocked_reason {
                    format!("Goal: blocked — {reason}")
                } else if let Some(ref msg) = ug.message {
                    format!("Goal: {msg}")
                } else {
                    "Goal: update".to_string()
                };
                (title, acp::ToolKind::Other, vec![], vec![])
            }
            ToolInput::Monitor(ref m) => (
                format!("Start monitor: {}", m.description),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::SchedulerCreate(ref sc) => {
                let title = match (&sc.task_id, &sc.interval) {
                    (Some(id), Some(interval)) => {
                        format!("Update scheduled task {id} (every {interval})")
                    }
                    (Some(id), None) => format!("Update scheduled task {id}"),
                    (None, Some(interval)) => {
                        format!("Create scheduled task (every {interval})")
                    }
                    (None, None) => "Create scheduled task".to_string(),
                };
                (title, acp::ToolKind::Other, vec![], vec![])
            }
            ToolInput::SchedulerDelete(ref sd) => (
                format!("Delete scheduled task: {}", sd.id),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            ToolInput::SchedulerList(_) => (
                "List scheduled tasks".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
            #[allow(unreachable_patterns)]
            _ => (
                "Tool call".to_string(),
                acp::ToolKind::Other,
                vec![],
                vec![],
            ),
        };
        if let Some(access) = self
            .agent
            .borrow()
            .tool_bridge()
            .read_resource::<xai_grok_tools::types::memory_v2::MemoryV2AccessResource>()
            .await
        {
            let roots = access.0.scope_roots();
            let path_is_memory = |path: &Path| {
                let resolved = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    self.tool_context
                        .cwd
                        .join(path.to_string_lossy())
                        .to_path_buf()
                };
                roots.iter().any(|root| resolved.starts_with(root))
            };
            let is_memory_activity = locations
                .iter()
                .any(|location| path_is_memory(&location.path))
                || ["path", "file_path", "target_directory"]
                    .iter()
                    .filter_map(|key| raw_input.get(key).and_then(|value| value.as_str()))
                    .any(|path| path_is_memory(Path::new(path)));
            if is_memory_activity {
                canonical_meta
                    .get_or_insert_with(Default::default)
                    .insert("memory_v2_activity".to_owned(), true.into());
            }
        }
        let tool_call_update = acp::ToolCallUpdate::new(
            tool_call_id.clone(),
            acp::ToolCallUpdateFields::new()
                .title(Some(title.clone()))
                .kind(Some(kind))
                .locations(Some(locations))
                .content(if content.is_empty() {
                    None
                } else {
                    Some(content)
                })
                .raw_input(Some(raw_input.clone())),
        )
        .meta(canonical_meta);
        self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_call_update), None)
            .await;
        Ok((title, kind, raw_input))
    }
    /// Resolves the path the way the read tool does, so `~` paths and forked sessions still match.
    async fn skill_for_read_path(
        &self,
        path: &str,
    ) -> Option<xai_grok_tools::implementations::skills::types::SkillInfo> {
        if self.is_chat_kind {
            return None;
        }
        let read_path = xai_grok_tools::types::resources::resolve_model_path(
            self.tool_context.cwd.as_path(),
            self.display_cwd.get().map(Path::new),
            path,
        );
        if read_path.file_name().is_none_or(|name| name != "SKILL.md") {
            return None;
        }
        let read_path = dunce::canonicalize(&read_path).unwrap_or(read_path);
        self.slash_skills_for_resolve()
            .await
            .into_iter()
            .find(|skill| {
                crate::session::telemetry::is_same_skill_file(Path::new(&skill.path), &read_path)
            })
    }
    fn emit_skill_md_read(&self, skill: xai_grok_tools::implementations::skills::types::SkillInfo) {
        let skill_source =
            crate::session::telemetry::skill_source(skill.scope, skill.plugin_name.as_deref());
        xai_grok_telemetry::event_span!(
            "skill.activated",
            skill_name = %skill.name,
            invocation_trigger = "skill_md_read",
            skill_source = skill_source,
        );
        xai_grok_telemetry::session_ctx::log_event(xai_grok_telemetry::events::SkillDispatched {
            skill_name: skill.name,
            plugin_source: skill.plugin_name,
            trigger: xai_grok_telemetry::events::SkillTrigger::SkillMdRead,
            skill_source: Some(skill_source.to_owned()),
            skill_origin: skill.origin,
        });
    }
    pub(super) fn make_pre_tool_use_envelope(
        &self,
        resolved_tool_name: &str,
        call_id: &str,
        input: &serde_json::Value,
    ) -> xai_grok_hooks::event::HookEventEnvelope {
        let (tool_input, tool_input_truncated) =
            xai_grok_hooks::event::truncate_payload(input.clone());
        self.make_hook_envelope(
            xai_grok_hooks::event::HookEventName::PreToolUse,
            None,
            xai_grok_hooks::event::HookPayload::PreToolUse {
                tool_name: resolved_tool_name.to_string(),
                tool_use_id: call_id.to_string(),
                tool_input,
                tool_input_truncated,
                subagent_type: self.subagent_type_label(),
            },
        )
    }
    async fn handle_tool_parse_error(
        &self,
        tool_call_id: &acp::ToolCallId,
        call_id: &str,
        function_name: &str,
        err: xai_tool_runtime::ToolError,
        raw_arguments: &str,
        model_id: &str,
    ) -> Result<(), acp::Error> {
        tracing::error!(
            session_id = %self.session_info.id.0,
            tool_name = function_name,
            model_id = model_id,
            error_kind = "parse_failure",
            error_message = %err,
            "tool_error: parse_failure"
        );
        self.signals_handle().record_tool_failure(function_name);
        let message = build_tool_parse_error_message(function_name, &err, raw_arguments);
        let title = (err.kind == xai_tool_runtime::ToolErrorKind::NotFound)
            .then(|| format!("Agent tried calling a tool that doesn't exist: {function_name}"));
        self.send_update(
            acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(
                tool_call_id.clone(),
                acp::ToolCallUpdateFields::new()
                    .status(Some(acp::ToolCallStatus::Failed))
                    .title(title)
                    .content(Some(vec![acp::ToolCallContent::from(
                        acp::ContentBlock::Text(acp::TextContent::new(message.clone())),
                    )])),
            )),
            None,
        )
        .await;
        let tool_chat = ConversationItem::tool_result(call_id.to_string(), message);
        self.chat_state_handle.push_tool_result(tool_chat);
        Ok(())
    }
    /// Queued auto-wake synthetic prompts for a task/subagent the model already learned about are dropped before they get flushed to chat history.
    /// Flushed, they would appear as a trailing `<system-reminder>` with no assistant reply.
    /// `TaskCompletionReminder` uses the same predicate; they cannot drift because they share the function.
    pub(super) async fn drop_pending_items_for_consumed_completions(&self, consumed_ids: &[&str]) {
        if consumed_ids.is_empty() {
            return;
        }
        let mut state = self.state.lock().await;
        let dropped = state.sweep_pending_inputs(|i| {
            i.input_origin
                .completion_id()
                .is_some_and(|id| consumed_ids.contains(&id))
        });
        let dropped_inputs = dropped.len();
        let before_notifications = state.pending_notifications.len();
        state
            .pending_notifications
            .retain(|n| !consumed_ids.contains(&n.source.task_id()));
        let dropped_notifications = before_notifications - state.pending_notifications.len();
        drop(state);
        if let Some(reservations) = &self.tool_context.task_completion_reservations {
            for task_id in dropped
                .iter()
                .filter_map(|input| input.input_origin.completion_id())
            {
                reservations.release(task_id);
            }
        }
        if dropped_inputs > 0 || dropped_notifications > 0 {
            tracing::info!(
                dropped_inputs,
                dropped_notifications,
                consumed_ids = ?consumed_ids,
                "auto-wake: dropped queued synthetic items for consumed completions"
            );
        }
    }
    /// Drain queued runtime producer wakes from `pending_inputs`, and clear ALL `pending_notifications` unconditionally.
    /// A runtime wake that slipped past the per-tool-result sweep must not be flushed to `chat_history.jsonl` after the actor returns.
    /// Drain-policy rows are preserved.
    pub(super) async fn drop_pending_synthetic_items(&self) {
        let mut state = self.state.lock().await;
        let mut kept = VecDeque::with_capacity(state.pending_inputs.len());
        let mut dropped = Vec::new();
        for input in std::mem::take(&mut state.pending_inputs) {
            if input.input_origin.is_preemptible_runtime_wake() {
                dropped.push(input);
            } else {
                kept.push_back(input);
            }
        }
        state.pending_inputs = kept;
        state.pending_notifications.clear();
        drop(state);
        if let Some(reservations) = &self.tool_context.task_completion_reservations {
            for task_id in dropped
                .iter()
                .filter_map(|input| input.input_origin.completion_id())
            {
                reservations.release(task_id);
            }
        }
    }
    /// Record git/PR ops from a successful tool result into session signals (`turn_result.json`) and telemetry.
    /// Detection runs here at the shell's tool-result chokepoint over the command and prompt output.
    /// Nothing is wired through the tool's output schema.
    fn record_git_pr_signals(&self, effective_tool_name: &str, result: &ToolRunResult) {
        use xai_grok_telemetry::enums::PrCreationSource;
        use xai_grok_tools::util::git_detect;
        match &result.output {
            xai_grok_tools::types::output::ToolOutput::Bash(b) if b.exit_code == 0 => {
                let Some(ops) = git_detect::detect_git_ops(&b.command, &b.output_for_prompt) else {
                    return;
                };
                if ops.committed {
                    self.signals_handle().record_git_commit();
                }
                if let Some(pr) = ops.pr_created {
                    self.record_pr_created(pr, PrCreationSource::Bash);
                }
                if ops.pr_merged {
                    self.signals_handle().record_pr_merged();
                    xai_grok_telemetry::session_ctx::log_event(
                        xai_grok_telemetry::events::PrMerged {},
                    );
                }
            }
            xai_grok_tools::types::output::ToolOutput::MCP(m)
                if !m.is_error && is_mcp_create_pull_request(effective_tool_name) =>
            {
                let pr = git_detect::PrRef::find_in(&result.prompt_text).unwrap_or_default();
                self.record_pr_created(pr, PrCreationSource::Mcp);
            }
            _ => {}
        }
    }
    /// Record a PR creation into session signals.
    /// `had_commit_in_session` is provisional here: the signals actor.
    /// reconciles it at `TakeTurnEndSnapshot`, after every event of the turn.
    fn record_pr_created(
        &self,
        pr: xai_grok_tools::util::git_detect::PrRef,
        source: xai_grok_telemetry::enums::PrCreationSource,
    ) {
        self.signals_handle()
            .record_pr_created(crate::session::signals::PrCreatedSignal {
                url: pr.url,
                number: pr.number,
                source,
                had_commit_in_session: false,
            });
    }
    pub(super) async fn handle_bridge_tool_success(
        &self,
        args: BridgeToolSuccess<'_>,
    ) -> Result<Vec<ConversationItem>, acp::Error> {
        use crate::session::acp_conversion::{acp_plan_update, acp_tool_update, maybe_rewrite};
        let BridgeToolSuccess {
            tool_call_id,
            call_id,
            requested_tool_name,
            effective_tool_name,
            drained,
            concatenated_json_count,
            coercion_note,
            model_id,
            tool_parsed_args,
            model_output_override,
        } = args;
        let (mut result, mut tool_layer_images) = drained.into_parts();
        let consumed_ids =
            xai_grok_tools::reminders::task_completion::consumed_completion_ids(&result.output);
        if !consumed_ids.is_empty() {
            self.drop_pending_items_for_consumed_completions(&consumed_ids)
                .await;
        }
        if let ToolsToolOutput::BackgroundTaskStarted(ref bg) = result.output {
            self.record_goal_turn_task_ids([bg.task_id.clone()]);
        }
        if matches!(
            &result.output,
            ToolsToolOutput::SearchReplace(
                xai_grok_tools::types::output::SearchReplaceOutput::EditsApplied(_)
            ) | ToolsToolOutput::Bash(_)
        ) {
            self.maybe_notify_git_branch().await;
        }
        if let xai_grok_tools::types::output::ToolOutput::Bash(ref b) = result.output
            && b.was_bare_echo
        {
            self.signals_handle().record_bare_echo();
        }
        self.record_git_pr_signals(effective_tool_name, &result);
        let path_rewriter = self.path_rewriter();
        let tool_meta = {
            let state = self.mcp_state.lock().await;
            state.mcp_tool_meta.get(effective_tool_name).cloned()
        };
        tool_layer_images.extend(drain_tool_layer_extracted_images(&mut result.output));
        if let Some(mut tool_update) =
            acp_tool_update(&result.output, call_id, path_rewriter.as_ref(), tool_meta)
        {
            if tool_update.fields.status == Some(acp::ToolCallStatus::Failed) {
                tracing::error!(
                    session_id = %self.session_info.id.0,
                    tool_name = requested_tool_name,
                    effective_tool_name = effective_tool_name,
                    model_id = model_id,
                    error_kind = "tool_output_error",
                    "tool_error: tool_output_error"
                );
                self.signals_handle()
                    .record_tool_failure(requested_tool_name);
            } else {
                self.signals_handle()
                    .record_tool_success(requested_tool_name);
            }
            if matches!(
                &result.output,
                xai_grok_tools::types::output::ToolOutput::EnterPlanMode(_)
                    | xai_grok_tools::types::output::ToolOutput::ExitPlanMode(_)
            ) {
                let plan_path = self.plan_mode.lock().plan_file_path().display().to_string();
                if let Some(ref mut content) = tool_update.fields.content {
                    for item in content.iter_mut() {
                        if let acp::ToolCallContent::Content(acp::Content {
                            content: acp::ContentBlock::Text(t),
                            ..
                        }) = item
                        {
                            t.text = format!("Plan file: {}", plan_path);
                        }
                    }
                }
            }
            tool_update.tool_call_id = tool_call_id.clone();
            self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_update), None)
                .await;
        } else {
            self.signals_handle()
                .record_tool_success(requested_tool_name);
        }
        if let Some(acp_plan) = acp_plan_update(&result.output) {
            self.send_update(acp::SessionUpdate::Plan(acp_plan), None)
                .await;
        }
        let output_replaced = model_output_override.is_some();
        if let Some(replacement) = model_output_override {
            result.prompt_text =
                substitute_rendered_output(&result.prompt_text, &result.output, replacement);
        }
        let prompt_text = if concatenated_json_count > 0 && !self.is_cursor_harness() {
            let remaining = concatenated_json_count - 1;
            format!(
                "{}\n\n<system-reminder>\nIMPORTANT: Your tool call contained {} concatenated JSON \
                 objects, but only the best-matching one was executed. The remaining {} \
                 were ignored. You MUST use separate tool calls (one per operation) \
                 instead of concatenating multiple JSON objects in a single call's \
                 arguments. Make {} individual tool call{} for the remaining \
                 operations.\n</system-reminder>",
                result.prompt_text,
                concatenated_json_count,
                remaining,
                remaining,
                if remaining == 1 { "" } else { "s" },
            )
        } else {
            result.prompt_text
        };
        let (prompt_text, inline_images, extracted_images) = if output_replaced {
            (
                maybe_rewrite(path_rewriter.as_ref(), prompt_text),
                Vec::new(),
                Vec::new(),
            )
        } else {
            self.render_non_replaced_tool_body(
                &result.output,
                prompt_text,
                path_rewriter.as_ref(),
                tool_parsed_args,
                effective_tool_name,
                requested_tool_name,
                tool_layer_images,
            )
            .await
        };
        let prompt_text =
            mcp_argument_coercion::append_coercion_reminder(prompt_text, coercion_note);
        let tool_chat = if inline_images.is_empty() {
            ConversationItem::tool_result(call_id.to_string(), prompt_text)
        } else {
            ConversationItem::tool_result_with_images(
                call_id.to_string(),
                prompt_text,
                inline_images,
            )
        };
        self.chat_state_handle.push_tool_result(tool_chat);
        let mut deferred_followups = Vec::new();
        if !extracted_images.is_empty() {
            let count = extracted_images.len();
            tracing::info!(
                session_id = %self.session_info.id,
                tool = requested_tool_name,
                count,
                "base64 images extracted from tool result",
            );
            let acp_images: Vec<acp::ImageContent> = extracted_images
                .into_iter()
                .map(|img| acp::ImageContent::new(img.data, img.mime_type))
                .collect();
            let is_cursor_for_tool_result = self.is_cursor_harness();
            let mut norm_result = crate::session::image_normalize::normalize_images(
                acp_images,
                is_cursor_for_tool_result,
            )
            .await;
            for text in std::mem::take(&mut norm_result.recovered_text) {
                deferred_followups.push(ConversationItem::user(text));
            }
            if !norm_result.re_encode_fallbacks.is_empty() {
                tracing::warn!(
                    session_id = %self.session_info.id,
                    notes = %norm_result.re_encode_fallbacks.join(" "),
                    "Extracted tool image kept original after re-encode failure",
                );
            }
            if let Some((notice, notes)) = crate::session::image_normalize::dropped_to_envelope(
                std::mem::take(&mut norm_result.dropped),
                is_cursor_for_tool_result,
            ) {
                deferred_followups.push(ConversationItem::system_reminder(notice));
                self.send_xai_notification(XaiSessionUpdate::ImageDropped { notes })
                    .await;
            }
            let parent = !super::prompt_build::nested_grok_oss_inlines_images(
                self.is_cursor_harness(),
                self.tool_context.subagent_depth,
            );
            let images_dir =
                xai_grok_shared::session::session_dir(&self.session_info).join("images");
            for norm in norm_result.images {
                if let Some(saved) = super::tool_layer_images::persist_extracted_tool_image(
                    &norm.mime_type,
                    &norm.data,
                    &images_dir,
                ) {
                    deferred_followups.push(super::tool_layer_images::extracted_image_followup(
                        &saved, parent,
                    ));
                } else if parent {
                    deferred_followups.push(ConversationItem::user(
                        "[Image extracted from tool result above]\nImage was not attached.",
                    ));
                } else {
                    let url = format!("data:{};base64,{}", norm.mime_type, norm.data);
                    let ocr = super::tool_layer_images::ocr_text_for_unsaved_image(
                        &norm.mime_type,
                        &norm.data,
                    );
                    let mut text = "[Image extracted from tool result above]".to_owned();
                    crate::session::plan_image_tesseract::append_rendered_picture_text(
                        &mut text, &ocr,
                    );
                    let mut image_msg = ConversationItem::system_reminder(text);
                    image_msg.add_image(url);
                    deferred_followups.push(image_msg);
                }
            }
        }
        Ok(deferred_followups)
    }
    async fn render_non_replaced_tool_body(
        &self,
        output: &ToolsToolOutput,
        prompt_text: String,
        path_rewriter: Option<&crate::session::acp_conversion::PathRewriter>,
        tool_parsed_args: &serde_json::Value,
        effective_tool_name: &str,
        requested_tool_name: &str,
        tool_layer_images: Vec<xai_grok_tools::util::base64_images::ExtractedImage>,
    ) -> (
        String,
        Vec<ContentPart>,
        Vec<xai_grok_tools::util::base64_images::ExtractedImage>,
    ) {
        use super::tool_layer_images::{
            parent_or_nested_tool_image_part, persist_extracted_tool_image,
        };
        use crate::session::acp_conversion::maybe_rewrite;
        let parent = !super::prompt_build::nested_grok_oss_inlines_images(
            self.is_cursor_harness(),
            self.tool_context.subagent_depth,
        );
        let images_dir = xai_grok_shared::session::session_dir(&self.session_info).join("images");
        let mut prompt_text = prompt_text;
        let mut inline_images: Vec<ContentPart> = Vec::new();
        let extraction = if !self.is_cursor_harness()
            && !matches!(
                *output,
                ToolsToolOutput::ReadFile(ReadFileOutput::ImageContent(_))
                    | ToolsToolOutput::ReadFile(ReadFileOutput::PdfPageImages(_))
            ) {
            xai_grok_tools::util::base64_images::extract_base64_images(prompt_text)
        } else {
            xai_grok_tools::util::base64_images::ExtractionResult {
                text: prompt_text,
                images: Vec::new(),
            }
        };
        let mut extracted_images = extraction.images;
        split_tool_layer_for_harness(
            self.is_cursor_harness(),
            &mut extracted_images,
            tool_layer_images,
        );
        prompt_text = maybe_rewrite(path_rewriter, extraction.text);
        if !self.is_cursor_harness()
            && let ToolsToolOutput::ReadFile(ReadFileOutput::ImageContent(ref image_content)) =
                *output
        {
            let path = tool_parsed_args
                .get("target_file")
                .or_else(|| tool_parsed_args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            use crate::session::image_normalize::{InlineAttachVerdict, inline_attach_verdict};
            match inline_attach_verdict(&image_content.data) {
                InlineAttachVerdict::TooSmall => {
                    prompt_text = format!(
                        "[Image from {path} was not attached: too small for vision models]"
                    );
                }
                InlineAttachVerdict::Unreadable => {
                    prompt_text = format!(
                        "[Image from {path} was not attached: invalid or unreadable image data]"
                    );
                }
                InlineAttachVerdict::Attach => {
                    match persist_extracted_tool_image(
                        &image_content.mime_type,
                        &image_content.data,
                        &images_dir,
                    ) {
                        Some(saved) => {
                            prompt_text =
                                format!("Read image file: {path}. Saved to {}", saved.display());
                            crate::session::plan_image_tesseract::append_ocr_picture_text(
                                &mut prompt_text,
                                &saved,
                            );
                            if let Some(part) = parent_or_nested_tool_image_part(&saved, parent) {
                                inline_images.push(part);
                            }
                        }
                        None if parent => {
                            prompt_text = format!(
                                "Read image file: {path}. Image was not attached to the parent conversation."
                            );
                        }
                        None => {
                            let url = format!(
                                "data:{};base64,{}",
                                image_content.mime_type, image_content.data
                            );
                            inline_images.push(ContentPart::Image {
                                url: std::sync::Arc::<str>::from(url),
                            });
                            prompt_text = format!("Read image file: {path}");
                            let ocr = super::tool_layer_images::ocr_text_for_unsaved_image(
                                &image_content.mime_type,
                                &image_content.data,
                            );
                            crate::session::plan_image_tesseract::append_rendered_picture_text(
                                &mut prompt_text,
                                &ocr,
                            );
                        }
                    }
                }
            }
        }
        if !self.is_cursor_harness()
            && let ToolsToolOutput::ReadFile(ReadFileOutput::PdfPageImages(ref pdf)) = *output
        {
            let mut saved_paths = Vec::new();
            let mut ocr_body = String::new();
            for page in &pdf.pages {
                match persist_extracted_tool_image(&page.mime_type, &page.data, &images_dir) {
                    Some(saved) => {
                        if let Some(part) = parent_or_nested_tool_image_part(&saved, parent) {
                            inline_images.push(part);
                        }
                        crate::session::plan_image_tesseract::append_ocr_picture_text(
                            &mut ocr_body,
                            &saved,
                        );
                        saved_paths.push(saved.display().to_string());
                    }
                    None if parent => {}
                    None => {
                        let url = format!("data:{};base64,{}", page.mime_type, page.data);
                        inline_images.push(ContentPart::Image {
                            url: std::sync::Arc::<str>::from(url),
                        });
                        let ocr = super::tool_layer_images::ocr_text_for_unsaved_image(
                            &page.mime_type,
                            &page.data,
                        );
                        crate::session::plan_image_tesseract::append_rendered_picture_text(
                            &mut ocr_body,
                            &ocr,
                        );
                    }
                }
            }
            let path = tool_parsed_args
                .get("target_file")
                .or_else(|| tool_parsed_args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            prompt_text = if saved_paths.is_empty() {
                format!(
                    "Read PDF file: {path} ({} pages rendered, {} total)",
                    pdf.pages.len(),
                    pdf.total_pages,
                )
            } else {
                format!(
                    "Read PDF file: {path} ({} pages rendered, {} total). Saved to: {}",
                    pdf.pages.len(),
                    pdf.total_pages,
                    saved_paths.join(", "),
                )
            };
            if !ocr_body.is_empty() {
                if !prompt_text.ends_with('\n') {
                    prompt_text.push('\n');
                }
                prompt_text.push('\n');
                prompt_text.push_str(&ocr_body);
            }
        }
        (prompt_text, inline_images, extracted_images)
    }
    /// Handle a hard tool execution error (dispatch/validation failure).
    /// Tool failures are not fed to the doom-loop detector (error-count streaks were removed).
    /// This therefore never warns/terminates and returns no deferred follow-ups today.
    pub(super) async fn handle_tool_error(
        &self,
        tool_call_id: &acp::ToolCallId,
        call_id: &str,
        requested_tool_name: &str,
        effective_tool_name: Option<&str>,
        err: &anyhow::Error,
        model_id: &str,
        coercion_note: Option<&str>,
    ) -> Vec<ConversationItem> {
        tracing::error!(
            session_id = %self.session_info.id.0,
            tool_name = requested_tool_name,
            effective_tool_name = effective_tool_name,
            model_id = model_id,
            error_kind = "execution_failure",
            error_message = %err,
            "tool_error: execution_failure"
        );
        self.signals_handle()
            .record_tool_failure(requested_tool_name);
        let rewriter = self.path_rewriter();
        let err_str = match rewriter.as_ref() {
            Some(rw) => rw.rewrite(&err.to_string()),
            None => err.to_string(),
        };
        let message = match effective_tool_name {
            Some(effective) if effective != requested_tool_name => {
                format!("Tool `{effective}` failed via `{requested_tool_name}`: {err_str}")
            }
            _ => format!("Tool `{requested_tool_name}` failed: {err_str}"),
        };
        let message = mcp_argument_coercion::append_coercion_reminder(message, coercion_note);
        self.send_update(
            acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(
                tool_call_id.clone(),
                acp::ToolCallUpdateFields::new()
                    .status(Some(acp::ToolCallStatus::Failed))
                    .content(Some(vec![acp::ToolCallContent::from(
                        acp::ContentBlock::Text(acp::TextContent::new(message.clone())),
                    )]))
                    .raw_output(Some(json!({
                        "error": "tool_execution_failed",
                        "message": err_str,
                    }))),
            )),
            None,
        )
        .await;
        let tool_chat = ConversationItem::tool_result(call_id.to_string(), message);
        self.chat_state_handle.push_tool_result(tool_chat);
        vec![]
    }
    /// One sentence when plan mode blocks a write. An edit path is the full
    /// path the tool tried to write. The same sentence names session
    /// `plan.md` (the main plan file beside the tracker path) so the model
    /// knows that editable path. A patch with no single path does not invent
    /// an edit path.
    pub(super) fn plan_mode_edit_rejected_message(&self, edit_path: Option<&Path>) -> String {
        let plan_file =
            crate::session::plan_mode::main_plan_file_path(self.plan_mode.lock().plan_file_path());
        match edit_path {
            Some(path) => {
                let blocked = crate::session::plan_mode::plan_mode_blocked_write_sentence(path);
                let blocked = blocked.strip_suffix('.').unwrap_or(blocked.as_str());
                format!(
                    "{blocked}, and the one editable path is {}.",
                    plan_file.display()
                )
            }
            None => format!(
                "Rejected: plan mode blocked this patch write, and the one editable path is {}.",
                plan_file.display()
            ),
        }
    }
    pub(super) async fn handle_tool_not_executed(
        &self,
        model_call_id: &str,
        tool_call_id: &acp::ToolCallId,
        reason: String,
    ) -> Result<(), acp::Error> {
        let tool_update = acp::ToolCallUpdate::new(
            tool_call_id.clone(),
            acp::ToolCallUpdateFields::new()
                .status(Some(acp::ToolCallStatus::Failed))
                .content(Some(vec![acp::ToolCallContent::from(
                    acp::ContentBlock::Text(acp::TextContent::new(reason.clone())),
                )])),
        );
        self.send_update(acp::SessionUpdate::ToolCallUpdate(tool_update), None)
            .await;
        let tool_chat = ConversationItem::tool_result(model_call_id.to_owned(), reason);
        self.chat_state_handle.push_tool_result(tool_chat);
        Ok(())
    }
}
/// The title peels a redundant leading `cd <cwd>` for chrome only; `raw_input` is serialized separately and stays full.
fn execute_tool_call_parts(
    command: &str,
    description: Option<&str>,
    cwd: &std::path::Path,
) -> (
    String,
    acp::ToolKind,
    Vec<acp::ToolCallLocation>,
    Vec<acp::ToolCallContent>,
) {
    let display = xai_grok_tools::util::strip_redundant_session_cd(command, cwd);
    (
        format!("Execute `{display}`"),
        acp::ToolKind::Execute,
        Vec::new(),
        vec![acp::ToolCallContent::from(acp::ContentBlock::Text(
            acp::TextContent::new(description.unwrap_or_default().to_string()),
        ))],
    )
}
#[cfg(test)]
mod execute_tool_call_parts_tests {
    use super::execute_tool_call_parts;
    use std::path::Path;
    #[test]
    fn peels_redundant_session_cd_from_title() {
        let (title, ..) =
            execute_tool_call_parts("cd /proj && echo hi", Some("desc"), Path::new("/proj"));
        assert_eq!(title, "Execute `echo hi`");
    }
    #[test]
    fn keeps_command_when_cd_not_redundant() {
        let (title, ..) = execute_tool_call_parts("cd /other && ls", None, Path::new("/proj"));
        assert_eq!(title, "Execute `cd /other && ls`");
    }
}
#[cfg(test)]
mod mcp_error_routing_tests {
    use super::is_mcp_error_result;
    use xai_grok_tools::types::output::{MCPOutput, TodoWriteOutput, ToolOutput};
    #[test]
    fn only_mcp_error_results_route_to_post_tool_use_failure() {
        let mcp_error = ToolOutput::MCP(MCPOutput::errored(
            "search".into(),
            "memory".into(),
            "boom".into(),
        ));
        assert!(
            is_mcp_error_result(&mcp_error),
            "MCP error result → failure"
        );
        let mcp_ok = ToolOutput::MCP(MCPOutput::okay_output(
            "search".into(),
            "memory".into(),
            "ok".into(),
        ));
        assert!(
            !is_mcp_error_result(&mcp_ok),
            "MCP success stays PostToolUse"
        );
        let builtin_error = ToolOutput::Todo(TodoWriteOutput::DuplicateId("dup".into()));
        assert!(
            builtin_error.is_error(),
            "guard: builtin is a logical error"
        );
        assert!(
            !is_mcp_error_result(&builtin_error),
            "built-in logical error stays PostToolUse"
        );
    }
}
#[cfg(test)]
mod exit_plan_tail_predicate_tests {
    use super::{
        is_file_backed_exit_plan_input, is_file_backed_exit_plan_kind, split_exit_plan_tail,
    };
    use xai_grok_tools::types::ToolInput;
    use xai_grok_tools::types::tool::ToolKind;
    fn call(name: &str, args: &str) -> crate::sampling::types::ToolCallResponse {
        crate::sampling::types::ToolCallResponse {
            id: format!("call_{name}"),
            kind: "function".into(),
            function: crate::sampling::types::ToolCallFunction::new(name, args),
        }
    }
    /// Wire name does not matter; only [`ToolKind::ExitPlan`] does.
    fn kind_of(name: &str) -> Option<ToolKind> {
        match name {
            "exit_plan_mode" | "FinishPlan" => Some(ToolKind::ExitPlan),
            _ => None,
        }
    }
    #[test]
    fn exit_plan_kind_is_file_backed_exit() {
        assert!(is_file_backed_exit_plan_kind(Some(ToolKind::ExitPlan)));
        assert!(!is_file_backed_exit_plan_kind(Some(ToolKind::Edit)));
        assert!(!is_file_backed_exit_plan_kind(None));
        assert!(is_file_backed_exit_plan_input(&ToolInput::ExitPlanMode(
            xai_grok_tools::implementations::grok_build::exit_plan_mode::ExitPlanModeInput {}
        )));
    }
    fn mixed(calls: Vec<crate::sampling::types::ToolCallResponse>) -> bool {
        let (body, tail) = split_exit_plan_tail(calls, kind_of);
        !body.is_empty() && !tail.is_empty()
    }
    #[test]
    fn split_puts_exit_plan_in_tail() {
        let write = call(
            "search_replace",
            r#"{"file_path":"/tmp/plan.md","old_string":"a","new_string":"b"}"#,
        );
        let exit = call("exit_plan_mode", "{}");
        let renamed_exit = call("FinishPlan", "{}");
        let create = call(
            "CreatePlan",
            r#"{"name":"p","overview":"o","plan":"plan body","todos":[]}"#,
        );
        assert!(mixed(vec![write.clone(), exit.clone()]));
        assert!(mixed(vec![exit.clone(), write.clone()]));
        assert!(mixed(vec![write.clone(), renamed_exit.clone()]));
        assert!(!mixed(vec![exit.clone()]));
        assert!(!mixed(vec![write.clone()]));
        assert!(!mixed(vec![write.clone(), create.clone()]));
        assert!(mixed(vec![write, exit, create]));
    }
}
#[cfg(test)]
mod exit_plan_intercept_tests {
    use super::{PlanFileRead, classify_plan_file_read, should_intercept_exit_plan_approval};
    #[test]
    fn exit_plan_mode_empty_plan_still_intercepts() {
        assert!(should_intercept_exit_plan_approval(
            true,
            false,
            false,
            &PlanFileRead::Absent,
        ));
    }
    #[test]
    fn exit_plan_mode_nonempty_plan_intercepts() {
        assert!(should_intercept_exit_plan_approval(
            true,
            false,
            false,
            &PlanFileRead::Present("plan body".into()),
        ));
    }
    #[test]
    fn create_plan_empty_still_intercepts() {
        assert!(should_intercept_exit_plan_approval(
            false,
            false,
            true,
            &PlanFileRead::Absent,
        ));
    }
    #[test]
    fn create_plan_nonempty_intercepts() {
        assert!(should_intercept_exit_plan_approval(
            false,
            false,
            true,
            &PlanFileRead::Present("inline plan".into()),
        ));
    }
    #[test]
    fn unrelated_tool_does_not_intercept() {
        assert!(!should_intercept_exit_plan_approval(
            false,
            false,
            false,
            &PlanFileRead::Absent,
        ));
        assert!(!should_intercept_exit_plan_approval(
            false,
            false,
            false,
            &PlanFileRead::Present("ignored".into()),
        ));
    }
    #[test]
    fn classify_plan_file_read_present() {
        assert_eq!(
            classify_plan_file_read(Ok("# plan".into())),
            PlanFileRead::Present("# plan".into())
        );
    }
    #[test]
    fn classify_plan_file_read_absent_empty() {
        assert_eq!(
            classify_plan_file_read(Ok("  \n".into())),
            PlanFileRead::Absent
        );
    }
    #[test]
    fn classify_plan_file_read_absent_not_found() {
        assert_eq!(
            classify_plan_file_read(Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing",
            ))),
            PlanFileRead::Absent
        );
    }
    #[test]
    fn classify_plan_file_read_unreadable_permission_denied() {
        assert_eq!(
            classify_plan_file_read(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "denied",
            ))),
            PlanFileRead::Unreadable
        );
    }

    /// Placeholder body is an empty-plan class. Do not present Plan ready.
    #[test]
    fn classify_plan_file_read_placeholder_body_is_empty_plan_class() {
        let bodies = [
            "[superseded plan write omitted]".to_string(),
            xai_chat_state::SUPERSEDED_PLAN_WRITE_PLACEHOLDER.to_string(),
            "<!-- grok-elided:superseded-plan-write -->".to_string(),
            "  [superseded plan write omitted]\n".to_string(),
            "# leftover\n[superseded plan write omitted]\n".to_string(),
        ];
        for body in bodies {
            assert_eq!(
                classify_plan_file_read(Ok(body.clone())),
                PlanFileRead::Absent,
                "placeholder body must be empty-plan class, not Present (Plan ready), body={body:?}"
            );
            assert!(
                !matches!(
                    classify_plan_file_read(Ok(body.clone())),
                    PlanFileRead::Present(_)
                ),
                "must not classify a placeholder as a presentable plan, body={body:?}"
            );
        }
        assert_eq!(
            classify_plan_file_read(Ok("# real plan\n1. Do the work\n".into())),
            PlanFileRead::Present("# real plan\n1. Do the work\n".into()),
            "a real plan body must stay Present"
        );
    }
}
#[cfg(test)]
mod plan_mode_edit_gate_tests {
    use super::{PlanEditGate, plan_mode_edit_gate};
    use crate::session::plan_mode::PlanModeTracker;
    use xai_grok_tools::types::ToolInput;
    use xai_grok_workspace::permission::AccessKind;
    /// Tracker with plan mode Active and plan file at `/tmp/gate-session/plan.md`.
    fn active_tracker() -> PlanModeTracker {
        let mut t = PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        assert!(t.enter_pending());
        assert!(t.activate());
        t
    }
    fn gate(tracker: &PlanModeTracker, input: &ToolInput) -> PlanEditGate {
        plan_mode_edit_gate(tracker, input, &AccessKind::from(input))
    }
    fn search_replace(path: &str) -> ToolInput {
        search_replace_with_new(path, "b")
    }
    fn search_replace_with_new(path: &str, new_string: &str) -> ToolInput {
        search_replace_with_old_and_new(path, "a", new_string)
    }
    fn search_replace_with_old_and_new(
        path: &str,
        old_string: &str,
        new_string: &str,
    ) -> ToolInput {
        use xai_grok_tools::implementations::grok_build::search_replace::SearchReplaceInput;
        ToolInput::SearchReplace(SearchReplaceInput {
            file_path: path.into(),
            old_string: old_string.into(),
            new_string: new_string.into(),
            replace_all: false,
        })
    }
    fn write(path: &str) -> ToolInput {
        write_with_content(path, "x")
    }
    fn write_with_content(path: &str, content: &str) -> ToolInput {
        use xai_grok_tools::implementations::opencode::write::WriteInput;
        ToolInput::Write(WriteInput {
            file_path: path.into(),
            content: content.into(),
        })
    }
    /// Grok edit tools are plan-file-only while plan mode is active: the enforcement that makes plan mode read-only even under always-approve.
    #[test]
    fn grok_edits_outside_plan_file_rejected() {
        let t = active_tracker();
        assert_eq!(
            gate(&t, &search_replace("/tmp/src/main.rs")),
            PlanEditGate::RejectNonPlanFile
        );
        assert_eq!(
            gate(&t, &write("/tmp/README.md")),
            PlanEditGate::RejectNonPlanFile,
            "grok tools get no markdown exception — plan file only"
        );
    }
    /// The carve-out and the permission bypass share `should_auto_approve_edit`, so the plan file itself stays editable.
    #[test]
    fn plan_file_edit_allowed() {
        let t = active_tracker();
        assert_eq!(
            gate(&t, &search_replace("/tmp/gate-session/plan.md")),
            PlanEditGate::Allow
        );
        assert_eq!(
            gate(&t, &write("/tmp/gate-session/plan.md")),
            PlanEditGate::Allow
        );
    }
    /// Contract: plan mode can write the inventory path the plan points at,
    /// and still refuses a Rust source edit. plan.md stays the main plan
    /// file. A path the plan does not name stays refused. A named path that
    /// is not a living document under `.agents/reports/` stays refused.
    #[test]
    fn plan_mode_can_write_the_inventory_path_the_plan_points_at_and_still_refuses_a_rust_source_edit()
     {
        let root = tempfile::tempdir().expect("tempdir");
        let session_dir = root.path().join("session");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let reports = root.path().join(".agents").join("reports");
        std::fs::create_dir_all(&reports).expect("reports dir");
        let inventory = reports.join("remaining-unwrapped-inventory.md");
        let unnamed = reports.join("not-named-by-the-plan.md");
        let rust_src = root.path().join("src").join("lib.rs");
        std::fs::create_dir_all(rust_src.parent().expect("src parent")).expect("src dir");
        let named_outside = root.path().join("notes.md");
        let inventory_s = inventory.to_string_lossy().into_owned();
        let unnamed_s = unnamed.to_string_lossy().into_owned();
        let rust_s = rust_src.to_string_lossy().into_owned();
        let outside_s = named_outside.to_string_lossy().into_owned();
        let plan_path = session_dir.join("plan.md");
        let plan_s = plan_path.to_string_lossy().into_owned();
        let plan_body = format!(
            "# Plan\n\nWhat remains is tracked in the living inventory at {inventory_s}. \
             This file is the living list.\n\n\
             The plan also mentions {rust_s} and {outside_s}. Those are not living inventory files.\n"
        );
        std::fs::write(&plan_path, plan_body).expect("write plan.md");
        let mut tracker = PlanModeTracker::new(session_dir);
        assert!(tracker.enter_pending());
        assert!(tracker.activate());
        assert_eq!(
            gate(&tracker, &write(&inventory_s)),
            PlanEditGate::Allow,
            "plan mode blocked the inventory write the plan points at"
        );
        assert_eq!(
            gate(&tracker, &search_replace(&rust_s)),
            PlanEditGate::RejectNonPlanFile,
            "plan mode must still refuse a Rust source edit"
        );
        assert_eq!(
            gate(&tracker, &write(&unnamed_s)),
            PlanEditGate::RejectNonPlanFile,
            "a path the plan does not name stays refused"
        );
        assert_eq!(
            gate(&tracker, &write(&outside_s)),
            PlanEditGate::RejectNonPlanFile,
            "a named path outside .agents/reports stays refused"
        );
        assert_eq!(
            gate(&tracker, &write(&plan_s)),
            PlanEditGate::Allow,
            "plan.md stays the main plan file"
        );
    }
    /// `apply_patch` carries a placeholder access path, never the plan file:
    /// always rejected in plan mode (conservative).
    #[test]
    fn apply_patch_rejected_in_plan_mode() {
        use xai_grok_tools::implementations::codex::apply_patch::ApplyPatchInput;
        let t = active_tracker();
        assert_eq!(
            gate(
                &t,
                &ToolInput::ApplyPatch(ApplyPatchInput {
                    patch: String::new()
                })
            ),
            PlanEditGate::RejectNonPlanFile
        );
    }
    fn task(subagent_type: &str, follow_up: Option<&str>) -> ToolInput {
        use xai_tool_types::TaskToolInput;
        ToolInput::Task(TaskToolInput {
            prompt: "p".into(),
            description: "d".into(),
            subagent_type: subagent_type.into(),
            subagent_type_specified: true,
            run_in_background: false,
            capability_mode: None,
            isolation: None,
            follow_up: follow_up.map(str::to_string),
            write_paths: Vec::new(),
            resume_from: None,
            cwd: None,
            model: None,
            workspace: None,
            task_id: None,
        })
    }
    /// Operator contract: while `plan_mode_active` is writing or presenting,
    /// nested explore and implement jobs are not started. Nested research and
    /// implement start after Approve. The Hierarchical fast path stays.
    #[test]
    fn nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting()
     {
        const CONTRACT: &str = "While `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve.";
        use xai_grok_tools::implementations::BashToolInput;
        let writing = active_tracker();
        let mut presenting = active_tracker();
        presenting.set_awaiting_plan_approval(true);
        let mut presenting_only =
            PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        presenting_only.set_awaiting_plan_approval(true);
        for (label, tracker) in [
            ("writing", &writing),
            ("presenting", &presenting),
            ("presenting-only", &presenting_only),
        ] {
            for kind in ["explore", "general-purpose", "implement"] {
                assert_eq!(
                    gate(tracker, &task(kind, None)),
                    PlanEditGate::RejectExploreOrImplementUntilApprove,
                    "{label}: {kind} must not start. {CONTRACT}"
                );
            }
            assert_eq!(
                gate(tracker, &task("plan", None)),
                PlanEditGate::Allow,
                "{label}: a plan type is not explore or implement"
            );
            assert_eq!(
                gate(tracker, &task("explore", Some("running-l2-id"))),
                PlanEditGate::Allow,
                "{label}: follow-up to a still-running L2 is not starting a job"
            );
            assert_eq!(
                gate(
                    tracker,
                    &ToolInput::Bash(BashToolInput {
                        command: "echo hi".into(),
                        timeout: None,
                        description: "already-named command".into(),
                        is_background: false,
                        block_until_ms: None,
                    })
                ),
                PlanEditGate::Allow,
                "{label}: Hierarchical fast path already-named command stays allowed"
            );
        }
        let after_approve = PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        assert_eq!(
            gate(&after_approve, &task("explore", None)),
            PlanEditGate::Allow,
            "nested research and implement start after Approve. {CONTRACT}"
        );
        assert_eq!(
            gate(&after_approve, &task("general-purpose", None)),
            PlanEditGate::Allow,
            "nested research and implement start after Approve. {CONTRACT}"
        );
        let refused = super::plan_mode_explore_implement_spawn_rejected_message();
        assert!(
            refused.contains(
                "while plan_mode_active is writing or presenting, nested explore and implement jobs are not started"
            ),
            "refuse text must quote the Operator contract. Got: {refused}"
        );
        assert!(
            refused.contains("Nested research and implement start after Approve"),
            "refuse text must say nested research and implement start after Approve. Got: {refused}"
        );
    }

    /// Extra 0016 Clause 4.8 coverage: presenting is not a hole for a fresh
    /// explore start, and follow-up to a still-running L2 is not a start.
    /// Keep `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting`.
    #[test]
    fn follow_up_to_a_running_l2_is_not_refused_while_plan_mode_is_presenting() {
        let mut presenting_only =
            PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        presenting_only.set_awaiting_plan_approval(true);
        assert_eq!(
            gate(&presenting_only, &task("explore", None)),
            PlanEditGate::RejectExploreOrImplementUntilApprove,
            "fresh explore must not start while plan mode is presenting"
        );
        assert_eq!(
            gate(&presenting_only, &task("general-purpose", None)),
            PlanEditGate::RejectExploreOrImplementUntilApprove,
            "fresh general-purpose must not start while plan mode is presenting"
        );
        for kind in ["explore", "general-purpose", "implement"] {
            assert_eq!(
                gate(&presenting_only, &task(kind, Some("running-l2-id"))),
                PlanEditGate::Allow,
                "{kind} follow-up to a still-running L2 is not starting a job while presenting"
            );
        }
    }

    /// GitHub #224 / FORK.md agent-depth: Hierarchical fast path on L1 is not
    /// spawn. Default accomplishment is still L1 spawn of an L2 coordinator.
    /// The exceptions stay listed in the refuse text.
    #[test]
    fn hierarchical_fast_path_exceptions_are_named_command_read_report_or_one_line_edit() {
        let refused = super::plan_mode_explore_implement_spawn_rejected_message();
        for exception in [
            "one already-named command",
            "one already-named file read",
            "the asked-for report",
            "one already-named one-line edit",
        ] {
            assert!(
                refused.contains(exception),
                "Hierarchical fast path must list {exception}. Got: {refused}"
            );
        }
        assert!(
            refused.contains("nested explore and implement jobs are not started"),
            "default implement/multi-file work is L1 spawn of L2, not L1 doing the job. Got: {refused}"
        );
    }

    /// Non-edit tools are never gated; they flow to the normal permission path (where yolo may auto-approve them).
    /// Plan mode blocks edits, not bash/reads.
    #[test]
    fn non_edit_tools_not_gated() {
        use xai_grok_tools::implementations::BashToolInput;
        let t = active_tracker();
        assert_eq!(
            gate(
                &t,
                &ToolInput::Bash(BashToolInput {
                    command: "echo hi > /tmp/f".into(),
                    timeout: None,
                    description: "write via bash".into(),
                    is_background: false,
                    block_until_ms: None,
                })
            ),
            PlanEditGate::Allow,
            "bash is deliberately not gated — plan mode blocks edits only"
        );
    }
    /// Inactive (or merely Pending) plan mode gates nothing.
    #[test]
    fn inactive_or_pending_plan_mode_allows_everything() {
        let inactive = PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        assert_eq!(
            gate(&inactive, &search_replace("/tmp/src/main.rs")),
            PlanEditGate::Allow
        );
        let mut pending = PlanModeTracker::new(std::path::PathBuf::from("/tmp/gate-session"));
        assert!(pending.enter_pending());
        assert_eq!(
            gate(&pending, &search_replace("/tmp/src/main.rs")),
            PlanEditGate::Allow,
            "Pending means the model has no plan-mode instructions yet — don't gate"
        );
    }

    const OLD_COPYABLE_PLACEHOLDER: &str = "[superseded plan write omitted]";
    const HTML_METADATA_PLACEHOLDER: &str = "<!-- grok-elided:superseded-plan-write -->";
    const SESSION_PLAN_ULID_PATH: &str = "/tmp/gate-session/plan-01M4EQ09QMP7BG3MK6TNEKNT9P.md";

    fn placeholder_bodies() -> [&'static str; 5] {
        [
            OLD_COPYABLE_PLACEHOLDER,
            xai_chat_state::SUPERSEDED_PLAN_WRITE_PLACEHOLDER,
            HTML_METADATA_PLACEHOLDER,
            "  [superseded plan write omitted]\n",
            "# leftover\n[superseded plan write omitted]\n",
        ]
    }

    /// Rewrite-full-plan error. Do not present Plan ready.
    #[test]
    fn plan_mode_placeholder_plan_write_rejected_message_tells_model_to_write_the_full_plan() {
        let msg = super::plan_mode_placeholder_plan_write_rejected_message();
        let lower = msg.to_lowercase();
        assert!(
            lower.contains("write the full plan"),
            "tool error must tell the model to write the full plan, got {msg:?}"
        );
        assert!(
            lower.contains("placeholder"),
            "tool error must name the placeholder, got {msg:?}"
        );
        assert!(
            !msg.contains("## Plan:"),
            "tool error must not present a plan body, got {msg:?}"
        );
        assert!(
            !lower.contains("your plan has been saved"),
            "tool error must not present Plan ready, got {msg:?}"
        );
    }

    /// Plan-file write whose new content equals or contains the placeholder is refused.
    #[test]
    fn plan_mode_edit_gate_refuses_plan_file_write_containing_superseded_placeholder() {
        let t = active_tracker();
        for body in placeholder_bodies() {
            assert_eq!(
                gate(&t, &write_with_content("/tmp/gate-session/plan.md", body)),
                PlanEditGate::RejectSupersededPlanPlaceholder,
                "write of plan.md with placeholder body must be refused, body={body:?}"
            );
        }
        assert_eq!(
            gate(
                &t,
                &write_with_content("/tmp/gate-session/plan.md", "# real plan\n1. Do the work\n")
            ),
            PlanEditGate::Allow,
            "a real plan.md write must still pass the gate"
        );
    }

    /// Plan-file search_replace whose new_string equals or contains the placeholder is refused.
    #[test]
    fn plan_mode_edit_gate_refuses_plan_file_search_replace_containing_superseded_placeholder() {
        let t = active_tracker();
        for body in placeholder_bodies() {
            assert_eq!(
                gate(
                    &t,
                    &search_replace_with_new("/tmp/gate-session/plan.md", body)
                ),
                PlanEditGate::RejectSupersededPlanPlaceholder,
                "search_replace of plan.md with placeholder new_string must be refused, body={body:?}"
            );
        }
        assert_eq!(
            gate(
                &t,
                &search_replace_with_new("/tmp/gate-session/plan.md", "real plan step")
            ),
            PlanEditGate::Allow,
            "a real plan.md search_replace must still pass the gate"
        );
    }

    /// `plan-<ulid>.md` is a session plan file. Placeholder writes are refused
    /// with the rewrite-full-plan error, not a non-plan-file reject.
    #[test]
    fn plan_mode_edit_gate_refuses_plan_ulid_file_write_containing_superseded_placeholder() {
        let t = active_tracker();
        assert!(
            xai_chat_state::is_session_plan_file(SESSION_PLAN_ULID_PATH),
            "plan-<ulid>.md is a session plan file"
        );
        assert_eq!(
            gate(
                &t,
                &write_with_content(SESSION_PLAN_ULID_PATH, OLD_COPYABLE_PLACEHOLDER)
            ),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "write of plan-<ulid>.md with placeholder body must be refused"
        );
        assert_eq!(
            gate(
                &t,
                &search_replace_with_new(SESSION_PLAN_ULID_PATH, HTML_METADATA_PLACEHOLDER)
            ),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "search_replace of plan-<ulid>.md with placeholder new_string must be refused"
        );
    }

    /// Issue 287: `session_plan_edit_is_placeholder` must inspect both
    /// `old_string` and `new_string`. Marker in one field and not the other
    /// is still a placeholder edit.
    #[test]
    fn session_plan_edit_is_placeholder_inspects_old_string_and_new_string() {
        let marker = xai_chat_state::SUPERSEDED_PLAN_WRITE_PLACEHOLDER;
        let path = "/tmp/gate-session/plan.md";
        let real_old = "# Plan\n1. Do the work\n";
        let real_new = "# Plan\n1. Do the work, revised\n";
        assert!(
            super::session_plan_edit_is_placeholder(&search_replace_with_old_and_new(
                path, marker, real_new
            )),
            "old_string sentinel must count as placeholder even when new_string is real"
        );
        assert!(
            super::session_plan_edit_is_placeholder(&search_replace_with_old_and_new(
                path, real_old, marker
            )),
            "new_string sentinel must count as placeholder even when old_string is real"
        );
        assert!(
            super::session_plan_edit_is_placeholder(&search_replace_with_old_and_new(
                path, marker, marker
            )),
            "sentinel in both old_string and new_string must count as placeholder"
        );
        assert!(
            !super::session_plan_edit_is_placeholder(&search_replace_with_old_and_new(
                path, real_old, real_new
            )),
            "real old_string and new_string must not count as placeholder"
        );
        assert!(
            !super::session_plan_edit_is_placeholder(&search_replace_with_old_and_new(
                "/tmp/src/main.rs",
                marker,
                real_new
            )),
            "non-plan search_replace must not count as a session-plan placeholder edit"
        );
    }

    /// Search_replace that carries SUPERSEDED_PLAN_WRITE_PLACEHOLDER in
    /// old_string or new_string is refused. Mismatched fields (marker in one
    /// field, real text in the other) are refused. Refuse copy names the field.
    /// Write keeps the current "write the full plan" / "placeholder" wording.
    #[test]
    fn plan_mode_search_replace_placeholder_in_old_or_new_string_is_refused() {
        let t = active_tracker();
        let marker = xai_chat_state::SUPERSEDED_PLAN_WRITE_PLACEHOLDER;
        let path = "/tmp/gate-session/plan.md";
        let real_old = "# Plan\n1. Do the work\n";
        let real_new = "# Plan\n1. Do the work, revised\n";

        assert_eq!(
            gate(&t, &search_replace_with_old_and_new(path, marker, real_new)),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "old_string sentinel must be refused even when new_string is real"
        );
        assert_eq!(
            gate(&t, &search_replace_with_old_and_new(path, real_old, marker)),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "new_string sentinel must be refused even when old_string is real"
        );
        assert_eq!(
            gate(&t, &search_replace_with_old_and_new(path, marker, marker)),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "sentinel in both old_string and new_string must be refused"
        );
        assert_eq!(
            gate(
                &t,
                &search_replace_with_old_and_new(SESSION_PLAN_ULID_PATH, marker, real_new)
            ),
            PlanEditGate::RejectSupersededPlanPlaceholder,
            "plan-<ulid>.md old_string sentinel must be refused"
        );
        assert_eq!(
            gate(
                &t,
                &search_replace_with_old_and_new(path, real_old, real_new)
            ),
            PlanEditGate::Allow,
            "a real plan.md search_replace must still pass the gate"
        );

        let write_msg = super::plan_mode_placeholder_plan_write_rejected_message();
        let write_lower = write_msg.to_lowercase();
        assert!(
            write_lower.contains("write the full plan"),
            "write refuse copy must tell the model to write the full plan, got {write_msg:?}"
        );
        assert!(
            write_lower.contains("placeholder"),
            "write refuse copy must name the placeholder, got {write_msg:?}"
        );
        const SEARCH_REPLACE_REFUSE_OLD: &str =
            "tool arguments contained the elided-history marker in old_string.";
        const SEARCH_REPLACE_REFUSE_NEW: &str =
            "tool arguments contained the elided-history marker in new_string.";
        assert!(
            !write_msg.contains(SEARCH_REPLACE_REFUSE_OLD)
                && !write_msg.contains(SEARCH_REPLACE_REFUSE_NEW)
                && !write_msg.contains("elided-history marker"),
            "write refuse copy must stay the full-plan wording, not the search_replace field copy, got {write_msg:?}"
        );
    }
}
#[cfg(test)]
mod plan_approval_helper_tests {
    use super::{
        PlanApprovalOutcome, ResumeAction, ext_method_no_client, ext_method_recv_failed,
        mid_turn_approved_tool_result, mid_turn_decision, questions_plan_message,
        resume_action_for, revise_plan_message,
    };
    use xai_grok_tools::implementations::grok_build::exit_plan_mode::ExitPlanModeExtResponse;
    fn resp(outcome: &str) -> ExitPlanModeExtResponse {
        ExitPlanModeExtResponse {
            outcome: outcome.into(),
            feedback: None,
        }
    }
    #[test]
    fn outcome_from_response_maps_known_and_fails_closed() {
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("approved")),
            PlanApprovalOutcome::Approved
        );
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("abandoned")),
            PlanApprovalOutcome::Abandoned
        );
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("cancelled")),
            PlanApprovalOutcome::Cancelled
        );
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("questions")),
            PlanApprovalOutcome::Questions
        );
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("approve")),
            PlanApprovalOutcome::Cancelled
        );
        assert_eq!(
            PlanApprovalOutcome::from_response(&resp("")),
            PlanApprovalOutcome::Cancelled
        );
    }
    #[test]
    fn ext_method_no_client_defaults_false_for_untagged_error() {
        assert!(!ext_method_no_client(&xai_acp_lib::acp_internal_error(
            "unrelated internal error"
        )));
    }
    #[test]
    fn ext_method_recv_failed_matches_tagged_recv_and_is_not_no_client() {
        let err = xai_acp_lib::acp_internal_error(
            "unable to receive 'ext_method' response, channel closed",
        )
        .data(serde_json::json!({"xaiAcpChannelFailure": "recv_failed"}));
        assert!(ext_method_recv_failed(&err));
        assert!(!ext_method_no_client(&err));
    }
    #[test]
    fn ext_method_no_client_matches_tagged_send_and_is_not_recv() {
        let err =
            xai_acp_lib::acp_internal_error("unable to send 'ext_method' request, channel closed")
                .data(serde_json::json!({"xaiAcpChannelFailure": "send_failed"}));
        assert!(ext_method_no_client(&err));
        assert!(!ext_method_recv_failed(&err));
    }
    #[test]
    fn revise_plan_message_includes_feedback_when_present() {
        let with = revise_plan_message("use async");
        assert!(with.contains("The user said:"));
        assert!(with.contains("use async"));
    }
    #[test]
    fn resume_action_maps_each_outcome() {
        assert_eq!(
            resume_action_for(PlanApprovalOutcome::Approved, None),
            ResumeAction::LeaveAndImplement(super::PLAN_APPROVED_IMPLEMENT_MESSAGE.to_string())
        );
        let notes = "Love it! Execute now.";
        match resume_action_for(PlanApprovalOutcome::Approved, Some(notes.to_string())) {
            ResumeAction::LeaveAndImplement(text) => {
                let implement = super::PLAN_APPROVED_IMPLEMENT_MESSAGE;
                assert_eq!(
                    text,
                    format!("{implement}\n\n{notes}"),
                    "non-empty feedback must be appended after the implement sentence and not dropped"
                );
                assert!(
                    text.starts_with(implement),
                    "None feedback stays the implement sentence only; notes follow it"
                );
                assert!(text.contains(notes), "feedback must not be dropped: {text}");
            }
            other => panic!("expected LeaveAndImplement, got {other:?}"),
        }
        assert_eq!(
            resume_action_for(PlanApprovalOutcome::Abandoned, Some("ignored".into())),
            ResumeAction::LeaveOnly
        );
        match resume_action_for(PlanApprovalOutcome::Cancelled, Some("tweak it".into())) {
            ResumeAction::StayAndRevise(text) => assert!(text.contains("tweak it")),
            other => panic!("expected StayAndRevise, got {other:?}"),
        }
        match resume_action_for(PlanApprovalOutcome::Questions, Some("why Redis?".into())) {
            ResumeAction::StayAndAnswer(text) => {
                assert!(text.contains("why Redis?"));
                assert!(text.contains("not requesting a rewrite"));
            }
            other => panic!("expected StayAndAnswer, got {other:?}"),
        }
    }

    #[test]
    fn mid_turn_approve_tool_result_is_implement_facing_not_present_only() {
        let body = mid_turn_approved_tool_result();
        assert!(
            body.contains("The user approved the plan. Implement"),
            "mid-turn Approve must tell the model to implement: {body}"
        );
        assert!(
            !body.contains("do not implement yet") && !body.contains("NOT operator approval"),
            "mid-turn Approve must not deliver the present-only tool body: {body}"
        );
    }

    /// Intercept wiring: Approve must complete the parked tool via
    /// `mid_turn_decision`. A helper-only string check would still pass if
    /// the match fell through to present-only `ExitPlanModeTool`.
    #[test]
    fn mid_turn_approve_intercept_completes_parked_tool_not_exit_plan_mode_tool() {
        let decision =
            mid_turn_decision(PlanApprovalOutcome::Approved, None, true, "exit_plan_mode");
        assert!(
            decision.completes_parked_tool,
            "Approve must complete the parked tool, not run present-only ExitPlanModeTool"
        );
        assert!(
            decision.leave_plan_mode,
            "Approve must leave plan mode instead of falling through to ExitPlanModeTool"
        );
        assert!(
            decision
                .message
                .contains("The user approved the plan. Implement"),
            "Approve intercept must be implement-facing: {}",
            decision.message
        );
        assert!(
            !decision.message.contains("do not implement yet")
                && !decision.message.contains("NOT operator approval"),
            "Approve intercept must not use the present-only tool body: {}",
            decision.message
        );
    }

    #[test]
    fn questions_plan_message_is_not_revise_and_forbids_rewrite() {
        let empty = questions_plan_message("");
        assert!(
            empty.contains("clarifying question"),
            "empty questions message must name clarifying intent: {empty}"
        );
        assert!(
            !empty.contains("revise the plan"),
            "questions must not use the revise framing: {empty}"
        );
        assert!(
            empty.contains("Do not rewrite plan.md"),
            "questions must forbid plan rewrite: {empty}"
        );
        let with = questions_plan_message("why Redis?");
        assert!(with.contains("why Redis?"));
    }
}
#[cfg(test)]
mod wait_interrupt_tests {
    use super::{
        BlockingWaitGuard, WaitInterruptCause, is_interruptible_wait_tool,
        should_flush_held_queue_before_wait,
    };
    #[test]
    fn interrupted_wait_result_does_not_consume_the_waited_task() {
        let result = super::interrupted_wait_tool_result(
            &serde_json::json!({"task_ids": ["bg-running"], "timeout_ms": 120_000}),
            WaitInterruptCause::HumanInterjection,
        );
        assert!(
            xai_grok_tools::reminders::task_completion::consumed_completion_ids(&result.output)
                .is_empty()
        );
    }
    #[test]
    fn wait_start_flush_skips_queue_mode_and_active_goals() {
        assert!(should_flush_held_queue_before_wait(true, true, false));
        assert!(
            !should_flush_held_queue_before_wait(true, false, false),
            "queue mode must keep follow-ups held across a wait"
        );
        assert!(
            !should_flush_held_queue_before_wait(true, true, true),
            "an active goal wait is not sendable; promoting would abort it immediately"
        );
        assert!(!should_flush_held_queue_before_wait(false, true, false));
    }
    #[test]
    fn interruptible_wait_tool_only_when_timeout_positive() {
        assert!(is_interruptible_wait_tool(
            "get_command_or_subagent_output",
            &serde_json::json!({"task_ids": ["t"], "timeout_ms": 120_000})
        ));
        assert!(!is_interruptible_wait_tool(
            "get_task_output",
            &serde_json::json!({"task_ids": ["t"], "timeout_ms": 0})
        ));
        assert!(!is_interruptible_wait_tool(
            "get_task_output",
            &serde_json::json!({"task_ids": ["t"]})
        ));
        assert!(is_interruptible_wait_tool(
            "wait_commands_or_subagents",
            &serde_json::json!({"task_ids": ["t"]})
        ));
        assert!(!is_interruptible_wait_tool(
            "read_file",
            &serde_json::json!({"target_file": "/tmp/x"})
        ));
    }
    /// `BlockingWaitGuard` counts nested waits; drop always decrements.
    #[test]
    fn blocking_wait_guard_counts_and_restores_on_drop() {
        use std::sync::Arc;
        let depth = Arc::new(crate::tools::tool_context::BlockingWaitState::new());
        {
            let _g1 = BlockingWaitGuard::enter(depth.clone());
            assert_eq!(depth.depth(), 1);
            {
                let _g2 = BlockingWaitGuard::enter(depth.clone());
                assert_eq!(depth.depth(), 2);
            }
            assert_eq!(depth.depth(), 1);
        }
        assert_eq!(depth.depth(), 0, "drop must restore");
    }
    /// An aborted wait future must not leak the depth count.
    #[tokio::test(start_paused = true)]
    async fn blocking_wait_guard_decrements_when_future_aborted() {
        use std::sync::Arc;
        let depth = Arc::new(crate::tools::tool_context::BlockingWaitState::new());
        let inner = depth.clone();
        let task = tokio::spawn(async move {
            let _g = BlockingWaitGuard::enter(inner);
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        });
        tokio::task::yield_now().await;
        assert_eq!(depth.depth(), 1);
        task.abort();
        let _ = task.await;
        assert_eq!(depth.depth(), 0, "abort must not leak");
    }
    #[test]
    fn blocking_wait_guard_reset_is_generation_scoped() {
        use std::sync::Arc;
        let depth = Arc::new(crate::tools::tool_context::BlockingWaitState::new());
        let old = BlockingWaitGuard::enter(depth.clone());
        assert_eq!(depth.depth(), 1);
        depth.reset();
        let new = BlockingWaitGuard::enter(depth.clone());
        assert_eq!(depth.depth(), 1);
        drop(old);
        assert_eq!(
            depth.depth(),
            1,
            "old-generation drop must not consume the new wait"
        );
        drop(new);
        assert_eq!(depth.depth(), 0);
    }
}
