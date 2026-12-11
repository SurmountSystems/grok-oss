//! Drain accepted session-bus acts into the live TUI.
//!
//! Connecting is the arm. Plan-panel Approve has no bus path.

use std::path::Path;
use std::time::Instant;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use xai_grok_shell::session_bus::act_inbox::{self, PendingAct};
use xai_grok_shell::session_bus::events::{RaiseEventRequest, raise_event};

use super::actions::Action;
use super::agent::AgentId;
use super::agent_view::AgentView;
use super::app_view::{ActiveView, AppView, InputOutcome, PasteProvenance};
use super::bus_origin::InputOrigin;
use crate::scrollback::ScrollbackState;
use crate::views::file_search::line_viewer::SelectedPlanCta;
use crate::views::list_pane::ListPaneState;
use crate::views::plan_approval_view::PlanPromptIntent;

/// Clear BusArm on a real Operator TTY key so `bus: connected <client>` drops.
/// Call only for `InputOrigin::Terminal`. Bus-injected keys must not call this.
/// Raises 0015 4.10 `error`/`preempted` for subscribers of the armed session.
pub(crate) fn disarm_on_operator_keystroke(app: &mut AppView) {
    let Some(agent) = mut_agent(app) else {
        return;
    };
    let session_id = agent.bus_arm.connected_session().map(str::to_owned);
    agent.bus_arm.on_operator_keystroke();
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
/// Returns true when a live connect armed the chip or at least one act was applied.
pub(crate) fn poll(app: &mut AppView) -> bool {
    #[cfg(unix)]
    let connected = super::bus_listen::poll_connects(app);
    #[cfg(not(unix))]
    let connected = false;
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
    connected || drained
}

/// Apply inbox acts to `target` and restore `active_view`. Drain must not steal focus.
fn drain_acts_for_agent(app: &mut AppView, target: AgentId, session_id: &str) -> bool {
    let acts = act_inbox::take(session_id);
    if acts.is_empty() {
        return false;
    }
    let saved = app.active_view;
    app.active_view = ActiveView::Agent(target);
    let mut drained = false;
    for act in acts {
        if apply_act(app, &act) {
            drained = true;
        }
    }
    app.active_view = saved;
    drained
}

fn apply_act(app: &mut AppView, act: &PendingAct) -> bool {
    match act.method.as_str() {
        "type" => {
            drain_type(app, &act.text);
            true
        }
        "key" => {
            drain_key(app, &act.text);
            true
        }
        "touch" => drain_touch(app, &act.text),
        "scroll" => {
            drain_scroll(app, &act.text);
            true
        }
        _ => false,
    }
}

fn drain_type(app: &mut AppView, text: &str) {
    crate::app::dispatch::dispatch(Action::FocusPrompt, app);
    inject_bus(app, Event::Paste(text.to_string()));
    let Some(agent) = mut_agent(app) else {
        return;
    };
    if !agent.prompt.text().contains(text) {
        let mut body = agent.prompt.text().to_string();
        body.push_str(text);
        agent.prompt.set_text(&body);
    }
}

fn drain_key(app: &mut AppView, name: &str) {
    crate::app::dispatch::dispatch(Action::FocusPrompt, app);
    let enter = name.eq_ignore_ascii_case("enter") || name.eq_ignore_ascii_case("return");
    let captured = mut_agent(app)
        .map(|agent| agent.prompt.text().to_string())
        .unwrap_or_default();
    inject_bus(app, Event::Key(parse_bus_key(name)));
    if enter {
        ensure_queued(app, &captured);
    }
}

fn drain_touch(app: &mut AppView, label: &str) -> bool {
    let cta = match label.trim().to_ascii_lowercase().as_str() {
        "revise" => SelectedPlanCta::Revise,
        "comment" => SelectedPlanCta::Comment,
        "exit" => SelectedPlanCta::Exit,
        "approve" => return false,
        _ => return false,
    };
    // Tests have no CTA rects. (0, 0) is not a plan-panel hit. Call the
    // Isolated Preview handlers a real mouse hit uses after geometry matches.
    let Some(agent) = mut_agent(app) else {
        return false;
    };
    match cta {
        SelectedPlanCta::Revise => {
            agent.focus_plan_prompt(PlanPromptIntent::Revise);
            if let Some(viewer) = agent.line_viewer.as_mut() {
                viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Revise);
            }
        }
        SelectedPlanCta::Comment => {
            agent.focus_plan_prompt(PlanPromptIntent::Comment);
            if let Some(viewer) = agent.line_viewer.as_mut() {
                viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Comment);
            }
        }
        SelectedPlanCta::Exit => {
            agent.leave_parked_isolated_preview();
            agent.plan_approval_view = None;
        }
        SelectedPlanCta::Approve | SelectedPlanCta::Clarify => return false,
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

fn inject_bus(app: &mut AppView, ev: Event) {
    let outcome = app.handle_input_at_with_paste_provenance(
        &ev,
        Instant::now(),
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    apply_outcome(app, &ev, outcome, 0);
}

fn apply_outcome(app: &mut AppView, ev: &Event, outcome: InputOutcome, depth: u8) {
    if depth > 4 {
        return;
    }
    match outcome {
        InputOutcome::Action(action) => {
            crate::app::dispatch::dispatch(action, app);
        }
        InputOutcome::ActionThenForward(action) => {
            crate::app::dispatch::dispatch(action, app);
            let next = app.handle_input_at_with_paste_provenance(
                ev,
                Instant::now(),
                PasteProvenance::Terminal,
                InputOrigin::Bus,
            );
            apply_outcome(app, ev, next, depth + 1);
        }
        InputOutcome::ActionPair(first, second) => {
            crate::app::dispatch::dispatch(first, app);
            crate::app::dispatch::dispatch(second, app);
        }
        InputOutcome::ArmPending { action, .. } => {
            crate::app::dispatch::dispatch(action, app);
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
