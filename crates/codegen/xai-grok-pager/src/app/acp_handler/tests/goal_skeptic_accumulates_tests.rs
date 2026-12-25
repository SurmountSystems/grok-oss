//! Operator 2026-12-05 screenshot contract: Goal already Done, live
//! `goal achievement skeptic` rows (and `goal summarizer` on the same spawn
//! or stop path) must not stay painted Responding with a running timer.

use super::*;
use crate::app::agent::AgentId;
use crate::theme::Theme;
use crate::views::agent_status::goal_status_line;
use std::time::{Duration, Instant};
use xai_grok_shell::extensions::notification::SessionUpdate as XaiSessionUpdate;

const SKEPTIC: &str = "goal achievement skeptic";
const SUMMARIZER: &str = "goal summarizer";

fn spawn_named(parent: &str, child: &str, description: &str) -> XaiSessionUpdate {
    let mut update = test_subagent_spawned(parent, child);
    match &mut update {
        XaiSessionUpdate::SubagentSpawned { description: d, .. } => {
            *d = description.to_string();
        }
        _ => unreachable!("test_subagent_spawned is SubagentSpawned"),
    }
    update
}

fn goal_chip_text(goal: &crate::app::agent::GoalDisplayState) -> String {
    let line = goal_status_line(goal, &Theme::current(), false, 0, None, 0);
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

fn live_named<'a>(
    agent: &'a crate::app::agent_view::AgentView,
    description: &str,
) -> Vec<&'a crate::app::subagent::SubagentInfo> {
    agent
        .subagent_sessions
        .values()
        .filter(|info| info.is_running() && info.description.as_ref() == description)
        .collect()
}

fn paint_live_goal_role(
    app: &mut crate::app::app_view::AppView,
    parent: &str,
    child: &str,
    description: &str,
    age: Duration,
) {
    let _ = handle(
        make_ext_session_notification(parent, spawn_named(parent, child, description)),
        app,
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let info = agent
            .subagent_sessions
            .get_mut(child)
            .unwrap_or_else(|| panic!("spawned {description} row {child}"));
        info.attempt.activity_label = Some("Responding".into());
        info.attempt.started_at = Instant::now() - age;
    }
}

/// The Goal harness left on a long time fails to end and evaluate goal
/// achievement skeptics and accumulates them. Screenshot 2026-12-05: header
/// `[Goal: Done]`, four live `goal achievement skeptic` rows at 8h45m, 6h37m,
/// 6h34m, 6h34m, plus a live `goal summarizer` at 6h29m. Those rows must not
/// stay painted live after Goal status is Done. Product GoalStatus::Complete
/// is the Done chip. A skeptic that has finished evaluating must stop, not
/// remain Responding with a running timer. The same class includes
/// `goal summarizer` because it shares that spawn or stop path.
#[test]
fn goal_done_stops_live_goal_achievement_skeptics() {
    let mut app = make_app_with_agent("sess-A");
    paint_live_goal_role(
        &mut app,
        "sess-A",
        "skeptic-8h45m",
        SKEPTIC,
        Duration::from_secs(8 * 3600 + 45 * 60),
    );
    paint_live_goal_role(
        &mut app,
        "sess-A",
        "skeptic-6h37m",
        SKEPTIC,
        Duration::from_secs(6 * 3600 + 37 * 60),
    );
    paint_live_goal_role(
        &mut app,
        "sess-A",
        "skeptic-6h34m-a",
        SKEPTIC,
        Duration::from_secs(6 * 3600 + 34 * 60),
    );
    paint_live_goal_role(
        &mut app,
        "sess-A",
        "skeptic-6h34m-b",
        SKEPTIC,
        Duration::from_secs(6 * 3600 + 34 * 60),
    );
    paint_live_goal_role(
        &mut app,
        "sess-A",
        "summarizer-6h29m",
        SUMMARIZER,
        Duration::from_secs(6 * 3600 + 29 * 60),
    );

    {
        let agent = test_agent(&app, AgentId(0));
        assert_eq!(
            live_named(agent, SKEPTIC).len(),
            4,
            "precondition: screenshot accumulation of more than one live skeptic row"
        );
        assert_eq!(
            live_named(agent, SUMMARIZER).len(),
            1,
            "precondition: live goal summarizer row"
        );
        let dock_skeptics = agent
            .dock_subagent_rows()
            .into_iter()
            .filter(|(_, _, row)| row.spinning && row.description == SKEPTIC)
            .count();
        assert_eq!(
            dock_skeptics, 4,
            "precondition: dock Subagents list paints each live skeptic; running rows are not collapsed when descriptions match"
        );
    }

    send_goal_update(
        &mut app,
        "g-done",
        "complete",
        8 * 3600 * 1000 + 45 * 60 * 1000,
    );

    let agent = test_agent(&app, AgentId(0));
    let goal = agent
        .goal_state
        .as_ref()
        .expect("Goal Done chip needs a complete goal");
    let chip = goal_chip_text(goal);
    assert!(
        chip.contains("[Goal: Done]"),
        "Goal status Done is the [Goal: Done] chip, got {chip:?}"
    );
    assert_eq!(
        live_named(agent, SKEPTIC).len(),
        0,
        "when Goal is Done, live goal achievement skeptic nested rows must be stopped"
    );
    assert_eq!(
        live_named(agent, SUMMARIZER).len(),
        0,
        "when Goal is Done, a live goal summarizer on the same stop path must be stopped"
    );
    let live_dock: Vec<String> = agent
        .dock_subagent_rows()
        .into_iter()
        .filter(|(_, _, row)| row.spinning)
        .map(|(_, _, row)| row.description)
        .collect();
    assert!(
        !live_dock.iter().any(|d| d == SKEPTIC || d == SUMMARIZER),
        "Goal Done must not leave skeptic or summarizer rows painted live on the Subagents list, got {live_dock:?}"
    );

    for child in [
        "skeptic-8h45m",
        "skeptic-6h37m",
        "skeptic-6h34m-a",
        "skeptic-6h34m-b",
        "summarizer-6h29m",
    ] {
        let info = agent
            .subagent_sessions
            .get(child)
            .unwrap_or_else(|| panic!("row {child} must remain in the registry after stop"));
        assert!(
            !info.is_running(),
            "{child} must not remain painted live after [Goal: Done]"
        );
        assert!(
            info.is_finished() || info.finished || info.has_terminal_host_status(),
            "{child} must stop, got finished={} host_finished={} terminal={}",
            info.is_finished(),
            info.finished,
            info.has_terminal_host_status()
        );
        assert_ne!(
            info.attempt.activity_label.as_deref(),
            Some("Responding"),
            "{child} must not remain Responding with a running timer"
        );
        let frozen = info.display_elapsed();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            info.display_elapsed(),
            frozen,
            "{child} timer must stop after Goal is Done"
        );
    }
}

/// Production starts `goal summarizer` after Complete is already on the wire.
/// Screenshot 2026-12-05: that row stayed live at 6h29m under `[Goal: Done]`.
/// A later SubagentSpawned must take the same host-exit stop.
#[test]
fn goal_done_does_not_leave_live_goal_summarizer_started_after_complete() {
    let mut app = make_app_with_agent("sess-A");
    send_goal_update(
        &mut app,
        "g-done",
        "complete",
        6 * 3600 * 1000 + 29 * 60 * 1000,
    );
    let chip = {
        let agent = test_agent(&app, AgentId(0));
        let goal = agent
            .goal_state
            .as_ref()
            .expect("Goal Done chip needs a complete goal");
        goal_chip_text(goal)
    };
    assert!(
        chip.contains("[Goal: Done]"),
        "Goal status Done is the [Goal: Done] chip, got {chip:?}"
    );

    let _ = handle(
        make_ext_session_notification(
            "sess-A",
            spawn_named("sess-A", "summarizer-6h29m", SUMMARIZER),
        ),
        &mut app,
    );

    let agent = test_agent(&app, AgentId(0));
    assert_eq!(
        live_named(agent, SUMMARIZER).len(),
        0,
        "a goal summarizer started after [Goal: Done] must not remain a live Subagents row"
    );
    let live_dock: Vec<String> = agent
        .dock_subagent_rows()
        .into_iter()
        .filter(|(_, _, row)| row.spinning)
        .map(|(_, _, row)| row.description)
        .collect();
    assert!(
        !live_dock.iter().any(|d| d == SUMMARIZER),
        "Goal Done must not leave a post-Complete goal summarizer painted live on the Subagents list, got {live_dock:?}"
    );
    let info = agent
        .subagent_sessions
        .get("summarizer-6h29m")
        .expect("post-Complete summarizer row remains in the registry after stop");
    assert!(
        !info.is_running(),
        "goal summarizer must not remain painted live after [Goal: Done]"
    );
    assert_ne!(
        info.attempt.activity_label.as_deref(),
        Some("Responding"),
        "goal summarizer must not remain Responding with a running timer"
    );
}
