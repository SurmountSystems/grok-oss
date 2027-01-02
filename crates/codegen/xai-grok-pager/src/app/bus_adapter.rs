//! Drain accepted session-bus acts into the live TUI.
//!
//! Connect arms that session for that client. Plan-panel Approve drains only
//! when `[bus] allow_plan_approve` is true.

use std::path::Path;
use std::time::Instant;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use xai_grok_shell::session_bus::act::{is_known_key_name, is_quit_key_name, with_skip_apply_wait};
use xai_grok_shell::session_bus::act_inbox::{self, PendingAct};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::events::{RaiseEventRequest, raise_event};

use super::actions::{Action, Effect};
use super::agent::{AgentCommand, AgentId, AgentState, InFlightPrompt};
use super::agent_view::AgentView;
use super::app_view::{
    ActiveView, AppView, InputOutcome, PasteProvenance, PendingAction, esc_double_press_ttl,
};
use super::bus_controls::{
    BusControlError, BusQueueAct, bus_press_control, bus_queue_act, bus_queue_rows,
};
use super::bus_origin::InputOrigin;
use crate::input::key::KeyShortcut;
use crate::scrollback::ScrollbackState;
use crate::views::file_search::line_viewer::SelectedPlanCta;
use crate::views::list_pane::ListPaneState;
use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};

/// Error code and effect when `bus type` is refused because the plan review
/// screen has the plan focused (issue #314). Use `bus touch approve|revise|comment`.
pub(crate) const PLAN_REVIEW_OPEN: &str = "plan_review_open";
/// Error code when bus type --submit (Enter) is refused because the session's
/// sign-in has expired (ReAuthRequired prompt on scrollback, issue #320).
pub(crate) const AUTH_EXPIRED: &str = "auth_expired";
/// Re-authentication hint paired with error: auth_expired on bus type --submit.
pub(crate) const AUTH_EXPIRED_HINT: &str = "Session sign-in has expired; run grok-oss login (or /login in the session) to re-authenticate.";

/// True when the agent has a recent ReAuthRequired prompt on scrollback and
/// the composer is not submitting /login.
pub(crate) fn auth_expired_blocks_submit(agent: &AgentView) -> bool {
    if !crate::app::dispatch::scrollback_has_reauth_prompt(&agent.scrollback) {
        return false;
    }
    let draft = agent.prompt.text();
    !draft.trim().starts_with("/login")
}

/// True when the plan review screen has the plan itself focused, not a text
/// box. Text typed then would end up in a plan line comment on Enter, so the
/// bus refuses it. `bus touch revise` or `bus touch comment` focuses the text box.
pub(crate) fn plan_review_holds_focus(agent: &AgentView) -> bool {
    match agent.plan_approval_view.as_ref() {
        Some(pav) => pav.focus == PlanApprovalFocus::Preview,
        None => agent.is_plan_viewer() && agent.casual_commenting_range.is_none(),
    }
}

/// Clear BusArm on a real Operator TTY key so `bus: connected <client>` drops.
/// Call only for `InputOrigin::Terminal`. Bus-injected keys must not call this.
/// Raises 0015 4.10 `error`/`preempted` only after a successful disarm.
pub(crate) fn disarm_on_operator_keystroke(
    app: &mut AppView,
    key: &crossterm::event::KeyEvent,
    arrived_at: std::time::Instant,
) {
    let Some(agent) = mut_agent(app) else {
        return;
    };
    let session_id = agent.bus_arm.connected_session().map(str::to_owned);
    if !agent.bus_arm.on_operator_keystroke(key, arrived_at) {
        return;
    }
    if let Some(session_id) = session_id {
        raise_preempted(&session_id);
    }
}

fn raise_preempted(session_id: &str) {
    let _ = raise_event(RaiseEventRequest {
        xdg_runtime_dir: Path::new(""),
        grok_home: Path::new(""),
        session_id,
        kind: "error",
        turn_id: None,
        summary: "preempted",
    });
}

/// Drain pending bus acts for each armed session into the real TUI.
///
/// A non-focused target still drains. The Operator's focused view is restored.
/// Returns true when a filled chip changed (connect or disconnect), at least
/// one act was applied, or `poll_connects` reports pulsing. Pulse after
/// connect is not an act. A bus read stamps activity without changing the
/// chip string; that pulsing still requests a redraw.
/// Plan-panel Approve drains only when `[bus] allow_plan_approve` is true.
pub(crate) fn poll(app: &mut AppView) -> bool {
    #[cfg(unix)]
    let (connected, pulsing) = {
        let before: Vec<(AgentId, Option<String>)> = app
            .agents
            .iter()
            .map(|(id, agent)| (*id, agent.bus_arm.status_chip()))
            .collect();
        let pulsing = with_skip_apply_wait(|| super::bus_listen::poll_connects(app));
        let connected = before.iter().any(|(id, chip)| {
            app.agents
                .get(id)
                .is_some_and(|agent| agent.bus_arm.status_chip() != *chip)
        });
        (connected, pulsing)
    };
    #[cfg(not(unix))]
    let (connected, pulsing) = (false, false);
    let armed: Vec<(AgentId, String)> = app
        .agents
        .iter()
        .filter_map(|(id, agent)| {
            agent
                .bus_arm
                .connected_session()
                .map(|session| (*id, session.to_owned()))
        })
        .collect();
    let mut drained = false;
    for (agent_id, session_id) in armed {
        if drain_acts_for_agent(app, agent_id, &session_id) {
            drained = true;
        }
    }
    connected || drained || pulsing
}

/// Apply inbox acts to `target` and restore `active_view`. Drain must not steal focus.
/// Type/key into the hidden home session from Welcome is first interaction: reveal, do not restore Welcome.
fn drain_acts_for_agent(app: &mut AppView, target: AgentId, session_id: &str) -> bool {
    let acts = act_inbox::take(session_id);
    if acts.is_empty() {
        return false;
    }
    let saved = app.active_view;
    app.active_view = ActiveView::Agent(target);
    let mut drained = false;
    let mut type_or_key = false;
    for act in acts {
        let (applied, effect) = apply_act(app, target, session_id, &act);
        act_inbox::complete(&act.origin_id, applied, effect);
        if applied {
            drained = true;
            if matches!(act.method.as_str(), "type" | "key") {
                type_or_key = true;
            }
        }
    }
    let reveal_hidden_home = matches!(saved, ActiveView::Welcome)
        && app.home_session_agent == Some(target)
        && type_or_key;
    if reveal_hidden_home {
        app.active_view = saved;
        crate::app::dispatch::reveal_home_session(app);
    } else if !matches!(saved, ActiveView::Agent(id) if !app.agents.contains_key(&id)) {
        app.active_view = saved;
    }
    drained
}

fn apply_act(
    app: &mut AppView,
    agent_id: AgentId,
    session_id: &str,
    act: &PendingAct,
) -> (bool, &'static str) {
    let (applied, effect) = match act.method.as_str() {
        "type" => drain_type(app, &act.text),
        "quit" => drain_quit(app, act.text.trim() == "all-tabs"),
        "key" => drain_key(app, &act.text, &act.origin_id, session_id),
        "touch" => drain_touch(app, agent_id, &act.text),
        "scroll" => {
            drain_scroll(app, &act.text);
            (true, "key_sent")
        }
        "press" => drain_press_control(app, agent_id, act.text.trim()),
        "pause" => drain_press_control(app, agent_id, pause_control_id(&act.text)),
        "soft-stop" | "soft_stop" => {
            drain_press_control(app, agent_id, soft_stop_control_id(&act.text))
        }
        "interject" => drain_interject(app, session_id, &act.text),
        "queue" => drain_queue_act(app, agent_id, &act.text),
        "queue-cancel" | "queue-edit" | "queue-send-now" | "queue-move" | "queue-clear" => {
            drain_f1_queue_act(app, agent_id, act.method.as_str(), &act.text)
        }
        "cancel" => drain_cancel(app, agent_id, &act.text),
        _ => (false, "not_applied_timeout"),
    };
    if applied {
        note_bus_activity(app);
    }
    (applied, effect)
}

/// Empty `text` is the L1 turn. Any other bytes look up `child_session_id` on
/// the addressed parent (no trim). Missing name is not an L1 cancel.
fn drain_cancel(app: &mut AppView, agent_id: AgentId, text: &str) -> (bool, &'static str) {
    if text.is_empty() {
        dispatch_and_keep_effects(app, Action::CancelTurn);
        return (true, "turn_cancelled");
    }
    let Some(subagent_id) = app.agents.get(&agent_id).and_then(|agent| {
        agent
            .subagent_sessions
            .values()
            .find(|info| info.child_session_id.as_ref() == text)
            .map(|info| info.subagent_id.to_string())
    }) else {
        return (false, "not_found");
    };
    dispatch_and_keep_effects(app, Action::KillSubagent(subagent_id));
    (true, "turn_cancelled")
}

fn drain_queue_act(app: &mut AppView, agent_id: AgentId, text: &str) -> (bool, &'static str) {
    let (was_idle, interject_in_flight) = app
        .agents
        .get(&agent_id)
        .map(|agent| {
            (
                agent.session.state.is_idle(),
                !agent.self_interjection_ids.is_empty(),
            )
        })
        .unwrap_or((false, false));
    ensure_queued(app, text);
    // Idle L1 starts a turn here. An in-flight interject is not idle for
    // drain: keep the queued bytes (including newlines) until that send
    // finishes. Global pause and soft stop still block drain.
    if !interject_in_flight {
        let effects = crate::app::dispatch::maybe_drain_queue_and_note_peek(app, agent_id);
        app.pending_effects.extend(effects);
    }
    let running = app
        .agents
        .get(&agent_id)
        .is_some_and(|agent| agent.session.state.is_turn_running());
    if was_idle && running {
        (true, "turn_started")
    } else {
        (true, "queued")
    }
}

pub(crate) fn drain_interject(
    app: &mut AppView,
    session_id: &str,
    text: &str,
) -> (bool, &'static str) {
    let effects = crate::app::bus_listen::apply_bus_interject(app, session_id, text, None);
    let applied = effects
        .iter()
        .any(|effect| matches!(effect, Effect::SendInterject { .. }));
    app.pending_effects.extend(effects);
    if applied {
        (true, "interjected")
    } else {
        (false, "not_applied_timeout")
    }
}

fn pause_control_id(text: &str) -> &'static str {
    match text.trim().to_ascii_lowercase().as_str() {
        "off" | "false" | "0" => "pause.off",
        _ => "pause.on",
    }
}

fn soft_stop_control_id(text: &str) -> &'static str {
    match text.trim().to_ascii_lowercase().as_str() {
        "off" | "false" | "0" => "soft_stop.off",
        _ => "soft_stop.on",
    }
}

fn drain_press_control(app: &mut AppView, agent: AgentId, id: &str) -> (bool, &'static str) {
    if id.is_empty() {
        return (false, "unknown_key");
    }
    match bus_press_control(app, agent, id) {
        Ok(effects) => {
            app.pending_effects.extend(effects);
            (true, "key_sent")
        }
        Err(BusControlError::NoSuchControl) => (false, "unknown_key"),
        Err(_) => (false, "not_applied_timeout"),
    }
}

fn drain_f1_queue_act(
    app: &mut AppView,
    agent: AgentId,
    method: &str,
    text: &str,
) -> (bool, &'static str) {
    let Some(act) = parse_f1_queue_act(app, agent, method, text) else {
        return (false, "not_applied_timeout");
    };
    let send_now = matches!(act, BusQueueAct::SendNow(_));
    match bus_queue_act(app, agent, act) {
        Ok(effects) => {
            app.pending_effects.extend(effects);
            if send_now {
                (true, "interjected")
            } else {
                (true, "queued")
            }
        }
        Err(_) => (false, "not_applied_timeout"),
    }
}

fn parse_f1_queue_act(
    app: &AppView,
    agent: AgentId,
    method: &str,
    text: &str,
) -> Option<BusQueueAct> {
    match method {
        "queue-clear" => Some(BusQueueAct::Clear),
        "queue-cancel" => Some(BusQueueAct::Cancel(resolve_queue_row_id(app, agent, text)?)),
        "queue-send-now" => Some(BusQueueAct::SendNow(resolve_queue_row_id(
            app, agent, text,
        )?)),
        "queue-edit" => {
            let (token, rest) = split_first_token(text);
            Some(BusQueueAct::Edit(
                resolve_queue_row_id(app, agent, token)?,
                rest.to_owned(),
            ))
        }
        "queue-move" => {
            let (token, rest) = split_first_token(text);
            let dest = rest.trim().parse::<usize>().ok()?;
            Some(BusQueueAct::Move(
                resolve_queue_row_id(app, agent, token)?,
                dest,
            ))
        }
        _ => None,
    }
}

fn split_first_token(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((token, rest)) => (token, rest.trim()),
        None => (text, ""),
    }
}

fn resolve_queue_row_id(app: &AppView, agent: AgentId, token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let rows = bus_queue_rows(app, agent);
    if let Ok(index) = token.parse::<usize>() {
        if let Some(id) = rows
            .iter()
            .find(|row| row.index == index)
            .map(|row| row.id.clone())
        {
            return Some(id);
        }
    }
    rows.into_iter()
        .find(|row| row.id == token)
        .map(|row| row.id)
        .or_else(|| Some(token.to_owned()))
}

fn note_bus_activity(app: &mut AppView) {
    if let Some(agent) = mut_agent(app) {
        agent.bus_arm.note_activity();
    }
}

fn drain_type(app: &mut AppView, text: &str) -> (bool, &'static str) {
    if mut_agent(app).is_some_and(|agent| plan_review_holds_focus(agent)) {
        return (false, PLAN_REVIEW_OPEN);
    }
    crate::app::dispatch::dispatch(Action::FocusPrompt, app);
    let Some(agent) = mut_agent(app) else {
        return (true, "typed");
    };
    // Event::Paste chips multi-line text as `[Pasted: N lines]` and
    // normalizes CRLF, so `prompt.text()` no longer contains the raw act
    // and the old append duplicated it. Put the typed bytes in once.
    // tab_width 0 so set_text does not expand `\t` in the payload.
    let current = agent.prompt.text();
    if !current.contains(text) {
        let mut body = current.to_string();
        body.push_str(text);
        let tab_width = agent.prompt.textarea.tab_width();
        agent.prompt.textarea.set_tab_width(0);
        agent.prompt.set_text(&body);
        agent.prompt.textarea.set_tab_width(tab_width);
        let end = agent.prompt.text().len();
        agent.prompt.set_cursor(end);
    }
    let composer = agent.prompt.text().to_string();
    agent.bus_arm.note_bus_type(&composer);
    (true, "typed")
}

/// Quit the addressed tab, or the whole TUI when `all_tabs` is set (issue #312).
fn drain_quit(app: &mut AppView, all_tabs: bool) -> (bool, &'static str) {
    if !all_tabs && app.agents.len() > 1 {
        if let ActiveView::Agent(closed_id) = app.active_view {
            let effects = crate::app::dispatch::dispatch_sessions_confirm_close(app, closed_id);
            app.pending_effects.extend(effects);
            return (true, "tab_closed");
        }
    }
    dispatch_and_keep_effects(app, Action::Quit);
    (true, "session_exiting")
}

fn drain_key(
    app: &mut AppView,
    name: &str,
    origin_id: &str,
    session_id: &str,
) -> (bool, &'static str) {
    if !is_known_key_name(name) {
        return (false, "unknown_key");
    }
    if is_quit_key_name(name) {
        return drain_quit(app, true);
    }
    crate::app::dispatch::dispatch(Action::FocusPrompt, app);
    if name.eq_ignore_ascii_case("esc") || name.eq_ignore_ascii_case("escape") {
        return drain_escape(app, session_id);
    }
    let enter = name.eq_ignore_ascii_case("enter") || name.eq_ignore_ascii_case("return");
    let captured = mut_agent(app)
        .map(|agent| agent.prompt.text().to_string())
        .unwrap_or_default();
    if !enter {
        inject_bus(app, Event::Key(parse_bus_key(name)));
        return (true, "key_sent");
    }
    // Live-submit tuple before this Enter. Inject may fill it via maybe_drain_queue.
    let already_holds = bus_enter_live_submit_holds(app, &captured);
    let type_then_enter = !captured.trim().is_empty()
        && mut_agent(app).is_some_and(|agent| agent.bus_arm.take_bus_type_then_enter(&captured));
    let eyes_key_enter = eyes_originated_act(origin_id);
    inject_bus(app, Event::Key(parse_bus_key(name)));
    finish_bus_enter_live_submit(
        app,
        &captured,
        already_holds,
        type_then_enter,
        eyes_key_enter,
    );
    (true, "key_sent")
}

/// One bus Escape arms cancel. A second press in the confirm window cancels the turn.
/// An open L2 overlay is left first, the same as the key a person presses.
pub(crate) fn drain_escape(app: &mut AppView, session_id: &str) -> (bool, &'static str) {
    let overlay_open = mut_agent(app).is_some_and(|agent| agent.active_subagent.is_some());
    crate::app::bus_listen::apply_bus_escape(app, session_id);
    if overlay_open && mut_agent(app).is_some_and(|agent| agent.active_subagent.is_none()) {
        return (true, "key_sent");
    }
    let running = mut_agent(app).is_some_and(|agent| agent.session.state.is_turn_running());
    let already_armed = matches!(
        app.pending_action.as_ref(),
        Some(pending) if matches!(pending.action, Action::CancelTurn) && !pending.expired()
    );
    if already_armed {
        app.pending_action = None;
        crate::app::dispatch::dispatch(Action::CancelTurn, app);
        return (true, "turn_cancelled");
    }
    if running {
        let key = parse_bus_key("Escape");
        app.pending_action = Some(PendingAction::with_ttl(
            Action::CancelTurn,
            KeyShortcut::from(key),
            Some("cancel"),
            esc_double_press_ttl(),
        ));
        return (true, "cancel_needs_second_press");
    }
    inject_bus(app, Event::Key(parse_bus_key("Escape")));
    (true, "key_sent")
}

/// grok-oss eyes tags each act as `eyes-{method}-{pid}-{seq}`.
fn eyes_originated_act(origin_id: &str) -> bool {
    origin_id.starts_with("eyes-")
}

/// Map plan labels onto F1 control ids, then [`bus_press_control`].
fn drain_touch(app: &mut AppView, agent_id: AgentId, label: &str) -> (bool, &'static str) {
    let lowered = label.trim().to_ascii_lowercase();
    let id = match lowered.as_str() {
        "revise" => "plan.revise",
        "comment" => "plan.comment",
        "exit" => "plan.exit",
        "approve" => "plan.approve",
        other if other.contains('.') => other,
        _ => {
            return if drain_touch_legacy(app, agent_id, label) {
                (true, "key_sent")
            } else {
                (false, "not_applied_timeout")
            };
        }
    };
    match bus_press_control(app, agent_id, id) {
        Ok(effects) => {
            app.pending_effects.extend(effects);
            (true, "key_sent")
        }
        Err(BusControlError::NoSuchControl) => {
            if drain_touch_legacy(app, agent_id, label) {
                (true, "key_sent")
            } else {
                (false, "unknown_key")
            }
        }
        Err(_) => (false, "not_applied_timeout"),
    }
}

fn drain_touch_legacy(app: &mut AppView, agent_id: AgentId, label: &str) -> bool {
    let cta = match label.trim().to_ascii_lowercase().as_str() {
        "revise" => SelectedPlanCta::Revise,
        "comment" => SelectedPlanCta::Comment,
        "exit" => SelectedPlanCta::Exit,
        "approve" => {
            if !load_bus_config(&live_bus_home()).allow_plan_approve {
                return false;
            }
            let Some(outcome) = app
                .agents
                .get_mut(&agent_id)
                .map(|agent| agent.bus_approve_plan())
            else {
                return false;
            };
            apply_outcome(app, &Event::Key(parse_bus_key("enter")), outcome, 0);
            return true;
        }
        _ => return false,
    };
    // Tests have no CTA rects. (0, 0) is not a plan-panel hit. Call the
    // Isolated Preview handlers a real mouse hit uses after geometry matches.
    let Some(agent) = app.agents.get_mut(&agent_id) else {
        return false;
    };
    let session_id = agent.session.session_id.as_ref().map(|s| s.0.to_string());
    let exclusive_refresh = agent.exclusive_covering_is_open()
        || (agent.plan_approval_view.is_some()
            && agent.docked_soft_plan_identity().is_none()
            && !agent.isolated_preview_shows_secondary_plan);
    match cta {
        SelectedPlanCta::Revise => {
            if let Some(viewer) = agent.line_viewer.as_mut() {
                viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Revise);
            }
            agent.focus_plan_prompt(PlanPromptIntent::Revise);
        }
        SelectedPlanCta::Comment => {
            if let Some(viewer) = agent.line_viewer.as_mut() {
                viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Comment);
            }
            agent.focus_plan_prompt(PlanPromptIntent::Comment);
        }
        SelectedPlanCta::Exit => {
            agent.leave_parked_isolated_preview();
            agent.plan_approval_view = None;
        }
        SelectedPlanCta::Approve | SelectedPlanCta::Clarify => return false,
    }
    if exclusive_refresh {
        if let Some(sid) = session_id {
            crate::app::bus_listen::request_last_presented_refresh(&sid);
        }
    }
    true
}

fn drain_scroll(app: &mut AppView, text: &str) {
    let lines: i32 = text.trim().parse().unwrap_or(1);
    let kind = if lines < 0 {
        MouseEventKind::ScrollUp
    } else {
        MouseEventKind::ScrollDown
    };
    inject_bus(
        app,
        Event::Mouse(MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }),
    );
    let Some(agent) = mut_agent(app) else {
        return;
    };
    let delta = lines.unsigned_abs() as u16;
    if delta == 0 {
        return;
    }
    // Isolated Preview swallows handle_scroll before the transcript, and a
    // mouse at (0, 0) misses last_popup_area until a draw. Apply the same
    // living methods a real wheel uses on each surface. Follow-bottom clamps
    // scroll_down, so the other living direction is the one that moves.
    apply_living_transcript_scroll(&mut agent.scrollback, lines, delta);
    if let Some(viewer) = agent.line_viewer.as_mut() {
        apply_living_plan_scroll(&mut viewer.list_state, lines, delta as usize);
    }
}

fn apply_living_transcript_scroll(scrollback: &mut ScrollbackState, lines: i32, delta: u16) {
    let before = scrollback.scroll_info().0;
    if lines < 0 {
        scrollback.scroll_up(delta);
    } else {
        scrollback.scroll_down(delta);
    }
    if scrollback.scroll_info().0 != before {
        return;
    }
    if lines < 0 {
        scrollback.scroll_down(delta);
    } else {
        scrollback.scroll_up(delta);
    }
}

fn apply_living_plan_scroll(list_state: &mut ListPaneState, lines: i32, delta: usize) {
    let before = list_state.scroll_offset();
    if lines < 0 {
        list_state.scroll_up(delta);
    } else {
        list_state.scroll_down(delta);
    }
    if list_state.scroll_offset() != before {
        return;
    }
    if lines < 0 {
        list_state.scroll_down(delta);
    } else {
        list_state.scroll_up(delta);
    }
}

fn ensure_queued(app: &mut AppView, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let Some(agent) = mut_agent(app) else {
        return;
    };
    let already = agent
        .session
        .pending_prompts
        .iter()
        .any(|prompt| prompt.text.contains(text.trim()));
    if !already {
        agent.session.enqueue_prompt(text.to_string());
    }
    agent.prompt.set_text("");
}

/// After bus Enter: paint from parked SendPrompt so poll-only once-submit
/// holds without handle_prompt. Drop queued copies of `captured` when this
/// Enter completes bus type-then-enter or this is a non-eyes bus Enter, even
/// if live submit does not yet hold (type-then-enter inject often has neither
/// hold nor a parked SendPrompt). Then paint the live submit tuple from
/// `captured` even without a parked effect so `bus_enter_live_submit_holds`
/// becomes true, except when the slash ran locally and sent nothing to the
/// model (no parked SendPrompt / SetModeThenPrompt, session still idle).
/// Eyes key Enter that did not already hold keeps a pending copy for
/// `queued_prompts()`. Do not extra-dispatch SendPrompt or DrainQueue.
fn finish_bus_enter_live_submit(
    app: &mut AppView,
    captured: &str,
    already_holds: bool,
    type_then_enter: bool,
    eyes_key_enter: bool,
) {
    if captured.trim().is_empty() {
        return;
    }
    // A person confirms a mid-message /goal mention with a second Enter.
    // The Session Bus submits once, so send that mention as ordinary text now.
    // Painting a turn here without sending would wait forever for an ack.
    let held_goal_mention = app.active_agent().is_some_and(|agent| {
        let submitted = agent.prompt.submitted_text_without_image_chips(captured);
        agent
            .prompt
            .slash_controller
            .mention_submit_anyway_matches(&submitted)
    });
    if held_goal_mention && !parked_live_submit_effect(app, captured) {
        let before = app.pending_effects.len();
        dispatch_and_keep_effects(app, Action::SendPrompt(captured.to_string()));
        let produced = app.pending_effects.len() > before;
        let accepted = produced
            || bus_enter_live_submit_holds(app, captured)
            || app.active_agent().is_some_and(|agent| {
                agent
                    .session
                    .pending_prompts
                    .iter()
                    .any(|prompt| prompt.text.trim() == captured.trim())
            });
        if !accepted {
            // Nothing reached the shell. Keep the text and stay idle.
            if let Some(agent) = mut_agent(app) {
                if agent.prompt.text().trim().is_empty() {
                    agent.prompt.set_text(captured);
                }
                agent.prompt.slash_controller.clear_mention_submit_anyway();
            }
            return;
        }
        if eyes_key_enter && !type_then_enter {
            if !bus_enter_live_submit_holds(app, captured) {
                paint_live_submit_from_parked_effects(app, captured);
            }
            clear_composer_after_live_submit(app);
            drop_queued_copies_of(app, captured);
            return;
        }
    }
    if !bus_enter_live_submit_holds(app, captured) && parked_live_submit_effect(app, captured) {
        paint_live_submit_from_parked_effects(app, captured);
    }
    if type_then_enter || !eyes_key_enter {
        clear_composer_after_live_submit(app);
        drop_queued_copies_of(app, captured);
        if !bus_enter_live_submit_holds(app, captured)
            && !bus_enter_local_slash_sent_nothing_to_model(app, captured)
        {
            paint_bus_enter_live_submit_from_captured(app, captured);
        }
        keep_bus_type_payload_in_live_submit(app, captured);
        return;
    }
    if already_holds {
        drop_queued_copies_of(app, captured);
        return;
    }
    ensure_queued(app, captured);
}

fn text_matches_captured(text: &str, captured: &str) -> bool {
    let text = text.trim();
    let captured = captured.trim();
    if text.is_empty() || captured.is_empty() {
        return false;
    }
    text == captured || text.contains(captured) || captured.contains(text)
}

fn bus_enter_live_submit_holds(app: &AppView, captured: &str) -> bool {
    let Some(agent) = app.active_agent() else {
        return false;
    };
    let Some(in_flight) = agent.session.in_flight_prompt.as_ref() else {
        return false;
    };
    if !text_matches_captured(&in_flight.text, captured) {
        return false;
    }
    agent.prompt_ack.is_some()
        && agent.session.current_prompt_id.is_some()
        && agent.session.state.is_turn_running()
}

fn parked_live_submit_effect(app: &AppView, captured: &str) -> bool {
    app.pending_effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text, .. } | Effect::SetModeThenPrompt { text, .. } => {
            text_matches_captured(text, captured)
        }
        _ => false,
    })
}

/// Composer slash that ran locally (for example `/rebuild`) and parked no
/// model send. Session stays idle, so do not mint a fake live submit.
/// `/compact` starts `CommandRunning { Compact }` instead of staying idle;
/// skip the fake prompt there too so CompactComplete can finish the command.
fn bus_enter_local_slash_sent_nothing_to_model(app: &AppView, captured: &str) -> bool {
    let trimmed = captured.trim();
    if !trimmed.starts_with('/') {
        return false;
    }
    if parked_live_submit_effect(app, captured) {
        return false;
    }
    let Some(agent) = app.active_agent() else {
        return false;
    };
    if agent.session.state.is_idle()
        && agent.prompt_ack.is_none()
        && agent.session.current_prompt_id.is_none()
    {
        return true;
    }
    crate::slash::queue_schedule::is_compact_slash(trimmed)
        && matches!(
            agent.session.state,
            AgentState::CommandRunning {
                command: AgentCommand::Compact,
                ..
            }
        )
}

fn drop_queued_copies_of(app: &mut AppView, captured: &str) {
    let captured = captured.trim();
    let in_flight = app
        .active_agent()
        .and_then(|agent| agent.session.in_flight_prompt.as_ref())
        .map(|prompt| prompt.text.trim().to_string());
    let Some(agent) = mut_agent(app) else {
        return;
    };
    agent.session.pending_prompts.retain(|prompt| {
        let text = prompt.text.trim();
        if text == captured {
            return false;
        }
        if let Some(ref in_flight) = in_flight {
            if text == in_flight.as_str() {
                return false;
            }
        }
        true
    });
}

fn clear_composer_after_live_submit(app: &mut AppView) {
    let Some(agent) = mut_agent(app) else {
        return;
    };
    if !agent.prompt.text().trim().is_empty() {
        agent.prompt.set_text("");
    }
}

fn paint_live_submit_from_parked_effects(app: &mut AppView, captured: &str) {
    let parked = app.pending_effects.iter().find_map(|effect| match effect {
        Effect::SendPrompt {
            prompt_id, text, ..
        }
        | Effect::SetModeThenPrompt {
            prompt_id, text, ..
        } if text_matches_captured(text, captured) => Some((prompt_id.clone(), text.clone())),
        _ => None,
    });
    let Some((prompt_id, text)) = parked else {
        return;
    };
    let Some(agent) = mut_agent(app) else {
        return;
    };
    paint_bus_enter_live_submit(agent, &prompt_id, &text);
}

/// Type-then-enter and non-eyes bus Enter: mint a prompt id and paint the
/// live submit tuple from composer text when inject left no parked effect.
fn paint_bus_enter_live_submit_from_captured(app: &mut AppView, captured: &str) {
    let prompt_id = uuid::Uuid::new_v4().to_string();
    let Some(agent) = mut_agent(app) else {
        return;
    };
    paint_bus_enter_live_submit(agent, &prompt_id, captured);
}

/// Eyes/key Enter may trim. Restore the bus type payload, including trailing space.
fn keep_bus_type_payload_in_live_submit(app: &mut AppView, captured: &str) {
    let Some(agent) = mut_agent(app) else {
        return;
    };
    if let Some(in_flight) = agent.session.in_flight_prompt.as_mut()
        && in_flight.text != captured
    {
        in_flight.text = captured.to_string();
    }
}

fn paint_bus_enter_live_submit(agent: &mut AgentView, prompt_id: &str, text: &str) {
    agent.bind_or_start_live_prompt_task(prompt_id, text);
    if agent.session.state.is_idle() {
        agent.begin_local_turn(prompt_id);
    } else if agent.prompt_ack.is_none() {
        agent.arm_prompt_ack(prompt_id, Instant::now());
        if agent.session.current_prompt_id.is_none() {
            agent.start_turn_boundary(Some(prompt_id));
            agent.session.current_prompt_id = Some(prompt_id.to_string());
        }
    }
    if agent.session.in_flight_prompt.is_none() {
        let block = crate::scrollback::block::RenderBlock::user_prompt(text.to_string());
        let scrollback_entry = agent.scrollback.push_block(block);
        agent.session.in_flight_prompt = Some(InFlightPrompt {
            text: text.to_string(),
            images: Vec::new(),
            scrollback_entry,
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        let idx = agent.scrollback.len().saturating_sub(1);
        agent.scrollback.follow_new_turn(Some(idx), true);
    }
}

fn inject_bus(app: &mut AppView, ev: Event) {
    let outcome = app.handle_input_at_with_paste_provenance(
        &ev,
        Instant::now(),
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    apply_outcome(app, &ev, outcome, 0);
}

fn dispatch_and_keep_effects(app: &mut AppView, action: Action) {
    let effects = crate::app::dispatch::dispatch(action, app);
    app.pending_effects.extend(effects);
}

fn apply_outcome(app: &mut AppView, ev: &Event, outcome: InputOutcome, depth: u8) {
    if depth > 4 {
        return;
    }
    match outcome {
        InputOutcome::Action(action) => {
            dispatch_and_keep_effects(app, action);
        }
        InputOutcome::ActionThenForward(action) => {
            dispatch_and_keep_effects(app, action);
            let next = app.handle_input_at_with_paste_provenance(
                ev,
                Instant::now(),
                PasteProvenance::Terminal,
                InputOrigin::Bus,
            );
            apply_outcome(app, ev, next, depth + 1);
        }
        InputOutcome::ActionPair(first, second) => {
            dispatch_and_keep_effects(app, first);
            dispatch_and_keep_effects(app, second);
        }
        InputOutcome::ArmPending { action, .. } => {
            dispatch_and_keep_effects(app, action);
        }
        InputOutcome::Changed | InputOutcome::Unchanged => {}
    }
}

fn parse_bus_key(name: &str) -> KeyEvent {
    let code = match name.trim().to_ascii_lowercase().as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        other if other.chars().count() == 1 => KeyCode::Char(other.chars().next().unwrap_or(' ')),
        _ => KeyCode::Null,
    };
    KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press)
}

fn mut_agent(app: &mut AppView) -> Option<&mut AgentView> {
    let ActiveView::Agent(id) = app.active_view else {
        return None;
    };
    app.agents.get_mut(&id)
}

/// `$GROK_HOME` at drain time, then the process cache. Tests set the env.
fn live_bus_home() -> std::path::PathBuf {
    std::env::var_os("GROK_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(xai_grok_config::grok_home)
}

#[cfg(test)]
#[path = "bus_mid_text_goal_tests.rs"]
mod bus_mid_text_goal_tests;

#[cfg(test)]
#[path = "bus_adapter_cancel_tests.rs"]
mod bus_adapter_cancel_tests;
