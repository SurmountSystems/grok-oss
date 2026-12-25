//! Short TOON look of a session. This is not a scrape of the painted terminal.
//!
//! A session that is still starting reports the ASCII status `Starting session...`
//! (three dots). Queued text is copied from the session. Nothing here calls the model.
//! `grok-oss eyes` verbs call [`short_toon_look`] on the live L1 session bus
//! when that socket exists, or on the labeled PTY simulation they start otherwise.

use crate::app::agent::AgentState;
use crate::app::agent_view::{ActivePane, AgentView};
use crate::app::app_view::{ActiveView, AppView};

mod eyes_toon_dump;
mod live_leader;
pub use eyes_toon_dump::{json_to_toon_dump, short_toon_look};

const TRANSCRIPT_TAIL: usize = 3;
pub(super) const STARTING_STATUS: &str = "Starting session...";

/// UI fields the short TOON look prints.
pub trait SessionUiState {
    fn status_text(&self) -> String;
    fn composer_text(&self) -> String;
    fn composer_focused(&self) -> bool;
    fn queued_prompts(&self) -> Vec<String>;
    fn transcript_lines(&self) -> Vec<String>;

    /// True when the focused composer has an insertion caret.
    /// This is not a pixel test. The default follows composer focus.
    fn composer_caret(&self) -> bool {
        self.composer_focused()
    }

    /// One visible plan line, when this session has a plan body.
    fn plan_line(&self) -> Option<String> {
        None
    }

    /// True when look is a PTY simulation because no L1 session-bus socket exists.
    fn is_pty_simulation(&self) -> bool {
        false
    }
}

impl SessionUiState for AppView {
    fn status_text(&self) -> String {
        let Some(agent) = active_agent(self) else {
            return String::new();
        };
        if agent.session_starting_since.is_some() {
            return STARTING_STATUS.to_string();
        }
        match &agent.session.state {
            AgentState::Idle => "Idle".to_string(),
            AgentState::TurnRunning => "Turn running".to_string(),
            AgentState::TurnCancelling => "Turn cancelling".to_string(),
            AgentState::CommandRunning { .. } => "Command running".to_string(),
            AgentState::CommandCancelling { .. } => "Command cancelling".to_string(),
        }
    }

    fn composer_text(&self) -> String {
        active_agent(self)
            .map(|agent| agent.prompt.text().to_string())
            .unwrap_or_default()
    }

    fn composer_focused(&self) -> bool {
        active_agent(self).is_some_and(|agent| agent.active_pane == ActivePane::Prompt)
    }

    fn queued_prompts(&self) -> Vec<String> {
        let Some(agent) = active_agent(self) else {
            return Vec::new();
        };
        agent
            .session
            .pending_prompts
            .iter()
            .map(|prompt| prompt.text.clone())
            .collect()
    }

    fn transcript_lines(&self) -> Vec<String> {
        let Some(agent) = active_agent(self) else {
            return Vec::new();
        };
        transcript_tail(agent)
    }
}

fn active_agent(app: &AppView) -> Option<&AgentView> {
    let ActiveView::Agent(id) = app.active_view else {
        return None;
    };
    app.agents.get(&id)
}

fn transcript_tail(agent: &AgentView) -> Vec<String> {
    let len = agent.scrollback.len();
    let start = len.saturating_sub(TRANSCRIPT_TAIL);
    let mut lines = Vec::new();
    for idx in start..len {
        let Some(entry) = agent.scrollback.get(idx) else {
            continue;
        };
        let Some(text) = entry.block.copy_text(false) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            lines.push(line.to_string());
        }
    }
    let skip = lines.len().saturating_sub(TRANSCRIPT_TAIL);
    lines.into_iter().skip(skip).collect()
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// Print one eyes verb. Unix tests capture the same string without changing stdout.
pub(super) fn emit_eyes_output(printed: &str) {
    println!("{printed}");
    #[cfg(all(test, unix))]
    printed_eyes_output::store(printed);
}

#[cfg(all(test, unix))]
mod printed_eyes_output {
    use std::cell::RefCell;

    thread_local! {
        static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub fn store(printed: &str) {
        LAST.with(|slot| *slot.borrow_mut() = Some(printed.to_string()));
    }

    pub fn take() -> Option<String> {
        LAST.with(|slot| slot.borrow_mut().take())
    }
}

#[cfg(all(test, unix))]
pub(super) fn take_printed_eyes_output() -> Option<String> {
    printed_eyes_output::take()
}

#[path = "eyes/session.rs"]
mod session;

pub use session::{EyesError, run};

#[cfg(all(test, unix))]
mod bus_act_tests;
#[cfg(all(test, unix))]
mod bus_look_tests;
#[cfg(all(test, unix))]
mod bus_quit_plan_review_tests;
#[cfg(all(test, unix))]
mod e2_act_reply_tests;
