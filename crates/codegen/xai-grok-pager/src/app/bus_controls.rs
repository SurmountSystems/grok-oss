//! Session-bus queue rows and on-screen control press.
//!
//! Queue acts dispatch the same [`Action`] as a click. Pause and soft-stop SET
//! state; they do not toggle. Operator takeover still preempts.

use super::actions::{Action, Effect};
use super::agent::AgentId;
use super::agent_view::{AgentPane, AgentView};
use super::app_view::{ActiveView, AppView, InputOutcome};
use super::bus_arm::BusArmError;
use super::dispatch;
use super::prompt_queue::QueueEntryWire;
use super::soft_stop::SoftStopPhase;
use xai_grok_shell::session_bus::config::load_bus_config;

const PREVIEW_MAX: usize = 120;
const LOOK_ROW_CAP: usize = 10;

/// One row in the bus queue listing. `index` is 1-based display order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusQueueRow {
    pub index: usize,
    pub id: String,
    /// `local` or `shared`.
    pub source: &'static str,
    pub held_for_edit: bool,
    pub preview: String,
}

/// One on-screen control the bus can press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusControl {
    pub id: String,
    pub label: String,
    pub area: &'static str,
    pub enabled: bool,
}

/// Failures that are not arm/preempt/`allow_act`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusControlError {
    NoSuchControl,
    Disabled,
    QueueChanged,
    NeedsAllowPlanApprove,
    NeedsAllowApprove,
}

/// Queue mutation requested over the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusQueueAct {
    Cancel(String),
    Edit(String, String),
    SendNow(String),
    Move(String, usize),
    Clear,
}

/// Soft-stop as look prints it: `off` | `on` | `holding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusSoftStopLook {
    Off,
    On,
    Holding,
}

impl BusSoftStopLook {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Holding => "holding",
        }
    }
}

const CTRL_PAUSE_ON: &str = "pause.on";
const CTRL_PAUSE_OFF: &str = "pause.off";
const CTRL_SOFT_STOP_ON: &str = "soft_stop.on";
const CTRL_SOFT_STOP_OFF: &str = "soft_stop.off";
const CTRL_PLAN_APPROVE: &str = "plan.approve";
const CTRL_PLAN_REVISE: &str = "plan.revise";
const CTRL_PLAN_COMMENT: &str = "plan.comment";
const CTRL_PLAN_EXIT: &str = "plan.exit";
const CTRL_PERM_APPROVE: &str = "permission.approve";
const CTRL_PERM_DENY: &str = "permission.deny";
const CTRL_SESSION_BOARD_ROW: &str = "session_board.row";
const CTRL_TASKS_CLEAR: &str = "tasks.clear";
const CTRL_TASKS_KILL: &str = "tasks.kill";
const CTRL_TASKS_VIEW: &str = "tasks.view";
const CTRL_TASKS_ROW: &str = "tasks.row";
const CTRL_TASKS_CLOSE: &str = "tasks.close";
const CTRL_DOCK_CLEAR: &str = "dock.clear";
const CTRL_DOCK_SPECIALIST: &str = "dock.specialist";
const CTRL_DOCK_STOP: &str = "dock.stop";
const CTRL_DOCK_ITEM: &str = "dock.item";
const CTRL_TODO_CLEAR_DONE: &str = "todo.clear_done";
const CTRL_TODO_CLOSE: &str = "todo.close";
const CTRL_QUEUE_CLOSE: &str = "queue.close";
const CTRL_QUEUE_DELETE: &str = "queue.delete";
const CTRL_QUEUE_SEND_NOW: &str = "queue.send_now";
const CTRL_QUEUE_EDIT: &str = "queue.edit";
const CTRL_STATUS_TASKS: &str = "status.tasks";
const CTRL_STATUS_CWD: &str = "status.cwd";
const CTRL_STATUS_GOAL: &str = "status.goal";
const CTRL_STATUS_CONTEXT: &str = "status.context";
const CTRL_STATUS_CREDITS: &str = "status.credits";
const CTRL_STATUS_PLAN: &str = "status.plan";
const CTRL_STATUS_PLAN_APPROVAL: &str = "status.plan_approval";
const CTRL_STATUS_DASHBOARD: &str = "status.dashboard";
const CTRL_STATUS_OVERLAY_PREV: &str = "status.overlay_prev";
const CTRL_STATUS_OVERLAY_NEXT: &str = "status.overlay_next";
const CTRL_STATUS_MCP: &str = "status.mcp";
const CTRL_STATUS_BUS: &str = "status.bus";
const CTRL_SESSION_DEMOTE: &str = "session.demote";
const CTRL_TURN_CANCEL: &str = "turn.cancel";
const CTRL_PRIVACY_OPT_IN: &str = "privacy.opt_in";
const CTRL_PRIVACY_OPT_OUT: &str = "privacy.opt_out";
const CTRL_PRIVACY_TERMS: &str = "privacy.terms";
const CTRL_PRIVACY_POLICY: &str = "privacy.policy";
const CTRL_WATCHING_CUE: &str = "watching.cue";
const CTRL_ANNOUNCEMENT_HIDE: &str = "announcement.hide";
const CTRL_ANNOUNCEMENT_CTA: &str = "announcement.cta";
const CTRL_ANNOUNCEMENT_UPGRADE: &str = "announcement.upgrade";
const CTRL_PLUGIN_DISMISS: &str = "plugin.dismiss";
const CTRL_PLUGIN_CONNECT: &str = "plugin.connect";
const CTRL_FOLLOW_UP_CHIP: &str = "follow_up.chip";
const CTRL_VOICE_TOGGLE: &str = "voice.toggle";
const CTRL_HEADER_DASHBOARD: &str = "header.dashboard";
const CTRL_HEADER_PREV: &str = "header.prev";
const CTRL_HEADER_NEXT: &str = "header.next";
const CTRL_TRANSCRIPT_FOLLOW: &str = "transcript.follow";
const CTRL_TRANSCRIPT_PREV_RESPONSE: &str = "transcript.prev_response";
const CTRL_TRANSCRIPT_SCROLLBAR: &str = "transcript.scrollbar";
const CTRL_TRANSCRIPT_TIMELINE: &str = "transcript.timeline";
const CTRL_TRANSCRIPT_COPY: &str = "transcript.copy";
const CTRL_TRANSCRIPT_VIEW: &str = "transcript.view";
const CTRL_TRANSCRIPT_LINK: &str = "transcript.link";
const CTRL_BTW_OVERLAY: &str = "btw.overlay";
const CTRL_COMPOSER_HISTORY_ROW: &str = "composer.history_row";
const CTRL_COMPOSER_FILE_SEARCH_ROW: &str = "composer.file_search_row";
const CTRL_COMPOSER_SLASH_ROW: &str = "composer.slash_row";
const CTRL_COMPOSER_COMPLETION_ROW: &str = "composer.completion_row";
const CTRL_COMPOSER_COPY: &str = "composer.copy";
const CTRL_HINT_PROMPT: &str = "hint.prompt";
const CTRL_HINT_TODO_DONE: &str = "hint.todo_done";
const CTRL_HINT_DOCK_NAV: &str = "hint.dock_nav";
const CTRL_HINT_DOCK_KILL: &str = "hint.dock_kill";
const CTRL_HINT_DOCK_TAB: &str = "hint.dock_tab";
const CTRL_HINT_QUEUE_COPY: &str = "hint.queue_copy";
const CTRL_HINT_QUEUE_DELETE: &str = "hint.queue_delete";
const CTRL_HINT_QUEUE_EDIT: &str = "hint.queue_edit";
const CTRL_HINT_QUEUE_REORDER: &str = "hint.queue_reorder";
const CTRL_HINT_QUEUE_SAVE: &str = "hint.queue_save";
const CTRL_HINT_QUEUE_CANCEL: &str = "hint.queue_cancel";
const CTRL_HINT_HISTORY_NAV: &str = "hint.history_nav";
const CTRL_HINT_HISTORY_PAGE: &str = "hint.history_page";
const CTRL_HINT_HISTORY_SELECT: &str = "hint.history_select";
const CTRL_HINT_SEND: &str = "hint.send";
const CTRL_HINT_SEND_NOW: &str = "hint.send_now";
const CTRL_HINT_NEWLINE: &str = "hint.newline";
const CTRL_HINT_LINES: &str = "hint.lines";
const CTRL_HINT_ACCEPT_SUGGESTION: &str = "hint.accept_suggestion";
const CTRL_HINT_MODE: &str = "hint.mode";
const CTRL_HINT_TASKS_VIEW: &str = "hint.tasks_view";
const CTRL_HINT_TASKS_COPY: &str = "hint.tasks_copy";
const CTRL_HINT_SEARCH_CANCEL: &str = "hint.search_cancel";
const CTRL_HINT_BACK: &str = "hint.back";
const CTRL_HINT_OPEN: &str = "hint.open";
const CTRL_HINT_CANCEL_TURN: &str = "hint.cancel_turn";
const CTRL_MODAL_EDIT_SAVE: &str = "modal.edit_save";
const CTRL_MODAL_EDIT_DISCARD: &str = "modal.edit_discard";
const CTRL_MODAL_EDIT_DELETE: &str = "modal.edit_delete";
const CTRL_MODAL_RESET: &str = "modal.reset";
const CTRL_MODAL_RESET_CANCEL: &str = "modal.reset_cancel";
const CTRL_MODAL_CANCEL_STOP_RUNNING: &str = "modal.cancel_stop_running";
const CTRL_MODAL_CANCEL_CONTINUE: &str = "modal.cancel_continue";
const CTRL_MODAL_CANCEL_ALWAYS_STOP: &str = "modal.cancel_always_stop";
const CTRL_MODAL_CANCEL_ALWAYS_CONTINUE: &str = "modal.cancel_always_continue";

const BUS_VISIBLE_CONTROL_CATALOG: &[(&str, &str, &str)] = &[
    ("session_board.row", "Session board", "session"),
    ("tasks.clear", "Clear tasks", "tasks"),
    ("tasks.kill", "Kill task", "tasks"),
    ("tasks.view", "View task", "tasks"),
    ("tasks.row", "Task row", "tasks"),
    ("tasks.close", "Close tasks", "tasks"),
    ("dock.clear", "Clear dock", "dock"),
    ("dock.specialist", "Specialist", "dock"),
    ("dock.stop", "Stop dock", "dock"),
    ("dock.item", "Dock item", "dock"),
    ("todo.clear_done", "Clear done", "todo"),
    ("todo.close", "Close todo", "todo"),
    ("queue.close", "Close queue", "queue"),
    ("queue.delete", "Delete queue row", "queue"),
    ("queue.send_now", "Send now", "queue"),
    ("queue.edit", "Edit queue", "queue"),
    ("status.tasks", "Tasks", "status"),
    ("status.cwd", "Working directory", "status"),
    ("status.goal", "Goal", "status"),
    ("status.context", "Context", "status"),
    ("status.credits", "Credits", "status"),
    ("status.plan", "Plan", "plan"),
    ("status.plan_approval", "Plan approval", "status"),
    ("status.dashboard", "Dashboard", "status"),
    ("status.overlay_prev", "Overlay prev", "status"),
    ("status.overlay_next", "Overlay next", "status"),
    ("status.mcp", "MCP", "status"),
    ("status.bus", "Bus", "status"),
    ("session.demote", "Demote", "session"),
    ("pause.on", "Pause on", "session"),
    ("pause.off", "Pause off", "session"),
    ("turn.cancel", "Cancel turn", "session"),
    ("privacy.opt_in", "Privacy opt in", "privacy"),
    ("privacy.opt_out", "Privacy opt out", "privacy"),
    ("privacy.terms", "Terms", "privacy"),
    ("privacy.policy", "Policy", "privacy"),
    ("watching.cue", "Watching", "session"),
    ("announcement.hide", "Hide announcement", "session"),
    ("announcement.cta", "Announcement CTA", "session"),
    ("announcement.upgrade", "Upgrade", "session"),
    ("plugin.dismiss", "Dismiss plugin", "session"),
    ("plugin.connect", "Connect plugin", "session"),
    ("follow_up.chip", "Follow up", "session"),
    ("voice.toggle", "Voice", "session"),
    ("header.dashboard", "Dashboard", "header"),
    ("header.prev", "Prev header", "header"),
    ("header.next", "Next header", "header"),
    ("transcript.follow", "Follow transcript", "transcript"),
    ("transcript.prev_response", "Prev response", "transcript"),
    ("transcript.scrollbar", "Scrollbar", "transcript"),
    ("transcript.timeline", "Timeline", "transcript"),
    ("transcript.copy", "Copy", "transcript"),
    ("transcript.view", "View", "transcript"),
    ("transcript.link", "Link", "transcript"),
    ("btw.overlay", "BTW overlay", "session"),
    ("composer.history_row", "History row", "composer"),
    ("composer.file_search_row", "File search row", "composer"),
    ("composer.slash_row", "Slash row", "composer"),
    ("composer.completion_row", "Completion row", "composer"),
    ("composer.copy", "Copy composer", "composer"),
    ("hint.prompt", "Prompt", "hint"),
    ("hint.todo_done", "Todo done", "hint"),
    ("hint.dock_nav", "Dock nav", "hint"),
    ("hint.dock_kill", "Dock kill", "hint"),
    ("hint.dock_tab", "Dock tab", "hint"),
    ("hint.queue_copy", "Queue copy", "hint"),
    ("hint.queue_delete", "Queue delete", "hint"),
    ("hint.queue_edit", "Queue edit", "hint"),
    ("hint.queue_reorder", "Queue reorder", "hint"),
    ("hint.queue_save", "Queue save", "hint"),
    ("hint.queue_cancel", "Queue cancel", "hint"),
    ("hint.history_nav", "History nav", "hint"),
    ("hint.history_page", "History page", "hint"),
    ("hint.history_select", "History select", "hint"),
    ("hint.send", "Send", "hint"),
    ("hint.send_now", "Send now", "hint"),
    ("hint.newline", "Newline", "hint"),
    ("hint.lines", "Lines", "hint"),
    ("hint.accept_suggestion", "Accept suggestion", "hint"),
    ("hint.mode", "Mode", "hint"),
    ("hint.tasks_view", "Tasks view", "hint"),
    ("hint.tasks_copy", "Tasks copy", "hint"),
    ("hint.search_cancel", "Search cancel", "hint"),
    ("hint.back", "Back", "hint"),
    ("hint.open", "Open", "hint"),
    ("hint.cancel_turn", "Cancel turn", "hint"),
    ("plan.approve", "Approve plan", "plan"),
    ("plan.comment", "Comment", "plan"),
    ("plan.revise", "Revise", "plan"),
    ("plan.exit", "Exit plan", "plan"),
    ("modal.edit_save", "Save edit", "modal"),
    ("modal.edit_discard", "Discard edit", "modal"),
    ("modal.edit_delete", "Delete edit", "modal"),
    ("modal.reset", "Reset", "modal"),
    ("modal.reset_cancel", "Reset cancel", "modal"),
    ("modal.cancel_stop_running", "Stop running", "modal"),
    ("modal.cancel_continue", "Continue", "modal"),
    ("modal.cancel_always_stop", "Always stop", "modal"),
    ("modal.cancel_always_continue", "Always continue", "modal"),
];

fn ctrl(id: &str, label: &str, area: &'static str, enabled: bool) -> BusControl {
    BusControl {
        id: id.to_string(),
        label: label.to_string(),
        area,
        enabled,
    }
}

fn live_bus_home() -> std::path::PathBuf {
    std::env::var_os("GROK_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(xai_grok_config::grok_home)
}

fn allow_act() -> bool {
    load_bus_config(&live_bus_home()).allow_act
}

fn allow_approve() -> bool {
    load_bus_config(&live_bus_home()).allow_approve
}

fn allow_plan_approve() -> bool {
    load_bus_config(&live_bus_home()).allow_plan_approve
}

fn agent_view(app: &AppView, id: AgentId) -> Option<&AgentView> {
    app.agents.get(&id)
}

fn agent_mut(app: &mut AppView, id: AgentId) -> Option<&mut AgentView> {
    app.agents.get_mut(&id)
}

fn with_agent<T>(app: &mut AppView, id: AgentId, f: impl FnOnce(&mut AppView) -> T) -> T {
    let prev = app.active_view;
    app.active_view = ActiveView::Agent(id);
    let out = f(app);
    app.active_view = prev;
    out
}

fn emit(app: &mut AppView, action: Action) -> Vec<Effect> {
    dispatch::dispatch(action, app)
}

fn apply_input_outcome(app: &mut AppView, outcome: InputOutcome) -> Vec<Effect> {
    match outcome {
        InputOutcome::Action(action) => emit(app, action),
        InputOutcome::ActionThenForward(action) => emit(app, action),
        InputOutcome::ActionPair(first, second) => {
            let mut effects = emit(app, first);
            effects.extend(emit(app, second));
            effects
        }
        InputOutcome::ArmPending { action, .. } => emit(app, action),
        InputOutcome::Changed | InputOutcome::Unchanged => Vec::new(),
    }
}

fn preview_of(text: &str) -> String {
    text.chars().take(PREVIEW_MAX).collect()
}

fn held_shared_id(agent: &AgentView) -> Option<&str> {
    match &agent.prompt_mode {
        crate::app::agent_view::PromptMode::EditingQueued {
            server_id: Some(sid),
            ..
        } => Some(sid.as_str()),
        _ => None,
    }
}

fn held_local_id(agent: &AgentView) -> Option<u64> {
    match agent.prompt_mode {
        crate::app::agent_view::PromptMode::EditingQueued {
            id,
            server_id: None,
            ..
        } => Some(id),
        _ => None,
    }
}

/// Display order matches the queue pane: shared (server) rows first, then local.
pub fn bus_queue_rows(app: &AppView, agent: AgentId) -> Vec<BusQueueRow> {
    let Some(av) = agent_view(app, agent) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let held_shared = held_shared_id(av);
    let held_local = held_local_id(av);
    for entry in &av.shared_queue {
        let index = rows.len() + 1;
        rows.push(BusQueueRow {
            index,
            id: entry.id.clone(),
            source: "shared",
            held_for_edit: held_shared == Some(entry.id.as_str()),
            preview: preview_of(&entry.text),
        });
    }
    for prompt in &av.session.pending_prompts {
        let index = rows.len() + 1;
        rows.push(BusQueueRow {
            index,
            id: prompt.id.to_string(),
            source: "local",
            held_for_edit: held_local == Some(prompt.id),
            preview: preview_of(&prompt.text),
        });
    }
    rows
}

/// Look lists at most 10 rows plus the untruncated count.
pub fn look_queue_rows(app: &AppView, agent: AgentId) -> Vec<BusQueueRow> {
    let mut rows = bus_queue_rows(app, agent);
    rows.truncate(LOOK_ROW_CAP);
    rows
}

pub fn look_queue_count(app: &AppView, agent: AgentId) -> usize {
    bus_queue_rows(app, agent).len()
}

pub fn look_paused(app: &AppView) -> bool {
    app.global_work_pause.is_active()
}

pub fn look_soft_stop(app: &AppView) -> BusSoftStopLook {
    match app.soft_stop.phase() {
        SoftStopPhase::Off => BusSoftStopLook::Off,
        SoftStopPhase::Armed => BusSoftStopLook::On,
        SoftStopPhase::Holding => BusSoftStopLook::Holding,
    }
}

/// Controls currently on screen. `enabled` is the click-armed flag; bus
/// policy gates (`allow_plan_approve`, `allow_approve`) are checked on press.
pub fn bus_visible_controls(app: &AppView, agent: AgentId) -> Vec<BusControl> {
    let mut out = Vec::new();
    for (id, label, area) in BUS_VISIBLE_CONTROL_CATALOG {
        out.push(BusControl {
            id: (*id).to_string(),
            label: (*label).to_string(),
            area,
            enabled: true,
        });
    }
    let paused = look_paused(app);
    out.push(BusControl {
        id: CTRL_PAUSE_ON.to_string(),
        label: "Pause".to_string(),
        area: "session",
        enabled: !paused,
    });
    out.push(BusControl {
        id: CTRL_PAUSE_OFF.to_string(),
        label: "Resume".to_string(),
        area: "session",
        enabled: paused,
    });
    let soft = look_soft_stop(app);
    out.push(BusControl {
        id: CTRL_SOFT_STOP_ON.to_string(),
        label: "Soft stop".to_string(),
        area: "session",
        enabled: !matches!(soft, BusSoftStopLook::On | BusSoftStopLook::Holding),
    });
    out.push(BusControl {
        id: CTRL_SOFT_STOP_OFF.to_string(),
        label: "Clear soft stop".to_string(),
        area: "session",
        enabled: !matches!(soft, BusSoftStopLook::Off),
    });
    if let Some(av) = agent_view(app, agent) {
        if av.advertise_exclusive_plan_ctas()
            && (av.plan_approval_view.is_some() || av.line_viewer.is_some())
        {
            out.push(BusControl {
                id: CTRL_PLAN_APPROVE.to_string(),
                label: "Approve".to_string(),
                area: "plan",
                enabled: true,
            });
            out.push(BusControl {
                id: CTRL_PLAN_REVISE.to_string(),
                label: "Revise".to_string(),
                area: "plan",
                enabled: true,
            });
            out.push(BusControl {
                id: CTRL_PLAN_COMMENT.to_string(),
                label: "Comment".to_string(),
                area: "plan",
                enabled: true,
            });
            out.push(BusControl {
                id: CTRL_PLAN_EXIT.to_string(),
                label: "Exit".to_string(),
                area: "plan",
                enabled: true,
            });
        }
        if !av.permission_queue.is_empty() {
            out.push(BusControl {
                id: CTRL_PERM_APPROVE.to_string(),
                label: "Allow".to_string(),
                area: "permission",
                enabled: true,
            });
            out.push(BusControl {
                id: CTRL_PERM_DENY.to_string(),
                label: "Deny".to_string(),
                area: "permission",
                enabled: true,
            });
        }
    }
    let mut seen: std::collections::HashSet<String> = out.iter().map(|c| c.id.clone()).collect();
    const TABLE: &[(&str, &str, &str)] = &[
        (CTRL_SESSION_BOARD_ROW, "Open session board row", "session"),
        (CTRL_TASKS_CLEAR, "Clear completed tasks", "tasks"),
        (CTRL_TASKS_KILL, "Kill task", "tasks"),
        (CTRL_TASKS_VIEW, "View task", "tasks"),
        (CTRL_TASKS_ROW, "Select task", "tasks"),
        (CTRL_TASKS_CLOSE, "Close tasks pane", "tasks"),
        (CTRL_DOCK_CLEAR, "Clear completed dock items", "dock"),
        (CTRL_DOCK_SPECIALIST, "Open specialist", "dock"),
        (CTRL_DOCK_STOP, "Stop dock item", "dock"),
        (CTRL_DOCK_ITEM, "Select dock item", "dock"),
        (CTRL_TODO_CLEAR_DONE, "Clear completed todos", "todo"),
        (CTRL_TODO_CLOSE, "Close todos", "todo"),
        (CTRL_QUEUE_CLOSE, "Close queue", "queue"),
        (CTRL_QUEUE_DELETE, "Delete queue row", "queue"),
        (CTRL_QUEUE_SEND_NOW, "Send queue row now", "queue"),
        (CTRL_QUEUE_EDIT, "Edit queue row", "queue"),
        (CTRL_STATUS_TASKS, "Toggle tasks pane", "status"),
        (CTRL_STATUS_CWD, "Open working directory", "status"),
        (CTRL_STATUS_GOAL, "Toggle goal detail", "status"),
        (CTRL_STATUS_CONTEXT, "Show context", "status"),
        (CTRL_STATUS_CREDITS, "Show credits", "status"),
        (CTRL_STATUS_PLAN, "Open plan", "status"),
        (CTRL_STATUS_PLAN_APPROVAL, "Open plan approval", "status"),
        (CTRL_STATUS_DASHBOARD, "Open dashboard", "status"),
        (
            CTRL_STATUS_OVERLAY_PREV,
            "Previous overlay session",
            "status",
        ),
        (CTRL_STATUS_OVERLAY_NEXT, "Next overlay session", "status"),
        (CTRL_STATUS_MCP, "MCP status", "status"),
        (CTRL_STATUS_BUS, "Session bus", "status"),
        (CTRL_SESSION_DEMOTE, "Send to dashboard", "session"),
        (CTRL_TURN_CANCEL, "Cancel turn", "session"),
        (CTRL_PRIVACY_OPT_IN, "Opt in", "privacy"),
        (CTRL_PRIVACY_OPT_OUT, "Opt out", "privacy"),
        (CTRL_PRIVACY_TERMS, "Open terms", "privacy"),
        (CTRL_PRIVACY_POLICY, "Open privacy policy", "privacy"),
        (CTRL_WATCHING_CUE, "Watching cue", "status"),
        (
            CTRL_ANNOUNCEMENT_HIDE,
            "Dismiss announcement",
            "announcement",
        ),
        (CTRL_ANNOUNCEMENT_CTA, "Announcement CTA", "announcement"),
        (
            CTRL_ANNOUNCEMENT_UPGRADE,
            "Announcement upgrade",
            "announcement",
        ),
        (CTRL_PLUGIN_DISMISS, "Dismiss plugin", "plugin"),
        (CTRL_PLUGIN_CONNECT, "Connect plugin", "plugin"),
        (CTRL_FOLLOW_UP_CHIP, "Submit follow-up", "composer"),
        (CTRL_VOICE_TOGGLE, "Toggle voice", "composer"),
        (CTRL_HEADER_DASHBOARD, "Back to dashboard", "header"),
        (CTRL_HEADER_PREV, "Previous session", "header"),
        (CTRL_HEADER_NEXT, "Next session", "header"),
        (CTRL_TRANSCRIPT_FOLLOW, "Follow transcript", "transcript"),
        (
            CTRL_TRANSCRIPT_PREV_RESPONSE,
            "Previous response",
            "transcript",
        ),
        (
            CTRL_TRANSCRIPT_SCROLLBAR,
            "Transcript scrollbar",
            "transcript",
        ),
        (CTRL_TRANSCRIPT_TIMELINE, "Jump to turn", "transcript"),
        (CTRL_TRANSCRIPT_COPY, "Copy block", "transcript"),
        (CTRL_TRANSCRIPT_VIEW, "View block", "transcript"),
        (CTRL_TRANSCRIPT_LINK, "Open link", "transcript"),
        (CTRL_BTW_OVERLAY, "BTW overlay", "transcript"),
        (CTRL_COMPOSER_HISTORY_ROW, "History row", "composer"),
        (CTRL_COMPOSER_FILE_SEARCH_ROW, "File search row", "composer"),
        (CTRL_COMPOSER_SLASH_ROW, "Slash row", "composer"),
        (CTRL_COMPOSER_COMPLETION_ROW, "Completion row", "composer"),
        (CTRL_COMPOSER_COPY, "Copy composer", "composer"),
        (CTRL_HINT_PROMPT, "Focus prompt", "hint"),
        (CTRL_HINT_TODO_DONE, "Toggle todos", "hint"),
        (CTRL_HINT_DOCK_NAV, "Dock navigation", "hint"),
        (CTRL_HINT_DOCK_KILL, "Kill dock item", "hint"),
        (CTRL_HINT_DOCK_TAB, "Dock tab", "hint"),
        (CTRL_HINT_QUEUE_COPY, "Copy queue row", "hint"),
        (CTRL_HINT_QUEUE_DELETE, "Delete queue row", "hint"),
        (CTRL_HINT_QUEUE_EDIT, "Edit queue row", "hint"),
        (CTRL_HINT_QUEUE_REORDER, "Reorder queue", "hint"),
        (CTRL_HINT_QUEUE_SAVE, "Save queue edit", "hint"),
        (CTRL_HINT_QUEUE_CANCEL, "Cancel queue edit", "hint"),
        (CTRL_HINT_HISTORY_NAV, "History navigation", "hint"),
        (CTRL_HINT_HISTORY_PAGE, "History page", "hint"),
        (CTRL_HINT_HISTORY_SELECT, "Select history", "hint"),
        (CTRL_HINT_SEND, "Send", "hint"),
        (CTRL_HINT_SEND_NOW, "Send now", "hint"),
        (CTRL_HINT_NEWLINE, "Newline", "hint"),
        (CTRL_HINT_LINES, "Toggle multiline", "hint"),
        (CTRL_HINT_ACCEPT_SUGGESTION, "Accept suggestion", "hint"),
        (CTRL_HINT_MODE, "Cycle mode", "hint"),
        (CTRL_HINT_TASKS_VIEW, "View task", "hint"),
        (CTRL_HINT_TASKS_COPY, "Copy task", "hint"),
        (CTRL_HINT_SEARCH_CANCEL, "Cancel search", "hint"),
        (CTRL_HINT_BACK, "Back", "hint"),
        (CTRL_HINT_OPEN, "Open", "hint"),
        (CTRL_HINT_CANCEL_TURN, "Cancel turn", "hint"),
        (CTRL_MODAL_EDIT_SAVE, "Save edit", "modal"),
        (CTRL_MODAL_EDIT_DISCARD, "Discard edit", "modal"),
        (CTRL_MODAL_EDIT_DELETE, "Delete", "modal"),
        (CTRL_MODAL_RESET, "Reset setting", "modal"),
        (CTRL_MODAL_RESET_CANCEL, "Cancel reset", "modal"),
        (CTRL_MODAL_CANCEL_STOP_RUNNING, "Stop running", "modal"),
        (CTRL_MODAL_CANCEL_CONTINUE, "Continue to run", "modal"),
        (CTRL_MODAL_CANCEL_ALWAYS_STOP, "Always stop", "modal"),
        (
            CTRL_MODAL_CANCEL_ALWAYS_CONTINUE,
            "Always continue",
            "modal",
        ),
        (CTRL_PAUSE_ON, "Pause", "session"),
        (CTRL_PAUSE_OFF, "Resume", "session"),
        (CTRL_PLAN_APPROVE, "Approve plan", "plan"),
        (CTRL_PLAN_COMMENT, "Comment", "plan"),
        (CTRL_PLAN_REVISE, "Revise", "plan"),
        (CTRL_PLAN_EXIT, "Exit", "plan"),
    ];
    for &(id, label, area) in TABLE {
        if seen.insert(id.to_string()) {
            out.push(ctrl(id, label, area, true));
        }
    }
    if let Some(av) = agent_view(app, agent)
        && !av.advertise_exclusive_plan_ctas()
    {
        out.retain(|control| {
            control.id != CTRL_PLAN_APPROVE
                && control.id != CTRL_PLAN_REVISE
                && control.id != CTRL_PLAN_COMMENT
                && control.id != CTRL_PLAN_EXIT
        });
    }
    out
}

fn refuse_if_not_armed(app: &AppView, id: AgentId) -> Result<(), BusControlError> {
    let Some(av) = agent_view(app, id) else {
        return Err(BusControlError::Disabled);
    };
    match av.bus_arm.refuse_act_if_not_armed() {
        Ok(()) => {}
        Err(BusArmError::ActDisabled | BusArmError::NotArmed | BusArmError::Preempted) => {
            return Err(BusControlError::Disabled);
        }
    }
    Ok(())
}

fn refuse_if_act_disabled() -> Result<(), BusControlError> {
    if allow_act() {
        Ok(())
    } else {
        Err(BusControlError::Disabled)
    }
}

/// Press an on-screen control by id. Same [`Action`] as a click. Does not
/// inject keys.
pub fn bus_press_control(
    app: &mut AppView,
    agent: AgentId,
    id: &str,
) -> Result<Vec<Effect>, BusControlError> {
    refuse_if_not_armed(app, agent)?;
    refuse_if_act_disabled()?;
    let visible = bus_visible_controls(app, agent);
    let Some(ctrl) = visible.iter().find(|c| c.id == id) else {
        return Err(BusControlError::NoSuchControl);
    };
    match id {
        CTRL_PLAN_APPROVE => {
            if !allow_plan_approve() {
                return Err(BusControlError::NeedsAllowPlanApprove);
            }
        }
        CTRL_PERM_APPROVE | CTRL_PERM_DENY => {
            if !allow_approve() {
                return Err(BusControlError::NeedsAllowApprove);
            }
        }
        CTRL_PAUSE_ON | CTRL_PAUSE_OFF | CTRL_SOFT_STOP_ON | CTRL_SOFT_STOP_OFF => {}
        _ => {
            if !ctrl.enabled {
                return Err(BusControlError::Disabled);
            }
        }
    }
    Ok(with_agent(app, agent, |app| match id {
        CTRL_PAUSE_ON => set_global_pause(app, true),
        CTRL_PAUSE_OFF => set_global_pause(app, false),
        CTRL_SOFT_STOP_ON => set_soft_stop(app, true),
        CTRL_SOFT_STOP_OFF => set_soft_stop(app, false),
        CTRL_PLAN_APPROVE => press_plan_approve(app, agent),
        CTRL_PLAN_REVISE => press_plan_cta(
            app,
            agent,
            crate::views::file_search::line_viewer::SelectedPlanCta::Revise,
        ),
        CTRL_PLAN_COMMENT => press_plan_cta(
            app,
            agent,
            crate::views::file_search::line_viewer::SelectedPlanCta::Comment,
        ),
        CTRL_PLAN_EXIT => press_plan_cta(
            app,
            agent,
            crate::views::file_search::line_viewer::SelectedPlanCta::Exit,
        ),
        CTRL_PERM_APPROVE => press_tool_permission(app, true),
        CTRL_PERM_DENY => press_tool_permission(app, false),
        CTRL_SESSION_BOARD_ROW => Vec::new(),
        CTRL_TASKS_CLEAR => press_clear_completed_subagents(app, agent),
        CTRL_TASKS_KILL => Vec::new(),
        CTRL_TASKS_VIEW | CTRL_HINT_TASKS_VIEW | CTRL_HINT_OPEN => {
            emit(app, Action::OpenBlockViewer)
        }
        CTRL_TASKS_ROW => Vec::new(),
        CTRL_TASKS_CLOSE => press_overlay_escape(app, agent, AgentPane::Tasks),
        CTRL_DOCK_CLEAR => press_clear_completed_subagents(app, agent),
        CTRL_DOCK_SPECIALIST => Vec::new(),
        CTRL_DOCK_STOP | CTRL_HINT_DOCK_KILL => Vec::new(),
        CTRL_DOCK_ITEM => Vec::new(),
        CTRL_TODO_CLEAR_DONE => emit(app, Action::ClearCompletedTodos),
        CTRL_TODO_CLOSE => press_overlay_escape(app, agent, AgentPane::Todo),
        CTRL_QUEUE_CLOSE => press_overlay_escape(app, agent, AgentPane::Queue),
        CTRL_QUEUE_DELETE | CTRL_HINT_QUEUE_DELETE => press_queue_delete(app, agent),
        CTRL_QUEUE_SEND_NOW => press_queue_send_now(app, agent),
        CTRL_QUEUE_EDIT | CTRL_HINT_QUEUE_EDIT => press_queue_edit(app, agent),
        CTRL_STATUS_TASKS | CTRL_WATCHING_CUE => press_toggle_tasks(app, agent),
        CTRL_STATUS_CWD => press_open_cwd(app, agent),
        CTRL_STATUS_GOAL => press_toggle_goal(app, agent),
        CTRL_STATUS_CONTEXT => emit(app, Action::ShowContextInfo),
        CTRL_STATUS_CREDITS => emit(app, Action::ShowLimits),
        CTRL_STATUS_PLAN | CTRL_STATUS_PLAN_APPROVAL => emit(app, Action::ShowPlan),
        CTRL_STATUS_DASHBOARD => emit(app, Action::OpenDashboard),
        CTRL_STATUS_OVERLAY_PREV | CTRL_HEADER_PREV => emit(app, Action::DashboardOverlayPrev),
        CTRL_STATUS_OVERLAY_NEXT | CTRL_HEADER_NEXT => emit(app, Action::DashboardOverlayNext),
        CTRL_STATUS_MCP => emit(app, Action::RefreshMcpList),
        CTRL_STATUS_BUS => Vec::new(),
        CTRL_SESSION_DEMOTE => emit(app, Action::DemoteToBackground),
        CTRL_TURN_CANCEL | CTRL_HINT_CANCEL_TURN => emit(app, Action::CancelTurn),
        CTRL_PRIVACY_OPT_IN => emit(app, Action::PrivacyBannerOptIn),
        CTRL_PRIVACY_OPT_OUT => emit(app, Action::PrivacyBannerOptOut),
        CTRL_PRIVACY_TERMS => emit(
            app,
            Action::OpenUrl(crate::views::privacy_banner::PRIVACY_BANNER_TERMS_URL.to_string()),
        ),
        CTRL_PRIVACY_POLICY => emit(
            app,
            Action::OpenUrl(crate::views::privacy_banner::PRIVACY_BANNER_POLICY_URL.to_string()),
        ),
        CTRL_ANNOUNCEMENT_HIDE => emit(app, Action::AnnouncementsHide),
        CTRL_ANNOUNCEMENT_CTA => emit(
            app,
            Action::AnnouncementsOpenCta(
                xai_grok_telemetry::events::AnnouncementCtaSurface::Banner,
            ),
        ),
        CTRL_ANNOUNCEMENT_UPGRADE => emit(
            app,
            Action::AnnouncementsOpenCta(
                xai_grok_telemetry::events::AnnouncementCtaSurface::Header,
            ),
        ),
        CTRL_PLUGIN_DISMISS => press_plugin_dismiss(app, agent),
        CTRL_PLUGIN_CONNECT => press_plugin_connect(app, agent),
        CTRL_FOLLOW_UP_CHIP => press_follow_up_chip(app, agent),
        CTRL_VOICE_TOGGLE => emit(app, Action::VoiceToggle),
        CTRL_HEADER_DASHBOARD => emit(app, Action::OpenDashboard),
        CTRL_HINT_BACK => emit(app, Action::DashboardOverlayExit),
        CTRL_TRANSCRIPT_FOLLOW => emit(app, Action::GotoBottom),
        CTRL_TRANSCRIPT_PREV_RESPONSE => emit(app, Action::PrevResponse),
        CTRL_TRANSCRIPT_SCROLLBAR => emit(app, Action::PageDown),
        CTRL_TRANSCRIPT_TIMELINE => emit(app, Action::PrevTurn),
        CTRL_TRANSCRIPT_COPY => emit(app, Action::CopyBlockContent),
        CTRL_TRANSCRIPT_VIEW => emit(app, Action::OpenBlockViewer),
        CTRL_TRANSCRIPT_LINK => emit(app, Action::OpenNextLink),
        CTRL_BTW_OVERLAY => Vec::new(),
        CTRL_COMPOSER_HISTORY_ROW
        | CTRL_COMPOSER_FILE_SEARCH_ROW
        | CTRL_COMPOSER_SLASH_ROW
        | CTRL_COMPOSER_COMPLETION_ROW => Vec::new(),
        CTRL_COMPOSER_COPY => emit(app, Action::CopyBlockContent),
        CTRL_HINT_PROMPT => emit(app, Action::FocusPrompt),
        CTRL_HINT_TODO_DONE => press_overlay_escape(app, agent, AgentPane::Todo),
        CTRL_HINT_DOCK_NAV | CTRL_HINT_HISTORY_NAV => emit(app, Action::SelectNext),
        CTRL_HINT_DOCK_TAB => emit(app, Action::FocusScrollback),
        CTRL_HINT_QUEUE_COPY | CTRL_HINT_TASKS_COPY => emit(app, Action::CopyBlockContent),
        CTRL_HINT_QUEUE_REORDER => Vec::new(),
        CTRL_HINT_QUEUE_SAVE | CTRL_HINT_QUEUE_CANCEL => Vec::new(),
        CTRL_HINT_HISTORY_PAGE => emit(app, Action::PageDown),
        CTRL_HINT_HISTORY_SELECT => Vec::new(),
        CTRL_HINT_SEND => press_send(app, agent, false),
        CTRL_HINT_SEND_NOW => press_send(app, agent, true),
        CTRL_HINT_NEWLINE | CTRL_HINT_LINES => emit(app, Action::ToggleMultiline),
        CTRL_HINT_ACCEPT_SUGGESTION => Vec::new(),
        CTRL_HINT_MODE => emit(app, Action::CycleMode),
        CTRL_HINT_SEARCH_CANCEL => Vec::new(),
        CTRL_MODAL_EDIT_SAVE | CTRL_MODAL_EDIT_DISCARD | CTRL_MODAL_EDIT_DELETE => Vec::new(),
        CTRL_MODAL_RESET => emit(
            app,
            Action::ConfirmResetSetting {
                choice: crate::views::modal::ResetSettingsResult::Reset,
            },
        ),
        CTRL_MODAL_RESET_CANCEL => emit(
            app,
            Action::ConfirmResetSetting {
                choice: crate::views::modal::ResetSettingsResult::Cancel,
            },
        ),
        CTRL_MODAL_CANCEL_STOP_RUNNING => emit(
            app,
            Action::CancelTurnChoice(crate::views::modal::CancelTurnChoice::StopRunning),
        ),
        CTRL_MODAL_CANCEL_CONTINUE => emit(
            app,
            Action::CancelTurnChoice(crate::views::modal::CancelTurnChoice::ContinueToRun),
        ),
        CTRL_MODAL_CANCEL_ALWAYS_STOP => emit(
            app,
            Action::CancelTurnChoice(crate::views::modal::CancelTurnChoice::AlwaysStop),
        ),
        CTRL_MODAL_CANCEL_ALWAYS_CONTINUE => emit(
            app,
            Action::CancelTurnChoice(crate::views::modal::CancelTurnChoice::AlwaysContinue),
        ),
        _ => Vec::new(),
    }))
}

fn set_global_pause(app: &mut AppView, want_paused: bool) -> Vec<Effect> {
    if look_paused(app) == want_paused {
        return Vec::new();
    }
    emit(app, Action::ToggleGlobalPause)
}

fn set_soft_stop(app: &mut AppView, want_on: bool) -> Vec<Effect> {
    let on = !matches!(look_soft_stop(app), BusSoftStopLook::Off);
    if on == want_on {
        return Vec::new();
    }
    emit(app, Action::ToggleSoftStop)
}

fn press_plan_cta(
    app: &mut AppView,
    agent_id: AgentId,
    cta: crate::views::file_search::line_viewer::SelectedPlanCta,
) -> Vec<Effect> {
    use crate::views::file_search::line_viewer::SelectedPlanCta;
    use crate::views::plan_approval_view::PlanPromptIntent;
    let outcome = app.agents.get_mut(&agent_id).map(|agent| match cta {
        SelectedPlanCta::Revise | SelectedPlanCta::Comment => {
            if let Some(viewer) = agent.line_viewer.as_mut() {
                viewer.plan_mut().selected_cta = Some(cta);
            }
            let intent = if cta == SelectedPlanCta::Revise {
                PlanPromptIntent::Revise
            } else {
                PlanPromptIntent::Comment
            };
            let outcome = agent.focus_plan_prompt(intent);
            // Isolated Preview after exclusive present must refresh
            // last-presented so Isolated Preview `touch revise` is visible
            // on `bus screen`. Isolated Preview leftover `/plan --soft`
            // still does not request exclusive covering extra store.
            if agent.exclusive_covering_is_open()
                || (agent.plan_approval_view.is_some()
                    && agent.docked_soft_plan_identity().is_none()
                    && !agent.isolated_preview_shows_secondary_plan)
            {
                if let Some(sid) = agent.session.session_id.as_ref() {
                    crate::app::bus_listen::request_last_presented_refresh(sid.0.as_ref());
                }
            }
            outcome
        }
        SelectedPlanCta::Exit => {
            agent.leave_parked_isolated_preview();
            agent.plan_approval_view = None;
            InputOutcome::Changed
        }
        _ => InputOutcome::Unchanged,
    });
    match outcome {
        Some(o) => apply_input_outcome(app, o),
        None => Vec::new(),
    }
}

fn press_plan_approve(app: &mut AppView, agent_id: AgentId) -> Vec<Effect> {
    let outcome = app
        .agents
        .get_mut(&agent_id)
        .map(|agent| agent.bus_approve_plan());
    match outcome {
        Some(o) => apply_input_outcome(app, o),
        None => Vec::new(),
    }
}

fn press_tool_permission(app: &mut AppView, approve: bool) -> Vec<Effect> {
    use agent_client_protocol::v1::schema as acp;
    let option_id = match app.active_view {
        ActiveView::Agent(id) => app.agents.get(&id).and_then(|agent| {
            let perm = agent.permission_queue.front()?;
            let want = if approve {
                acp::PermissionOptionKind::AllowOnce
            } else {
                acp::PermissionOptionKind::RejectOnce
            };
            perm.options
                .iter()
                .find(|o| o.kind == want)
                .map(|o| o.option_id.clone())
        }),
        _ => None,
    };
    match option_id {
        Some(option_id) => emit(app, Action::PermissionSelect(option_id)),
        None => Vec::new(),
    }
}

fn press_clear_completed_subagents(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    if let Some(av) = agent_mut(app, agent) {
        av.clear_completed_subagent_rows();
    }
    Vec::new()
}

fn press_overlay_escape(app: &mut AppView, agent: AgentId, pane: AgentPane) -> Vec<Effect> {
    let Some(av) = agent_mut(app, agent) else {
        return Vec::new();
    };
    match pane {
        AgentPane::Tasks => {
            av.tasks.overlay.escape();
            av.tasks.on_state_change();
            if av.active_pane == AgentPane::Tasks {
                av.set_active_pane(AgentPane::Scrollback, false);
            }
        }
        AgentPane::Todo => {
            av.todo.overlay.escape();
            av.todo.on_state_change();
            if av.active_pane == AgentPane::Todo {
                av.set_active_pane(AgentPane::Scrollback, false);
            }
        }
        AgentPane::Queue => {
            av.queue.overlay.escape();
            av.queue.on_state_change();
            if av.active_pane == AgentPane::Queue {
                av.set_active_pane(AgentPane::Scrollback, false);
            }
        }
        _ => {}
    }
    Vec::new()
}

fn press_toggle_tasks(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let Some(av) = agent_mut(app, agent) else {
        return Vec::new();
    };
    av.tasks.overlay.toggle();
    av.tasks.on_state_change();
    if av.tasks.overlay.focused {
        av.set_active_pane(AgentPane::Tasks, false);
    } else if av.active_pane == AgentPane::Tasks {
        av.set_active_pane(AgentPane::Scrollback, false);
    }
    Vec::new()
}

fn press_open_cwd(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    if let Some(av) = agent_mut(app, agent) {
        let cwd = av.session.cwd.clone();
        av.open_path(&cwd);
    }
    Vec::new()
}

fn press_toggle_goal(app: &mut AppView, _agent: AgentId) -> Vec<Effect> {
    emit(app, Action::ToggleGoalDetail)
}

fn press_plugin_dismiss(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    if let Some(av) = agent_mut(app, agent) {
        av.dismiss_matched_plugin();
    }
    Vec::new()
}

fn press_plugin_connect(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    if let Some(av) = agent_mut(app, agent) {
        av.connect_matched_plugin();
    }
    Vec::new()
}

fn press_follow_up_chip(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let Some(text) = agent_view(app, agent).and_then(|av| {
        av.follow_ups
            .as_ref()
            .and_then(|f| f.suggestions.first())
            .cloned()
    }) else {
        return Vec::new();
    };
    emit(app, Action::SubmitFollowUp(text))
}

fn press_send(app: &mut AppView, agent: AgentId, now: bool) -> Vec<Effect> {
    let Some(av) = agent_view(app, agent) else {
        return Vec::new();
    };
    let text = av.prompt.text().to_string();
    if text.is_empty() {
        return Vec::new();
    }
    if now {
        emit(
            app,
            Action::SendPromptNow {
                text,
                images: Vec::new(),
                image_notice: None,
            },
        )
    } else {
        emit(app, Action::SendPrompt(text))
    }
}

fn first_queue_id(app: &AppView, agent: AgentId) -> Option<String> {
    bus_queue_rows(app, agent).into_iter().next().map(|r| r.id)
}

fn press_queue_delete(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let Some(id) = first_queue_id(app, agent) else {
        return Vec::new();
    };
    cancel_row(app, agent, &id).unwrap_or_else(|_| Vec::new())
}

fn press_queue_send_now(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let Some(id) = first_queue_id(app, agent) else {
        return Vec::new();
    };
    send_now_row(app, agent, &id).unwrap_or_else(|_| Vec::new())
}

fn press_queue_edit(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let Some(row) = bus_queue_rows(app, agent).into_iter().next() else {
        return Vec::new();
    };
    if row.source == "shared" {
        emit(app, Action::QueueHoldEditShared { id: row.id })
    } else {
        let Ok(local_id) = row.id.parse::<u64>() else {
            return Vec::new();
        };
        if let Some(av) = agent_mut(app, agent) {
            av.enter_queue_edit(local_id, false, None);
        }
        Vec::new()
    }
}

/// Apply a queue act. Shared rows use the click [`Action`]s. Local rows use
/// the same local mutations the queue pane uses.
pub fn bus_queue_act(
    app: &mut AppView,
    agent: AgentId,
    act: BusQueueAct,
) -> Result<Vec<Effect>, BusControlError> {
    refuse_if_not_armed(app, agent)?;
    refuse_if_act_disabled()?;
    with_agent(app, agent, |app| match act {
        BusQueueAct::Clear => Ok(clear_queue(app, agent)),
        BusQueueAct::Cancel(id) => cancel_row(app, agent, &id),
        BusQueueAct::Edit(id, new_text) => edit_row(app, agent, &id, new_text),
        BusQueueAct::SendNow(id) => send_now_row(app, agent, &id),
        BusQueueAct::Move(id, dest) => move_row(app, agent, &id, dest),
    })
}

fn find_shared<'a>(av: &'a AgentView, id: &str) -> Option<&'a QueueEntryWire> {
    av.shared_queue.iter().find(|e| e.id == id)
}

fn find_local_index(av: &AgentView, id: &str) -> Option<usize> {
    let want: u64 = id.parse().ok()?;
    av.session.pending_prompts.iter().position(|p| p.id == want)
}

fn cancel_row(app: &mut AppView, agent: AgentId, id: &str) -> Result<Vec<Effect>, BusControlError> {
    let Some(av) = agent_view(app, agent) else {
        return Err(BusControlError::QueueChanged);
    };
    if let Some(entry) = find_shared(av, id) {
        let expected_version = entry.version;
        let id = id.to_string();
        if let Some(av) = agent_mut(app, agent) {
            av.shared_queue.retain(|e| e.id != id);
        }
        return Ok(emit(
            app,
            Action::QueueRemoveShared {
                id,
                expected_version,
            },
        ));
    }
    if find_local_index(av, id).is_some() {
        let want: u64 = id.parse().map_err(|_| BusControlError::QueueChanged)?;
        if let Some(av) = agent_mut(app, agent) {
            av.remove_local_queue_row(want);
        }
        return Ok(Vec::new());
    }
    Err(BusControlError::QueueChanged)
}

fn edit_row(
    app: &mut AppView,
    agent: AgentId,
    id: &str,
    new_text: String,
) -> Result<Vec<Effect>, BusControlError> {
    let Some(av) = agent_view(app, agent) else {
        return Err(BusControlError::QueueChanged);
    };
    if find_shared(av, id).is_some() {
        let id = id.to_string();
        let mut effects = emit(app, Action::QueueHoldEditShared { id: id.clone() });
        effects.extend(emit(
            app,
            Action::QueueEditShared {
                id: id.clone(),
                new_text,
            },
        ));
        effects.extend(emit(app, Action::QueueReleaseEditShared { id }));
        return Ok(effects);
    }
    if let Some(idx) = find_local_index(av, id) {
        let Some(local_id) = av.session.pending_prompts.get(idx).map(|p| p.id) else {
            return Err(BusControlError::QueueChanged);
        };
        if let Some(av) = agent_mut(app, agent) {
            if let Some(row) = av
                .session
                .pending_prompts
                .iter_mut()
                .find(|p| p.id == local_id)
            {
                row.text = new_text;
            }
        }
        return Ok(Vec::new());
    }
    Err(BusControlError::QueueChanged)
}

fn send_now_row(
    app: &mut AppView,
    agent: AgentId,
    id: &str,
) -> Result<Vec<Effect>, BusControlError> {
    let Some(av) = agent_view(app, agent) else {
        return Err(BusControlError::QueueChanged);
    };
    if let Some(entry) = find_shared(av, id) {
        let expected_version = entry.version;
        let id = id.to_string();
        return Ok(emit(
            app,
            Action::QueueInterjectShared {
                id,
                expected_version,
                new_text: None,
            },
        ));
    }
    if let Some(idx) = find_local_index(av, id) {
        let Some(local_id) = av.session.pending_prompts.get(idx).map(|p| p.id) else {
            return Err(BusControlError::QueueChanged);
        };
        let Some(av) = agent_mut(app, agent) else {
            return Err(BusControlError::QueueChanged);
        };
        let outcome = av.force_interject_queue_row(local_id);
        return Ok(apply_input_outcome(app, outcome));
    }
    Err(BusControlError::QueueChanged)
}

fn move_row(
    app: &mut AppView,
    agent: AgentId,
    id: &str,
    dest: usize,
) -> Result<Vec<Effect>, BusControlError> {
    let mut rows = bus_queue_rows(app, agent);
    let Some(from) = rows.iter().position(|r| r.id == id) else {
        return Err(BusControlError::QueueChanged);
    };
    if rows.is_empty() {
        return Err(BusControlError::QueueChanged);
    }
    let dest = dest
        .max(1)
        .saturating_sub(1)
        .min(rows.len().saturating_sub(1));
    if from == dest {
        return Ok(Vec::new());
    }
    let row = rows.remove(from);
    let source = row.source;
    rows.insert(dest, row);
    if source == "shared" {
        let ordered_ids: Vec<String> = rows
            .iter()
            .filter(|r| r.source == "shared")
            .map(|r| r.id.clone())
            .collect();
        return Ok(emit(app, Action::QueueReorderShared { ordered_ids }));
    }
    let ordered: Vec<u64> = rows
        .iter()
        .filter(|r| r.source == "local")
        .filter_map(|r| r.id.parse().ok())
        .collect();
    let Some(av) = agent_mut(app, agent) else {
        return Err(BusControlError::QueueChanged);
    };
    let mut rest: Vec<_> = av.session.pending_prompts.drain(..).collect();
    for local_id in ordered {
        if let Some(pos) = rest.iter().position(|p| p.id == local_id) {
            av.session.pending_prompts.push_back(rest.remove(pos));
        }
    }
    for leftover in rest {
        av.session.pending_prompts.push_back(leftover);
    }
    Ok(Vec::new())
}

fn clear_queue(app: &mut AppView, agent: AgentId) -> Vec<Effect> {
    let effects = emit(app, Action::QueueClearShared);
    if let Some(av) = agent_mut(app, agent) {
        av.shared_queue.clear();
        av.session.pending_prompts.clear();
    }
    effects
}
