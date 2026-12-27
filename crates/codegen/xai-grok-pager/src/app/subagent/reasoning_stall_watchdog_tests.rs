//! Stall watchdog: 10-minute nudge, 15-minute kill, parent gets a finish.
//!
//! Kill is a cancelled or blocked finish for the parent. It is not a second
//! nudge. Trailing idle text after the nudge must not reset the 15-minute kill
//! clock (GitHub issue 293). A later 10-minute interval must not SendInterject
//! again.

use super::*;
use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::test_fixtures::{
    make_agent, running_subagent_info, simulate_task_output_wait,
};
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::subagent::SubagentLifecycleState;
use crate::scrollback::AgentMessageBlock;
use std::sync::Arc;

const SUBAGENT: &str = "sa-watchdog-parent-report";
const CHILD: &str = "child-session";
const WAIT_TOOL: &str = "wait-1";
/// Ordinary trailing idle text after the 10-minute nudge. Not a tool call.
const TRAILING_IDLE_LEN: usize = 80;

fn parent_sid() -> acp::SessionId {
    acp::SessionId::new("parent-session")
}

fn send_interject_count(effects: &[Effect], child: &acp::SessionId) -> usize {
    effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::SendInterject { session_id, .. } if session_id == child
            )
        })
        .count()
}

fn send_prompt_count(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|effect| matches!(effect, Effect::SendPrompt { .. }))
        .count()
}

fn kill_count(effects: &[Effect], parent: &acp::SessionId) -> usize {
    effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::KillSubagent {
                    session_id,
                    subagent_id,
                    ..
                } if session_id == parent && subagent_id == SUBAGENT
            )
        })
        .count()
}

fn parent_finish_is_cancelled_or_blocked(status: Option<&str>) -> bool {
    matches!(status, Some("cancelled" | "blocked"))
}

fn push_trailing_idle_text(app: &mut crate::app::app_view::AppView, len: usize) {
    let parent = app
        .agents
        .get_mut(&AgentId(0))
        .expect("test app has agent 0");
    let child = parent
        .subagent_view_mut(CHILD)
        .expect("child view is inserted");
    child
        .scrollback
        .push_block(RenderBlock::AgentMessage(AgentMessageBlock::new(
            "x".repeat(len),
        )));
}

/// The 10-minute `SendInterject` restarts the child turn (`TurnRunning`).
/// That bump is not a tool call and must not reset the kill clock.
fn restart_child_turn_after_nudge(app: &mut crate::app::app_view::AppView) {
    let parent = app
        .agents
        .get_mut(&AgentId(0))
        .expect("test app has agent 0");
    {
        let info = parent
            .subagent_sessions
            .get_mut(CHILD)
            .expect("child registry row");
        info.attempt.turn_count = Some(1);
    }
    let child = parent
        .subagent_view_mut(CHILD)
        .expect("child view is inserted");
    child.session.state = AgentState::TurnRunning;
}

fn wait_tool_status(app: &crate::app::app_view::AppView) -> Option<&str> {
    app.agents
        .get(&AgentId(0))
        .and_then(|agent| agent.session.tracker.wait_tool_finish_status(WAIT_TOOL))
}

/// Kill at 15 minutes reports cancelled or blocked to the parent wait-tool.
/// Trailing idle text after the 10-minute nudge must not reset that kill clock.
/// A later 10-minute interval must not SendInterject or SendPrompt again.
#[test]
fn watchdog_ends_stalled_child_with_report_to_parent() {
    with_app_stall_map(|map| map.forget(SUBAGENT));

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = acp::SessionId::new(CHILD);
    let parent = parent_sid();
    {
        let agent = app
            .agents
            .get_mut(&parent_id)
            .expect("test app has agent 0");
        agent.session.session_id = Some(parent.clone());
        agent.session.state = AgentState::TurnRunning;
        let mut info = running_subagent_info(CHILD);
        info.subagent_id = Arc::from(SUBAGENT);
        info.attempt.activity_label = Some("Thinking".into());
        info.attempt.turn_count = Some(0);
        info.attempt.tool_call_count = Some(0);
        info.attempt.lifecycle = SubagentLifecycleState::running_legacy_for_test();
        agent.subagent_sessions.insert(CHILD.to_owned(), info);
        agent.insert_test_child(CHILD.to_owned(), Box::new(make_agent()));
        simulate_task_output_wait(agent, SUBAGENT);
    }

    let t0 = Instant::now();
    let at_start = app.apply_reasoning_stall(t0);
    assert_eq!(send_interject_count(&at_start, &child_sid), 0);
    assert_eq!(kill_count(&at_start, &parent), 0);
    assert!(
        wait_tool_status(&app).is_none(),
        "parent wait-tool stays open at start, got {:?}",
        wait_tool_status(&app)
    );

    let t_nudge = t0 + NUDGE_AFTER;
    let nudged = app.apply_reasoning_stall(t_nudge);
    assert_eq!(
        send_interject_count(&nudged, &child_sid),
        1,
        "10-minute nudge stays SendInterject once"
    );
    assert_eq!(
        send_prompt_count(&nudged),
        0,
        "nudge must not be SendPrompt; that queues behind a stuck turn"
    );
    assert_eq!(
        kill_count(&nudged, &parent),
        0,
        "kill is at 15 minutes, not at the nudge"
    );
    assert!(
        wait_tool_status(&app).is_none(),
        "nudge must not finish the parent wait-tool, got {:?}",
        wait_tool_status(&app)
    );

    restart_child_turn_after_nudge(&mut app);
    push_trailing_idle_text(&mut app, TRAILING_IDLE_LEN);
    let t_idle = t_nudge + Duration::from_secs(1);
    let idle = app.apply_reasoning_stall(t_idle);
    assert_eq!(
        send_interject_count(&idle, &child_sid),
        0,
        "trailing idle text after the nudge must not send another nudge"
    );
    assert_eq!(send_prompt_count(&idle), 0);
    assert_eq!(
        kill_count(&idle, &parent),
        0,
        "kill stays at 15 minutes, not at trailing idle text"
    );

    push_trailing_idle_text(&mut app, TRAILING_IDLE_LEN + 40);
    let t_kill = t0 + KILL_AFTER;
    let killed = app.apply_reasoning_stall(t_kill);
    assert_eq!(
        send_interject_count(&killed, &child_sid),
        0,
        "15-minute stall must not send another nudge after trailing idle text"
    );
    assert_eq!(send_prompt_count(&killed), 0);
    assert_eq!(
        kill_count(&killed, &parent),
        1,
        "kill must still fire at 15 minutes when the child only writes trailing idle text after the 10-minute nudge, got {killed:?}"
    );
    {
        let info = app
            .agents
            .get(&parent_id)
            .and_then(|agent| agent.subagent_sessions.get(CHILD))
            .expect("child registry row");
        assert!(
            info.attempt.pending_kill,
            "kill stamps pending_kill like dispatch_kill_subagent"
        );
        assert_eq!(info.attempt.kill_requested_at, Some(t_kill));
        assert!(
            info.attempt.status.is_none(),
            "do not stamp attempt.status while the row is still running; that hides a live row on dock /clear, status={:?}",
            info.attempt.status.as_deref()
        );
    }
    let parent_status = wait_tool_status(&app);
    assert!(
        parent_finish_is_cancelled_or_blocked(parent_status),
        "parent wait-tool finish after kill is cancelled or blocked, not another nudge, got {parent_status:?}"
    );
    assert!(
        app.agents.get(&parent_id).is_some_and(|agent| agent
            .session
            .tracker
            .wait_tool_finishes_cancelled_or_blocked()),
        "L1 wait-tool tracker records cancelled or blocked"
    );

    let t_second_interval = t_nudge + NUDGE_AFTER;
    let second_interval = app.apply_reasoning_stall(t_second_interval);
    assert_eq!(
        send_interject_count(&second_interval, &child_sid),
        0,
        "a later 10-minute interval must not send another SendInterject, got {second_interval:?}"
    );
    assert_eq!(
        send_prompt_count(&second_interval),
        0,
        "a second 10-minute tick must not SendPrompt, got {second_interval:?}"
    );
    assert_eq!(
        kill_count(&second_interval, &parent),
        0,
        "the later 10-minute interval must not send another kill after the 15-minute finish, got {second_interval:?}"
    );

    let t_after = t_kill + Duration::from_secs(10 * 60);
    let after = app.apply_reasoning_stall(t_after);
    assert_eq!(
        send_interject_count(&after, &child_sid),
        0,
        "after kill the watchdog must not nudge again"
    );
    assert_eq!(
        kill_count(&after, &parent),
        0,
        "after kill the watchdog must not kill again"
    );
    assert!(
        parent_finish_is_cancelled_or_blocked(wait_tool_status(&app)),
        "cancelled or blocked wait-tool finish stays for the parent after the quiet tick, got {:?}",
        wait_tool_status(&app)
    );
}
