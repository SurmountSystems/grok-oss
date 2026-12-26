//! Offscreen renderer for bus screen --subagent <child_session_id>.
//!
//! Paints a descendant (L2 or L3) child view into an offscreen ratatui Buffer
//! using ScrollbackEntry::output_uncached without touching the live TUI or
//! AgentView::draw.

use std::path::Path;

use agent_client_protocol::v1::schema as acp;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use crate::acp::tracker::AcpUpdateTracker;
use crate::app::agent::{AgentId, AgentSession, AgentState, SessionNotes};
use crate::app::agent_view::AgentView;
use crate::app::subagent::replay_inherited_updates;
use crate::render::SafeBuf;
use crate::scrollback::state::ScrollbackState;
use crate::theme::Theme;
use xai_grok_shell::session::storage::ReplayLookupFallback;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubagentScreenError {
    Unknown,
    Invalid,
    Unavailable,
}

impl SubagentScreenError {
    #[must_use]
    pub(crate) const fn wire_code(self) -> &'static str {
        match self {
            Self::Unknown => "unknown_subagent",
            Self::Invalid => "invalid_subagent",
            Self::Unavailable => "subagent_unavailable",
        }
    }
}

#[must_use]
pub(crate) fn is_valid_subagent_id(id: &str) -> bool {
    !id.is_empty() && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Paint a known descendant child view offscreen into Buffer::empty(area).
pub(crate) fn render_subagent_offscreen(
    parent: &AgentView,
    child_session_id: &str,
    area: Rect,
) -> Result<Buffer, SubagentScreenError> {
    if !is_valid_subagent_id(child_session_id) {
        return Err(SubagentScreenError::Invalid);
    }

    let info = parent
        .subagent_sessions
        .values()
        .find(|info| info.child_session_id.as_ref() == child_session_id);

    if let Some(child_view) = parent.subagent_views.get(child_session_id) {
        if info.is_none() {
            return Err(SubagentScreenError::Unknown);
        }
        return Ok(paint_scrollback_offscreen(&child_view.scrollback, area));
    }

    let Some(info) = info else {
        return Err(SubagentScreenError::Unknown);
    };

    // Evicted child: construct a detached AgentView, replay from disk, paint, then drop.
    let mut detached = build_detached_child_view(parent, child_session_id);
    let child_cwd = info.child_cwd.as_deref().map(Path::new);
    let _emission = replay_inherited_updates(
        &mut detached,
        child_session_id,
        &parent.session.cwd,
        child_cwd,
        ReplayLookupFallback::Relocation,
    )
    .map_err(|_| SubagentScreenError::Unavailable)?;

    Ok(paint_scrollback_offscreen(&detached.scrollback, area))
}

fn build_detached_child_view(parent: &AgentView, child_sid: &str) -> AgentView {
    let tracker = AcpUpdateTracker::sharing_labels(&parent.session.tracker.subagent_labels);
    let child_session = AgentSession {
        id: AgentId(0),
        acp_tx: parent.session.acp_tx.clone(),
        session_id: Some(acp::SessionId::new(child_sid.to_string())),
        models: parent.session.models.clone(),
        state: AgentState::TurnRunning,
        tracker,
        cwd: parent.session.cwd.clone(),
        is_worktree: parent.session.is_worktree,
        forked_from: None,
        pending_prompts: std::collections::VecDeque::new(),
        next_queue_id: 0,
        yolo_mode: true,
        auto_mode: false,
        prompt_history: Vec::new(),
        prompt_history_loading: false,
        loading_replay: false,
        restore_degree: None,
        rate_limited: false,
        model_incompatible: false,
        credit_limit_blocked: false,
        free_usage_blocked: false,
        available_commands: Vec::new(),
        available_commands_generation: 0,
        available_tools: None,
        model_switch_pending: false,
        hook_block_hold: false,
        blocked_prompt: None,
        user_model_preference: None,
        deferred_model_switch: None,
        bg_tasks: std::collections::BTreeMap::new(),
        bg_tool_call_to_task: std::collections::HashMap::new(),
        scheduled_tasks: std::collections::HashMap::new(),
        in_flight_prompt: None,
        compact_held_prompt: None,
        current_prompt_id: None,
        last_prompt_id: None,
        created_via_new: false,
        session_notes: SessionNotes::default(),
    };
    let mut child_scrollback = ScrollbackState::new();
    child_scrollback.set_appearance(parent.scrollback.appearance().clone());
    AgentView::new(child_session, child_scrollback)
}

fn paint_scrollback_offscreen(scrollback: &ScrollbackState, area: Rect) -> Buffer {
    let mut buf = Buffer::empty(area);
    if area.width == 0 || area.height == 0 {
        return buf;
    }

    let theme = Theme::current();
    let bg = Style::default().bg(theme.bg_base);
    for row in 0..area.height {
        let y = area.y.saturating_add(row);
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_style(bg);
                cell.set_symbol(" ");
            }
        }
    }

    let appearance = scrollback.appearance();
    let cwd = scrollback.cwd();
    let mut lines: Vec<Line<'static>> = Vec::new();
    for idx in 0..scrollback.len() {
        let Some(entry) = scrollback.entry(idx) else {
            continue;
        };
        let ctx = entry.context_with_budget(area.width, area.height, appearance, cwd);
        let output = entry.output_uncached(&ctx);
        lines.extend(output.lines.into_iter().map(|bl| bl.content));
    }

    let height = usize::from(area.height);
    let start = lines.len().saturating_sub(height);
    for (row_idx, line) in lines.get(start..).unwrap_or(&[]).iter().enumerate() {
        let y = area.y.saturating_add(row_idx as u16);
        if y >= area.y.saturating_add(area.height) {
            break;
        }
        buf.set_line_safe_bidi(area.x, y, line, area.width);
    }

    buf
}
