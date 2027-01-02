use agent_client_protocol::v1::schema as acp;
use xai_acp_lib::AcpResult;

pub use xai_grok_tools::implementations::grok_build::exit_plan_mode::{
    ExitPlanModeExtRequest, ExitPlanModeExtResponse,
};

use crate::views::prompt_widget::{PromptWidget, StashedPrompt};

/// Placeholder body for the plan-approval preview when `exit_plan_mode` parks with no plan content.
/// No content means a missing/empty `plan.md`, or a whitespace-only body. Must be non-empty after
/// trim so `LineViewerState::open_markdown_content` accepts it; empty bodies are rejected there.
pub const EMPTY_PLAN_PLACEHOLDER: &str = "\
# No plan written yet

The agent exited plan mode without writing a plan.

- **Approve**: leave plan mode and start implementing
- **Request changes**: send the agent back to planning
- **Quit**: abandon and turn plan mode off
";

/// Status while Revise unparked and the agent is rewriting `plan.md`
/// (waiting for a new `exit_plan_mode` present). Not idle click ceremony.
pub const PLAN_REVISING_STATUS: &str = "Revising plan...";

/// Status while Clarify unparked and the agent is answering without a new
/// present yet. Same no-idle-chrome contract as revise-in-flight.
pub const PLAN_WAITING_UPDATED_STATUS: &str = "Waiting for updated plan...";

/// Status while a plan-update turn is rewriting `plan.md` (second `/plan`
/// prompt). Isolated Preview stays docked as rewriting-wait. Idle Approve
/// / Comment / Revise / Exit do not arm. Empty Enter never Approves.
pub const PLAN_REWRITE_WAIT_STATUS: &str = "Rewriting plan...";

/// Isolated Preview heading while a plan-update turn is in flight.
pub const PLAN_REWRITE_WAIT_HEADING: &str = "Rewriting the plan";

/// Status-line label while plan mode is active without a live reverse-request.
pub const PLAN_IDLE_REVIEW_STATUS: &str = "Plan written. Click or /view-plan";

/// Toast when a parked plan offers Approve, Revise, and Shift+Tab.
pub const PLAN_IDLE_REVIEW_TOAST: &str =
    "Side panel open. Approve, Revise, or Shift+Tab to leave plan mode.";

/// Toast when freeform Enter cannot attach to a live plan-feedback channel.
pub const PLAN_FEEDBACK_QUEUE_TOAST: &str =
    "No live plan feedback channel. Message will queue as a normal follow-up.";

/// Human scrollback line when decisive Revise unparks with no freeform notes.
pub const PLAN_REVISE_HUMAN_LINE: &str = "Revise the plan";

/// Short status that used to paint while a plan was parked and the side
/// panel was shut. Do not return this while the composer is Enter:send.
pub const PLAN_READY_STATUS: &str = "Plan ready";

/// Synthetic tool_call_id for local idle decision park (no shell reverse-request).
pub const IDLE_PLAN_DECISION_TOOL_CALL_ID: &str = "local-idle-plan-decision";

/// Model-facing text after a real plan-panel Approve with no live waiter.
/// Mid-turn Approve uses the same sentence in the shell tool result.
pub const PLAN_APPROVED_IMPLEMENT_MESSAGE: &str =
    "The user approved the plan. Implement the plan in plan.md.";

/// Lead-in when Approve sends typed review comments with the implement turn.
pub const PLAN_APPROVED_REVIEW_COMMENTS_LEAD: &str =
    "The user approved the plan with the following review comments:";

/// Isolated Preview body for `/plan --soft` before `exit_plan_mode` writes
/// the secondary plan. Must be non-empty after trim. Must not copy leftover
/// primary `plan.md`.
pub const SECONDARY_PLAN_PLACEHOLDER: &str = "\
# Secondary plan

Soft planning. This Isolated Preview is a secondary plan. It does not reset the primary session plan.md.

- Empty Enter never Approves
- Comment then Approve works after exit_plan_mode writes this secondary plan
";

/// Isolated Preview body while L1 is researching and drafting the plan.
/// Must be non-empty after trim so `LineViewerState::open_markdown_content` accepts it.
pub const SECONDARY_PLAN_DRAFTING_PLACEHOLDER: &str = "\
# Drafting plan

L1 is researching and drafting this plan. Work starts only after Approve.
";

/// Isolated Preview drafting copy is not exclusive `/plan` park.
pub fn is_isolated_preview_drafting_placeholder(body: &str) -> bool {
    let body = body.trim();
    body == SECONDARY_PLAN_DRAFTING_PLACEHOLDER.trim()
        || body.contains("Work starts only after Approve.")
}

/// Isolated Preview body while a plan-update turn is rewriting `plan.md`.
pub fn isolated_preview_rewrite_wait_markdown(operator_prompt: &str) -> String {
    let quoted = operator_prompt
        .trim()
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let quoted = if quoted.is_empty() {
        "> (empty)".to_string()
    } else {
        quoted
    };
    format!(
        "# {PLAN_REWRITE_WAIT_HEADING}\n\n\
         Isolated Preview is waiting while the mill rewrites `plan.md` from this Operator prompt:\n\n\
         {quoted}\n\n\
         Idle Approve, Comment, Revise, and Exit are not armed. Empty Enter never Approves.\n"
    )
}

/// What decisive plan feedback is waiting on before decision chrome re-arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanFeedbackInFlight {
    /// Revise (ACP cancelled / Interject rewrite).
    Revising,
    /// Clarify (ACP questions / Interject answer-only).
    Clarifying,
    /// `/plan` extra Operator text / plan-update turn. Isolated Preview
    /// stays docked as rewriting-wait until a new `exit_plan_mode` present.
    Updating,
}

impl PlanFeedbackInFlight {
    /// Status-line label while this feedback is in flight (no live park).
    pub fn status_label(self) -> &'static str {
        match self {
            Self::Revising => PLAN_REVISING_STATUS,
            Self::Clarifying => PLAN_WAITING_UPDATED_STATUS,
            Self::Updating => PLAN_REWRITE_WAIT_STATUS,
        }
    }
}

/// Empty Updating wait yields when a real session plan file is already
/// written. A non-empty Operator prompt stays quoted on rewrite-wait.
/// Revise stays on rewrite-wait. A secondary plan stays on rewrite-wait.
/// Leftover bodies that still say why the agent stopped, or that name
/// TECH.md, are not that saved plan.
pub fn rewrite_wait_should_yield_to_plan_file(
    kind: PlanFeedbackInFlight,
    operator_prompt: &str,
    plan_file_body: Option<&str>,
    shows_secondary_plan: bool,
) -> bool {
    if shows_secondary_plan || !matches!(kind, PlanFeedbackInFlight::Updating) {
        return false;
    }
    if !operator_prompt.trim().is_empty() {
        return false;
    }
    plan_file_body.is_some_and(|body| {
        let trimmed = body.trim();
        !trimmed.is_empty()
            && !trimmed.contains("why the agent stopped")
            && !trimmed.contains("TECH.md")
    })
}

/// Toast shown when `exit_plan_mode` parks approval and auto-opens the
/// non-capturing side panel (default soft park).
///
/// Empty plans use an active decision prompt instead of "Waiting…", so the UI doesn't look stuck when there is no preview body to open.
pub fn plan_approval_status_label(has_plan: bool) -> &'static str {
    if has_plan {
        "Plan ready. Side panel open"
    } else {
        "No plan written: approve or request changes"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanApprovalFocus {
    Preview,
    Prompt,
    Commenting,
}

/// What freeform Enter on the plan-approval prompt means.
///
/// - **Comment**: comment composer hub. Enter does not decide. Click
///   Approve, Clarify, or Revise to attach the typed comment.
/// - **Revise**: ACP `"cancelled"` after typed notes (or comments) on Enter.
/// - **Questions** (`?` clarify): ACP `"questions"`; answer read-only; do not rewrite.
/// - **ApproveNotes**: ACP `"approved"` + notes via the Approve button or Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlanPromptIntent {
    #[default]
    Revise,
    Questions,
    ApproveNotes,
    Comment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanReviewSource {
    Inline,
    FileBacked,
}

/// A revision request is not an outcome: the review reopens and plan mode stays on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanReviewOutcome {
    Approved,
    Abandoned,
}

/// In-turn reviews hold an ext-method channel. After-turn reviews never do.
/// Answering an in-turn review leaves this as `InTurn(None)`.
pub enum ReviewOrigin {
    InTurn(Option<tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>>),
    AfterTurn,
}

#[derive(Debug, Clone)]
pub struct PlanComment {
    pub id: u64,
    pub line_range: std::ops::Range<usize>,
    pub text: String,
}

pub struct PlanApprovalViewState {
    pub tool_call_id: String,
    pub has_plan: bool,
    pub plan_content: Option<String>,
    pub source: PlanReviewSource,
    pub stashed_prompt: StashedPrompt,
    pub origin: ReviewOrigin,

    pub focus: PlanApprovalFocus,
    /// Semantic for Prompt Enter with non-empty text (or comments).
    pub prompt_intent: PlanPromptIntent,
    pub comments: Vec<PlanComment>,
    pub next_comment_id: u64,
    pub editing_comment_id: Option<u64>,
    pub commenting_range: Option<std::ops::Range<usize>>,

    /// Composer saved while a line comment is open. Same widget as
    /// `AgentView.prompt`. Empty text is not "no stash": `stashed_feedback_held`
    /// is that flag, so a blank composer is not replaced by a later comment.
    pub stashed_feedback_prompt: PromptWidget,
    /// Set when `stashed_feedback_prompt` holds the composer, including
    /// a blank one. Not a second character buffer.
    pub stashed_feedback_held: bool,
    /// Last non-slash Revise / Comment box. Same `PromptWidget` as the L1
    /// composer. Text is inserted with `PromptWidget::set_text`, not a
    /// side `String`. Survives `/view-plan`, pane close, and resume replace.
    pub feedback_draft: PromptWidget,
    /// Comment CTA Enter already stashed this compose for ride-Approve.
    /// Keystroke snapshots also write `feedback_draft`; they must not count
    /// as that Enter. A later matching Enter still SendPrompt.
    pub comment_held_from_enter: bool,
    /// Keep-draft is the next Operator turn because Isolated Preview was
    /// closed, reopened, or restored after close. Live present `stash()` is
    /// not this: idle notes already in the Operator box at present ride
    /// click Approve as review comments.
    pub keep_draft_is_next_operator_turn: bool,
    /// Local idle decision park: no live `exit_plan_mode` reverse-request.
    /// Approve / Revise / Quit still work; Revise Interjects a rewrite.
    pub is_local_idle_decision: bool,
}

impl PlanApprovalViewState {
    pub fn new(
        request: ExitPlanModeExtRequest,
        stashed_prompt: StashedPrompt,
        response_tx: tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>,
    ) -> Self {
        Self::with_source(
            request,
            PlanReviewSource::Inline,
            stashed_prompt,
            response_tx,
        )
    }

    pub fn with_source(
        request: ExitPlanModeExtRequest,
        source: PlanReviewSource,
        stashed_prompt: StashedPrompt,
        response_tx: tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>,
    ) -> Self {
        let plan_content = request.plan_content.filter(|s| !s.trim().is_empty());
        let has_plan = plan_content.is_some();
        Self {
            tool_call_id: request.tool_call_id,
            has_plan,
            plan_content,
            source,
            stashed_prompt,
            origin: ReviewOrigin::InTurn(Some(response_tx)),
            focus: PlanApprovalFocus::Preview,
            prompt_intent: PlanPromptIntent::Revise,
            comments: Vec::new(),
            next_comment_id: 0,
            editing_comment_id: None,
            commenting_range: None,
            stashed_feedback_prompt: PromptWidget::new(),
            stashed_feedback_held: false,
            feedback_draft: PromptWidget::new(),
            comment_held_from_enter: false,
            keep_draft_is_next_operator_turn: false,
            is_local_idle_decision: false,
        }
    }

    /// CreatePlan already ended; no ext method to answer.
    pub fn after_turn(
        tool_call_id: String,
        plan_content: String,
        stashed_prompt: StashedPrompt,
    ) -> Self {
        let plan_content = (!plan_content.trim().is_empty()).then_some(plan_content);
        let has_plan = plan_content.is_some();
        PlanApprovalViewState {
            tool_call_id,
            has_plan,
            plan_content,
            source: PlanReviewSource::Inline,
            stashed_prompt,
            origin: ReviewOrigin::AfterTurn,
            focus: PlanApprovalFocus::Preview,
            prompt_intent: PlanPromptIntent::Revise,
            comments: Vec::new(),
            next_comment_id: 0,
            editing_comment_id: None,
            commenting_range: None,
            stashed_feedback_prompt: PromptWidget::new(),
            stashed_feedback_held: false,
            feedback_draft: PromptWidget::new(),
            comment_held_from_enter: false,
            keep_draft_is_next_operator_turn: false,
            is_local_idle_decision: false,
        }
    }

    /// Local decision park when plan mode is idle with a plan body but no
    /// live `exit_plan_mode` reverse-request. Same side-panel CTAs; decisions
    /// leave plan mode / Interject rather than ACP outcomes. Starts on
    /// Preview so first paint is idle Comment, not comment-flow Clarify.
    pub fn for_idle_decision(plan_content: Option<String>) -> Self {
        let plan_content = plan_content.filter(|s| !s.trim().is_empty());
        let has_plan = plan_content.is_some();
        Self {
            tool_call_id: IDLE_PLAN_DECISION_TOOL_CALL_ID.to_owned(),
            has_plan,
            plan_content,
            source: PlanReviewSource::FileBacked,
            stashed_prompt: StashedPrompt::default(),
            origin: ReviewOrigin::AfterTurn,
            focus: PlanApprovalFocus::Preview,
            prompt_intent: PlanPromptIntent::Revise,
            comments: Vec::new(),
            next_comment_id: 0,
            editing_comment_id: None,
            commenting_range: None,
            stashed_feedback_prompt: PromptWidget::new(),
            stashed_feedback_held: false,
            feedback_draft: PromptWidget::new(),
            comment_held_from_enter: false,
            keep_draft_is_next_operator_turn: false,
            is_local_idle_decision: true,
        }
    }

    /// Install planning notes with the L1 composer method (`set_text`).
    /// One write. The letter a stays the letter a. Empty clears the widget.
    pub fn set_feedback_draft_text(&mut self, text: &str) {
        self.feedback_draft.set_text(text);
    }

    /// Non-empty draft text, or `None` when the widget is blank.
    /// Blank matches the old `Option::None` snapshot.
    pub fn feedback_draft_nonempty(&self) -> Option<&str> {
        let text = self.feedback_draft.text();
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Move `stashed` into the planning widget. Marks the stash held even
    /// when the composer text is empty.
    pub fn store_stashed_feedback(&mut self, stashed: StashedPrompt) {
        self.stashed_feedback_prompt.restore(stashed);
        self.stashed_feedback_held = true;
    }

    /// True when commenting has not yet saved the composer here.
    pub fn stashed_feedback_is_absent(&self) -> bool {
        !self.stashed_feedback_held
    }

    /// Take the held composer back. `None` when nothing was stored.
    /// The widget is cleared with `set_text` after `stash`, so the text
    /// lives in the returned snapshot, not in a side buffer.
    pub fn take_stashed_feedback(&mut self) -> Option<StashedPrompt> {
        if !self.stashed_feedback_held {
            return None;
        }
        self.stashed_feedback_held = false;
        let taken = self.stashed_feedback_prompt.stash();
        self.stashed_feedback_prompt.set_text("");
        Some(taken)
    }

    pub fn format_feedback(&self, freeform: Option<&str>) -> String {
        let mut parts: Vec<String> = self
            .comments
            .iter()
            .map(|comment| match self.source {
                PlanReviewSource::Inline => {
                    let label = if comment.line_range.len() == 1 {
                        format!("Proposed plan line {}:", comment.line_range.start)
                    } else {
                        format!(
                            "Proposed plan lines {}-{}:",
                            comment.line_range.start,
                            comment.line_range.end - 1
                        )
                    };
                    let snippets =
                        inline_plan_snippets(self.plan_content.as_deref(), &comment.line_range);
                    format!("{label}\n{snippets}\n\nComment:\n{}", comment.text)
                }
                PlanReviewSource::FileBacked => format_file_backed_plan_comment(comment),
            })
            .collect();

        if let Some(text) = freeform
            && !text.trim().is_empty()
        {
            let text = match (self.source, self.comments.is_empty()) {
                (PlanReviewSource::Inline, false) => format!("Additional feedback:\n{text}"),
                _ => text.to_owned(),
            };
            parts.push(text);
        }

        parts.join("\n\n")
    }
}

pub fn send_exit_plan_response(
    tx: tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>,
    outcome: &str,
    feedback: Option<String>,
) {
    let feedback = feedback.filter(|f| !f.trim().is_empty());
    let resp = ExitPlanModeExtResponse {
        outcome: outcome.into(),
        feedback,
    };
    let raw = serde_json::value::to_raw_value(&resp)
        .expect("ExitPlanModeExtResponse serialization should not fail");
    tx.send(Ok(acp::ExtResponse::new(raw.into()))).ok();
}

fn send_ext_response(
    tx: Option<tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>>,
    outcome: &str,
    feedback: Option<String>,
) -> bool {
    let Some(tx) = tx else {
        return false;
    };
    send_exit_plan_response(tx, outcome, feedback);
    true
}

impl PlanApprovalViewState {
    pub fn is_after_turn(&self) -> bool {
        matches!(self.origin, ReviewOrigin::AfterTurn)
    }

    pub fn is_in_turn(&self) -> bool {
        matches!(self.origin, ReviewOrigin::InTurn(_))
    }

    /// Live `exit_plan_mode` waiter. Taken responses and after-turn reviews are not live.
    pub fn has_live_ext_waiter(&self) -> bool {
        matches!(self.origin, ReviewOrigin::InTurn(Some(_)))
    }

    fn take_response_tx(
        &mut self,
    ) -> Option<tokio::sync::oneshot::Sender<AcpResult<acp::ExtResponse>>> {
        match &mut self.origin {
            ReviewOrigin::InTurn(tx) => tx.take(),
            ReviewOrigin::AfterTurn => None,
        }
    }

    /// `feedback` is the review comment attached to this approval.
    /// Approve with a typed comment passes that text. Empty Approve passes None.
    pub fn send_approved(&mut self, feedback: Option<String>) -> bool {
        send_ext_response(self.take_response_tx(), "approved", feedback)
    }

    pub fn send_abandoned(&mut self) -> bool {
        send_ext_response(self.take_response_tx(), "abandoned", None)
    }

    pub fn send_cancelled(&mut self, feedback: Option<String>) -> bool {
        send_ext_response(self.take_response_tx(), "cancelled", feedback)
    }

    /// Clarifying questions — plan mode stays Active; shell injects answer-only turn.
    pub fn send_questions(&mut self, feedback: Option<String>) -> bool {
        send_ext_response(self.take_response_tx(), "questions", feedback)
    }

    pub fn send_stale_cancel(&mut self) -> bool {
        self.send_cancelled(None)
    }
}

fn format_file_backed_plan_comment(comment: &PlanComment) -> String {
    let range = if comment.line_range.len() == 1 {
        format!("@plan.md:{}", comment.line_range.start)
    } else {
        format!(
            "@plan.md:{}-{}",
            comment.line_range.start,
            comment.line_range.end - 1
        )
    };
    format!("{range}\n{}", comment.text)
}

pub(crate) fn inline_plan_snippets(
    plan_content: Option<&str>,
    range: &std::ops::Range<usize>,
) -> String {
    let Some(plan_content) = plan_content else {
        return "> [plan content unavailable]".to_owned();
    };
    let lines: Vec<&str> = plan_content.lines().collect();
    if range.start == 0 || range.start >= range.end || range.start > lines.len() {
        return "> [selected lines unavailable]".to_owned();
    }

    let Some(start) = range.start.checked_sub(1) else {
        return "> [selected lines unavailable]".to_owned();
    };
    let end = range.end.saturating_sub(1).min(lines.len());
    if end < range.start {
        return "> [selected lines unavailable]".to_owned();
    }

    let Some(snippet) = lines.get(start..end) else {
        return "> [selected lines unavailable]".to_owned();
    };
    snippet
        .iter()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn format_plan_comments(comments: &[PlanComment], plan_content: Option<&str>) -> String {
    comments
        .iter()
        .map(|comment| {
            let label = if comment.line_range.len() == 1 {
                format!("Proposed plan line {}:", comment.line_range.start)
            } else {
                format!(
                    "Proposed plan lines {}-{}:",
                    comment.line_range.start,
                    comment.line_range.end - 1
                )
            };
            let snippets = inline_plan_snippets(plan_content, &comment.line_range);
            format!("{label}\n{snippets}\n\nComment:\n{}", comment.text)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_state() -> (
        PlanApprovalViewState,
        tokio::sync::oneshot::Receiver<AcpResult<acp::ExtResponse>>,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call_123".into(),
            plan_content: Some("# Plan\n\n## Step 1\nDo something".into()),
            soft_plan_identity: None,
        };
        let state = PlanApprovalViewState::new(
            request,
            StashedPrompt {
                text: "stashed text".into(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            },
            tx,
        );
        (state, rx)
    }

    #[test]
    fn test_send_approved() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_approved(None));
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(
            parsed.get("outcome").and_then(|v| v.as_str()),
            Some("approved")
        );
        assert!(parsed.get("feedback").is_none());
    }

    #[test]
    fn test_send_cancelled_with_feedback() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_cancelled(Some("fix auth flow".into())));
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(
            parsed.get("outcome").and_then(|v| v.as_str()),
            Some("cancelled")
        );
        assert_eq!(
            parsed.get("feedback").and_then(|v| v.as_str()),
            Some("fix auth flow")
        );
    }

    #[test]
    fn test_send_cancelled_without_feedback() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_cancelled(None));
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(
            parsed.get("outcome").and_then(|v| v.as_str()),
            Some("cancelled")
        );
        assert!(parsed.get("feedback").is_none());
    }

    #[test]
    fn test_send_questions_with_feedback() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_questions(Some("Why Redis?".into())));
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(
            parsed.get("outcome").and_then(|v| v.as_str()),
            Some("questions"),
            "clarifying questions send the questions outcome"
        );
        assert_eq!(
            parsed.get("feedback").and_then(|v| v.as_str()),
            Some("Why Redis?")
        );
    }

    #[test]
    fn test_send_cancelled_empty_feedback_is_none() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_cancelled(Some("   ".into())));
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(parsed["outcome"], "cancelled");
        assert!(parsed.get("feedback").is_none());
    }

    #[test]
    fn test_send_stale_cancel() {
        let (mut state, mut rx) = make_test_state();
        assert!(state.send_stale_cancel());
        let resp = rx.try_recv().expect("should receive response");
        let raw = resp.expect("should be Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("should be valid JSON");
        assert_eq!(
            parsed.get("outcome").and_then(|v| v.as_str()),
            Some("cancelled")
        );
        assert!(parsed.get("feedback").is_none());
    }

    #[test]
    fn test_double_send_returns_false() {
        let (mut state, _rx) = make_test_state();
        assert!(state.send_approved(None));
        assert!(!state.send_approved(None));
        assert!(!state.send_cancelled(None));
    }

    #[test]
    fn after_turn_review_has_no_ext_method() {
        let mut state = PlanApprovalViewState::after_turn(
            "CreatePlan".into(),
            "# Plan".into(),
            StashedPrompt {
                text: String::new(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            },
        );
        assert!(state.is_after_turn());
        assert!(state.has_plan);
        assert!(!state.send_approved(None));
        assert!(!state.send_abandoned());
    }

    #[test]
    fn test_constructor_defaults() {
        let (state, _rx) = make_test_state();
        assert_eq!(state.tool_call_id, "call_123");
        assert!(state.has_plan);
        assert_eq!(
            state.plan_content.as_deref(),
            Some("# Plan\n\n## Step 1\nDo something")
        );
        assert_eq!(state.source, PlanReviewSource::Inline);
        assert_eq!(state.stashed_prompt.text, "stashed text");
        assert!(state.is_in_turn());
        assert_eq!(state.focus, PlanApprovalFocus::Preview);
        assert!(state.comments.is_empty());
        assert_eq!(state.next_comment_id, 0);
        assert!(state.editing_comment_id.is_none());
        assert!(state.commenting_range.is_none());
        assert!(!state.stashed_feedback_held);
        assert!(state.stashed_feedback_prompt.text().is_empty());
        assert!(state.feedback_draft.text().is_empty());
    }

    fn make_empty_plan_state() -> (
        PlanApprovalViewState,
        tokio::sync::oneshot::Receiver<AcpResult<acp::ExtResponse>>,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call_456".into(),
            plan_content: None,
            soft_plan_identity: None,
        };
        let state = PlanApprovalViewState::new(
            request,
            StashedPrompt {
                text: "stashed".into(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            },
            tx,
        );
        (state, rx)
    }

    #[test]
    fn test_empty_plan_has_plan_false() {
        let (state, _rx) = make_empty_plan_state();
        assert!(!state.has_plan);
        assert!(state.plan_content.is_none());
    }

    #[test]
    fn plan_approval_status_label_distinguishes_empty() {
        assert_eq!(
            plan_approval_status_label(true),
            "Plan ready. Side panel open"
        );
        assert_eq!(
            plan_approval_status_label(false),
            "No plan written: approve or request changes"
        );
        assert!(
            PLAN_IDLE_REVIEW_TOAST.contains("Side panel open")
                && PLAN_IDLE_REVIEW_TOAST.contains("Approve")
                && PLAN_IDLE_REVIEW_TOAST.contains("Revise")
                && PLAN_IDLE_REVIEW_TOAST.contains("Shift+Tab"),
            "idle-review toast must name panel + decision CTAs + exit; got {PLAN_IDLE_REVIEW_TOAST:?}"
        );
        assert!(
            PLAN_IDLE_REVIEW_STATUS.contains("Click")
                && PLAN_IDLE_REVIEW_STATUS.contains("/view-plan"),
            "idle-review status must be click-discoverable; got {PLAN_IDLE_REVIEW_STATUS:?}"
        );
        assert_eq!(
            PlanFeedbackInFlight::Revising.status_label(),
            PLAN_REVISING_STATUS
        );
        assert_eq!(
            PlanFeedbackInFlight::Clarifying.status_label(),
            PLAN_WAITING_UPDATED_STATUS
        );
        assert!(
            PLAN_REVISING_STATUS.contains("Revising")
                && !PLAN_REVISING_STATUS.contains("Click")
                && !PLAN_REVISING_STATUS.contains("/view-plan"),
            "revising status must not be idle click ceremony; got {PLAN_REVISING_STATUS:?}"
        );
        assert!(
            PLAN_WAITING_UPDATED_STATUS.contains("Waiting")
                && !PLAN_WAITING_UPDATED_STATUS.contains("Click"),
            "waiting status must not be idle click ceremony; got {PLAN_WAITING_UPDATED_STATUS:?}"
        );
        assert!(
            PLAN_FEEDBACK_QUEUE_TOAST.to_lowercase().contains("queue"),
            "queue toast must mention queue; got {PLAN_FEEDBACK_QUEUE_TOAST:?}"
        );
        // Placeholder must be non-empty so the line viewer accepts it.
        assert!(!EMPTY_PLAN_PLACEHOLDER.trim().is_empty());
        assert!(
            PLAN_FEEDBACK_QUEUE_TOAST.to_lowercase().contains("queue"),
            "queue toast must mention queue; got {PLAN_FEEDBACK_QUEUE_TOAST:?}"
        );
        assert_eq!(PLAN_REVISE_HUMAN_LINE, "Revise the plan");
    }

    #[test]
    fn test_empty_plan_whitespace_only() {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call_789".into(),
            plan_content: Some("   \n\n  ".into()),
            soft_plan_identity: None,
        };
        let state = PlanApprovalViewState::new(
            request,
            StashedPrompt {
                text: "stashed".into(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            },
            tx,
        );
        assert!(!state.has_plan);
        assert!(state.plan_content.is_none());
    }

    #[test]
    fn inline_plan_feedback_quotes_selected_line_snippets() {
        let (mut state, _rx) = make_test_state();
        state.plan_content = Some("alpha\nbravo\ncharlie\ndelta".into());
        state.comments.push(PlanComment {
            id: 0,
            line_range: 2..3,
            text: "rewrite this".into(),
        });
        state.comments.push(PlanComment {
            id: 1,
            line_range: 3..5,
            text: "combine these".into(),
        });

        let feedback = state.format_feedback(Some("overall note"));

        assert_eq!(
            feedback,
            "Proposed plan line 2:\n> bravo\n\nComment:\nrewrite this\n\nProposed plan lines 3-4:\n> charlie\n> delta\n\nComment:\ncombine these\n\nAdditional feedback:\noverall note"
        );
    }

    #[test]
    fn inline_plan_feedback_handles_out_of_range_lines() {
        let (mut state, _rx) = make_test_state();
        state.plan_content = Some("alpha".into());
        state.comments.push(PlanComment {
            id: 0,
            line_range: 9..10,
            text: "where is this".into(),
        });

        assert_eq!(
            state.format_feedback(None),
            "Proposed plan line 9:\n> [selected lines unavailable]\n\nComment:\nwhere is this"
        );
    }

    #[test]
    fn file_backed_plan_feedback_keeps_plan_md_references() {
        let (mut state, _rx) = make_test_state();
        state.source = PlanReviewSource::FileBacked;
        state.plan_content = Some("alpha\nbravo".into());
        state.comments.push(PlanComment {
            id: 0,
            line_range: 1..3,
            text: "keep file ref".into(),
        });

        assert_eq!(
            state.format_feedback(Some("freeform")),
            "@plan.md:1-2\nkeep file ref\n\nfreeform"
        );
    }
}
