//! F2: every painted/clickable control from the bus-controls audit must have a bus id.
//!
//! Catalog ids come from `/home/hunter/.agents/reports/l3-f2-bus-controls-audit.md`.
//! `bus_visible_controls` must return each id (or the test lists the GAP).

use std::collections::HashSet;

use crate::app::app_view::tests::test_app_with_agent;
use crate::app::bus_controls::bus_visible_controls;

/// Unique recommended ids from the F2 audit (duplicate paint/click rows collapsed).
const EXPECTED_BUS_CONTROL_IDS: &[&str] = &[
    "session_board.row",
    "tasks.clear",
    "tasks.kill",
    "tasks.view",
    "tasks.row",
    "tasks.close",
    "dock.clear",
    "dock.specialist",
    "dock.stop",
    "dock.item",
    "todo.clear_done",
    "todo.close",
    "queue.close",
    "queue.delete",
    "queue.send_now",
    "queue.edit",
    "status.tasks",
    "status.cwd",
    "status.goal",
    "status.context",
    "status.credits",
    "status.plan",
    "status.plan_approval",
    "status.dashboard",
    "status.overlay_prev",
    "status.overlay_next",
    "status.mcp",
    "status.bus",
    "session.demote",
    "pause.on",
    "pause.off",
    "turn.cancel",
    "privacy.opt_in",
    "privacy.opt_out",
    "privacy.terms",
    "privacy.policy",
    "watching.cue",
    "announcement.hide",
    "announcement.cta",
    "announcement.upgrade",
    "plugin.dismiss",
    "plugin.connect",
    "follow_up.chip",
    "voice.toggle",
    "header.dashboard",
    "header.prev",
    "header.next",
    "transcript.follow",
    "transcript.prev_response",
    "transcript.scrollbar",
    "transcript.timeline",
    "transcript.copy",
    "transcript.view",
    "transcript.link",
    "btw.overlay",
    "composer.history_row",
    "composer.file_search_row",
    "composer.slash_row",
    "composer.completion_row",
    "composer.copy",
    "hint.prompt",
    "hint.todo_done",
    "hint.dock_nav",
    "hint.dock_kill",
    "hint.dock_tab",
    "hint.queue_copy",
    "hint.queue_delete",
    "hint.queue_edit",
    "hint.queue_reorder",
    "hint.queue_save",
    "hint.queue_cancel",
    "hint.history_nav",
    "hint.history_page",
    "hint.history_select",
    "hint.send",
    "hint.send_now",
    "hint.newline",
    "hint.lines",
    "hint.accept_suggestion",
    "hint.mode",
    "hint.tasks_view",
    "hint.tasks_copy",
    "hint.search_cancel",
    "hint.back",
    "hint.open",
    "hint.cancel_turn",
    "plan.approve",
    "plan.comment",
    "plan.revise",
    "plan.exit",
    "modal.edit_save",
    "modal.edit_discard",
    "modal.edit_delete",
    "modal.reset",
    "modal.reset_cancel",
    "modal.cancel_stop_running",
    "modal.cancel_continue",
    "modal.cancel_always_stop",
    "modal.cancel_always_continue",
];

#[test]
fn every_visible_control_has_a_bus_control_id() {
    let app = test_app_with_agent();
    let agent = app
        .active_agent()
        .expect("test_app_with_agent leaves an agent")
        .session
        .id;
    let visible: HashSet<String> = bus_visible_controls(&app, agent)
        .into_iter()
        .map(|c| c.id)
        .collect();
    let missing: Vec<&str> = EXPECTED_BUS_CONTROL_IDS
        .iter()
        .copied()
        .filter(|id| !visible.contains(*id))
        .collect();
    assert!(
        missing.is_empty(),
        "GAP: these visible controls have no bus id in bus_visible_controls: {missing:?}. \
         returned {visible:?}. expected {EXPECTED_BUS_CONTROL_IDS:?}"
    );
}
