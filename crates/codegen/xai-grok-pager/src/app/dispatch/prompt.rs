//! Prompt and bash-command submission dispatchers and reload-window helpers.

use crate::slash::commands::doctor as doctor_src;

use super::auth::{
    apply_nested_resume_copy_outcome, scrollback_has_recent_context_too_large,
    scrollback_has_recent_disk_full, scrollback_has_recent_reauth_prompt,
    scrollback_has_recent_request_failed,
};
use super::billing::is_credit_limit_error;
use super::ctx::{get_active_agent_mut, visible_agent_mut, with_active_agent};
use super::interject;
use super::queue::{
    apply_turn_start_shim, attach_prompt_state_to_last_queued, immediate_server_send_eligible,
    maybe_drain_queue, note_peek_page_flip, push_and_page_flip, push_server_queue_echo,
    retire_optimistic_echo,
};
use super::router::dispatch;
use super::turn::finish_turn_view;
use super::voice::{merge_prompt_with_voice_interim, voice_stop_on_submit};
use crate::app::actions::{Action, DoctorFixTarget, Effect};
use crate::app::agent::{AgentCommand, AgentId, AgentState};
use crate::app::agent_view::AgentView;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::cancel_latency::TurnEnd;
use crate::notifications::{NotificationEvent, NotificationEventKind};
use crate::scrollback::block::RenderBlock;
use crate::scrollback::blocks::{MemoryCommandKind, SessionEvent};
use crate::slash::command::DoctorRequest;
use crate::views::plan_approval_view::PlanFeedbackInFlight;
use agent_client_protocol::v1::schema as acp;
use xai_grok_telemetry::session_ctx::log_event;

/// Shared by every submit guard that refuses while the session reconnects.
pub(super) const RECONNECTING_NOTICE: &str = "Reconnecting, please wait...";

pub(super) use crate::app::agent_view::{
    BUILD_IN_FLIGHT_ABANDON_NOTICE, BUILD_IN_FLIGHT_REVISE_NOTICE, LEAVE_PLAN_REVISE_NOTICE,
};
pub(super) const LEAVE_PLAN_BUILD_NOTICE: &str =
    "Wait for plan mode to finish switching before building the plan.";

/// Chat kind for the next create: CLI `--chat` (`app.chat_mode`) or one-shot
/// `/chat` (`deferred_startup.pending_chat`, consumed here).
pub(super) fn consume_chat_kind(app: &mut AppView) -> bool {
    let pending = std::mem::take(&mut app.deferred_startup.pending_chat);
    app.chat_mode || pending
}

/// The prompt is always pushed to the queue first.
/// It does nothing special for auth or session lifecycle: it reuses the exact `NewSession` / `SendPrompt` actions the welcome screen dispatches.
/// `NewSession` is only dispatched when no session is active yet; a `--resume`/`-c`/`-w` session started earlier in startup is reused.
pub(crate) fn dispatch_initial_prompt(app: &mut AppView, prompt: String) -> Vec<Effect> {
    let mut effects = Vec::new();
    if matches!(app.active_view, ActiveView::Welcome) {
        // Same leave-home path as interactive send (Always worktree, draft swap).
        effects.extend(super::session::lifecycle::leave_welcome_for_session(app));
    } else if !matches!(app.active_view, ActiveView::Agent(_)) {
        effects.extend(dispatch(Action::NewSession, app));
    }
    if matches!(app.active_view, ActiveView::Welcome) {
        // Workspace ACK / create failed: replay after the gate, do not drop.
        app.deferred_startup.prompt = Some(prompt);
        return effects;
    }
    effects.extend(dispatch(Action::SendPrompt(prompt), app));
    effects
}

pub(super) fn collect_live_doctor_report_for_terminal(
    app: &AppView,
    agent_id: AgentId,
    terminal: &crate::terminal::TerminalContext,
) -> Option<crate::diagnostics::DiagnosticReport> {
    let agent = app.agents.get(&agent_id)?;
    let mut report = doctor_src::DoctorCommand::report_for_terminal(
        terminal,
        app.screen_mode,
        crate::diagnostics::TuiRuntimeRequest {
            workspace: &agent.session.cwd,
            notification_method: app.notification_service.config().method,
            notification_protocol: app.notification_service.protocol(),
            notification_condition: app.notification_service.config().condition,
        },
    );
    if crate::app::voice_mode_enabled() {
        crate::diagnostics::apply_voice_probe(&mut report, true);
    }
    Some(report)
}

fn doctor_fix_target(agent: &AgentView) -> DoctorFixTarget {
    DoctorFixTarget {
        agent_id: agent.session.id,
        session_id: agent.session.session_id.clone(),
        session_binding_epoch: agent.session_binding_epoch,
        cwd: agent.session.cwd.clone(),
    }
}

pub(super) fn dispatch_doctor(request: DoctorRequest, app: &mut AppView) -> Vec<Effect> {
    let ActiveView::Agent(agent_id) = app.active_view else {
        return vec![];
    };
    let terminal = crate::terminal::terminal_context().clone();
    let Some(report) = collect_live_doctor_report_for_terminal(app, agent_id, &terminal) else {
        return vec![];
    };

    match request {
        DoctorRequest::Report => {
            if let Some(agent) = app.agents.get_mut(&agent_id) {
                agent.scrollback.push_block(RenderBlock::system(
                    crate::diagnostics::format_doctor(&report),
                ));
            }
        }
        DoctorRequest::ListFixes | DoctorRequest::Fix(_) => {
            let Some(agent) = app.agents.get(&agent_id) else {
                return vec![];
            };
            let target = doctor_fix_target(agent);
            return vec![Effect::PlanDoctorFix {
                target,
                report: Box::new(report),
                terminal,
                request,
            }];
        }
    }
    vec![]
}

pub(super) fn open_doctor_fix_question(
    app: &mut AppView,
    target: DoctorFixTarget,
    plan: Box<crate::diagnostics::FixPlan>,
) {
    use crate::views::question_view::{LocalQuestionKind, QuestionViewState};
    use xai_grok_tools::implementations::grok_build::ask_user_question::{
        Question, QuestionOption,
    };

    let Some(agent) = app.agents.get_mut(&target.agent_id) else {
        return;
    };
    if agent.question_view.is_some() {
        agent.scrollback.push_block(RenderBlock::system(
            "Close the current question before applying this fix.",
        ));
        return;
    }
    let preview = crate::diagnostics::format_fix_preview(&plan);
    let question = Question {
        question: "Apply this fix?".to_owned(),
        options: vec![
            QuestionOption {
                label: "Apply".to_owned(),
                description: "Make the changes shown above.".to_owned(),
                preview: Some(preview),
                id: None,
            },
            QuestionOption {
                label: "Cancel".to_owned(),
                description: "Do not change the configuration.".to_owned(),
                preview: None,
                id: None,
            },
        ],
        multi_select: Some(false),
        id: None,
    };
    let stashed = agent.prompt.stash();
    let state = QuestionViewState::new("doctor-fix".to_owned(), vec![question], stashed)
        .with_local_kind(LocalQuestionKind::DoctorFix { target, plan })
        .with_no_freeform();
    agent.install_local_question(state);
    agent.prompt.set_text("");
}

pub(super) fn dispatch_execute_plan(
    app: &mut AppView,
    plan_file_content: String,
    plan_file_uri: Option<String>,
) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    // Same gate as send/bash: do not mark TurnRunning or fire ExecutePlan on a dead ACP channel.
    if app.reconnect_pending {
        agent.show_toast(RECONNECTING_NOTICE);
        return vec![];
    }
    let Some(session_id) = agent.session.session_id.clone() else {
        agent.show_toast(super::ctx::NO_SESSION_NOTICE);
        return vec![];
    };
    if !agent.session.state.is_idle() {
        agent.show_toast("Wait for the current turn to end before building the plan.");
        return vec![];
    }
    // Shift+Tab / set_mode Off stages leave-Plan first. Approve must not
    // start ExecutePlan while that switch can still clear last_plan.
    if agent.plan_mode_pending == Some(false) {
        agent.show_toast(LEAVE_PLAN_BUILD_NOTICE);
        return vec![];
    }
    let prompt_id = uuid::Uuid::new_v4().to_string();
    // Stay mounted until the worker accepts. Local gates are not that
    // signal: a later refuse must not record approved or drop comments.
    agent.begin_local_turn(&prompt_id);
    // No local user row: `start_turn` armed echo-skip for a prompt we never pushed.
    // The daemon's execute-plan kickoff is the initiating message (same as cron/adopt).
    agent.session.tracker.clear_user_echo_skip();
    agent.set_execute_plan_prompt(prompt_id.clone());
    vec![Effect::ExecutePlan {
        agent_id: id,
        session_id,
        prompt_id,
        plan_file_content,
        plan_file_uri,
    }]
}

pub(in crate::app::dispatch) const LOAD_FAILED_NOTICE: &str =
    "This session didn't open. Open it again with /resume, or start a new one with /new.";

/// A tab whose session never opened has nothing to send to, so its prompt or command would queue forever.
fn refuse_if_load_failed(app: &mut AppView, id: AgentId) -> bool {
    let minimal = app.screen_mode.is_minimal();
    app.agents
        .get_mut(&id)
        .is_some_and(|agent| refuse_on_failed_tab(agent, minimal))
}

/// Minimal mode shows no toasts, so the notice goes to the scrollback there.
fn refuse_on_failed_tab(agent: &mut AgentView, minimal: bool) -> bool {
    if !agent.load_failed {
        return false;
    }
    if minimal {
        agent
            .scrollback
            .push_block(RenderBlock::system(LOAD_FAILED_NOTICE.to_owned()));
    } else {
        agent.show_toast(LOAD_FAILED_NOTICE);
    }
    true
}

pub(super) fn dispatch_send_prompt(app: &mut AppView, text: String) -> Vec<Effect> {
    crate::unified_log::info(
        "prompt.enqueue",
        None,
        Some(serde_json::json!({"len": text.len()})),
    );
    dispatch_send_prompt_inner(
        app, text, /* consume_input */ true, /* literal */ false,
        /* is_follow_up */ false,
    )
}

/// Post-turn revise: keep approve/build open until the inner send is accepted.
/// Reconnect, a missing session, an in-flight build, and other inner aborts
/// must not toast "sent" or drop the review. Notes are literal so slash
/// commands and exit aliases go to the model instead of running as pager
/// commands (same as `SubmitFollowUp`).
pub(super) fn dispatch_revise_plan(
    app: &mut AppView,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    // `send_plan_feedback` already drained these bytes onto the action. Put
    // them back on a refuse so a dropped revise does not lose the screenshot.
    // The send path stamps Action images onto the outgoing request
    // (`SendPromptBlocks` / `SendInterject` blocks) and does not round-trip
    // through `insert_image`. The pre-review draft stays on the review stash.
    if app.reconnect_pending {
        restore_plan_revise_images(app, images);
        if let Some(agent) = get_active_agent_mut(app) {
            agent.show_toast(RECONNECTING_NOTICE);
        } else {
            app.show_toast(RECONNECTING_NOTICE);
        }
        return vec![];
    }
    let (has_post_turn_review, build_in_flight, leave_plan_pending) = match app.active_view {
        ActiveView::Agent(id) => app.agents.get(&id).map_or((false, false, false), |agent| {
            (
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| pav.is_after_turn()),
                agent.execute_plan.is_some(),
                agent.plan_mode_pending == Some(false),
            )
        }),
        _ => (false, false, false),
    };
    if has_post_turn_review && leave_plan_pending {
        restore_plan_revise_images(app, images);
        if let Some(agent) = get_active_agent_mut(app) {
            agent.show_toast(LEAVE_PLAN_REVISE_NOTICE);
        } else {
            app.show_toast(LEAVE_PLAN_REVISE_NOTICE);
        }
        return vec![];
    }
    if has_post_turn_review && build_in_flight {
        restore_plan_revise_images(app, images);
        if let Some(agent) = get_active_agent_mut(app) {
            agent.show_toast(BUILD_IN_FLIGHT_REVISE_NOTICE);
        } else {
            app.show_toast(BUILD_IN_FLIGHT_REVISE_NOTICE);
        }
        return vec![];
    }
    let stamp_text = (!images.is_empty()).then(|| text.clone());
    let dispatched = dispatch_send_prompt_with_outcome(
        app, text, /* consume_input */ false, /* literal */ true,
        /* is_follow_up */ false,
    );
    if has_post_turn_review
        && dispatched.outcome.accepted_for_revise()
        && let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        agent.commit_post_turn_plan_revised();
    }
    if dispatched.outcome.accepted_for_revise() {
        if let Some(stamp_text) = stamp_text {
            stamp_plan_revise_images_onto_send(app, dispatched.effects, stamp_text, images)
        } else {
            dispatched.effects
        }
    } else {
        restore_plan_revise_images(app, images);
        dispatched.effects
    }
}

/// Put drained plan-turn chips back on the composer when a revise is refused.
fn restore_plan_revise_images(app: &mut AppView, images: Vec<crate::prompt_images::PastedImage>) {
    if images.is_empty() {
        return;
    }
    if let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        for image in images {
            let _ = agent.prompt.insert_image(image);
        }
    }
}

/// Stamp Action images onto the outgoing send. Same shape as
/// [`interject::dispatch_interject`]: image-bearing requests become
/// [`Effect::SendPromptBlocks`] (or `SendInterject` / `SendPromptNow` blocks).
fn stamp_plan_revise_images_onto_send(
    app: &mut AppView,
    mut effects: Vec<Effect>,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    if images.is_empty() {
        return effects;
    }
    let cwd = match app.active_view {
        ActiveView::Agent(id) => app.agents.get(&id).map(|agent| agent.session.cwd.clone()),
        _ => None,
    };
    let build = crate::prompt_images::build_content_blocks_with_workspace_report_ref(
        text.clone(),
        &images,
        cwd.as_deref(),
    );
    let notice = if let Some(agent) = get_active_agent_mut(app) {
        if let Some(queued) = agent.session.pending_prompts.back_mut()
            && queued.images.is_empty()
            && queued.text == text
        {
            queued.images = images;
        }
        agent.skipped_image_send_notice(&build.skipped_display_numbers)
    } else {
        None
    };
    app.pending_image_notices.extend(notice);
    let blocks = build.blocks;
    for effect in &mut effects {
        match effect {
            Effect::SendPrompt {
                agent_id,
                session_id,
                prompt_id,
                ..
            } => {
                *effect = Effect::SendPromptBlocks {
                    agent_id: *agent_id,
                    session_id: session_id.clone(),
                    blocks: blocks.clone(),
                    prompt_id: prompt_id.clone(),
                };
                break;
            }
            Effect::SendInterject {
                blocks: dest_blocks,
                ..
            } => {
                *dest_blocks = Some(blocks.clone());
                break;
            }
            Effect::SendPromptNow {
                blocks: dest_blocks,
                ..
            }
            | Effect::SendPromptBlocks {
                blocks: dest_blocks,
                ..
            } => {
                *dest_blocks = blocks.clone();
                break;
            }
            _ => {}
        }
    }
    effects
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptSendOutcome {
    None,
    Sent,
    Enqueued,
    Interjected,
}

impl PromptSendOutcome {
    fn accepted_for_revise(self) -> bool {
        matches!(self, Self::Sent | Self::Enqueued | Self::Interjected)
    }
}

struct PromptDispatchResult {
    effects: Vec<Effect>,
    outcome: PromptSendOutcome,
}

fn dispatch_send_prompt_with_outcome(
    app: &mut AppView,
    text: String,
    consume_input: bool,
    literal: bool,
    is_follow_up: bool,
) -> PromptDispatchResult {
    let queue_before = match app.active_view {
        ActiveView::Agent(id) => app
            .agents
            .get(&id)
            .map_or(0, |agent| agent.session.queue_len()),
        _ => 0,
    };
    let effects = dispatch_send_prompt_inner(app, text, consume_input, literal, is_follow_up);
    let outcome = classify_prompt_send(&effects, app, queue_before);
    PromptDispatchResult { effects, outcome }
}

fn classify_prompt_send(
    effects: &[Effect],
    app: &AppView,
    queue_before: usize,
) -> PromptSendOutcome {
    if effects
        .iter()
        .any(|effect| matches!(effect, Effect::SendInterject { .. }))
    {
        return PromptSendOutcome::Interjected;
    }
    if effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::SendPrompt { .. }
                | Effect::SendPromptNow { .. }
                | Effect::SendPromptBlocks { .. }
        )
    }) {
        return PromptSendOutcome::Sent;
    }
    let Some(agent) = (match app.active_view {
        ActiveView::Agent(id) => app.agents.get(&id),
        _ => None,
    }) else {
        return PromptSendOutcome::None;
    };
    if agent.session.session_id.is_some()
        && agent.session.queue_len() > queue_before
        && agent
            .session
            .pending_prompts
            .back()
            .is_some_and(|queued| queued.kind == crate::app::agent::QueueEntryKind::Prompt)
    {
        return PromptSendOutcome::Enqueued;
    }
    PromptSendOutcome::None
}

/// Clear the active prompt into the stash (Esc Esc).
///
/// The draft goes to the stash, not the recall list. `Ctrl+S` is how it comes back.
pub(super) fn dispatch_clear_prompt(app: &mut AppView) -> Vec<Effect> {
    with_active_agent(app, |agent| {
        // Recoverable with the stash chord, but Esc-Esc is a discard: it never comes back on its own.
        agent.stash_prompt_draft(crate::app::agent_view::StashCause::ClearedDraft);
    });
    vec![]
}

/// Open the prompt-history search panel on the active agent (composer as the filter query).
/// Dispatched by `/history`; the slash pipeline has already cleared the composer, so the panel opens with an empty query.
pub(super) fn dispatch_open_history_search(app: &mut AppView) -> Vec<Effect> {
    with_active_agent(app, |agent| {
        let history = agent.combined_prompt_history();
        let current_text = agent.prompt.text().to_string();
        let opened = agent
            .prompt
            .history_search
            .activate(&history, &current_text);
        if !opened {
            // Matcher thread didn't start: the overlay stays closed on purpose (nothing could ever populate it)
            tracing::debug!("history search unavailable: matcher spawn failed");
        }
    });
    vec![]
}

/// Show the "ctrl+z to undo" hint after the user wiped a substantial draft.
/// Gated by the per-tip `contextual_hints.undo` gate (default ON).
/// The ephemeral-tip seen gate caps it at `UNDO_TIP_SEEN_CAP` shows per session (in-memory `app.tip_seen_counts`); nothing is persisted to disk.
pub(super) fn dispatch_show_undo_tip(app: &mut AppView) -> Vec<Effect> {
    if !app.contextual_hints.undo {
        return vec![];
    }
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    // Shows and increments the per-session count in place (no disk write).
    // Emit the impression only when the tip actually took the slot (mirrors the `tip.shown` gate), so gated no-ops and TTL refreshes don't count
    if agent.show_ephemeral_tip(
        crate::tips::clear_detector::undo_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::Undo,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
    vec![]
}

/// Show the one-shot "Tight on space? Try /compact-mode" hint after the first stable agent-view draw landed in the small-screen band.
/// The trigger gates on the band and user compact OFF; see `AppView::maybe_trigger_small_screen_tip`.
/// Called directly from the draw-path trigger, not routed as an `Action`, so it returns `()` and "no effects from draw" holds structurally.
pub(in crate::app) fn show_small_screen_tip(app: &mut AppView) {
    if !app.contextual_hints.small_screen {
        return;
    }
    let ActiveView::Agent(id) = app.active_view else {
        return;
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return;
    };
    // Impression only when the tip actually takes the slot (mirrors undo/plan).
    if agent.show_ephemeral_tip(
        crate::tips::small_screen::small_screen_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::SmallScreen,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
}

/// Show the existing one-shot SSH discovery tip, redirected to `/doctor`.
pub(in crate::app) fn show_ssh_wrap_tip(app: &mut AppView) {
    if !app.contextual_hints.ssh_wrap {
        return;
    }
    let ActiveView::Agent(id) = app.active_view else {
        return;
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return;
    };
    if agent.show_ephemeral_tip(
        crate::tips::ssh_wrap::ssh_wrap_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::SshWrap,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
}

pub(super) fn dispatch_show_plan_nudge(app: &mut AppView) -> Vec<Effect> {
    if !app.contextual_hints.plan_mode {
        return vec![];
    }
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    // Shows and increments the per-session count in place (no disk write).
    // Impression counts only on a real show (see `dispatch_show_undo_tip`).
    if agent.show_ephemeral_tip(
        crate::tips::plan_nudge::plan_nudge_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::PlanMode,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
    vec![]
}

/// After a fold/nav double-click on scrollback, tip that Word select lives in `/settings`. Gated by `contextual_hints.word_select` (default ON).
/// `/settings`. Gated by `contextual_hints.word_select` (default ON).
pub(super) fn dispatch_show_word_select_tip(app: &mut AppView) -> Vec<Effect> {
    if !app.contextual_hints.word_select {
        return vec![];
    }
    // Already on word_select: the tip would be wrong or redundant
    if crate::appearance::cache::load_keep_text_selection().selects_word() {
        return vec![];
    }
    let Some(agent) = visible_agent_mut(&mut app.agents, app.active_view) else {
        return vec![];
    };
    if agent.show_ephemeral_tip(
        crate::tips::word_select::word_select_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::WordSelect,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
    // Snapshot the prompt as of this double-click (also on a same-key TTL refresh: a new double-click is a new moment)
    // Any later divergence (typed, pasted, dropped) refuses the chord and retires the tip
    // A no-show gated by the seen cap leaves the slot to another tip and skips this
    if agent.ephemeral_tip.current_key() == Some(crate::tips::word_select::WORD_SELECT_TIP_KEY) {
        agent.word_select_tip_prompt_snapshot = Some(agent.prompt.text().to_string());
    }
    vec![]
}

/// Gate + telemetry + show for one view. Tick path is the only caller.
pub(in crate::app) fn present_export_copy_tip(
    agent: &mut AgentView,
    seen_counts: &mut std::collections::HashMap<&'static str, u32>,
    gate: bool,
) -> bool {
    if !gate {
        return false;
    }
    // Already on screen: that timer owns the slot (do not refresh TTL or re-count).
    if agent.ephemeral_tip.current_key() == Some(crate::tips::export_copy::EXPORT_COPY_TIP_KEY) {
        return false;
    }
    let shown = agent.show_ephemeral_tip(crate::tips::export_copy::export_copy_tip(), seen_counts);
    if shown {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::ExportCopy,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
    shown
}

/// Accept the word-select tip via its advertised chord.
/// Retires the tip so one impression maps to at most one acceptance.
/// No-op unless the tip is on screen: the chord is tip-scoped and must not become a global setting toggle.
pub(super) fn dispatch_accept_word_select_tip(app: &mut AppView) -> Vec<Effect> {
    let Some(agent) = get_active_agent_mut(app) else {
        return vec![];
    };
    if agent.ephemeral_tip.current_key() != Some(crate::tips::word_select::WORD_SELECT_TIP_KEY) {
        return vec![];
    }
    agent
        .ephemeral_tip
        .clear(crate::tips::word_select::WORD_SELECT_TIP_KEY);
    agent.word_select_tip_prompt_snapshot = None;
    log_event(xai_grok_telemetry::events::ContextualTip {
        tip: xai_grok_telemetry::events::ContextualTipKind::WordSelect,
        action: xai_grok_telemetry::events::ContextualTipAction::Accepted,
    });
    super::settings::setters::set_keep_text_selection(
        app,
        crate::appearance::TextSelection::WordSelect,
    )
}

/// Transient `Queued · Enter to send now` after a mid-turn queue. Skipped when the dock is active, since its Queued section surfaces the same queue; still fires when the dock is off.
/// the dock is active, since its Queued section surfaces the same queue; still
/// fires when the dock is off.
fn maybe_show_send_now_tip(app: &mut AppView) {
    if !app.contextual_hints.send_now {
        return;
    }
    let ActiveView::Agent(id) = app.active_view else {
        return;
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return;
    };
    // `dock_on` (dock enabled with room to paint), not `dock_shown`: the queue
    // we just added flips `dock_shown` true only on the next render, but the
    // dock will surface it, so the tip is redundant now.
    if agent.dock_on {
        return;
    }
    if agent.show_ephemeral_tip(
        crate::tips::send_now::send_now_tip(),
        &mut app.tip_seen_counts,
    ) {
        log_event(xai_grok_telemetry::events::ContextualTip {
            tip: xai_grok_telemetry::events::ContextualTipKind::SendNow,
            action: xai_grok_telemetry::events::ContextualTipAction::Shown,
        });
    }
}

/// Mid-turn Enter interjects when the turn can take it. If interject
/// produces no effect (no session, L3 overlay refuse), enqueue locally
/// instead of clearing the composer into nowhere.
///
/// Never wipe the composer unless interject sent or local enqueue landed.
fn enqueue_if_interject_dropped(
    app: &mut AppView,
    id: AgentId,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    let send_text = if crate::slash::queue_schedule::plan_slash_is_update_turn(&text) {
        crate::slash::queue_schedule::plan_description_from_command(&text)
            .unwrap_or_else(|| text.clone())
    } else {
        text.clone()
    };
    let effects = interject::dispatch_interject(app, send_text.clone(), images.clone());
    let Some(agent) = app.agents.get_mut(&id) else {
        return effects;
    };
    if mill_work_continues_after_isolated_preview(&text) {
        agent.leave_or_reread_isolated_preview_after_mill_continues();
    } else if crate::slash::queue_schedule::plan_slash_is_update_turn(&text) {
        agent
            .enter_isolated_preview_rewrite_wait_quoted(PlanFeedbackInFlight::Updating, &send_text);
    }
    let sent = effects
        .iter()
        .any(|e| matches!(e, Effect::SendInterject { .. }));
    let mut enqueued = false;
    if !sent {
        agent.append_prompt_wal(
            xai_grok_shell::session::prompt_wal::PromptWalKind::Queue,
            &send_text,
            &images,
        );
        agent.start_pending_live_prompt_task(&send_text);
        let qid = agent.session.next_queue_id;
        agent.session.next_queue_id += 1;
        agent
            .session
            .pending_prompts
            .push_back(crate::app::agent::QueuedPrompt {
                images,
                ..crate::app::agent::QueuedPrompt::plain(
                    qid,
                    send_text.clone(),
                    crate::app::agent::QueueEntryKind::Prompt,
                )
            });
        persist_pending_prompts(agent);
        enqueued = agent
            .session
            .pending_prompts
            .iter()
            .any(|p| p.text == send_text);
    }
    if sent || enqueued {
        agent.prompt.set_text("");
        agent.clear_sent_human_from_plan_feedback_draft(&send_text);
    } else if agent.prompt.text().trim() != text.trim()
        && agent.prompt.text().trim() != send_text.trim()
    {
        agent.prompt.set_text(&text);
        agent.persist_unsent_composer_draft_now();
    }
    effects
}

/// Prompt ids for /goal clear sent while another turn is running.
/// Their responses must not finish or otherwise change the running turn.
const MID_TURN_GOAL_CLEAR_PROMPT_PREFIX: &str = "mid-turn-goal-clear-";

/// /goal clear while a turn is running: dismiss the card now and send the
/// shell builtin immediately, without interjecting or cancelling anything.
/// Nested work keeps running.
fn send_goal_clear_without_interject(
    app: &mut AppView,
    id: AgentId,
    text: String,
    consume_input: bool,
) -> Vec<Effect> {
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    agent.show_goal_detail = false;
    if let Some(g) = agent.goal_state.take() {
        agent.last_cleared_goal_id = Some(g.goal_id);
    }
    let Some(session_id) = agent.session.session_id.clone() else {
        // No session can receive the command yet; keep the queued fallback.
        agent.append_prompt_wal(
            xai_grok_shell::session::prompt_wal::PromptWalKind::Queue,
            &text,
            &[],
        );
        agent.start_pending_live_prompt_task(&text);
        agent.session.enqueue_prompt(text.clone());
        if consume_input {
            let (_, images, chip_elements) = agent.prompt.stash().into_submission();
            let mut untaken = attach_prompt_state_to_last_queued(
                agent,
                images,
                chip_elements,
                &mut app.pending_image_notices,
            );
            crate::prompt_images::drain_and_cleanup(
                crate::prompt_images::SessionPathPolicy::Preserve,
                &mut untaken,
            );
            agent.prompt.set_text("");
            agent.clear_sent_human_from_plan_feedback_draft(&text);
        }
        persist_pending_prompts(agent);
        return vec![];
    };

    let command = "/goal clear".to_string();
    let prompt_id = format!(
        "{MID_TURN_GOAL_CLEAR_PROMPT_PREFIX}{}",
        uuid::Uuid::new_v4()
    );
    agent.append_prompt_wal(
        xai_grok_shell::session::prompt_wal::PromptWalKind::Send,
        &command,
        &[],
    );
    if consume_input {
        let (_, mut images, _) = agent.prompt.stash().into_submission();
        if !images.is_empty() {
            app.pending_image_notices
                .push(agent.images_dropped_by_command_notice(
                    images.len(),
                    crate::app::agent_view::ImagesDroppedBy::SlashAction("goal".into()),
                ));
        }
        crate::prompt_images::drain_and_cleanup(
            crate::prompt_images::SessionPathPolicy::Preserve,
            &mut images,
        );
        agent.prompt.set_text("");
        agent.clear_sent_human_from_plan_feedback_draft(&text);
    }
    vec![Effect::SendPrompt {
        agent_id: id,
        session_id,
        text: command,
        prompt_id,
        skill_token_ranges: Vec::new(),
    }]
}

/// Nested specialist finish must not close Isolated Preview. `/plan`
/// extra text is a plan-update turn. A leftover slash-palette `/` is not
/// mill continue. Auto-run `/implement` must not vanish a pane with a live waiter.
fn mill_work_continues_after_isolated_preview(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let token = trimmed.trim_end_matches('/');
    if token.is_empty() {
        return false;
    }
    if matches!(token, "/view-plan" | "/show-plan" | "/plan-view") {
        return false;
    }
    if token == "/plan" || trimmed.starts_with("/plan ") {
        return false;
    }
    if crate::app::auto_implement::is_implement_command_sentence(trimmed)
        || crate::app::auto_implement::is_implement_command_sentence(token)
    {
        return true;
    }
    !trimmed.starts_with('/')
}

/// True when operator text names this live subagent (description, tag, full or short id).
fn text_names_subagent(text: &str, info: &crate::app::subagent::SubagentInfo) -> bool {
    let hay = text.to_ascii_lowercase();
    let sid = info.child_session_id.as_ref();
    let aid = info.subagent_id.as_ref();
    if !sid.is_empty() && hay.contains(&sid.to_ascii_lowercase()) {
        return true;
    }
    if !aid.is_empty() && aid != sid && hay.contains(&aid.to_ascii_lowercase()) {
        return true;
    }
    if sid.len() >= 8 && hay.contains(&sid[..8].to_ascii_lowercase()) {
        return true;
    }
    if aid.len() >= 8 && aid != sid && hay.contains(&aid[..8].to_ascii_lowercase()) {
        return true;
    }
    let (tag, clean) = crate::app::subagent::parse_tag_prefix(info.description.as_ref());
    let clean = clean.trim();
    if clean.len() >= 3 && hay.contains(&clean.to_ascii_lowercase()) {
        return true;
    }
    if let Some(tag) = tag {
        let tag = tag.trim();
        if tag.len() >= 3 && hay.contains(&tag.to_ascii_lowercase()) {
            return true;
        }
    }
    false
}

/// Main-thread text that names exactly one live L2. Ambiguous matches stay on L1.
/// An L3 specialist is not a target.
pub(super) fn resolve_uniquely_named_live_l2(
    agent: &AgentView,
    text: &str,
) -> Option<acp::SessionId> {
    let child_ids: std::collections::HashSet<&str> = agent
        .subagent_sessions
        .values()
        .map(|info| info.child_session_id.as_ref())
        .collect();
    let matches: Vec<_> = agent
        .subagent_sessions
        .values()
        .filter(|info| info.is_running())
        .filter(|info| !info.attempt.depth.is_some_and(|d| d >= 2))
        .filter(|info| {
            !matches!(
                info.attempt.parent_session_id.as_deref(),
                Some(parent) if child_ids.contains(parent)
            )
        })
        .filter(|info| text_names_subagent(text, info))
        .collect();
    if matches.len() != 1 {
        return None;
    }
    Some(acp::SessionId::new(
        matches
            .first()
            .expect("index out of bounds")
            .child_session_id
            .as_ref(),
    ))
}

fn persist_pending_prompts(agent: &mut crate::app::agent_view::AgentView) {
    agent.drop_stale_queue_occupancy_with_chat_history();
    let Some(sid) = agent.session.session_id.as_ref() else {
        return;
    };
    let cwd = agent.session.cwd.to_string_lossy();
    let rows: Vec<_> = agent
        .session
        .pending_prompts
        .iter()
        .map(|prompt| {
            xai_grok_shell::session::unsent_prompt_draft::pending_prompts::PersistedQueuedPrompt {
                id: prompt.id,
                text: prompt.text.clone(),
                kind: prompt.kind.as_label().to_string(),
            }
        })
        .collect();
    let _ = xai_grok_shell::session::unsent_prompt_draft::pending_prompts::write_pending_prompts_with_fsync(
        cwd.as_ref(),
        sid.0.as_ref(),
        &rows,
        xai_grok_shell::session::unsent_prompt_draft::pending_prompts::PENDING_PROMPTS_QUEUE_SNAPSHOT_FSYNC,
    );
}

fn queue_kind_from_label(label: &str) -> crate::app::agent::QueueEntryKind {
    match label {
        "command" => crate::app::agent::QueueEntryKind::Command,
        "bash_command" => crate::app::agent::QueueEntryKind::BashCommand,
        _ => crate::app::agent::QueueEntryKind::Prompt,
    }
}

fn collapse_consecutive_queue_bodies(agent: &mut crate::app::agent_view::AgentView) {
    let mut kept = std::collections::VecDeque::new();
    for prompt in agent.session.pending_prompts.drain(..) {
        let duplicate = kept
            .back()
            .is_some_and(|prev: &crate::app::agent::QueuedPrompt| {
                let trimmed = prompt.text.trim();
                !trimmed.is_empty() && prev.text.trim() == trimmed
            });
        if !duplicate {
            kept.push_back(prompt);
        }
    }
    agent.session.pending_prompts = kept;
}

impl crate::app::agent_view::AgentView {
    pub(crate) fn persist_pending_prompts(&mut self) {
        persist_pending_prompts(self);
    }

    /// Scrollback Human turns are stale queue occupancy. `continue_prior_work`
    /// rows stay. Nested sessions are not queue rows.
    pub(crate) fn drop_stale_queue_occupancy(&mut self) {
        self.drop_stale_queue_occupancy_inner(false);
    }

    /// Same drop, plus `chat_history.jsonl` when live scrollback was compacted away.
    pub(crate) fn drop_stale_queue_occupancy_with_chat_history(&mut self) {
        self.drop_stale_queue_occupancy_inner(true);
    }

    fn drop_stale_queue_occupancy_inner(&mut self, include_chat_history: bool) {
        let needles = self.committed_human_turn_texts(true, include_chat_history);
        let matches = |text: &str| {
            needles.iter().any(|recorded| {
                xai_grok_shell::session::prompt_wal::operator_text_matches_recorded(text, recorded)
            })
        };
        self.session.pending_prompts.retain(|prompt| {
            prompt.continue_prior_work
                || prompt.kind != crate::app::agent::QueueEntryKind::Prompt
                || !matches(&prompt.text)
        });
        self.shared_queue
            .retain(|wire| wire.kind != "prompt" || !matches(&wire.text));
        collapse_consecutive_queue_bodies(self);
    }

    pub(crate) fn restore_pending_prompts_from_disk(&mut self) {
        let Some(sid) = self.session.session_id.as_ref() else {
            return;
        };
        let cwd = self.session.cwd.to_string_lossy();
        let Ok(rows) =
            xai_grok_shell::session::unsent_prompt_draft::pending_prompts::load_pending_prompts(
                cwd.as_ref(),
                sid.0.as_ref(),
            )
        else {
            return;
        };
        if self.session.pending_prompts.is_empty() {
            self.session.pending_prompts = rows
                .into_iter()
                .map(|row| {
                    crate::app::agent::QueuedPrompt::plain(
                        row.id,
                        row.text,
                        queue_kind_from_label(&row.kind),
                    )
                })
                .collect();
        } else {
            let have: std::collections::HashSet<u64> = self
                .session
                .pending_prompts
                .iter()
                .map(|prompt| prompt.id)
                .collect();
            for row in rows {
                if have.contains(&row.id) {
                    continue;
                }
                self.session
                    .pending_prompts
                    .push_back(crate::app::agent::QueuedPrompt::plain(
                        row.id,
                        row.text,
                        queue_kind_from_label(&row.kind),
                    ));
            }
        }
        if let Some(max_id) = self
            .session
            .pending_prompts
            .iter()
            .map(|prompt| prompt.id)
            .max()
            && self.session.next_queue_id <= max_id
        {
            self.session.next_queue_id = max_id.saturating_add(1);
        }
        self.drop_stale_queue_occupancy_with_chat_history();
        self.sync_queue_pane();
    }

    pub(crate) fn restore_unsent_composer_draft_from_disk(&mut self) {
        let before = self.prompt.text().to_string();
        self.maybe_restore_unsent_prompt_draft();
        let restored = self.prompt.text().to_string();
        if before.trim().is_empty()
            && !restored.trim().is_empty()
            && self.plan_mode_active
            && let Some(view) = self.plan_approval_view.as_mut()
        {
            let feedback_empty = view.feedback_draft.text().trim().is_empty();
            if feedback_empty {
                view.feedback_draft.set_text(&restored);
            }
        }
    }

    pub(crate) fn committed_human_turn_texts(
        &self,
        include_scrollback: bool,
        include_chat_history: bool,
    ) -> Vec<String> {
        use crate::scrollback::block::RenderBlock;
        let mut texts = Vec::new();
        if include_scrollback {
            for idx in 0..self.scrollback.len() {
                let Some(entry) = self.scrollback.entry(idx) else {
                    continue;
                };
                let RenderBlock::UserPrompt(block) = &entry.block else {
                    continue;
                };
                texts.push(block.text.clone());
            }
        }
        if include_chat_history && let Some(sid) = self.session.session_id.as_ref() {
            let cwd = self.session.cwd.to_string_lossy();
            if let Some(history) =
                xai_grok_shell::session::prompt_wal::chat_history_path(cwd.as_ref(), sid.0.as_ref())
                    .and_then(Self::cached_chat_history_user_texts)
            {
                texts.extend(history.iter().cloned());
            }
        }
        texts
    }

    pub(crate) fn queue_text_matches_committed_human_turn(
        text: &str,
        committed: &[String],
    ) -> bool {
        committed.iter().any(|recorded| {
            xai_grok_shell::session::prompt_wal::operator_text_matches_recorded(text, recorded)
        })
    }
}

/// Body of [`dispatch_send_prompt`], parameterized over whether to consume the prompt textarea after the command is processed.
/// `consume_input = true` (Enter from the prompt) wipes the textarea, drains pending images into the queue, and inserts the text into up-arrow history.
/// The slash-command and exit-alias branches are skipped so server- or model-controlled chip text can never execute a command.
pub(super) fn dispatch_send_prompt_inner(
    app: &mut AppView,
    text: String,
    consume_input: bool,
    literal: bool,
    is_follow_up: bool,
) -> Vec<Effect> {
    let text = rewrite_submitted_implement_effort(app, text);
    dispatch_send_prompt_submission(app, text, None, consume_input, literal, is_follow_up)
}

/// Token Economy on a submitted `/implement` line. Thoroughness only.
/// Compact completion must not call this.
fn rewrite_submitted_implement_effort(app: &mut AppView, text: String) -> String {
    if !text.trim().starts_with("/implement") {
        return text;
    }
    let economic = crate::appearance::cache::load_economic_mode();
    let rewrite = crate::app::auto_implement::apply_implement_effort_for_product(&text, economic);
    if let Some(toast) = rewrite.toast.as_deref().filter(|toast| !toast.is_empty()) {
        app.show_toast(toast);
    }
    rewrite.command
}

pub(super) fn dispatch_send_prompt_submission(
    app: &mut AppView,
    text: String,
    submission: Option<crate::views::prompt_widget::StashedPrompt>,
    consume_input: bool,
    literal: bool,
    is_follow_up: bool,
) -> Vec<Effect> {
    // Submitting is a fresh intent that retires any pending double-press
    // The AppView pending-action check only resets on KEY events
    // A submit with no intervening key (mouse send, `SubmitFollowUp`, `RevisePlan`, `SendSlashCommandPreservingDraft`) would otherwise leave a stale pending action
    app.pending_action = None;

    // `/view-plan` is local. Reconnect must not toast it away, and Welcome
    // must stick the request instead of deferring the slash as a prompt.
    // The pane opens on SessionLoaded, not on this key.
    if is_view_plan_slash(&text) {
        if app.reconnect_pending {
            if let ActiveView::Agent(id) = app.active_view
                && let Some(agent) = app.agents.get_mut(&id)
            {
                agent.view_plan_requested = true;
            }
            return vec![];
        }
        if matches!(app.active_view, ActiveView::Welcome) {
            return super::modes::dispatch_show_plan(app);
        }
    }

    if app.reconnect_pending {
        app.show_toast(RECONNECTING_NOTICE);
        return vec![];
    }

    let mut prelude = Vec::new();
    if matches!(app.active_view, ActiveView::Welcome) {
        prelude = super::session::lifecycle::leave_welcome_for_session(app);
    }

    let ActiveView::Agent(id) = app.active_view else {
        if !text.trim().is_empty() {
            app.deferred_startup.prompt = Some(text);
        }
        return prelude;
    };
    // A leftover slash-palette `/` is not a prompt and not mill continue.
    // Keep Isolated Preview and the parked waiter. Do not Approve.
    if text.trim() == "/" {
        return prelude;
    }
    // A slash command is refused below only if it would queue, so `/new`, `/resume`, and `exit` still run
    let runs_locally = !literal
        && (text.trim().starts_with('/')
            || crate::slash::commands::exit::is_exit_alias(text.trim()));
    if !runs_locally && refuse_if_load_failed(app, id) {
        return prelude;
    }
    // Match the later slash path: only a line that itself starts with `/` is a command.
    // Chip-stripped text can look like `/feedback` after a leading image without being one.
    if !literal && text.trim().starts_with('/') {
        let slash_input = submission.as_ref().map_or_else(
            || {
                app.agents.get(&id).map_or_else(
                    || text.clone(),
                    |agent| agent.prompt.submitted_text_without_image_chips(&text),
                )
            },
            |submission| submission.text_without_image_chips(),
        );
        if let Some(invocation) = crate::slash::parse_invocation(slash_input.trim())
            && let Some(agent) = app.agents.get(&id)
            && let Some(command) = agent
                .prompt
                .slash_controller
                .registry()
                .get_for_dispatch(invocation.token)
        {
            let voice_owns_prompt = consume_input
                && app.voice_recording_target()
                    == Some(crate::app::app_view::VoiceTarget::Agent(id));
            if let Some(refusal) = command.submission_refusal(invocation.args, voice_owns_prompt) {
                if app.screen_mode.is_minimal() {
                    with_active_agent(app, |agent| {
                        agent
                            .scrollback
                            .push_block(RenderBlock::system(refusal.to_string()));
                    });
                } else {
                    app.show_toast(refusal);
                }
                return vec![];
            }
        }
    }

    // Promote the interim and hard-reset; merge only when consuming the composer.
    let interim = voice_stop_on_submit(app);
    let text = if consume_input {
        merge_prompt_with_voice_interim(text, interim)
    } else {
        text
    };
    let economy = xai_grok_shell::token_economy::token_economy_from_disk();
    let implement_rewrite = xai_grok_shell::token_economy::apply_implement_effort_policy(
        &text,
        crate::appearance::cache::load_economic_mode(),
        &economy,
    );
    let text = implement_rewrite.command;

    // Capture app-level fields before the mut-borrow on `agent`.
    let coding_data_sharing_opt_out_from_app = app.coding_data_retention_opt_out;
    let coding_data_sharing_lock_from_app = app.coding_data_sharing_lock();
    let show_tips_from_app = app.show_tips;
    let auto_update_from_app = app.auto_update;
    let respect_manual_folds_from_app = app.appearance.scrollback.scroll.respect_manual_folds;
    let auto_mode_gate_from_app = app.auto_mode_gate;
    let ask_user_question_timeout_enabled_from_app = app.ask_user_question_timeout_enabled;
    let voice_stt_language_from_app = app.voice_config.language.clone();
    let subagent_model_inheritance_from_app = app.subagent_model_inheritance;
    let notifications_session_recap_from_app = app.notification_service.config().session_recap;
    let notifications_session_recap_threshold_from_app = app
        .notification_service
        .config()
        .session_recap_threshold_secs;
    let features_session_recap_from_app = app.session_recap_available;
    let login_method_id_from_app = app.login_method_id.as_ref().map(|id| id.0.to_string());
    let scheduler_background_loops_for_prompt = app
        .session_loop_fire_detached
        .get(&id)
        .copied()
        .unwrap_or(false);
    let leader_mode = app.leader_mode;
    let screen_mode_is_minimal = app.screen_mode.is_minimal();
    let Some(agent) = app.agents.get_mut(&id) else {
        return prelude;
    };
    // `/unstick` is an L1 hammer. Nested overlay must not swallow it as an
    // interject or L3-unbothered toast.
    let unstick_slash = text.trim() == "/unstick" || text.trim().starts_with("/unstick ");
    if !unstick_slash {
        match interject::overlay_operator_clarify(agent) {
            interject::OverlayOperatorClarify::L3Unbothered => {
                agent.show_toast(
                    "Specialists are not interrupted. Ask the coordinator from that coordinator's view.",
                );
                // Refuse must not wipe the Human box. The Operator can Esc the
                // overlay and send again on L1 or the L2 coordinator view.
                return vec![];
            }
            interject::OverlayOperatorClarify::L2(_) => {
                // `/goal` is GoalSet, not an L2 interject string.
                if !crate::slash::queue_schedule::is_goal_slash(&text) {
                    // Same clear contract as bare mid-turn Enter: after a successful
                    // interject (or local enqueue fallback), the composer must not
                    // still hold that body. Draft-preserving sends keep the stash.
                    if consume_input {
                        let images = agent.prompt.drain_images();
                        return enqueue_if_interject_dropped(app, id, text, images);
                    }
                    return interject::dispatch_interject(app, text, Vec::new());
                }
            }
            interject::OverlayOperatorClarify::None => {}
        }
    }
    if let Some(toast) = implement_rewrite.toast {
        agent.show_toast(&toast);
    }

    // Paste-then-immediate-send: an image probe from a just-pasted Cmd+V is still off-thread
    // Stash this send and re-issue it once the probe completes so the image is never dropped from the built content blocks
    // Scoped to `consume_input` sends: only those clear the draft, so only they can drop a not-yet-attached image
    if consume_input && agent.paste_probe_in_flight > 0 {
        agent.deferred_send = Some(crate::app::agent_view::AgentDeferredSend::SendPrompt);
        return prelude;
    }

    // Orphan `[Image #N]` text (yank, plain paste) must be bound before the chip strip below and the
    // route decision read the composer; a deferred resubmit carries its images in `submission`. The
    // unbound notice waits until the text is accepted, so a refusal keeps its own toast.
    if consume_input && submission.is_none() {
        agent.prompt.rebind_image_placeholders();
    }

    // Submitting the prompt retires any edit-contextual ephemeral tip (ambient tips live out their TTL across the submit)
    agent.ephemeral_tip.clear_on_submit();

    let slash_input = submission.as_ref().map_or_else(
        || agent.prompt.submitted_text_without_image_chips(&text),
        |submission| submission.text_without_image_chips(),
    );
    // Raw text decides command-ness so a chip-stripped ` /btw q` still hoists.
    // `/goal` is checked on that typed line first; `/btw` hoist would bury it.
    let is_plain_submission = !literal && !text.trim().starts_with('/');
    if is_plain_submission
        && crate::slash::mid_text_hoist::contains_goal_command_token(
            &slash_input,
            agent.prompt.slash_controller.registry(),
        )
        && !agent
            .prompt
            .slash_controller
            .mention_submit_anyway_matches(&slash_input)
    {
        agent
            .prompt
            .slash_controller
            .arm_mention_submit_anyway(slash_input.clone());
        if screen_mode_is_minimal {
            agent.scrollback.push_block(RenderBlock::system(
                crate::slash::mid_text_hoist::MID_TEXT_GOAL_NOTICE.to_owned(),
            ));
        } else {
            agent.show_toast(crate::slash::mid_text_hoist::MID_TEXT_GOAL_NOTICE);
        }
        return prelude;
    }
    if agent
        .prompt
        .slash_controller
        .mention_submit_anyway_matches(&slash_input)
    {
        // Live Enter already cleared toast in handle_prompt_key; dispatch-only send must match.
        agent.toast = None;
    }
    agent.prompt.slash_controller.clear_mention_submit_anyway();
    let hoisted = if is_plain_submission {
        crate::slash::mid_text_hoist::hoist_mid_text_command(
            &slash_input,
            agent.prompt.slash_controller.registry(),
        )
    } else {
        None
    };

    // Recorded before the registry runs, because most command outcomes return on their own path.
    let recorded_as_command =
        !literal && consume_input && (hoisted.is_some() || text.trim().starts_with('/'));
    if recorded_as_command {
        // Up-arrow history recalls the message as typed, not the hoisted `/command` rewrite.
        agent.record_prompt_in_history(text.trim());
    }
    // The args site re-parses `slash_input`, so the hoisted line has to replace it too.
    let (text, slash_input) = match hoisted {
        Some(hoisted) => (hoisted.clone(), hoisted),
        None => (text, slash_input),
    };
    let trimmed = text.trim();

    let mut effects = prelude;
    let mut tip_send_now_after_queue = false;

    // Tier restricted command upsell
    // A typed invocation would otherwise fall through the unknown-command path below and leak to the model as a raw prompt
    // Upsell instead; genuinely unknown commands still pass through (shell/ACP commands depend on that)
    if !literal
        && trimmed.starts_with('/')
        && let Some(invocation) = crate::slash::parse_invocation(trimmed)
        && agent
            .prompt
            .slash_controller
            .registry()
            .is_restricted(invocation.token)
    {
        // Only consume the composer when the upsell can actually open
        // With another question modal already up, `open_supergrok_upsell` would no-op and wiping the composer here would silently drop the typed text
        // Keep it instead so the user can resubmit after closing the modal, and never fall through to passthrough for restricted commands
        if agent.question_view.is_none() {
            if consume_input {
                agent.prompt.set_text("");
            }
            let opened =
                super::billing::open_restricted_command_upsell(agent, login_method_id_from_app);
            debug_assert!(opened, "no modal was open, so the upsell must open");
        }
        return effects;
    }

    // Registry based slash command execution
    // If the text starts with `/`, run it through the slash registry.
    // `literal` (chip click) skips this so chip text is never a command.
    if !literal && trimmed.starts_with('/') {
        use crate::slash::command::{CommandExecCtx, CommandResult};
        use crate::slash::parse_invocation;

        // Build execution context.
        let exec_result = {
            let mut ctx = CommandExecCtx {
                models: &agent.session.models,
                session_id: agent.session.session_id.as_ref(),
                bundle_state: &app.bundle_state,
                screen_mode: app.screen_mode,
                billing_surface_visible: app.usage_visible,
                usage_command_visible: !app.has_external_auth_provider,
                // PAGER-owned snapshot for slash commands.
                pager_state: crate::settings::PagerLocalSnapshot {
                    multiline_mode: agent.multiline_mode,
                    yolo_mode: agent.session.is_yolo(),
                    auto_mode: agent.session.is_auto(),
                    current_model_name: agent.session.models.current_model_name(),
                    available_models: agent
                        .session
                        .models
                        .available
                        .iter()
                        .map(|(id, info)| (info.name.clone(), id.clone()))
                        .collect(),
                    coding_data_sharing_opt_out: coding_data_sharing_opt_out_from_app,
                    coding_data_sharing_lock: coding_data_sharing_lock_from_app,
                    // Prefer optimistic pending over confirmed active.
                    plan_mode_active: agent.plan_mode_pending.unwrap_or(agent.plan_mode_active),
                    show_tips: show_tips_from_app,
                    auto_update: auto_update_from_app,
                    auto_compact_threshold_percent: app.auto_compact_threshold_percent,
                    auto_compact_threshold_tokens: app.auto_compact_threshold_tokens,
                    notifications_session_recap: notifications_session_recap_from_app,
                    notifications_session_recap_threshold_secs:
                        notifications_session_recap_threshold_from_app,
                    features_session_recap: features_session_recap_from_app,
                    vim_mode: crate::appearance::cache::load_vim_mode(),
                    scroll_speed: crate::appearance::cache::load_scroll_speed(),
                    respect_manual_folds: respect_manual_folds_from_app,
                    auto_mode_gate: auto_mode_gate_from_app,
                    ask_user_question_timeout_enabled: ask_user_question_timeout_enabled_from_app,
                    voice_stt_language: voice_stt_language_from_app,
                    subagent_model_inheritance: subagent_model_inheritance_from_app,
                    context_only_mode: !agent.session.is_yolo()
                        && !agent.session.is_auto()
                        && matches!(
                            app.current_ui.permission_mode.as_deref(),
                            Some("context-only")
                        ),
                    default_reasoning_effort: app.default_reasoning_effort.clone(),
                    scheduler_background_loops: scheduler_background_loops_for_prompt,
                },
            };

            if let Some(invocation) = parse_invocation(trimmed) {
                let (is_builtin, command) = {
                    let reg = agent.prompt.slash_controller.registry();
                    let is_builtin = reg.is_builtin(invocation.token);
                    // Bypasses only the menu-only hide (hard gates still return `None`); see `CommandRegistry::get_for_dispatch`
                    let command = reg.get_for_dispatch(invocation.token).cloned();
                    (is_builtin, command)
                };
                {
                    use xai_grok_telemetry::events::{PagerCommandSource, PagerSlashCommand};
                    use xai_grok_telemetry::session_ctx::log_event;
                    let source = if is_builtin {
                        PagerCommandSource::Builtin
                    } else {
                        PagerCommandSource::NonBuiltin
                    };
                    log_event(PagerSlashCommand {
                        command_name: invocation.token.to_string(),
                        source,
                    });
                }
                if let Some(command) = command {
                    // Central screen-mode gate
                    // A fully-typed invocation thus earns a hint that names the way out instead of leaking to the model
                    // A refusal added here must also extend the pre-check in `EditedCommandGate` (`dispatch::queue`)
                    if let Some(refusal) = command
                        .mode_support()
                        .refusal(invocation.token, ctx.screen_mode)
                    {
                        CommandResult::Message(refusal)
                    } else {
                        agent
                            .prompt
                            .slash_controller
                            .record_command_use(invocation.token, invocation.token);
                        let args = parse_invocation(slash_input.trim())
                            .map_or(invocation.args, |invocation| invocation.args);
                        command.run(&mut ctx, args)
                    }
                } else {
                    // Unknown command: pass through to shell
                    CommandResult::PassThrough(text.clone())
                }
            } else {
                // Bare `/` or malformed: pass through
                CommandResult::PassThrough(text.clone())
            }
        };

        // Map CommandResult to pager behavior. (MRU persistence is queued off-thread inside `record_command_use` above.)
        // The feedback modal owns the composer only once it accepts the open, so it settles before the
        // shared image disposition below.
        if matches!(
            exec_result,
            CommandResult::QueueCommand(_)
                | CommandResult::InjectSkill { .. }
                | CommandResult::QueueLater { .. }
                | CommandResult::PassThrough(_)
        ) && refuse_on_failed_tab(agent, app.screen_mode.is_minimal())
        {
            return effects;
        }
        let exec_result = match exec_result {
            CommandResult::Action(Action::OpenFeedbackModal(mut open)) => {
                // Composer chips stay put until this open is accepted. A no-session
                // or blocker refusal drops `open`, and FeedbackImages Drop would
                // unlink any drained files. An already-open modal is also a refusal.
                let prior_modal_id = agent.feedback_modal.as_ref().map(|modal| modal.id());
                open.images = submission
                    .map(|submission| submission.into_submission().1)
                    .unwrap_or_default()
                    .into();
                let open_effects = dispatch(Action::OpenFeedbackModal(open), app);
                let Some(agent) = app.agents.get_mut(&id) else {
                    effects.extend(open_effects);
                    return effects;
                };
                let accepted = agent
                    .feedback_modal
                    .as_ref()
                    .is_some_and(|modal| Some(modal.id()) != prior_modal_id);
                let mut rehydrate = Vec::new();
                if accepted && consume_input {
                    let drained = agent.prompt.drain_images();
                    if !drained.is_empty()
                        && let Some(modal) = agent.feedback_modal.as_mut()
                    {
                        let modal_id = modal.id();
                        for (image_identity, path) in modal.absorb_composer_images(drained) {
                            rehydrate.push(Effect::RehydrateFeedbackImage {
                                agent_id: id,
                                modal_id,
                                image_identity,
                                path,
                            });
                        }
                    }
                    agent.prompt.set_text("");
                }
                effects.extend(open_effects);
                effects.extend(rehydrate);
                return effects;
            }
            other => other,
        };

        // One snapshot re-binds orphan placeholders and then owns the chips and images; the composer's
        // image state is not read again below.
        let mut submitted_images = submission
            .map(|submission| submission.into_submission().1)
            .unwrap_or_default();
        let carries_images = matches!(
            exec_result,
            CommandResult::Action(Action::SendFeedback { .. } | Action::SendBtw { .. })
        );
        let queues = matches!(
            exec_result,
            CommandResult::QueueCommand(_)
                | CommandResult::InjectSkill { .. }
                | CommandResult::QueueLater { .. }
                | CommandResult::PassThrough(_)
        );
        // The typed text reaches a model as a queued row or as the `/btw` side question; a feedback
        // report is not a model send.
        let sends_typed_text =
            queues || matches!(exec_result, CommandResult::Action(Action::SendBtw { .. }));
        let mut chip_elements = Vec::new();
        if consume_input {
            // Read the placeholders before the snapshot drains the records they are checked against.
            if sends_typed_text {
                app.pending_image_notices
                    .extend(agent.unbound_image_placeholder_notice());
            }
            let (_, images, chips) = agent.prompt.stash().into_submission();
            submitted_images.extend(images);
            chip_elements = chips;
        }
        // The notice is queued now and shown when this dispatch ends, after any toast the command sets.
        if !carries_images && !queues && !submitted_images.is_empty() {
            let command = parse_invocation(trimmed).map_or("", |inv| inv.token);
            app.pending_image_notices
                .push(agent.images_dropped_by_command_notice(
                    submitted_images.len(),
                    crate::app::agent_view::ImagesDroppedBy::SlashAction(command.to_owned()),
                ));
            crate::prompt_images::drain_and_cleanup(
                crate::prompt_images::SessionPathPolicy::Preserve,
                &mut submitted_images,
            );
        }
        match exec_result {
            CommandResult::Handled => {
                if consume_input {
                    agent.prompt.set_text("");
                }
                return effects;
            }
            CommandResult::Error(msg) | CommandResult::Message(msg) => {
                if consume_input {
                    agent.prompt.set_text("");
                }
                push_and_page_flip(&mut agent.scrollback, RenderBlock::system(msg));
                return effects;
            }
            CommandResult::Doctor(request) => {
                if consume_input {
                    agent.prompt.set_text("");
                }
                effects.extend(dispatch_doctor(request, app));
                return effects;
            }
            CommandResult::Action(Action::SendRememberNote(note)) => {
                if consume_input {
                    agent.prompt.set_text("");
                }
                // The typed `/remember <text>` is the row already recorded above.
                effects.extend(super::notes::dispatch_send_remember_note_from_command(
                    app, note,
                ));
                return effects;
            }
            CommandResult::Action(mut action) => {
                match &mut action {
                    Action::SendFeedback { images, .. } => {
                        *images = std::mem::take(&mut submitted_images).into();
                    }
                    // Same as feedback: these images are the question, not leftover chips.
                    Action::SendBtw { images, .. } => {
                        *images = std::mem::take(&mut submitted_images);
                    }
                    _ => {}
                }
                if consume_input {
                    agent.prompt.set_text("");
                }
                let plan_desc = crate::slash::queue_schedule::plan_description_from_command(&text)
                    .filter(|_| crate::slash::queue_schedule::plan_slash_is_update_turn(&text));
                effects.extend(dispatch(action, app));
                if let Some(desc) = plan_desc.as_deref() {
                    note_isolated_preview_plan_update(app, id, desc);
                }
                return effects;
            }
            CommandResult::QueueCommand(cmd_text) => {
                agent.session.enqueue_command(cmd_text);
            }
            CommandResult::QueueLater {
                text,
                as_command,
                wire_blocks,
                display_as_skill,
            } => {
                // Named hold (`/queue /plan`, `/queue /finish`, `/plan queue`).
                // Do not drain or interject on this dispatch. A running turn
                // tells the operator the row waits.
                let turn_running = agent.session.state.is_turn_running();
                if as_command {
                    agent.session.enqueue_command(text);
                } else {
                    let qid = agent.session.next_queue_id;
                    agent.session.next_queue_id += 1;
                    if display_as_skill {
                        agent.start_pending_live_prompt_task(&text);
                    }
                    agent
                        .session
                        .pending_prompts
                        .push_back(crate::app::agent::QueuedPrompt {
                            wire_blocks,
                            display_as_skill,
                            ..crate::app::agent::QueuedPrompt::plain(
                                qid,
                                text,
                                crate::app::agent::QueueEntryKind::Prompt,
                            )
                        });
                }
                if turn_running {
                    agent.show_toast("Queued on the prompt queue. It will not run this turn.");
                }
                if consume_input {
                    agent.prompt.set_text("");
                    agent.note_draft_consumed();
                }
                return effects;
            }
            CommandResult::InjectSkill {
                display_text,
                prompt_blocks,
                display_as_skill,
                scheduled_task_preview,
            } => {
                // Enqueue with display text for scrollback but wire_blocks for the actual prompt sent to the model
                // Leading skill invocation: display_as_skill owns styling (no ranges)
                let id = agent.session.next_queue_id;
                agent.session.next_queue_id += 1;
                agent.start_pending_live_prompt_task(&display_text);
                agent
                    .session
                    .pending_prompts
                    .push_back(crate::app::agent::QueuedPrompt {
                        wire_blocks: Some(prompt_blocks),
                        display_as_skill,
                        ..crate::app::agent::QueuedPrompt::plain(
                            id,
                            display_text,
                            crate::app::agent::QueueEntryKind::Prompt,
                        )
                    });

                // Insert a provisional scheduled task so the tasks pane shows it immediately, before the LLM round-trips through scheduler_create
                // Keyed by a provisional ID; replaced when the real ScheduledTaskCreated notification arrives
                if let Some(preview) = scheduled_task_preview {
                    use crate::app::agent::ScheduledTaskInfo;
                    let provisional_id = format!("provisional-{}", id);
                    agent.session.scheduled_tasks.insert(
                        provisional_id.clone(),
                        ScheduledTaskInfo {
                            task_id: provisional_id,
                            prompt: preview.prompt,
                            human_schedule: preview.human_schedule,
                            created_at: std::time::Instant::now(),
                            next_fire_at: preview.next_fire_at,
                            tag: preview.tag,
                            last_subagent_id: None,
                        },
                    );
                }
            }
            CommandResult::PassThrough(pass_text) => {
                // Mid-turn Enter: slash PassThrough that is not a named hold
                // (including `/goal ...`) merges into this turn via
                // `x.ai/interject`. `/goal clear` is not that path: dismiss
                // the card immediately and send the shell builtin now,
                // without steering the model.
                // Named `/queue /finish` still waits. Send now of
                // an already-queued `/goal` row is GoalSet (`SendPromptNow`
                // in `force_interject_queue_row`), a different path. Idle
                // `/goal` still enqueues as GoalSet.
                if consume_input && agent.session.state.is_turn_running() {
                    if crate::slash::queue_schedule::is_goal_clear_slash(&pass_text) {
                        return send_goal_clear_without_interject(
                            app,
                            id,
                            pass_text,
                            consume_input,
                        );
                    }
                    let images = agent.prompt.drain_images();
                    return enqueue_if_interject_dropped(app, id, pass_text, images);
                } else {
                    // A recognized token later in the passthrough text still styles the echo.
                    let skill_token_ranges = agent
                        .prompt
                        .slash_controller
                        .recognized_token_ranges(&pass_text, &agent.session.models);
                    agent.append_prompt_wal(
                        xai_grok_shell::session::prompt_wal::PromptWalKind::Send,
                        &pass_text,
                        &agent.prompt.images,
                    );
                    agent.start_pending_live_prompt_task(&pass_text);
                    agent
                        .session
                        .enqueue_prompt_with_skill_tokens(pass_text, skill_token_ranges);
                }
            }
        }
        // Reaching here means the command queued or passed text through, a real submission
        // Local-UI commands returned above and must keep the hook-block hold
        agent.credit_limit_stashed_prompt = None;
        agent.release_hook_block_hold();
        let mut untaken = attach_prompt_state_to_last_queued(
            agent,
            submitted_images,
            chip_elements,
            &mut app.pending_image_notices,
        );
        crate::prompt_images::drain_and_cleanup(
            crate::prompt_images::SessionPathPolicy::Preserve,
            &mut untaken,
        );
        if consume_input {
            agent.prompt.set_text("");
            agent.note_draft_consumed();
        }
    } else if !literal && crate::slash::commands::exit::is_exit_alias(trimmed) {
        if consume_input {
            agent.prompt.set_text("");
        }
        effects.extend(dispatch(Action::Quit, app));
        return effects;
    } else {
        // Comment, and Revise with the plan pane shut, stay parked.
        // Isolated Preview (pane open) and Revise Prompt focus still send.
        if !literal && hold_parked_plan_follow_up(agent, &text) {
            return effects;
        }
        // Idle Human SendPrompt re-reads disk plan.md here. The running-turn
        // interject return and the immediate SendPrompt return leave before
        // the shared mill call at the end of this function.
        if agent.session.state.is_idle() && mill_work_continues_after_isolated_preview(&text) {
            agent.leave_or_reread_isolated_preview_after_mill_continues();
        }
        // Server-authoritative immediate send (plain prompt only)
        // The agent appends it to its authoritative `pending_inputs` (turn starts never overlap) and drives the drain via `x.ai/queue/changed`
        // So the chips are cleared ONLY when the suggestion actually sends or enqueues
        agent.release_hook_block_hold();
        if is_follow_up && agent.session.session_id.is_some() {
            agent.clear_follow_ups();
        }

        // Mid-turn composer Enter with text merges into the running turn
        // (soft interject). A parked sendable wait (task-output / wait-all)
        // is send-now, not interject. The named tests encode immediate
        // `SendPrompt`. Exception: main-thread text that uniquely names a
        // live L2 soft-interjects that L2 even while L1 is parked waiting on
        // it (do not cancel-and-send L1, do not wait for the L2 to exit).
        // Named `/queue` hold and empty Enter (plan Approve / force-send of
        // a queued row) are other paths. Ctrl+Enter / Send now is the
        // explicit InterjectPrompt path (`SendInterject`), not cancel-and-send.
        if consume_input && agent.session.state.is_turn_running() {
            if crate::slash::queue_schedule::is_goal_clear_slash(&text) {
                return send_goal_clear_without_interject(app, id, text, consume_input);
            }
            let named_live_l2 = matches!(
                interject::overlay_operator_clarify(agent),
                interject::OverlayOperatorClarify::None
            ) && resolve_uniquely_named_live_l2(agent, &text).is_some();
            // Eligible parked send-now stays below. Images ride
            // SendPromptNow. Plain text rides immediate SendPrompt.
            // Soft-interject when the Operator box still holds that body,
            // or when the body uniquely names a live L2 (the action text is
            // the operator line; the box may already have been consumed).
            // An empty box that does not name a live L2 is SendPrompt, or no
            // effects when a local row is already queued. A non-leader Queue
            // or Steer session with an empty box falls through: Queue stays
            // on the local drip-feed, Steer with an empty local queue is
            // SendPrompt, and a parked Steer wait flushes through maybe_release.
            // Named `/queue` hold is QueueLater above and still waits.
            let parked = agent.is_parked_on_sendable_wait();
            let hold_behind = parked && agent.has_held_user_queue();
            let defer_to_send_now = parked
                && !named_live_l2
                && immediate_server_send_eligible(agent, leader_mode)
                && (agent.prompt.images.is_empty() || !hold_behind);
            let composer_trim = agent.prompt.text().trim().to_string();
            let submitted = text.trim();
            let typed_enter = !composer_trim.is_empty()
                && (composer_trim == submitted || composer_trim.contains(submitted));
            // try_send already emptied the composer. A new SendPrompt would
            // start a turn and cancel the live exit_plan_mode waiter
            // (Plan: Exit at 0.0s, empty transcript).
            let plan_present_freeform = plan_present_running_turn_freeform_interjects(agent, &text);
            if (typed_enter || named_live_l2 || plan_present_freeform) && !defer_to_send_now {
                let images = agent.prompt.drain_images();
                return enqueue_if_interject_dropped(app, id, text, images);
            }
            if leader_mode && !defer_to_send_now && !agent.session.pending_prompts.is_empty() {
                // Empty Operator box and a local row already queued: no effects.
                return effects;
            }
        }

        // Composer-recognized slash tokens at submit time: they style the scrollback echo and travel in the wire meta so replay restyles it
        let skill_token_ranges = agent
            .prompt
            .slash_controller
            .recognized_token_ranges(&text, &agent.session.models);

        let immediate_server_send =
            immediate_server_send_eligible(agent, leader_mode) && agent.prompt.images.is_empty();
        tracing::debug!(
            target: "qtrace",
            pid = std::process::id(),
            event = "send_route_plain",
            immediate = immediate_server_send,
            is_turn_running = agent.session.state.is_turn_running(),
            shared_queue_len = agent.shared_queue.len(),
            pending_len = agent.session.pending_prompts.len(),
            current_prompt_id = agent.session.current_prompt_id.as_deref().unwrap_or(""),
            session = agent.session.session_id.as_ref().map(|s| s.0.as_ref()).unwrap_or(""),
            images = agent.prompt.images.len(),
            text = %text.chars().take(48).collect::<String>(),
            "plain prompt send routing decision",
        );

        // Occupancy/park flags: only the image branch below does an immediate Send Now on an empty held wait
        let parked_sendable_wait = agent.is_parked_on_sendable_wait();
        let hold_behind_existing_queue = parked_sendable_wait && agent.has_held_user_queue();
        let queued_while_running = agent.session.state.is_turn_running();

        // Images can't use immediate server-send; a park on an empty held wait still does a Send Now
        if !immediate_server_send
            && immediate_server_send_eligible(agent, leader_mode)
            && !agent.prompt.images.is_empty()
            && parked_sendable_wait
            && !hold_behind_existing_queue
        {
            let image_notice = if consume_input {
                agent.unbound_image_placeholder_notice()
            } else {
                None
            };
            let images = agent.prompt.drain_images();
            if consume_input {
                agent.prompt.set_text("");
                agent.note_draft_consumed();
            }
            // A new prompt is taking over (same contract as the immediate-send branch below)
            agent.clear_follow_ups();
            effects.extend(interject::dispatch_send_prompt_now(
                app,
                text,
                images,
                image_notice,
            ));
            return effects;
        }

        if immediate_server_send {
            let session_id = agent
                .session
                .session_id
                .clone()
                .expect("session_id is_some checked");
            let agent_id = agent.session.id;
            let prompt_id = uuid::Uuid::new_v4().to_string();
            // Self-originated: when this prompt becomes the running turn, the ACP gate must treat its deltas as ours, not another client's
            // Adoption happens via the `running_prompt_id` broadcast and the turn-start shim
            agent.note_self_originated_prompt(&prompt_id);
            agent.start_and_bind_live_prompt_task(&prompt_id, &text);
            // Plain image-free sends set no send-now cancel expectation: shell queue state and cancelTrigger decide the outcome

            if consume_input {
                app.pending_image_notices
                    .extend(agent.unbound_image_placeholder_notice());
                // Plain prompt: no images to drain
                // Clear the textarea and record up-arrow history (same as the local path's history insert)
                agent.prompt.set_text("");
                agent.note_draft_consumed();
                agent.record_prompt_in_history(&text);
            }

            // A new prompt is taking over: the previous response's follow-up chips must not linger into it
            // This immediate-send path returns early, so it must clear them here too (notably a chip click, which submits while a turn is running)
            // `clear_follow_ups` keeps `follow_up_seen` (it marks the turn boundary) so a stale re-delivery stays rejected
            agent.clear_follow_ups();
            agent.credit_limit_stashed_prompt = None;

            // `agent` borrow ends here; push the optimistic echo via `app`.
            let sid_str = session_id.0.to_string();
            push_server_queue_echo(app, agent_id, &sid_str, &prompt_id, &text, "prompt");
            crate::unified_log::info(
                "prompt.send_server_authoritative",
                Some(&sid_str),
                Some(serde_json::json!({ "kind": "prompt", "len": text.len() })),
            );
            if queued_while_running
                && !parked_sendable_wait
                && !crate::appearance::cache::load_follow_up_steer()
            {
                maybe_show_send_now_tip(app);
            }
            effects.push(Effect::SendPrompt {
                agent_id,
                session_id,
                text,
                prompt_id,
                skill_token_ranges,
            });
            return effects;
        }

        // This path always lands on `pending_prompts` first. When drain is
        // blocked (turn running, no session, server queue owns next turn),
        // the WAL line is `queue` at enqueue time. Idle drain in the same
        // dispatch still asks the model; that is `send` below.
        let drain_blocked = !agent.session.state.is_idle()
            || agent.session.session_id.is_none()
            || agent.session.model_switch_pending
            || agent.session.loading_replay
            || agent
                .shared_queue
                .iter()
                .any(|e| Some(e.id.as_str()) != agent.session.current_prompt_id.as_deref());
        agent.append_prompt_wal(
            if drain_blocked {
                xai_grok_shell::session::prompt_wal::PromptWalKind::Queue
            } else {
                xai_grok_shell::session::prompt_wal::PromptWalKind::Send
            },
            &text,
            &agent.prompt.images,
        );
        agent.start_pending_live_prompt_task(&text);
        let qid = agent
            .session
            .enqueue_prompt_with_skill_tokens(text.clone(), skill_token_ranges);
        agent.credit_limit_stashed_prompt = None;
        let enqueued_ok = agent
            .session
            .pending_prompts
            .back()
            .is_some_and(|p| p.text == text || p.text.trim() == text.trim());
        // Never wipe the composer unless enqueue (or a later send) succeeded.
        if consume_input && enqueued_ok {
            app.pending_image_notices
                .extend(agent.unbound_image_placeholder_notice());
            // Take the composer's chips and images before `set_text("")` clears them.
            let (_, images, chip_elements) = agent.prompt.stash().into_submission();
            let mut untaken = attach_prompt_state_to_last_queued(
                agent,
                images,
                chip_elements,
                &mut app.pending_image_notices,
            );
            crate::prompt_images::drain_and_cleanup(
                crate::prompt_images::SessionPathPolicy::Preserve,
                &mut untaken,
            );
            agent.prompt.set_text("");
            agent.note_draft_consumed();
        }
        tip_send_now_after_queue = queued_while_running;
    }

    if tip_send_now_after_queue {
        let inline_hint_shown = app
            .agents
            .get(&id)
            .is_some_and(|agent| agent.held_queue_count() > 0);
        if !inline_hint_shown {
            maybe_show_send_now_tip(app);
        }
    }

    let drain = {
        let Some(agent) = app.agents.get_mut(&id) else {
            return effects;
        };
        let _ = crate::acp::turbo_planning::stamp_request_effort(
            agent.session.models.reasoning_effort,
            crate::appearance::cache::load_turbo_planning(),
            crate::acp::turbo_planning::live_plan_turn(
                agent.plan_mode_pending,
                agent.plan_mode_active,
                agent.isolated_preview_shows_secondary_plan,
            ),
        );

        // Skipped for modal-driven dispatch: the user didn't type these commands and shouldn't see them in up-arrow history.
        // `PassThrough`, `QueueCommand` and `InjectSkill` reach here, so a command recorded above would land twice.
        if consume_input && !recorded_as_command {
            agent.record_prompt_in_history(&text);
        }
        maybe_drain_queue(agent, &mut app.pending_image_notices)
    };
    effects.extend(drain.effects);
    note_peek_page_flip(app, id, drain.page_flip_entry);
    // A prompt queued while the turn is already busy (wait, live watcher, running tool) would otherwise sit locally until the next ACP batch
    // An open /btw overlay does not produce that batch, so a send after `/btw` would stay queued for the rest of the wait
    // Release here, with the same helper the ACP re-check uses; a no-op when the turn is not busy
    effects.extend(super::queue::maybe_release_queued_prompt_into_turn(
        app, None,
    ));
    if let Some(agent) = app.agents.get_mut(&id) {
        persist_pending_prompts(agent);
    }
    // Drain dropped with no model ask and no queued copy: put the paste back.
    // Do not fit a silent wipe. Pause-button chrome must not swallow Enter.
    // Isolated Preview Human SendPrompt must also drop a leftover
    // `feedback_draft` of that sent turn so unsent persist is not stale.
    if consume_input {
        let sent = consume_input_model_ask_landed(&effects, &text);
        if let Some(agent) = app.agents.get_mut(&id) {
            let enqueued = agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text == text || p.text.trim() == text.trim());
            if sent || enqueued {
                // After send, the Operator box clears. Example the Operator
                // still saw: "I ran it for you, thank me later." A landed
                // ask or a real queued copy must not leave that body, or
                // its image chip, in the composer.
                let live_trim = agent.prompt.text().trim().to_string();
                let sent_trim = text.trim();
                let holds_this_send = !live_trim.is_empty()
                    && (live_trim == sent_trim || live_trim.contains(sent_trim));
                if holds_this_send {
                    agent.prompt.set_text("");
                }
                agent.clear_sent_human_from_plan_feedback_draft(&text);
            } else if agent.prompt.text().trim().is_empty() {
                agent.prompt.set_text(&text);
                agent.persist_unsent_composer_draft_now();
            }
        }
    }
    if mill_work_continues_after_isolated_preview(&text)
        && let Some(agent) = app.agents.get_mut(&id)
    {
        agent.leave_or_reread_isolated_preview_after_mill_continues();
    }
    effects
}

fn is_view_plan_slash(text: &str) -> bool {
    matches!(text.trim(), "/view-plan" | "/show-plan" | "/plan-view")
}

/// Park a follow-up that must not start a sampler turn.
///
/// Comment intent keeps the critique in the composer and in
/// `feedback_draft` so Approve can wrap it. Revise with the pane shut
/// (rebuild restore, live park, Preview focus) is the same hold. An open
/// Isolated Preview pane is a Human turn. Revise on the Prompt focus
/// still asks the model.
fn hold_parked_plan_follow_up(agent: &mut AgentView, text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return false;
    }
    let Some(pav) = agent.plan_approval_view.as_ref() else {
        return false;
    };
    let comment = matches!(
        pav.prompt_intent,
        crate::views::plan_approval_view::PlanPromptIntent::Comment
    );
    // A real post-turn review is waiting UI. A later SendPrompt starts a
    // turn that CancelTurn must leave cancelling. A local idle park still
    // holds Revise text instead of starting a sampler turn.
    let real_post_turn = pav.is_after_turn() && !pav.is_local_idle_decision;
    let shut_preview_revise = !real_post_turn
        && agent.line_viewer.is_none()
        && matches!(
            pav.prompt_intent,
            crate::views::plan_approval_view::PlanPromptIntent::Revise
        )
        && pav.focus != crate::views::plan_approval_view::PlanApprovalFocus::Prompt;
    if !comment && !shut_preview_revise {
        return false;
    }
    if let Some(pav) = agent.plan_approval_view.as_mut() {
        pav.feedback_draft.set_text(text);
        pav.comment_held_from_enter = true;
    }
    agent.prompt.set_text(text);
    true
}

/// Running-turn freeform on a parked plan present must interject.
///
/// Isolated Preview idle still SendPrompt. Revise Prompt idle still
/// asks the model. Commenting stays a line-comment save. Empty and
/// slash text are not this path.
fn plan_present_running_turn_freeform_interjects(agent: &AgentView, text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return false;
    }
    let Some(pav) = agent.plan_approval_view.as_ref() else {
        return false;
    };
    pav.focus != crate::views::plan_approval_view::PlanApprovalFocus::Commenting
}

/// Whether consume-input dispatch already asked the model (or compact/bash).
///
/// Image-bearing idle sends drain as [`Effect::SendPromptBlocks`], not
/// [`Effect::SendPrompt`]. Matching only `SendPrompt` treated a real Human
/// turn as a failed wipe and restored the composer (text plus image chips)
/// while chrome already showed Waiting for the model.
fn consume_input_model_ask_landed(effects: &[Effect], text: &str) -> bool {
    effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text: sent, .. }
        | Effect::SendInterject { text: sent, .. }
        | Effect::SetModeThenPrompt { text: sent, .. } => sent == text || text.contains(sent),
        Effect::SendPromptBlocks { .. }
        | Effect::SendPromptNow { .. }
        | Effect::Compact { .. }
        | Effect::SendBashCommand { .. } => true,
        _ => false,
    })
}

/// `/plan` plus a body, while Isolated Preview is docked, is a plan-update
/// turn. Quote that prompt as rewriting-wait. Do not Approve. Do not paint
/// leftover `plan.md` as a live present.
fn note_isolated_preview_plan_update(app: &mut AppView, id: AgentId, desc: &str) {
    let Some(agent) = app.agents.get_mut(&id) else {
        return;
    };
    if !agent.is_plan_viewer() {
        return;
    }
    agent.append_prompt_wal(
        xai_grok_shell::session::prompt_wal::PromptWalKind::Send,
        desc,
        &[],
    );
    agent.enter_isolated_preview_rewrite_wait_quoted(PlanFeedbackInFlight::Updating, desc);
    agent.prompt.set_text("");
    agent.clear_sent_human_from_plan_feedback_draft(desc);
}

/// Wipe the Operator box only after a `/plan` extra-text send or enqueue
/// landed. Isolated Preview leftover must not consume_input with empty effects.
fn consume_plan_update_composer(
    app: &mut AppView,
    id: crate::app::agent::AgentId,
    desc: &str,
    effects: &[Effect],
) {
    let Some(agent) = app.agents.get_mut(&id) else {
        return;
    };
    let landed = consume_input_model_ask_landed(effects, desc);
    let enqueued = agent
        .session
        .pending_prompts
        .iter()
        .any(|p| p.text == desc || p.text.contains(desc));
    if landed || enqueued {
        agent.prompt.set_text("");
        agent.clear_sent_human_from_plan_feedback_draft(desc);
    }
}

/// Enqueue a bash command and try to drain immediately.
/// Bash commands go through the same enqueue/drain pipeline as normal prompts, just with `QueueEntryKind::BashCommand`. No scrollback block is pushed here; the execute block from the shell IS the visual entry.
pub(super) fn dispatch_send_bash_command(app: &mut AppView, command: String) -> Vec<Effect> {
    if app.reconnect_pending {
        app.show_toast(RECONNECTING_NOTICE);
        return vec![];
    }

    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    if refuse_if_load_failed(app, id) {
        return vec![];
    }
    let leader_mode = app.leader_mode;
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    // Submitting a bash command retires any edit-contextual ephemeral tip.
    agent.ephemeral_tip.clear_on_submit();
    agent.release_hook_block_hold();

    agent.record_prompt_in_history(&crate::app::agent_view::prompt_history_text(
        &command,
        crate::app::agent_view::PromptInputMode::Bash,
    ));

    // Server-authoritative immediate send for bash while running
    // A bash command typed while a turn is RUNNING is sent to the agent immediately (it's already a `session/prompt` with bash meta)
    // It is echoed into the shared queue with `kind="bash"`
    let bash_immediate = immediate_server_send_eligible(agent, leader_mode);
    tracing::debug!(
        target: "qtrace",
        pid = std::process::id(),
        event = "send_route_bash",
        immediate = bash_immediate,
        is_turn_running = agent.session.state.is_turn_running(),
        shared_queue_len = agent.shared_queue.len(),
        pending_len = agent.session.pending_prompts.len(),
        current_prompt_id = agent.session.current_prompt_id.as_deref().unwrap_or(""),
        session = agent.session.session_id.as_ref().map(|s| s.0.as_ref()).unwrap_or(""),
        text = %command.chars().take(48).collect::<String>(),
        "bash command send routing decision",
    );
    if bash_immediate {
        let session_id = agent
            .session
            .session_id
            .clone()
            .expect("session_id is_some checked");
        let agent_id = agent.session.id;
        let prompt_id = uuid::Uuid::new_v4().to_string();
        // Self-originated (see the plain immediate-send path): keep this turn's deltas ours in the ACP gate once it becomes the running turn
        agent.note_self_originated_prompt(&prompt_id);
        agent.prompt.set_text("");
        agent.note_draft_consumed();

        let sid_str = session_id.0.to_string();
        push_server_queue_echo(app, agent_id, &sid_str, &prompt_id, &command, "bash");
        crate::unified_log::info(
            "prompt.send_server_authoritative",
            Some(&sid_str),
            Some(serde_json::json!({ "kind": "bash", "len": command.len() })),
        );
        return vec![Effect::SendBashCommand {
            agent_id,
            session_id,
            command,
            prompt_id,
        }];
    }

    agent.session.enqueue_bash_command(command.clone());
    agent.prompt.set_text("");
    agent.note_draft_consumed();

    let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
    note_peek_page_flip(app, id, drain.page_flip_entry);
    drain.effects
}

/// Whether a load-result handler must stand down because a reconnect reload window is open on the agent.
/// A load result resolving mid-window (a stale fresh-view load, or `/resume` racing a reconnect) must not close it.
/// Flipping `loading_replay` would make the replay gate drop the rest of the reconnect replay, and a failure block would be pushed into staging state.
pub(super) fn defer_to_open_reload_window(
    agent: &AgentView,
    agent_id: AgentId,
    result: &str,
) -> bool {
    if agent.session_reload.is_none() {
        return false;
    }
    tracing::warn!(
        agent = ?agent_id,
        result,
        "load result during an open reload window — deferring to the window finalize"
    );
    true
}

/// The initiation-side counterpart of [`defer_to_open_reload_window`].
/// A load INITIATION that takes over the agent (fork/worktree-fork/remote-restore binding a session) finalizes any open reload window as failed first.
/// Unreachable through today's flows: these arms target freshly created `session_id: None` agents, which can never host a window.
pub(super) fn supersede_open_reload_window(
    agent: &mut AgentView,
    agent_id: AgentId,
    initiation: &str,
) {
    if agent.session_reload.is_none() {
        return;
    }
    tracing::warn!(
        agent = ?agent_id,
        initiation,
        "load initiation supersedes an open reload window (finalizing as failed)"
    );
    agent.abort_session_reload();
}

// TaskResult handlers.

pub(super) fn handle_prompt_response(
    app: &mut AppView,
    agent_id: AgentId,
    result: Result<acp::PromptResponse, String>,
    http_status: Option<u16>,
    prompt_id: Option<String>,
) -> Vec<Effect> {
    if prompt_id
        .as_deref()
        .is_some_and(|pid| pid.starts_with(MID_TURN_GOAL_CLEAR_PROMPT_PREFIX))
    {
        // This side request clears the goal without ending the running turn.
        if let Err(error) = result
            && let Some(agent) = app.agents.get_mut(&agent_id)
        {
            agent.show_toast(&format!("Could not clear the goal: {error}"));
        }
        return vec![];
    }

    // A server-authoritative queued prompt may have drained into the running slot while this turn was still finishing
    // The leader's `running_prompt_id` broadcast can arrive before this `PromptResponse`
    // Take any stashed adoption now; it is applied after `finish_turn` clears `current_prompt_id` below
    let pending_adoption = app.pending_running_adoptions.remove(&agent_id);
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        // Discard PromptResponses that don't belong to the currently active prompt
        // They belong to a turn the user rewound, or to a queued prompt that never became the running turn
        // Without the `Err` fallback, a queued prompt's RPC error has no id to gate on and is misattributed to the running turn
        let response_pid = match &result {
            Ok(pr) => pr
                .meta
                .as_ref()
                .and_then(|m| m.get("promptId"))
                .and_then(|v| v.as_str())
                .map(str::to_string),
            Err(_) => prompt_id.clone(),
        };
        apply_nested_resume_copy_outcome(
            agent,
            prompt_id.as_deref(),
            response_pid.as_deref(),
            result.is_ok(),
            result.as_ref().err().map(String::as_str),
        );
        // Success, error, and cancel all write prompt_exec_metrics. A
        // response that never became the running turn still closes its
        // own live task. Missing grok_oss.db stays fail-open.
        let usage_map = match &result {
            Ok(pr) => pr.meta.as_ref().and_then(|meta| {
                meta.get("usage").map(|usage| {
                    let mut map = serde_json::Map::new();
                    map.insert("usage".to_string(), usage.clone());
                    map
                })
            }),
            Err(_) => None,
        };
        if let Some(pid) = response_pid.as_deref() {
            agent.complete_live_prompt_task(Some(pid), usage_map.as_ref());
        }
        // The turn-end RPC for this prompt arrived: clear the lost-response reconcile that `handle_prompt_complete` set for it
        // The broadcast is emitted before the RPC response, so in the healthy path the marker lives only a few ms
        if let Some(pending) = agent.pending_turn_end_reconcile.as_ref()
            && response_pid.as_deref() == Some(pending.prompt_id.as_str())
        {
            agent.pending_turn_end_reconcile = None;
        }
        if let Some(response_pid) = response_pid.as_deref()
            && agent.session.current_prompt_id.as_deref() != Some(response_pid)
        {
            if (agent.session.current_prompt_id.is_none()
                || agent
                    .session
                    .current_prompt_id
                    .as_deref()
                    .is_some_and(crate::app::acp_handler::is_server_initiated_prompt))
                && crate::app::acp_handler::is_server_initiated_prompt(response_pid)
            {
                // Server-initiated turn (auto-wake): adopt
                agent.session.current_prompt_id = Some(response_pid.to_string());
            } else {
                // Not the running turn: this response (Ok rewound/stale, or Err from a queued/removed prompt) must not touch the active turn
                // Restore the adoption we popped above so a genuinely-draining next prompt can still be adopted by the real running turn's PromptResponse
                // Unless it is the stashed turn's own response: that spent the turn's only exit, so consume (discard), never restore
                if let Some(p) = pending_adoption {
                    if p.prompt_id == response_pid {
                        agent.discard_pending_adoption_updates(&p.prompt_id);
                    } else {
                        app.pending_running_adoptions.insert(agent_id, p);
                    }
                }
                // This prompt's RPC resolved without becoming the running turn (removed, cancelled, rewound)
                // Retire its optimistic echo so a later `x.ai/queue/changed` broadcast can't re-pin a stale placeholder and reorder the queue
                if let Some(sid) = agent.session.session_id.as_ref().map(|s| s.0.to_string()) {
                    retire_optimistic_echo(
                        &mut app.optimistic_prompt_echoes,
                        &mut app.shared_prompt_queues,
                        &sid,
                        response_pid,
                    );
                    agent.shared_queue.retain(|e| e.id != response_pid);
                    agent.note_queue_echo_retired(response_pid);
                }
                // Resolved-without-running never adopts; explicit for the session-less arm (no note_queue_echo_retired above)
                // Exception: an active-goal Send Now painted block still awaiting its interjection claim stays put
                // Retiring it here (before that claim wins the race) would drop and re-push the message at the scrollback end
                if !agent.is_send_now_awaiting_interjection_claim(response_pid) {
                    agent.retire_send_now_painted_block(response_pid);
                }
                return vec![];
            }
        }
        let was_cancelling = agent.session.state.is_cancelling()
            || matches!(
                &result,
                Ok(pr) if pr.stop_reason == acp::StopReason::Cancelled
            );
        // Send-now cancel: suppress the "Turn cancelled by user" marker (the new prompt follows right under the partial)
        // Wire `cancelTrigger` wins, else the client-side expectation; consumed at every turn end (no stale flag)
        let expected_send_now = agent.expect_send_now_cancel.take();
        let wire_cancel_trigger = result.as_ref().ok().and_then(|pr| {
            pr.meta
                .as_ref()?
                .get(crate::app::turn_completion::CANCEL_TRIGGER_KEY)?
                .as_str()
                .map(str::to_string)
        });
        let send_now_cancel = was_cancelling
            && match wire_cancel_trigger.as_deref() {
                Some(trigger) => trigger == "send_now",
                None => expected_send_now.is_some(),
            };
        // `RemovedFromQueue` is also `Cancelled` on the wire; only the stamped
        // kind is silent. A newer wake is not evidence this response was a
        // queue removal (it can land before a delayed PromptResponse).
        let removed_from_queue = was_cancelling
            && result.as_ref().ok().is_some_and(|pr| {
                pr.meta
                    .as_ref()
                    .and_then(|m| m.get(crate::app::turn_completion::COMPLETION_KIND_KEY))
                    .and_then(|v| v.as_str())
                    == Some(crate::app::turn_completion::REMOVED_FROM_QUEUE_KIND)
            });
        let suppress_cancel_marker = send_now_cancel || removed_from_queue;
        // A hook-denied end arrives with the cancelled stop reason but is a policy block, not a user cancel; `cancelled_turn_event` picks the marker
        let wire_cancellation_category = result.as_ref().ok().and_then(|pr| {
            pr.meta
                .as_ref()?
                .get(crate::app::turn_completion::CANCELLATION_CATEGORY_KEY)?
                .as_str()
                .map(str::to_string)
        });
        let wire_cancellation_context = result.as_ref().ok().and_then(|pr| {
            pr.meta
                .as_ref()?
                .get(crate::app::turn_completion::CANCELLATION_CONTEXT_KEY)
                .cloned()
        });
        crate::app::turn_completion::note_hook_blocked_turn(
            agent,
            // A reply without the server-stamped id still names this client's own request: never leave the self/foreign check without an id
            response_pid.as_deref().or(prompt_id.as_deref()),
            wire_cancellation_category.as_deref(),
            wire_cancellation_context.as_ref(),
        );
        let rate_limited = agent.session.rate_limited;
        // Fallback mirroring the credit-limit race guard below
        // If the retry notification lost the race with (or never reached) this PromptResponse, detect the free-usage code from the prompt error itself
        // The flattened 429 body embeds it
        let free_usage_blocked = agent.session.free_usage_blocked
            || result
                .as_ref()
                .err()
                .is_some_and(|e| xai_grok_shell::sampling::error::is_free_usage_exhausted_error(e));
        let model_incompatible = agent.session.model_incompatible;
        // Context overflow: the RetryState handler already pushed the actionable block, so the generic TurnFailed and error toast are redundant
        // Derived from the scrollback (mirrors reauth), not a session flag
        let context_overflow = scrollback_has_recent_context_too_large(&agent.scrollback);
        let disk_full_from_error = result
            .as_ref()
            .err()
            .is_some_and(|e| crate::app::effects::is_disk_full_error(e));
        if disk_full_from_error && !scrollback_has_recent_disk_full(&agent.scrollback) {
            agent
                .scrollback
                .push_block(RenderBlock::session_event(SessionEvent::DiskFull));
        }
        let disk_full = disk_full_from_error || scrollback_has_recent_disk_full(&agent.scrollback);
        // Fallback for when the retry notification didn't set the flag
        // Detect credit-limit denials (legacy 403 or pool 402) from the PromptResponse error and HTTP status
        // The error text is already banner-formatted ("Request failed (402): …"), so recover the status from it when the field is absent
        let credit_limit_blocked = agent.session.credit_limit_blocked
            || result.as_ref().err().is_some_and(|e| {
                let status =
                    http_status.or_else(|| crate::app::error_display::parse_http_status(e));
                is_credit_limit_error(status, e)
            });
        // A 401/auth failure already showed an actionable `ReAuthRequired` prompt via the RetryState handler (which runs before this PromptResponse)
        // Suppress the redundant "Turn failed" block and error toast so only the prompt shows
        // The needle matches both the raw "Unauthorized (401)" dump and the banner-formatted "Request failed (401): …" text
        let reauth_prompted = scrollback_has_recent_reauth_prompt(&agent.scrollback)
            || (http_status == Some(401)
                && result.as_ref().err().is_some_and(|e| {
                    e.contains(xai_grok_shell::extensions::notification::HTTP_401_NEEDLE)
                }));
        let request_failed_shown = scrollback_has_recent_request_failed(&agent.scrollback);
        // A dedicated prompt/modal/banner replaces the generic TurnFailed marker and error toast
        // The cases: rate limit, free-usage paywall, model incompatibility, credit 402/403, 401 re-auth, context overflow, and disk-full
        // A formatted RequestFailed banner from RetryState also counts
        let dedicated_ux_shown = rate_limited
            || free_usage_blocked
            || model_incompatible
            || credit_limit_blocked
            || reauth_prompted
            || context_overflow
            || disk_full
            || request_failed_shown
            || crate::app::error_display::written_report_with_nested_running_is_not_turn_failure(
                agent
                    .subagent_sessions
                    .values()
                    .any(|info| info.is_running()),
                agent.session.tracker.output_since_last_finish(),
                None,
                result.as_ref().err().map(String::as_str).unwrap_or(""),
            );
        let elapsed = agent.turn_elapsed();

        {
            let sid = agent.session.session_id.as_ref().map(|s| s.0.as_ref());
            let elapsed_ms = elapsed.map(|d| d.as_millis() as u64).unwrap_or(0);
            let ok = result.is_ok();
            crate::unified_log::info(
                "turn.complete",
                sid,
                Some(serde_json::json!({
                    "elapsed_ms": elapsed_ms,
                    "ok": ok,
                    "was_cancelling": was_cancelling,
                    "send_now_cancel": send_now_cancel,
                    "removed_from_queue": removed_from_queue,
                })),
            );
        }

        // Stash the complete in-flight prompt before finish_turn clears it.
        // Used by CreditLimitRecheckComplete to retry after a tier upgrade.
        if credit_limit_blocked && let Some(prompt) = agent.session.in_flight_prompt.clone() {
            agent.credit_limit_stashed_prompt = Some(prompt);
        }
        // Stash for AuthComplete after 401
        // Prefer in_flight; fall back to compact_held (cleared for cancel-rewind during auto-compact)
        // Skip if both None
        if reauth_prompted {
            let held = agent
                .session
                .in_flight_prompt
                .clone()
                .or_else(|| agent.session.compact_held_prompt.clone());
            if let Some(prompt) = held {
                agent.reauth_stashed_prompt = Some(prompt);
            }
        }

        // qtrace: turn end on this client
        // This clears current_prompt_id and (briefly) returns the client to Idle, the start of the leader-mode turn-end window
        // In that window a freshly-sent prompt can be wrongly local-drained before the next running-prompt broadcast is adopted
        tracing::debug!(
            target: "qtrace",
            pid = std::process::id(),
            event = "turn_end",
            prompt_id = prompt_id.as_deref().unwrap_or(""),
            was_cancelling,
            shared_queue_len = agent.shared_queue.len(),
            pending_len = agent.session.pending_prompts.len(),
            has_pending_adoption = pending_adoption.is_some(),
            session = agent.session.session_id.as_ref().map(|s| s.0.as_ref()).unwrap_or(""),
            "turn ended; client returning to idle",
        );

        let cancel_resume_keep_text = agent
            .session
            .in_flight_prompt
            .as_ref()
            .map(|prompt| prompt.text.clone());
        let cancel_resume_keep_pid = agent.session.current_prompt_id.clone();
        agent.session.finish_turn(&mut agent.scrollback);

        // Insert the session event message (skip TurnCompleted for bash-mode, which has no agent turn)
        let event = match (&result, was_cancelling) {
            (Ok(_), false) if agent.bash_turn => None,
            (Err(_), _) if dedicated_ux_shown => None,
            // `err` is already banner-formatted by `format_acp_error` at the producer, the single formatting owner
            // Don't re-format here
            (Err(err), _) => Some(SessionEvent::TurnFailed {
                error: err.clone(),
                elapsed,
            }),
            (Ok(_), _) => {
                let stop = if was_cancelling {
                    crate::app::turn_completion::TurnStopReason::Cancelled
                } else {
                    crate::app::turn_completion::TurnStopReason::EndTurn
                };
                crate::app::turn_completion::terminal_marker(
                    crate::app::turn_completion::TerminalMarkerInput {
                        stop,
                        elapsed_ms: crate::app::turn_completion::duration_to_elapsed_ms(elapsed),
                        agent_result: None,
                        send_now_cancel: suppress_cancel_marker,
                        cancel_trigger: wire_cancel_trigger.as_deref(),
                        cancellation_category: wire_cancellation_category.as_deref(),
                        // Ok-path marker: the Error arm is unreachable here.
                        error_kind: None,
                        error_banner_present: false,
                    },
                )
            }
        };
        crate::app::turn_completion::push_turn_terminal_marker(agent, event);

        let notification = match (&result, was_cancelling) {
            (Ok(_), false) if !agent.bash_turn => {
                let body = match elapsed {
                    Some(d) => {
                        format!("Turn complete in {}.", crate::util::format_duration(d))
                    }
                    None => String::from("Turn complete."),
                };
                Some((NotificationEventKind::TurnComplete, body))
            }
            (Err(err), _) if !dedicated_ux_shown => {
                Some((NotificationEventKind::AgentError, format!("Error: {err}")))
            }
            _ => None,
        };

        let was_bash_turn = agent.bash_turn;
        finish_turn_view(agent, TurnEnd::Completed);
        // A failed revision is no longer being revised. Keep plan mode itself.
        if result.is_err()
            && pending_adoption.is_none()
            && matches!(
                agent.plan_feedback_in_flight,
                Some(PlanFeedbackInFlight::Revising | PlanFeedbackInFlight::Clarifying)
            )
        {
            agent.plan_feedback_in_flight = None;
        }
        // Worker threads go idle holding this turn's freed pages, and jemalloc on macOS has no decay thread to return them.
        // Here, not in `finish_turn_view`: that also runs on the animation tick, where purges must wait for the frame to draw.
        crate::memory_release::release_retained_memory("turn-end");

        // In-turn reviews die with their ext method. A post-turn review is the waiting UI and stays.
        // Cancelled or failed turns do not open approve/build for an in-progress or rejected plan.
        let dismissed_in_turn_review = agent.dismiss_in_turn_plan_review();
        // Snapshot before take: Default already dropped the review, so a
        // later user Plan entry must not be yanked without set_mode.
        let leave_after_lost_default = agent.is_post_turn_build_starting();
        let execute_plan_settled = agent.take_execute_plan_prompt(prompt_id.as_deref());
        let completed_end_turn = matches!(
            &result,
            Ok(pr) if !was_cancelling && pr.stop_reason == acp::StopReason::EndTurn
        );
        if execute_plan_settled {
            // Failed or cancelled start keeps the original review. Do
            // not treat !plan_mode_active as proof: a user Default can
            // clear that before ExecutePlan refuses.
            if completed_end_turn {
                agent.commit_post_turn_plan_approved();
                agent.clear_kept_plan();
                if leave_after_lost_default {
                    agent.leave_plan_after_approved_build();
                }
            } else {
                agent.pending_post_turn_commit = None;
                agent.show_plan_preview_if_available();
            }
        } else if !dismissed_in_turn_review {
            // EndTurn, cancel, and fail all open review when a keep exists.
            // has_kept_plan / plan-mode guards live in open_post_turn_plan_review.
            agent.open_post_turn_plan_review();
        }

        // TurnComplete suppressed when the queue is non-empty (the badge fires only after the final queued turn); AgentError always fires
        if let Some((kind, body)) = notification {
            // A stashed server-authoritative adoption means the next turn is about to start
            // So treat the queue as non-empty (suppress TurnComplete and the idle escapes), mirroring the local non-empty-queue behavior
            let queue_empty =
                agent.session.pending_prompts.is_empty() && pending_adoption.is_none();
            let session_name = agent
                .display_name
                .as_deref()
                .or(agent.generated_session_title.as_deref());

            // Skip idle escapes when the queue is non-empty: the next turn starts immediately and would overwrite them (title flicker)
            if queue_empty {
                let cwd_str = app.cwd.to_string_lossy();
                let model = agent.session.models.current_model_name();
                let idle_title = crate::notifications::TitleState {
                    session_name,
                    model: model.as_deref(),
                    activity: None,
                    has_pending_permissions: false,
                    cwd: Some(&cwd_str),
                    turn_elapsed: None,
                    is_busy: false,
                    focused: true,
                    spawn_description: None,
                };
                app.pending_notification_escapes =
                    app.notification_service.build_idle_escapes(&idle_title);
            }

            if kind != NotificationEventKind::TurnComplete || queue_empty {
                // Defer the notification so the terminal has time to apply the idle title
                // Ghostty debounces setTitle() by 75 ms (SurfaceView_AppKit.swift:576)
                // So we need more than 75 ms before the notification reads self.title for the subtitle; 3 ticks × 33 ms ≈ 99 ms
                let session_id = agent.session.session_id.as_ref().map(|s| s.0.to_string());

                // Use the session name as the notification title so terminals that show it (Ghostty/OSC 777) display which session completed
                // For body-only protocols (Warp, iTerm2/OSC 9), emit_notification folds the title into the body automatically
                let notif_title = session_name
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "Grok".into());

                app.deferred_notification = Some((
                    NotificationEvent {
                        kind,
                        title: notif_title,
                        body,
                        session_id,
                    },
                    3,
                ));
            }
        }

        if let Err(ref err) = result {
            tracing::error!(agent = ?agent_id, error = %err, "Prompt failed");
        }

        // Predicted-next-prompt (tab autocomplete): wipe any stale suggestion at every turn boundary
        // This must run before the reconnect and credit-limit early returns below, which skip the fetch gate entirely
        // A prior ghost would otherwise survive those paths
        agent.prompt.prompt_suggestion.clear();

        // Cancelled turns resume queue processing one item at a time through the same drain path as normal completions
        // `maybe_drain_queue` keeps the idle-only and editing-front guards so we do not send from under the user
        if app.reconnect_pending {
            if let Some(p) = pending_adoption {
                agent.discard_pending_adoption_updates(&p.prompt_id);
            }
            // Kind prompt stays queued across reconnect. After this skip, a
            // command row still drains: PromptResponse already left L1 idle.
            let command_ready = agent
                .session
                .pending_prompts
                .front()
                .is_some_and(|row| row.kind == crate::app::agent::QueueEntryKind::Command);
            if command_ready {
                let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
                persist_pending_prompts(agent);
                let page_flip_entry = drain.page_flip_entry;
                let effects = drain.effects;
                note_peek_page_flip(app, agent_id, page_flip_entry);
                return effects;
            }
            return vec![];
        }

        // Credit-limit (403 legacy / 402 pool): strip stale error blocks, then do a one-shot subscription re-check
        // If the tier changed (user upgraded mid-session), the stashed prompt is retried automatically; otherwise the upsell is shown
        if credit_limit_blocked
            && let Some(pool) =
                super::billing::pooled_credit_limit(result.as_ref().err().map(String::as_str))
        {
            // Pooled mode: report the pool itself. Do not recheck one account's
            // subscription or offer to buy credits for it.
            let to_remove: Vec<usize> = super::auth::trailing_session_events(&agent.scrollback)
                .filter(|(_, ev)| {
                    matches!(
                        ev,
                        SessionEvent::RequestFailed { .. }
                            | SessionEvent::RetryFailed { .. }
                            | SessionEvent::TurnFailed { .. }
                    )
                })
                .map(|(idx, _)| idx)
                .collect();
            for idx in to_remove {
                agent.scrollback.remove_from(idx);
            }
            if let Some(p) = pending_adoption {
                agent.discard_pending_adoption_updates(&p.prompt_id);
            }
            agent.session.credit_limit_blocked = false;
            super::billing::open_pooled_credit_limit(agent, &pool);
            let drain = super::queue::maybe_drain_queue(agent, &mut app.pending_image_notices);
            super::queue::note_peek_page_flip(app, agent_id, drain.page_flip_entry);
            return drain.effects;
        }
        if credit_limit_blocked {
            // Strip stale error blocks that were pushed before the credit-limit was detected
            let to_remove: Vec<usize> = super::auth::trailing_session_events(&agent.scrollback)
                .filter(|(_, ev)| {
                    matches!(
                        ev,
                        SessionEvent::RequestFailed { .. }
                            | SessionEvent::RetryFailed { .. }
                            | SessionEvent::TurnFailed { .. }
                    )
                })
                .map(|(idx, _)| idx)
                .collect();
            for idx in to_remove {
                agent.scrollback.remove_from(idx);
            }

            // Defer the upsell until the subscription re-check completes
            // Queue drain and billing fetch happen in the CreditLimitRecheckComplete handler
            if let Some(p) = pending_adoption {
                agent.discard_pending_adoption_updates(&p.prompt_id);
            }
            return vec![Effect::CreditLimitRecheck { agent_id }];
        }

        // Free-usage paywall (a 429 with subscription:free-usage-exhausted)
        // Driver-only by construction: viewers never receive a PromptResponse
        // No queue drain: queued prompts would fail on the same exhausted quota
        if free_usage_blocked {
            let auth_method = app.login_method_id.as_ref().map(|id| id.0.to_string());
            super::billing::open_free_usage_upsell(agent, auth_method);
            if let Some(p) = pending_adoption {
                agent.discard_pending_adoption_updates(&p.prompt_id);
            }
            return vec![];
        }

        // FIFO order: a server-authoritative prompt may have drained into the running slot during this turn's teardown
        // Adopt it now (finish_turn cleared current_prompt_id) and run the turn-start shim
        // This sets `TurnRunning`, so the `maybe_drain_queue` below no-ops rather than draining a local prompt; the leader owns the drain order
        let adopted_page_flip = if let Some(p) = pending_adoption
            && agent.session.current_prompt_id.is_none()
        {
            if response_pid.as_deref() != Some(p.prompt_id.as_str())
                && agent.should_adopt_running_prompt(&p.prompt_id)
            {
                apply_turn_start_shim(agent, p.prompt_id, p.text, &p.kind, p.combined_texts)
            } else {
                agent.discard_pending_adoption_updates(&p.prompt_id);
                None
            }
        } else {
            None
        };

        // Auto-run a sentence-leading `/implement` follow-up from the prior
        // user prompt (settings-gated, default on). Before drain so the
        // enqueue is visible to `maybe_drain_queue`. Skip cancel/error/bash
        // and when a server adoption already owns the running slot.
        if result.is_ok()
            && !was_cancelling
            && !was_bash_turn
            && agent.session.current_prompt_id.is_none()
        {
            crate::app::auto_implement::on_successful_turn_end(agent);
            // Successful finish: clear marker unless live background subagents
            // still own incomplete work (implement killall dogfood).
            super::turn::finalize_cancel_resume_after_successful_turn(
                agent,
                cancel_resume_keep_text.as_deref(),
                cancel_resume_keep_pid.as_deref(),
            );
        } else if result.is_err()
            && !was_cancelling
            && !rate_limited
            && !credit_limit_blocked
            && !free_usage_blocked
            && agent.session.current_prompt_id.is_none()
        {
            // Failed PromptResponse (not rate-limit / credits): ensure a
            // cancel-resume marker is on disk so reopen / `/rebuild` auto-
            // resumes even when an older clear-on-error path wiped the eager
            // turn-start file. History recovery also covers the no-marker
            // case via `last_primary_user_turn_failed_in_replay` after load
            // replay of durable `stop_reason: error`.
            if let Some(text) = cancel_resume_keep_text
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                let now = jiff::Timestamp::now().to_string();
                if let Some(marker) =
                    xai_grok_shell::session::canceled_turn_resume::build_user_cancel_marker(
                        text,
                        cancel_resume_keep_pid.as_deref(),
                        now,
                    )
                {
                    let cwd = agent.session.cwd.to_string_lossy().into_owned();
                    if let Some(sid) = agent.session.session_id.as_ref().map(|s| s.0.as_ref()) {
                        match xai_grok_shell::session::canceled_turn_resume::write_canceled_turn_resume(
                            &cwd, sid, &marker,
                        ) {
                            Ok(()) => tracing::info!(
                                session = %sid,
                                prompt_len = text.len(),
                                "canceled_turn_resume: marker written (error terminal PromptResponse)"
                            ),
                            Err(e) => tracing::warn!(
                                error = %e,
                                session = %sid,
                                "canceled_turn_resume: error-terminal write failed"
                            ),
                        }
                    }
                }
            }
        }
        let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
        persist_pending_prompts(agent);
        let page_flip_entry = adopted_page_flip.or(drain.page_flip_entry);
        let mut effects = drain.effects;
        if reauth_prompted {
            effects.push(Effect::AskSiblingAuthorize { delay_ms: 0 });
        }

        // Predicted-next-prompt (tab autocomplete): fetch a fresh suggestion (the stale one was wiped above)
        // It fetches only after a clean, non-bash agent turn that leaves the session idle with an empty prompt and no queued work, local or server-side
        // A draft in progress or a draining queue means the user is already mid-thought
        if crate::views::prompt_suggestion::resolve_enabled()
            && result.is_ok()
            && !was_cancelling
            && !was_bash_turn
            && agent.prompt.text().is_empty()
            && agent.session.pending_prompts.is_empty()
            && agent.shared_queue.is_empty()
            && agent.session.state.is_idle()
            && let Some(session_id) = agent.session.session_id.as_ref().map(|s| s.0.to_string())
        {
            let generation = agent.prompt.prompt_suggestion.begin_fetch();
            let model = crate::views::prompt_suggestion::resolve_model();
            effects.push(Effect::FetchPromptSuggestion {
                agent_id,
                generation,
                model,
                session_id: Some(session_id),
            });
        }

        effects.push(Effect::FetchBilling {
            agent_id,
            silent: true,
            nonce: Default::default(),
            force_refresh: false,
        });
        note_peek_page_flip(app, agent_id, page_flip_entry);
        return effects;
    }
    vec![]
}

/// `/flush` or `/dream` finished: close the command state and post its outcome line.
pub(super) fn handle_memory_command_complete(
    app: &mut AppView,
    agent_id: AgentId,
    kind: MemoryCommandKind,
    result: Result<(String, bool), String>,
) -> Vec<Effect> {
    let Some(agent) = app.agents.get_mut(&agent_id) else {
        return vec![];
    };
    let command = match kind {
        MemoryCommandKind::Flush => AgentCommand::MemoryFlush,
        MemoryCommandKind::Dream => AgentCommand::MemoryDream,
    };
    if agent.session.state.command_in_flight() != Some(&command) {
        tracing::debug!(
            ?command,
            "Ignoring memory command result (not in its command state)"
        );
        return vec![];
    }
    let elapsed = agent.turn_elapsed().unwrap_or_default();
    agent.session.finish_command();

    let (summary, succeeded) = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::error!(agent = ?agent_id, ?command, %error, "Memory command failed");
            (error, false)
        }
    };
    agent.scrollback.push_block(RenderBlock::session_event(
        SessionEvent::MemoryCommandCompleted {
            summary,
            succeeded,
            elapsed,
        },
    ));

    agent.mark_turn_finished(TurnEnd::Completed);
    agent.activity_started_at = None;
    agent.last_activity = None;

    if app.reconnect_pending {
        return vec![];
    }
    let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
    note_peek_page_flip(app, agent_id, drain.page_flip_entry);
    drain.effects
}

pub(super) fn handle_compact_complete(
    app: &mut AppView,
    agent_id: AgentId,
    result: Result<(), crate::app::effects::CompactError>,
) -> Vec<Effect> {
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        // Defensive: only process if we're still in a compact command state.
        let was_cancelling = matches!(
            agent.session.state,
            AgentState::CommandCancelling {
                command: AgentCommand::Compact,
            }
        );
        if !matches!(
            agent.session.state,
            AgentState::CommandRunning {
                command: AgentCommand::Compact,
                ..
            } | AgentState::CommandCancelling {
                command: AgentCommand::Compact,
            }
        ) {
            tracing::debug!("Ignoring CompactComplete (not in compact command state)");
            return vec![];
        }

        let elapsed = agent.turn_elapsed();
        agent.session.finish_command();

        match &result {
            Ok(()) => {
                agent.scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::CompactCompleted {
                        elapsed: elapsed.unwrap_or_default(),
                    },
                ));
            }
            // Typed kind with old-shell text fallback, per `compact_error`.
            Err(err) if was_cancelling || err.cancelled => {
                agent.scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::CompactionCancelled,
                ));
            }
            Err(err) => {
                tracing::error!(agent = ?agent_id, error = %err.message, "Compaction failed");
                // The message is already sanitized and capped by the effect layer
                agent.scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::CompactionFailed {
                        error: err.message.clone(),
                    },
                ));
            }
        }

        agent.mark_turn_finished(TurnEnd::Completed);
        agent.activity_started_at = None;
        agent.last_activity = None;

        if app.reconnect_pending {
            return vec![];
        }
        let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
        note_peek_page_flip(app, agent_id, drain.page_flip_entry);
        return drain.effects;
    }
    vec![]
}

pub(super) fn handle_suggestion_debounce_expired(
    app: &mut AppView,
    agent_id: AgentId,
    generation: u64,
) -> Vec<Effect> {
    // Route by the agent that set the timer (the timer carries it), not the active view
    // A view switch inside the debounce window must neither fire a spurious fetch on another agent nor drop this one's
    let Some(agent) = app.agents.get(&agent_id) else {
        return vec![];
    };
    // Bash-mode feature: a debounce that outlives the mode fetches nothing.
    if agent.prompt_input_mode != crate::app::agent_view::PromptInputMode::Bash {
        return vec![];
    }
    if !agent.prompt.suggestions.on_debounce_expired(generation) {
        return vec![];
    }
    let text = agent.prompt.text().to_owned();
    let cursor = agent.prompt.cursor();
    let cwd = agent.session.cwd.to_string_lossy().into_owned();
    let include_ai = agent.prompt.suggestions.ai_enabled;
    let ai_model = agent.prompt.suggestions.ai_model.clone();
    let session_id = agent.session.session_id.as_ref().map(|s| s.0.to_string());
    vec![Effect::FetchShellSuggestions {
        agent_id,
        text,
        cursor,
        cwd,
        generation,
        limit: crate::views::suggestion_controller::SHELL_SUGGEST_WIRE_LIMIT,
        include_ai,
        ai_model,
        session_id,
        // The as-you-type (ghost) suggestions keep the history/AI providers
        token_only: false,
    }]
}

#[cfg(test)]
mod tests {
    use crate::app::actions::{Action, Effect};
    use crate::app::agent::AgentId;
    use crate::app::dispatch::router::dispatch;
    use crate::app::dispatch::tests::test_app_with_agent;

    /// Surmount / grok-oss fork; tests are contracts.
    /// Operator Enter send appends `prompt_wal.jsonl` before the model wait
    /// (`Effect::SendPrompt`) is returned.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn prompt_wal_appends_on_enter_before_model_wait() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-enter-send";
        let body = "operator enter send that must hit the WAL first";

        let mut app = test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
        }

        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == body)),
            "Enter send must still ask the model; WAL is extra durability, got {effects:?}"
        );
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            rows.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Send
                    && r.text == body
                    && r.session_id == sid
            }),
            "prompt_wal.jsonl must contain the Enter send before model wait, got {rows:?}"
        );
    }

    /// Operator: "you're still not clearing the prompt input in the latest
    /// build." Screenshot 2026-09-15: Human line already in the transcript
    /// (`why is my system being rly gay rn? [Image #1]`), Waiting for the
    /// model, composer still holding that same text and image chip,
    /// Enter:interject. After a successful send that starts Waiting for the
    /// model, composer text and image chips must be empty. WAL still records
    /// the sent body. Isolated Preview persist-clear and compact clear stay
    /// on their own tests.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn successful_send_with_image_chip_must_clear_composer_while_waiting_for_the_model() {
        use crate::views::prompt_widget::KIND_IMAGE;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "clear-composer-after-image-send";
        let typed = "why is my system being rly gay rn?";

        let mut app = test_app_with_agent();
        let agent_id = AgentId(0);
        let body = {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.prompt.set_text(typed);
            let img = crate::prompt_images::from_clipboard_data(&crate::clipboard::ImageData {
                data: vec![1, 2, 3],
                mime_type: "image/png".into(),
            });
            agent.prompt.insert_image(img).expect("image chip attached");
            assert!(
                agent
                    .prompt
                    .textarea
                    .elements()
                    .iter()
                    .any(|e| e.kind == KIND_IMAGE),
                "fixture must include an image chip, not only plain text"
            );
            assert!(
                !agent.prompt.images.is_empty(),
                "fixture must keep the pasted image on the composer"
            );
            agent.prompt.text().to_string()
        };
        assert!(
            body.contains(typed) && body.contains("[Image #1]"),
            "send payload must be the Human line plus image chip, got {body:?}"
        );

        let effects = dispatch(Action::SendPrompt(body.clone()), &mut app);
        let sent_blocks = effects.iter().any(|e| {
            matches!(e, Effect::SendPromptBlocks { .. })
                || matches!(e, Effect::SendPrompt { text, .. } if text == &body)
        });
        assert!(
            sent_blocks,
            "idle image send must start Waiting for the model (SendPromptBlocks or SendPrompt), got {effects:?}"
        );

        let agent = app.agents.get(&agent_id).unwrap();
        assert!(
            agent.session.state.is_turn_running(),
            "successful send must start the model wait, state={:?}",
            agent.session.state
        );
        assert!(
            agent.prompt.text().trim().is_empty(),
            "you're still not clearing the prompt input in the latest build: leftover composer text={:?}",
            agent.prompt.text()
        );
        assert!(
            agent.prompt.images.is_empty()
                && !agent
                    .prompt
                    .textarea
                    .elements()
                    .iter()
                    .any(|e| e.kind == KIND_IMAGE),
            "image chip must leave the composer after the send starts Waiting for the model"
        );
        assert!(
            !agent.prompt.text().contains(typed),
            "unsent persist must not keep the sent Human body; persist={:?}",
            agent.prompt.text()
        );
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            rows.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Send
                    && r.text == body
                    && r.session_id == sid
            }),
            "cleared composer is not a lost prompt: WAL must still hold the sent body, got {rows:?}"
        );
    }

    /// Enter with a pasted (or typed) prompt must not wipe the composer without
    /// enqueueing or sending. `[pause]` must not swallow that Enter into a silent
    /// drop. Prompt WAL must record the send. Do not fit tests to a wipe.
    ///
    /// Operator: 15-line paste chip `[Pasted: 15 lines]`, footer `[pause]` (that
    /// chrome is the pause *button*, not engaged pause; engaged pause paints
    /// `[resume]`), caret after the chip, Enter. Composer emptied. No Human
    /// turn. No Waiting for the model. Still `[pause]`. Enter:send hint gone.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn enter_after_paste_chip_must_wal_send_not_wipe_without_enqueue() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-paste-chip-enter";
        // 15-line paste → `[Pasted: 15 lines]` chip; caret after chip sends.
        let body = (1..=15)
            .map(|n| format!("paste line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        let mut app = test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            let _ = agent.prompt.handle_paste(&body);
            assert!(
                agent
                    .prompt
                    .textarea
                    .elements()
                    .iter()
                    .any(|e| e.kind == crate::views::prompt_widget::KIND_PASTE),
                "15-line paste must become a paste chip"
            );
            let payload = agent
                .prompt
                .try_send()
                .expect("try_send after paste chip must yield the 15 lines");
            assert_eq!(
                payload, body,
                "paste-chip payload must be the 15 lines, not an empty string"
            );
        }
        assert!(
            !app.global_work_pause.is_active(),
            "footer [pause] button chrome is not engaged pause"
        );

        let effects = dispatch(Action::SendPrompt(body.clone()), &mut app);
        let sent = effects
            .iter()
            .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == &body));
        let agent = app.agents.get(&agent_id).unwrap();
        let enqueued = agent.session.pending_prompts.iter().any(|p| p.text == body);
        assert!(
            sent || enqueued,
            "Enter after paste chip must SendPrompt or leave a visible enqueue, got effects={effects:?} pending={:?}",
            agent
                .session
                .pending_prompts
                .iter()
                .map(|p| &p.text)
                .collect::<Vec<_>>()
        );
        if !sent && !enqueued {
            assert!(
                !agent.prompt.text().trim().is_empty(),
                "composer must not be empty when neither send nor enqueue happened"
            );
        }
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            rows.iter().any(|r| {
                (r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Send
                    || r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Queue)
                    && r.text == body
                    && r.session_id == sid
            }),
            "prompt_wal.jsonl must record the paste-chip Enter (Send or Queue), got {rows:?}"
        );
        if sent {
            assert!(
                rows.iter().any(|r| {
                    r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Send
                        && r.text == body
                }),
                "idle Enter after paste chip must WAL Send, got {rows:?}"
            );
        }
    }

    /// Same Enter while global-pause *chrome* `[pause]` is visible (idle, not
    /// engaged). Engaged pause paints `[resume]`. Must still send.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn enter_after_paste_chip_with_pause_button_chrome_still_sends() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-paste-pause-chrome";
        let body = (1..=15)
            .map(|n| format!("pause-chrome line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        let mut app = test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            let _ = agent.prompt.handle_paste(&body);
            assert_eq!(agent.prompt.try_send().as_deref(), Some(body.as_str()));
        }
        // Pause *button* chrome can paint while idle hosts show work controls;
        // engaged pause is `is_active()` and paints `[resume]`.
        assert!(!app.global_work_pause.is_active());
        let chrome = crate::views::turn_status::work_control_chrome(
            true, /* turn_running */ false, /* subagents */ 0,
            /* global_paused */ false,
        );
        assert!(
            !chrome.pause_is_resume,
            "[pause] button chrome is not engaged pause"
        );

        let effects = dispatch(Action::SendPrompt(body.clone()), &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == &body)),
            "Enter with [pause] button chrome (not engaged) must still SendPrompt, got {effects:?}"
        );
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            rows.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Send && r.text == body
            }),
            "WAL must record Send when pause button chrome is not engaged, got {rows:?}"
        );
        let agent = app.agents.get(&agent_id).unwrap();
        assert!(
            agent.prompt.text().trim().is_empty(),
            "successful send may clear the composer"
        );
    }

    /// drain_blocked (e.g. TurnCancelling) must not wipe without WAL + enqueue.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn enter_while_drain_blocked_must_wal_queue_or_keep_composer() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-drain-blocked-paste";
        let body = (1..=15)
            .map(|n| format!("drain-blocked line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        let mut app = test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            // Not turn_running, not idle → local enqueue + drain_blocked.
            agent.session.state = crate::app::agent::AgentState::TurnCancelling;
            let _ = agent.prompt.handle_paste(&body);
            assert_eq!(agent.prompt.try_send().as_deref(), Some(body.as_str()));
        }

        let effects = dispatch(Action::SendPrompt(body.clone()), &mut app);
        let sent = effects
            .iter()
            .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == &body));
        let agent = app.agents.get(&agent_id).unwrap();
        let enqueued = agent.session.pending_prompts.iter().any(|p| p.text == body);
        assert!(
            !sent,
            "TurnCancelling must not drain to SendPrompt, got {effects:?}"
        );
        assert!(
            enqueued || !agent.prompt.text().trim().is_empty(),
            "drain_blocked must enqueue or keep the composer; pending={:?} composer={:?}",
            agent
                .session
                .pending_prompts
                .iter()
                .map(|p| &p.text)
                .collect::<Vec<_>>(),
            agent.prompt.text()
        );
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        if enqueued {
            assert!(
                rows.iter().any(|r| {
                    r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Queue
                        && r.text == body
                }),
                "drain_blocked enqueue must WAL Queue, got {rows:?}"
            );
        }
    }
}
