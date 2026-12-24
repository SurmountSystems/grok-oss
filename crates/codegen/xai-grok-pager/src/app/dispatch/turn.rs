//! Turn cancellation, task and subagent kills, and overdue turn reconciliation.

use super::ctx::{active_subagent_view_mut, get_active_agent_mut};
use super::permissions::drain_permission_queue;
use super::queue::{apply_turn_start_shim, maybe_drain_queue, note_peek_page_flip};
use crate::app::acp_handler::task_view_by_session_id;
use crate::app::actions::Effect;
use crate::app::agent::{AgentId, AgentSession};
use crate::app::agent_view::{ActivePane, AgentView};
use crate::app::app_view::{ActiveView, AppView};
use crate::app::cancel_latency::{CancelOrigin, TurnEnd};
use crate::scrollback::EntryId;
use crate::scrollback::blocks::SessionEvent;
use crate::scrollback::state::ScrollbackState;
use std::time::Instant;
use xai_grok_telemetry::events::CancellationScope;

/// Map `[ui].cancel_subagents_on_turn_cancel` / in-memory agent preference to `cancel_subagents` for the cancel wire payload.
/// `None` means prompt.
fn effective_cancel_subagents_preference(
    agent_pref: Option<bool>,
    ui: &xai_grok_shell::agent::config::UiConfig,
) -> Option<bool> {
    agent_pref.or(match ui.cancel_subagents_on_turn_cancel.as_deref() {
        Some("always_stop") => Some(true),
        Some("always_continue") => Some(false),
        _ => None,
    })
}

fn cancel_subagents_pref_canonical(stop: bool) -> &'static str {
    if stop {
        "always_stop"
    } else {
        "always_continue"
    }
}

fn cancel_subagents_pref_canonical_from_ui(
    ui: &xai_grok_shell::agent::config::UiConfig,
) -> &'static str {
    match ui.cancel_subagents_on_turn_cancel.as_deref() {
        Some("always_stop") => "always_stop",
        Some("always_continue") => "always_continue",
        _ => "ask",
    }
}

/// Apply a global always-stop / always-continue preference to every agent and `app.current_ui`.
/// In-memory only; the caller emits `Effect::PersistSetting`.
pub(super) fn apply_cancel_subagents_preference_global(app: &mut AppView, stop: bool) {
    let canonical = cancel_subagents_pref_canonical(stop);
    app.current_ui.cancel_subagents_on_turn_cancel = Some(canonical.to_string());
    for agent in app.agents.values_mut() {
        agent.cancel_subagents_preference = Some(stop);
    }
}

/// Nested jobs overlay [stop] must kill.
///
/// Parented specialists always. The overlay row itself only when the parent
/// is Idle: session/cancel on the overlay view can sit on Cancelling without
/// ending that background nested job. A TurnRunning parent cancels the overlay
/// child with CancelTurn; KillSubagent for that same row uses the parent session.
fn overlay_live_kill_ids(app: &AppView, id: AgentId) -> Vec<String> {
    let Some(agent) = app.agents.get(&id) else {
        return vec![];
    };
    let Some(child_sid) = agent.visible_nested_overlay_sid() else {
        return vec![];
    };
    if !agent.subagent_views.contains_key(child_sid) {
        return vec![];
    }
    let mut ids = Vec::new();
    let mut push = |info: &crate::app::subagent::SubagentInfo| {
        if info.is_running() && info.attempt.workflow_run_id.is_none() {
            let id = info.subagent_id.to_string();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    };
    if agent.session.state.is_idle()
        && let Some(info) = agent.subagent_sessions.get(child_sid)
    {
        push(info);
    }
    for info in agent.subagent_sessions.values() {
        if info.attempt.parent_session_id.as_deref() == Some(child_sid) {
            push(info);
        }
    }
    ids
}

/// Second `[stop]` while already Cancelling re-sends `CancelTurn` and
/// finishes the local spinner so the Operator box accepts typing.
/// The first stop stays in `TurnCancelling` so resend grace can run.
/// Mouse `[stop]` and the dashboard stop key are that force-finish.
/// A hint-less retry keeps `pending_cancel_resend` and stays Cancelling.
fn cancel_retry_is_force_finish(agent: &crate::app::agent_view::AgentView) -> bool {
    matches!(
        agent.cancel_trigger_hint,
        Some(crate::app::actions::CancelTrigger::Mouse)
            | Some(crate::app::actions::CancelTrigger::DashboardStop)
    )
}

fn finish_user_cancel_retry(agent: &mut crate::app::agent_view::AgentView) {
    agent.session.state = crate::app::agent::AgentState::Idle;
    agent.pending_cancel_resend = None;
    agent.cancel_trigger_hint = None;
    // Scrollback binds bare `h` to fold. After cancel the Operator box must take that key.
    let _ = agent.set_active_pane(ActivePane::Prompt, true);
}

pub(super) fn dispatch_cancel_turn(app: &mut AppView) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    // Overlay [stop] is the child's turn. Parent may be Idle (background Task) and the ask panel would render under the overlay, unreachable.
    if let Some(agent) = active_subagent_view_mut(app) {
        // No wire target: leave local state alone (do not flip to Cancelling).
        let Some(session_id) = agent.session.session_id.clone() else {
            return vec![];
        };
        let retrying = agent.any_cancel_pending();
        crate::unified_log::info(
            if retrying {
                "cancel.retry"
            } else {
                "cancel.overlay"
            },
            Some(&session_id.0),
            Some(serde_json::json!({
                "current_prompt_id": agent.session.current_prompt_id,
            })),
        );
        if retrying {
            agent.clear_send_now_expectation();
            let effect = emit_cancel_turn(
                agent, session_id, /* cancel_subagents */ true,
                /* rewind_prompt_id */ None,
            );
            // Overlay [stop] while the child is already Cancelling re-sends
            // and finishes. The parent pane keeps the mouse / dashboard
            // split: a hint-less retry stays Cancelling.
            finish_user_cancel_retry(agent);
            return vec![effect];
        }
        let mut overlay_notices = Vec::new();
        let (effects, _page_flip) = cancel_agent_turn(
            agent,
            /* cancel_rewind_enabled */ false,
            /* cancel_subagents */ true,
            CancelOrigin::UserGesture,
            &mut overlay_notices,
        );
        return effects;
    }
    // Focused running subagent with no child view (no overlay to cancel through): kill is the same action as the row's kill button
    let focused_subagent_kill = app.agents.get(&id).and_then(|agent| {
        let child_sid = agent.active_subagent.as_ref()?;
        let info = agent.subagent_sessions.get(child_sid.as_str())?;
        info.is_running().then(|| info.subagent_id.to_string())
    });
    if let Some(subagent_id) = focused_subagent_kill {
        return dispatch_kill_subagent(app, subagent_id);
    }
    let ui_pref = effective_cancel_subagents_preference(None, &app.current_ui);

    // Scoped agent borrow: extract decisions, then release before `do_cancel_turn`.
    let preferred_cancel_subagents = {
        let Some(agent) = app.agents.get_mut(&id) else {
            return vec![];
        };
        let resolved_pref = agent.cancel_subagents_preference.or(ui_pref);
        // Retry path: a cancel was already sent (`TurnCancelling`) but the turn never resolved
        // Ctrl+C / palette CancelTurn is then never a dead key on a stuck "Cancelling…" spinner
        // A retry after a one-shot "Continue to run" must not escalate to killing the subagents the user chose to keep
        let resolve_cancel_subagents = |agent: &crate::app::agent_view::AgentView| {
            let target = agent
                .running_wake_turn
                .as_ref()
                .map(|wake| wake.prompt_id.clone())
                .or_else(|| agent.session.current_prompt_id.clone());
            agent
                .pending_cancel_resend
                .as_ref()
                .filter(|p| p.prompt_id == target)
                .map(|p| p.cancel_subagents)
                .or(resolved_pref)
                .unwrap_or(true)
        };
        if agent.session.state.is_cancelling() {
            let Some(session_id) = agent.session.session_id.clone() else {
                return vec![];
            };
            crate::unified_log::info(
                "cancel.retry",
                Some(&session_id.0),
                Some(serde_json::json!({
                    "current_prompt_id": agent.session.current_prompt_id,
                })),
            );
            // Explicit user cancel supersedes any pending send-now expectation (its marker renders).
            agent.clear_send_now_expectation();
            let force_finish = cancel_retry_is_force_finish(agent);
            let cancel_subagents = resolve_cancel_subagents(agent);
            let effect = emit_cancel_turn(
                agent,
                session_id,
                cancel_subagents,
                /* rewind_prompt_id */ None,
            );
            // Mouse [stop] and the dashboard stop key finish the spinner.
            // A hint-less retry (Esc / palette) re-sends and stays Cancelling
            // so the recorded subagent choice survives reconcile.
            if force_finish {
                finish_user_cancel_retry(agent);
            }
            return vec![effect];
        }
        // Compact owns the pane (`CommandRunning`) even if a leftover wake marker is still set; `/compact` can drain while that marker is live
        // This branch must beat the wake early-return or Esc never calls cancel_compact
        if agent.session.state.is_compact_running() {
            resolved_pref.or(Some(true))
        } else if agent.running_wake_turn.is_some() {
            // Keyed on the wake marker, not on an idle pane: a local send during a wake start_turn's the pane while the shell's front turn is still the wake
            // Cancel that wake; the queued user prompt must survive
            let Some(session_id) = agent.session.session_id.clone() else {
                return vec![];
            };
            agent.clear_send_now_expectation();
            let cancel_subagents = resolve_cancel_subagents(agent);
            agent.mark_wake_cancel_sent();
            return vec![emit_cancel_turn(
                agent,
                session_id,
                cancel_subagents,
                /* rewind_prompt_id */ None,
            )];
        } else if !agent.session.state.is_turn_running() {
            return vec![];
        } else {
            // Check all running subagents, not just those from the current turn.
            // A dangling `active_subagent` is not an overlay. The parent ask
            // panel still opens, even when always-continue would skip it.
            let dangling_overlay = agent
                .active_subagent
                .as_ref()
                .is_some_and(|sid| !agent.subagent_views.contains_key(sid.as_str()));
            let running_count = agent
                .subagent_sessions
                .values()
                .filter(|s| s.is_running() && s.attempt.workflow_run_id.is_none())
                .count();
            if (dangling_overlay || resolved_pref.is_none())
                && running_count > 0
                && agent.cancel_turn_view.is_none()
            {
                // Mandatory ingress wins: evict an open feedback modal before the cancel prompt takes input.
                agent.displace_feedback_modal(
                    crate::views::feedback_modal::FeedbackModalDisplacement::CancelTurn,
                );
                agent.cancel_turn_view = Some(crate::views::modal::CancelTurnViewState {
                    active_idx: 0,
                    running_count,
                });
                // Default focus to the picker so keyboard up/down navigates options immediately
                // With the scrollback pane focused (e.g. browsing history) the modal would open but keys would still go to scrollback.
                // The picker was then only reachable via mouse hover/click
                if agent.active_pane == ActivePane::Scrollback {
                    agent.active_pane = ActivePane::Prompt;
                }
                return vec![];
            }
            resolved_pref
        }
    };

    do_cancel_turn(
        app,
        preferred_cancel_subagents.unwrap_or(true),
        CancelOrigin::UserGesture,
    )
}

pub(super) fn dispatch_cancel_turn_choice(
    app: &mut AppView,
    choice: crate::views::modal::CancelTurnChoice,
) -> Vec<Effect> {
    use crate::views::modal::CancelTurnChoice;
    let cancel_subagents = matches!(
        choice,
        CancelTurnChoice::StopRunning | CancelTurnChoice::AlwaysStop
    );

    if let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        agent.cancel_turn_view = None;
        agent.cancel_turn_buttons.clear();
    }

    let mut effects = Vec::new();
    match choice {
        CancelTurnChoice::AlwaysStop | CancelTurnChoice::AlwaysContinue => {
            let stop = matches!(choice, CancelTurnChoice::AlwaysStop);
            let prev_canonical = cancel_subagents_pref_canonical_from_ui(&app.current_ui);
            let new_canonical = cancel_subagents_pref_canonical(stop);
            apply_cancel_subagents_preference_global(app, stop);
            if prev_canonical != new_canonical {
                tracing::info!(
                    target: "settings",
                    key = "cancel_subagents_on_turn_cancel",
                    value = new_canonical,
                    "setting changed",
                );
                effects.push(Effect::PersistSetting {
                    key: "cancel_subagents_on_turn_cancel",
                    value: crate::settings::SettingValue::Enum(new_canonical),
                    rollback_value: crate::settings::SettingValue::Enum(prev_canonical),
                });
            }
        }
        // One-shot choices: apply only to this cancel; global/session pref unchanged.
        CancelTurnChoice::StopRunning | CancelTurnChoice::ContinueToRun => {}
    }

    effects.extend(do_cancel_turn(
        app,
        cancel_subagents,
        CancelOrigin::UserGesture,
    ));
    effects
}

pub(super) fn do_cancel_turn_for(
    app: &mut AppView,
    id: crate::app::agent::AgentId,
    cancel_subagents: bool,
    cancel_rewind_enabled: bool,
) -> Vec<Effect> {
    let (effects, page_flip) = {
        let Some(agent) = app.agents.get_mut(&id) else {
            return vec![];
        };
        cancel_agent_turn(
            agent,
            cancel_rewind_enabled,
            cancel_subagents,
            CancelOrigin::UserGesture,
            &mut app.pending_image_notices,
        )
    };
    note_peek_page_flip(app, id, page_flip);
    effects
}

pub(super) fn do_cancel_turn(
    app: &mut AppView,
    cancel_subagents: bool,
    origin: CancelOrigin,
) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let cancel_rewind_enabled = app.cancel_rewind_enabled;
    let (effects, page_flip) = {
        let Some(agent) = app.agents.get_mut(&id) else {
            return vec![];
        };
        cancel_agent_turn(
            agent,
            cancel_rewind_enabled,
            cancel_subagents,
            origin,
            &mut app.pending_image_notices,
        )
    };
    note_peek_page_flip(app, id, page_flip);
    effects
}

fn cancel_agent_turn(
    agent: &mut AgentView,
    cancel_rewind_enabled: bool,
    cancel_subagents: bool,
    origin: CancelOrigin,
    notices: &mut Vec<String>,
) -> (Vec<Effect>, Option<EntryId>) {
    if agent.session.state.is_compact_running() {
        agent.cancel_and_arm(CancellationScope::Compaction, origin);
        agent.cancel_turn_view = None;
        agent.cancel_turn_buttons.clear();
        drain_permission_queue(agent);
        let Some(session_id) = agent.session.session_id.clone() else {
            return (vec![], None);
        };
        agent.clear_send_now_expectation();
        return (
            vec![emit_cancel_turn(
                agent,
                session_id,
                cancel_subagents,
                /* rewind_prompt_id */ None,
            )],
            None,
        );
    }
    if agent.running_wake_turn.is_some() {
        let Some(session_id) = agent.session.session_id.clone() else {
            return (vec![], None);
        };
        agent.clear_send_now_expectation();
        agent.mark_wake_cancel_sent();
        return (
            vec![emit_cancel_turn(
                agent,
                session_id,
                cancel_subagents,
                /* rewind_prompt_id */ None,
            )],
            None,
        );
    }
    // Dead park: a local idle decision, or an in-turn park whose waiter is
    // gone. Finish Idle. Do not CancelTurn or write a rebuild-flush WAL.
    // A post-turn review is not that park. Cancel of a later turn must
    // keep it, comments included. A live waiter stays below, in plan mode.
    if agent.plan_approval_view.as_ref().is_some_and(|pav| {
        pav.is_local_idle_decision || (pav.is_in_turn() && !pav.has_live_ext_waiter())
    }) {
        if let Some(mut pav) = agent.plan_approval_view.take() {
            let _ = pav.send_stale_cancel();
            agent.plan_next_comment_id = pav.next_comment_id;
            agent.prompt.restore(pav.stashed_prompt);
            agent.line_viewer = None;
        }
        agent.session.finish_turn(&mut agent.scrollback);
        agent.mark_turn_finished(TurnEnd::Completed);
        agent.clear_send_now_expectation();
        let drain = maybe_drain_queue(agent, notices);
        return (drain.effects, drain.page_flip_entry);
    }
    if !agent.session.state.is_turn_running() {
        return (vec![], None);
    }
    // The UI then looks like the user never hit Send
    // Minimal mode prints each committed block once into the terminal's native scrollback, and that print can't be "un-printed"
    // A user-prompt block commits immediately (it is never `is_running`)
    let in_flight_committed = match agent.session.in_flight_prompt.as_ref() {
        Some(stashed) => agent.scrollback.is_committed(stashed.scrollback_entry),
        None => false,
    };
    // The rewind REPLACES the composer with the stashed in-flight prompt.
    // Esc (and the mouse stop / palette cancel) fire with the draft intact, unlike keyboard Ctrl+C, which only cancels on an empty prompt
    // A non-empty composer thus holds a NEWER draft the rewind would clobber
    let composer_has_draft = !agent.prompt.text().is_empty() || !agent.prompt.images.is_empty();
    // Captured before `finish_turn` clears it; no id means the standard cancel
    let rewind_prompt_id = agent.session.current_prompt_id.clone();
    let queue_held_behind_turn = !agent.session.pending_prompts.is_empty()
        || agent
            .shared_queue
            .iter()
            .any(|e| Some(e.id.as_str()) != rewind_prompt_id.as_deref());
    let rewinding = cancel_rewind_enabled
        && agent.session.in_flight_prompt.is_some()
        && !queue_held_behind_turn
        && !in_flight_committed
        && !composer_has_draft
        && rewind_prompt_id.is_some();
    if rewinding
        && let Some(pid) = rewind_prompt_id.as_deref()
        && let Some(stashed) = agent.session.in_flight_prompt.take()
    {
        rewind_in_flight_prompt(agent, stashed, pid, RewindTarget::ReplaceComposer);
    } else {
        agent.cancel_and_arm(CancellationScope::Turn, origin);
    }
    agent.cancel_turn_view = None;
    agent.cancel_turn_buttons.clear();
    drain_permission_queue(agent);
    agent.dismiss_in_turn_plan_review();

    let Some(session_id) = agent.session.session_id.clone() else {
        return (vec![], None);
    };

    // Explicit user cancel supersedes any pending send-now expectation (its marker renders).
    agent.clear_send_now_expectation();

    // On an interactive cancel we only tear down the running turn and let the agent promote the FRONT queued prompt as the next turn
    // We do NOT pull any queued prompt back into the input or predict the new queue order client-side
    // `rewinding` mirrors the local rewind on the wire so the shell trims its stored copy too
    (
        vec![emit_cancel_turn(
            agent,
            session_id,
            cancel_subagents,
            if rewinding { rewind_prompt_id } else { None },
        )],
        None,
    )
}

/// Turn-end view teardown shared by every path that ends a turn: timing marker, stale permission
/// prompts (each gets Cancelled), the cancel panel, and the bash-mode focus reset.
pub(super) fn finish_turn_view(agent: &mut AgentView, end: TurnEnd) {
    agent.mark_turn_finished(end);
    agent.activity_started_at = None;
    agent.last_activity = None;
    drain_permission_queue(agent);
    agent.cancel_turn_view = None;
    agent.cancel_turn_buttons.clear();
    // After a bash-mode turn, scroll to bottom so the user sees the command output
    if agent.bash_turn {
        agent.bash_turn = false;
        agent.scrollback.goto_bottom();
    }
}

/// Where a rewound prompt's text goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RewindTarget {
    /// The composer is empty: restore text, chips, images, and cursor verbatim.
    ReplaceComposer,
    /// The composer holds a newer image-free draft: prepend the rewound text; the draft's chips fall back to raw text.
    MergeIntoDraft,
}

/// Pull a sent-but-unacknowledged prompt back into the composer and end its turn locally.
/// Records the prompt id as rewound so a late queue broadcast, update, or response for it is dropped by the existing gates.
pub(super) fn rewind_in_flight_prompt(
    agent: &mut AgentView,
    stashed: crate::app::agent::InFlightPrompt,
    rewind_prompt_id: &str,
    target: RewindTarget,
) {
    agent.note_rewound_prompt(rewind_prompt_id);
    match target {
        RewindTarget::ReplaceComposer => {
            agent.prompt.set_text(&stashed.text);
            agent.prompt.restore_chip_elements(&stashed.chip_elements);
            agent.prompt.set_images(stashed.images);
            agent.prompt.set_cursor(stashed.text.len());
        }
        RewindTarget::MergeIntoDraft => {
            let merged = format!("{}\n\n{}", stashed.text, agent.prompt.text());
            agent.prompt.set_text(&merged);
            // The rewound text is the prefix, so its chip ranges still hold; the draft's chips fall back to raw text
            agent.prompt.restore_chip_elements(&stashed.chip_elements);
            agent.prompt.set_images(stashed.images);
            agent.prompt.set_cursor(merged.len());
        }
    }
    // A block already printed into native scrollback (minimal mode) cannot be un-printed; the text still comes back
    for id in stashed
        .combined_scrollback_entries
        .into_iter()
        .chain([stashed.scrollback_entry])
    {
        if !agent.scrollback.is_committed(id) {
            agent.scrollback.remove_entry(id);
        }
    }
    agent.shared_queue.retain(|e| e.id != rewind_prompt_id);
    // Full state reset: tracker cleanup, state back to Idle, timing fields and current_prompt_id cleared
    agent.session.finish_turn(&mut agent.scrollback);
    agent.prompt_ack = None;
    agent.turn_started_at = None;
    agent.activity_started_at = None;
    agent.last_activity = None;
}

/// Build `Effect::CancelTurn`, consuming the gesture hint and arming the resend reconcile (skipped for a rewind, which leaves no cancelling state).
pub(super) fn emit_cancel_turn(
    agent: &mut crate::app::agent_view::AgentView,
    session_id: agent_client_protocol::v1::schema::SessionId,
    cancel_subagents: bool,
    rewind_prompt_id: Option<String>,
) -> Effect {
    let rewind_if_no_output = rewind_prompt_id.is_some();
    let target_prompt_id = if agent.session.state.is_compact_running()
        || matches!(
            &agent.session.state,
            crate::app::agent::AgentState::CommandCancelling { command }
                if command.is_compact()
        ) {
        agent.session.current_prompt_id.clone()
    } else {
        agent
            .running_wake_turn
            .as_ref()
            .map(|wake| wake.prompt_id.clone())
            .or_else(|| agent.session.current_prompt_id.clone())
    };
    // Prefer the live hint; a hint-less retry (palette) replays the recorded gesture so the shell still arms the wake barrier
    let trigger = agent
        .cancel_trigger_hint
        .take()
        .or_else(|| agent.pending_cancel_resend.as_ref().map(|p| p.trigger));
    // A local send during a wake adopts the user prompt while the shell's front turn is still the wake
    // Auto-resend has no prompt id on the wire, so arming it here would cancel the promoted user turn after the grace
    let desynced_from_wake = agent.running_wake_turn.as_ref().is_some_and(|wake| {
        agent
            .session
            .current_prompt_id
            .as_ref()
            .is_some_and(|pid| pid != &wake.prompt_id)
    });
    // Resend recovery is for user gestures; programmatic cancels (no trigger, e.g. login flows) own their retries.
    // A rewind leaves no cancelling state to key recovery on, so it never arms one either
    if let Some(trigger) = trigger
        && !rewind_if_no_output
        && !desynced_from_wake
    {
        // Keep `confirmed` across a manual retry: `[stop]` stays clickable while cancelling
        // Resetting the flag would re-arm auto-resend against a queued prompt the shell may already have promoted
        let existing = agent
            .pending_cancel_resend
            .as_ref()
            .filter(|p| p.prompt_id == target_prompt_id);
        let confirmed = existing.is_some_and(|p| p.confirmed);
        let attempts = existing.map(|p| p.attempts.max(1)).unwrap_or(1);
        let sent_at = existing.map(|p| p.sent_at).unwrap_or_else(Instant::now);
        agent.pending_cancel_resend = Some(crate::app::agent_view::PendingCancelResend {
            prompt_id: target_prompt_id.or_else(|| existing.and_then(|p| p.prompt_id.clone())),
            sent_at,
            attempts,
            confirmed,
            cancel_subagents,
            trigger,
        });
    }
    Effect::CancelTurn {
        session_id,
        cancel_subagents,
        trigger,
        rewind_prompt_id,
    }
}

/// Grace before a still-cancelling pane re-sends its (fire-and-forget, loss-prone) `session/cancel`.
pub(crate) const CANCEL_RESEND_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// Resend cap; past it a fresh gesture owns recovery.
pub(crate) const CANCEL_RESEND_MAX_ATTEMPTS: u8 = 3;

/// Re-send the (shell-idempotent) cancel for panes still in a cancelling state past [`CANCEL_RESEND_GRACE`].
/// Returns `None` when nothing fired.
pub(crate) fn reconcile_overdue_cancels(app: &mut AppView) -> Option<Vec<Effect>> {
    // Animation tick already owns overdue recovery. StoppedLive timeout finalize shares that beat.
    reconcile_overdue_subagent_kills(app);
    let mut effects = Vec::new();
    for agent in app.agents.values_mut() {
        if let Some(effect) = overdue_cancel_for_agent(agent) {
            effects.push(effect);
        }
        for child in agent.subagent_views.values_mut() {
            if let Some(effect) = overdue_cancel_for_agent(child) {
                effects.push(effect);
            }
        }
    }
    (!effects.is_empty()).then_some(effects)
}

fn overdue_cancel_for_agent(agent: &mut AgentView) -> Option<Effect> {
    // A cancelled wake turn keeps the pane Idle (never adopted), so its cancelling phase lives on `running_wake_turn` instead of the state
    if !agent.any_cancel_pending() {
        // The turn resolved (or a new one adopted); the marker is stale.
        agent.pending_cancel_resend = None;
        return None;
    }
    let session_id = agent.session.session_id.clone()?;
    // A received `prompt_complete` broadcast proves the cancel landed; the turn-end reconcile owns the exit from here
    // Resending would race it and could cancel a queued prompt the shell has already promoted
    if agent.pending_turn_end_reconcile.is_some() {
        if let Some(pending) = agent.pending_cancel_resend.as_mut() {
            pending.confirmed = true;
        }
        return None;
    }
    let pending = agent.pending_cancel_resend.as_mut()?;
    if pending.attempts >= CANCEL_RESEND_MAX_ATTEMPTS
        && pending.sent_at.elapsed() >= CANCEL_RESEND_GRACE
        && agent.pending_turn_end_reconcile.is_none()
    {
        let prompt_id = agent
            .session
            .current_prompt_id
            .clone()
            .or_else(|| pending.prompt_id.clone())
            .unwrap_or_default();
        crate::unified_log::warn(
            "cancel.force_finish_after_resend_cap",
            Some(&session_id.0),
            Some(serde_json::json!({
                "attempts": pending.attempts,
                "target_prompt_id": pending.prompt_id,
            })),
        );
        agent.pending_turn_end_reconcile = Some(crate::app::agent_view::PendingTurnEnd {
            prompt_id,
            stop_reason: Some("cancelled".into()),
            agent_result: None,
            cancellation_category: None,
            cancellation_context: None,
            cancel_trigger: None,
            error_kind: None,
            received_at: Instant::now() - TURN_END_RECONCILE_GRACE,
        });
        return None;
    }
    if pending.confirmed
        || pending.attempts >= CANCEL_RESEND_MAX_ATTEMPTS
        || pending.sent_at.elapsed() < CANCEL_RESEND_GRACE
    {
        return None;
    }
    pending.attempts += 1;
    pending.sent_at = Instant::now();
    crate::unified_log::warn(
        "cancel.resend",
        Some(&session_id.0),
        Some(serde_json::json!({
            "attempts": pending.attempts,
            "target_prompt_id": pending.prompt_id,
        })),
    );
    Some(Effect::CancelTurn {
        session_id,
        cancel_subagents: pending.cancel_subagents,
        trigger: Some(pending.trigger),
        rewind_prompt_id: None,
    })
}

/// Grace window between a driver-side `x.ai/session/prompt_complete` broadcast and that turn's `session/prompt` RPC response.
/// Past it, [`reconcile_overdue_turn_ends`] finishes the turn from the broadcast.
/// The healthy-path gap is milliseconds (the shell emits the broadcast just before writing the RPC response).
pub(crate) const TURN_END_RECONCILE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Finish turns whose end was announced by `x.ai/session/prompt_complete` but whose `session/prompt` RPC response never arrived.
/// The RPC response is the driver's only turn-state exit, and it can be lost in leader response routing / reconnect races.
/// The loss left the TUI latched in `TurnCancelling` until a restart (Esc dead, prompts piling into a queue that never drains).
pub(super) fn finalize_cancel_resume_after_successful_turn(
    agent: &AgentView,
    _keep_text: Option<&str>,
    _keep_pid: Option<&str>,
) {
    if agent
        .subagent_sessions
        .values()
        .any(|info| info.is_running())
    {
        return;
    }
    clear_cancel_resume_marker_for_session(&agent.session);
}

pub(super) fn clear_cancel_resume_marker_for_session(session: &AgentSession) {
    let Some(sid) = session.session_id.as_ref() else {
        return;
    };
    let cwd = session.cwd.to_string_lossy();
    let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
        cwd.as_ref(),
        sid.0.as_ref(),
    );
}

pub(crate) fn reconcile_overdue_turn_ends(app: &mut AppView) -> Option<Vec<Effect>> {
    let overdue: Vec<AgentId> = app
        .agents
        .iter()
        .filter(|(_, a)| {
            a.pending_turn_end_reconcile
                .as_ref()
                .is_some_and(|p| p.received_at.elapsed() >= TURN_END_RECONCILE_GRACE)
        })
        .map(|(id, _)| *id)
        .collect();
    let overdue_children: Vec<(AgentId, String)> = app
        .agents
        .iter()
        .flat_map(|(id, parent)| {
            parent
                .subagent_views
                .iter()
                .filter(|(_, child)| {
                    child
                        .pending_turn_end_reconcile
                        .as_ref()
                        .is_some_and(|p| p.received_at.elapsed() >= TURN_END_RECONCILE_GRACE)
                })
                .map(|(sid, _)| (*id, sid.clone()))
        })
        .collect();
    if overdue.is_empty() && overdue_children.is_empty() {
        return None;
    }

    let mut fired = false;
    let mut effects = Vec::new();
    let mut drained_ids = Vec::new();
    for id in overdue {
        // Take the stashed adoption before borrowing the agent (disjoint `app` fields; same pattern as the PromptResponse arm)
        let pending_adoption = app.pending_running_adoptions.remove(&id);
        let Some(agent) = app.agents.get_mut(&id) else {
            continue;
        };
        let Some(pending) = agent.pending_turn_end_reconcile.take() else {
            continue;
        };

        let still_ours =
            agent.session.current_prompt_id.as_deref() == Some(pending.prompt_id.as_str());
        let busy = agent.session.state.is_turn_running() || agent.session.state.is_cancelling();
        if !still_ours || !busy {
            // The turn already resolved through the normal path (or a new turn was adopted); the marker is stale
            // Restore the adoption for the path that owns it
            if let Some(p) = pending_adoption {
                app.pending_running_adoptions.insert(id, p);
            }
            continue;
        }

        fired = true;
        let was_cancelling = agent.session.state.is_cancelling()
            || pending.stop_reason.as_deref() == Some("cancelled");
        // Send-now cancel: suppress the marker (wire `cancelTrigger` wins, else the armed expectation)
        // Consumed every reconcile (no stale flag)
        let expected_send_now = agent.expect_send_now_cancel.take();
        let send_now_cancel = was_cancelling
            && match pending.cancel_trigger.as_deref() {
                Some(trigger) => trigger == "send_now",
                None => expected_send_now.is_some(),
            };
        let elapsed = agent.turn_elapsed();
        crate::unified_log::warn(
            "turn.end_reconciled_from_broadcast",
            agent.session.session_id.as_ref().map(|s| s.0.as_ref()),
            Some(serde_json::json!({
                "prompt_id": pending.prompt_id,
                "stop_reason": pending.stop_reason,
                "was_cancelling": was_cancelling,
                "send_now_cancel": send_now_cancel,
                "grace_ms": TURN_END_RECONCILE_GRACE.as_millis() as u64,
            })),
        );

        // Before `finish_turn`: the blocked-prompt requeue reads `in_flight_prompt`, which finish_turn clears
        crate::app::turn_completion::note_hook_blocked_turn(
            agent,
            Some(pending.prompt_id.as_str()),
            pending.cancellation_category.as_deref(),
            pending.cancellation_context.as_ref(),
        );
        let cancel_resume_keep_text = agent
            .session
            .in_flight_prompt
            .as_ref()
            .map(|prompt| prompt.text.clone());
        let cancel_resume_keep_pid = agent.session.current_prompt_id.clone();
        agent.session.finish_turn(&mut agent.scrollback);
        let elapsed_ms = crate::app::turn_completion::duration_to_elapsed_ms(elapsed);
        let stop = if was_cancelling {
            crate::app::turn_completion::TurnStopReason::Cancelled
        } else {
            crate::app::turn_completion::TurnStopReason::from(pending.stop_reason.as_deref())
        };
        let event = crate::app::turn_completion::terminal_marker(
            crate::app::turn_completion::TerminalMarkerInput {
                stop,
                elapsed_ms,
                agent_result: pending.agent_result.as_deref(),
                send_now_cancel,
                cancel_trigger: pending.cancel_trigger.as_deref(),
                cancellation_category: pending.cancellation_category.as_deref(),
                error_kind: pending.error_kind,
                error_banner_present: !was_cancelling
                    && crate::app::dispatch::scrollback_has_recent_error_banner(&agent.scrollback),
            },
        );
        crate::app::turn_completion::push_turn_terminal_marker(agent, event);
        finish_turn_view(agent, TurnEnd::Completed);
        // Lost PromptResponse: do not leave execute_plan_prompt_id blocking review.
        agent.take_execute_plan_prompt(Some(pending.prompt_id.as_str()));

        // FIFO handoff (mirrors the PromptResponse arm): adopt the next server-authoritative running prompt now that the slot is free
        let adopted_page_flip = if let Some(p) = pending_adoption
            && agent.session.current_prompt_id.is_none()
        {
            if p.prompt_id != pending.prompt_id && agent.should_adopt_running_prompt(&p.prompt_id) {
                apply_turn_start_shim(agent, p.prompt_id, p.text, &p.kind, p.combined_texts)
            } else {
                agent.discard_pending_adoption_updates(&p.prompt_id);
                None
            }
        } else {
            None
        };
        // Same auto-implement follow-up path as PromptResponse (settings-gated).
        // Only on successful non-cancel reconcile exits.
        let clean_success = !was_cancelling
            && !matches!(pending.stop_reason.as_deref(), Some("error" | "rate_limit"))
            && agent.session.current_prompt_id.is_none();
        if clean_success {
            crate::app::auto_implement::on_successful_turn_end(agent);
            finalize_cancel_resume_after_successful_turn(
                agent,
                cancel_resume_keep_text.as_deref(),
                cancel_resume_keep_pid.as_deref(),
            );
        } else if !was_cancelling
            && matches!(pending.stop_reason.as_deref(), Some("rate_limit"))
            && agent.session.current_prompt_id.is_none()
            && !agent
                .subagent_sessions
                .values()
                .any(|info| info.is_running())
        {
            // Rate-limit terminal: drop the eager turn-start marker (dedicated
            // paywall / retry UX owns the next step). User cancel leaves the
            // marker (`was_cancelling`). Error terminals re-arm below.
            clear_cancel_resume_marker_for_session(&agent.session);
        } else if !was_cancelling
            && matches!(pending.stop_reason.as_deref(), Some("error"))
            && agent.session.current_prompt_id.is_none()
        {
            // Error terminal: ensure marker on disk (reopen / rebuild auto-
            // resume). Prefer kept whole-turn text; history recovery still
            // covers no-marker sessions via durable stop_reason error.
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
                                "canceled_turn_resume: marker written (error terminal reconcile)"
                            ),
                            Err(e) => tracing::warn!(
                                error = %e,
                                session = %sid,
                                "canceled_turn_resume: error-terminal reconcile write failed"
                            ),
                        }
                    }
                }
            }
        }
        let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
        effects.extend(drain.effects);
        drained_ids.push((id, adopted_page_flip.or(drain.page_flip_entry)));
    }
    for (parent_id, child_sid) in overdue_children {
        let Some(parent) = app.agents.get_mut(&parent_id) else {
            continue;
        };
        let Some(child) = parent.subagent_views.get_mut(&child_sid) else {
            continue;
        };
        let Some(pending) = child.pending_turn_end_reconcile.take() else {
            continue;
        };
        let still_ours =
            child.session.current_prompt_id.as_deref() == Some(pending.prompt_id.as_str());
        let cancelling = child.session.state.is_cancelling();
        let busy = child.session.state.is_turn_running() || cancelling;
        if !busy || (!still_ours && !cancelling) {
            continue;
        }
        fired = true;
        let was_cancelling = child.session.state.is_cancelling()
            || pending.stop_reason.as_deref() == Some("cancelled");
        let expected_send_now = child.expect_send_now_cancel.take();
        let send_now_cancel = was_cancelling
            && match pending.cancel_trigger.as_deref() {
                Some(trigger) => trigger == "send_now",
                None => expected_send_now.is_some(),
            };
        let elapsed = child.turn_elapsed().unwrap_or_default();
        crate::app::turn_completion::record_terminal_stop_reason(
            child,
            pending.stop_reason.as_deref(),
            pending.agent_result.as_deref(),
            child.turn_elapsed(),
            was_cancelling,
        );
        child.complete_live_prompt_task(Some(pending.prompt_id.as_str()), None);
        child.session.finish_turn(&mut child.scrollback);
        let event = if was_cancelling {
            (!send_now_cancel).then_some(SessionEvent::TurnCancelled {
                elapsed: Some(elapsed),
                cause: crate::scrollback::blocks::CancelledBy::User,
            })
        } else {
            Some(SessionEvent::TurnCompleted {
                elapsed: Some(elapsed),
            })
        };
        crate::app::turn_completion::push_turn_terminal_marker(child, event);
        child.mark_turn_finished(TurnEnd::Completed);
        child.pending_cancel_resend = None;
        child.activity_started_at = None;
        child.last_activity = None;
        child.cancel_turn_view = None;
        child.cancel_turn_buttons.clear();
    }
    for (id, page_flip_entry) in drained_ids {
        note_peek_page_flip(app, id, page_flip_entry);
    }
    fired.then_some(effects)
}

pub(super) fn dispatch_cancel_scheduled_task(app: &mut AppView, task_id: String) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    let Some(session_id) = agent.session.session_id.clone() else {
        return vec![];
    };

    // Remove from local state immediately (optimistic).
    agent.session.scheduled_tasks.remove(&task_id);

    vec![Effect::DeleteScheduledTask {
        session_id,
        task_id,
    }]
}

/// Kills a task of the active agent. During a subagent takeover, the active agent is the child.
pub(super) fn dispatch_kill_bg_task(app: &mut AppView, task_id: String) -> Vec<Effect> {
    let Some(agent) = get_active_agent_mut(app) else {
        return vec![];
    };
    let Some(session_id) = agent.session.session_id.clone() else {
        return vec![];
    };

    // Mark as pending_kill for UI feedback
    if let Some(task) = agent.session.bg_tasks.get_mut(&task_id) {
        task.pending_kill = true;
        task.kill_requested_at = Some(Instant::now());
    }

    vec![Effect::KillBgTask {
        session_id,
        task_id,
        source: xai_grok_shell::extensions::task::TaskKillSource::ClientUi,
    }]
}

pub(super) fn dispatch_kill_subagent(app: &mut AppView, subagent_id: String) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let (session_id, drop_idle_listed, attempt_id) = {
        let Some(agent) = app.agents.get_mut(&id) else {
            return vec![];
        };
        let Some(session_id) = agent.session.session_id.clone() else {
            return vec![];
        };

        // Child view already idle: the list row is stale. Finish it now so
        // list [x] does not wait on ACP. A still-running child stays listed.
        let drop_idle_listed = {
            let sessions = &agent.subagent_sessions;
            let views = &agent.subagent_views;
            sessions.values().any(|info| {
                info.subagent_id.as_ref() == subagent_id
                    && info.is_running()
                    && views
                        .get(info.child_session_id.as_ref())
                        .is_some_and(|child| !child.session.state.is_busy())
            })
        };

        let attempt_id = agent
            .subagent_sessions
            .values_mut()
            .find(|info| info.subagent_id.as_ref() == subagent_id)
            .and_then(|info| {
                info.attempt.pending_kill = true;
                info.attempt.kill_requested_at = Some(Instant::now());
                info.attempt
                    .lifecycle
                    .current_attempt_id()
                    .map(str::to_owned)
            });
        (session_id, drop_idle_listed, attempt_id)
    };

    let effects = vec![Effect::KillSubagent {
        session_id: session_id.clone(),
        subagent_id: subagent_id.clone(),
        attempt_id: attempt_id.clone(),
    }];
    if drop_idle_listed {
        let _ = crate::app::acp_handler::finalize_killed_subagent(
            app,
            &session_id,
            &subagent_id,
            attempt_id.as_deref(),
            "completed",
        );
    }
    effects
}

/// Clear leftover `pending_kill` on rows that already finished.
/// Unfinished overdue kills are finalized by [`reconcile_overdue_subagent_kills`].
pub(crate) fn sweep_stale_pending_kills(agent: &mut AgentView, now: Instant) {
    use crate::app::agent::PENDING_KILL_TIMEOUT_SECS;
    for info in agent.subagent_sessions.values_mut() {
        if !info.is_finished() {
            continue;
        }
        if let Some(requested) = info.attempt.kill_requested_at
            && now.duration_since(requested).as_secs() >= PENDING_KILL_TIMEOUT_SECS
        {
            info.attempt.pending_kill = false;
            info.attempt.kill_requested_at = None;
        }
    }
}

/// Finalize unfinished pending-kill rows after [`crate::app::agent::PENDING_KILL_TIMEOUT_SECS`]
/// when SubagentFinished never arrived after StoppedLive.
pub(crate) fn reconcile_overdue_subagent_kills(app: &mut AppView) {
    use crate::app::agent::PENDING_KILL_TIMEOUT_SECS;
    let now = Instant::now();
    let mut overdue = Vec::new();
    for agent in app.agents.values() {
        let Some(session_id) = agent.session.session_id.clone() else {
            continue;
        };
        for info in agent.subagent_sessions.values() {
            if info.is_finished() || !info.attempt.pending_kill {
                continue;
            }
            let Some(requested) = info.attempt.kill_requested_at else {
                continue;
            };
            if now.duration_since(requested).as_secs() < PENDING_KILL_TIMEOUT_SECS {
                continue;
            }
            overdue.push((
                session_id.clone(),
                info.subagent_id.to_string(),
                info.attempt
                    .lifecycle
                    .current_attempt_id()
                    .map(str::to_owned),
            ));
        }
    }
    for (session_id, subagent_id, attempt_id) in overdue {
        let _ = crate::app::acp_handler::finalize_killed_subagent(
            app,
            &session_id,
            &subagent_id,
            attempt_id.as_deref(),
            "cancelled",
        );
    }
}

fn take_l1_blocking_execute_auto_background(
    app: &mut AppView,
    agent_id: AgentId,
) -> Option<Effect> {
    app.agents
        .get_mut(&agent_id)
        .and_then(AgentView::take_l1_blocking_auto_background)
}

pub(super) fn dispatch_demote_to_background(app: &mut AppView) -> Vec<Effect> {
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    // GitHub #243: Ctrl+B still sends a blocking nested agent to the
    // background. Auto-background of L1 execute / nested wait is separate
    // and must not delete this capability.
    if agent.active_subagent.is_some() {
        return agent
            .take_send_blocking_subagent_to_background()
            .into_iter()
            .collect();
    }
    agent
        .take_l1_blocking_auto_background()
        .into_iter()
        .collect()
}

/// GitHub #232: an L1 execute / CommandRunning that can block the Operator
/// box auto-backgrounds. GitHub #243: a nested agent that is blocking L1
/// also auto-backgrounds. send-to-background for blocking subagents stays.
pub(crate) fn maybe_auto_background_l1_blocking_execute(app: &mut AppView) -> Vec<Effect> {
    let ids: Vec<_> = app.agents.keys().copied().collect();
    ids.into_iter()
        .filter_map(|id| take_l1_blocking_execute_auto_background(app, id))
        .collect()
}

// TaskResult handlers.

pub(super) fn handle_bg_task_killed(
    app: &mut AppView,
    session_id: String,
    task_id: String,
    outcome: Option<xai_grok_tools::types::KillOutcome>,
) -> Vec<Effect> {
    use xai_grok_tools::types::KillOutcome;
    if let Some((session, scrollback)) = task_view_by_session_id(app, &session_id) {
        match outcome {
            Some(KillOutcome::Killed) => {
                // Stay in pending_kill state; task_completed notification will arrive and clear it
                tracing::info!(task_id = %task_id, "Kill signal sent");
            }
            Some(KillOutcome::AlreadyExited) => {
                clear_pending_kill(session, &task_id);
            }
            Some(KillOutcome::NotFound) => {
                tracing::info!(task_id = %task_id, "Task not found, removing");
                remove_stale_task_row(session, scrollback, &task_id);
            }
            None => {
                // Error envelope or unparseable payload: clear the pending state so the user can retry, keep the row
                tracing::warn!(task_id = %task_id, "Kill outcome missing or unparseable");
                clear_pending_kill(session, &task_id);
            }
        }
    }
    vec![]
}

pub(super) fn clear_pending_kill(session: &mut AgentSession, task_id: &str) {
    if let Some(task) = session.bg_tasks.get_mut(task_id) {
        task.pending_kill = false;
        task.kill_requested_at = None;
    }
}

/// Removes a task row that a resume replay restored. Its process died with the previous session.
fn remove_stale_task_row(
    session: &mut AgentSession,
    scrollback: &mut ScrollbackState,
    task_id: &str,
) {
    if let Some(task) = session.bg_tasks.remove(task_id)
        && let Some(entry_id) = task.scrollback_entry_id
    {
        scrollback.finish_running(entry_id);
    }
}
