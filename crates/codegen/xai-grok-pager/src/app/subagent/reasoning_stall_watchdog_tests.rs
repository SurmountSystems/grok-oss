//! Stall watchdog: 10-minute nudge, 15-minute kill, parent gets a finish.
//!
//! Kill is a cancelled or blocked finish for the parent. It is not a second
//! nudge. Trailing idle text after the nudge must not reset the 15-minute kill
//! clock (GitHub issue 293). A later 10-minute interval must not SendInterject
//! again.

use super::*;
use crate::acp::meta::NotificationMeta;
use crate::acp::tracker::TurnActivity;
use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::test_fixtures::{
    make_agent, running_subagent_info, simulate_task_output_wait,
};
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::subagent::{SubagentAttemptInfo, SubagentLifecycleState};
use crate::scrollback::AgentMessageBlock;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    kill_count_named(effects, parent, SUBAGENT)
}

fn kill_count_named(effects: &[Effect], parent: &acp::SessionId, named: &str) -> usize {
    effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::KillSubagent {
                    session_id,
                    subagent_id,
                    ..
                } if session_id == parent && subagent_id == named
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

fn stall_attempt(now: Instant) -> SubagentAttemptInfo {
    SubagentAttemptInfo {
        lifecycle: SubagentLifecycleState::running_legacy_for_test(),
        persona: None,
        role: None,
        model: None,
        context_source: None,
        resumed_from: None,
        capability_mode: None,
        workflow_run_id: None,
        context_normalized: false,
        parent_prompt_id: None,
        parent_session_id: Some(Arc::from("parent-session")),
        depth: Some(2),
        started_at: now,
        last_progress_at: now,
        status: None,
        error: None,
        duration_ms: None,
        tool_calls: None,
        turns: None,
        turn_count: Some(0),
        tool_call_count: Some(0),
        tokens_used: None,
        tokens_past: 0,
        context_window_tokens: None,
        context_usage_pct: None,
        tools_used: Vec::new(),
        error_count: None,
        activity_label: Some("Thinking".into()),
        is_background: false,
        pending_kill: false,
        kill_requested_at: None,
        scrollback_entry_id: None,
        terminal_entry_id: None,
    }
}

fn stall_tick(
    map: &mut ReasoningStallMap,
    now: Instant,
    info: &mut SubagentAttemptInfo,
    output_len: Option<usize>,
    busy_with_work: bool,
) -> Vec<Effect> {
    tick_reasoning_stall(
        map,
        ReasoningStallTick {
            now,
            agent_id: AgentId(0),
            parent_session_id: parent_sid(),
            child_session_id: acp::SessionId::new(CHILD),
            subagent_id: SUBAGENT,
            info,
            non_reasoning_output_len: output_len,
            busy_with_work,
            allow_interject_nudge: true,
        },
    )
}

/// After the 10-minute nudge, a later `tool_call_count` bump is not real
/// progress. It must not restart `last_real_progress_at`. Kill stays at
/// 15 minutes from last **pre-nudge** real progress. No second SendInterject.
#[test]
fn reasoning_stall_after_nudge_a_later_tool_call_does_not_reset_the_kill_clock() {
    let t0 = Instant::now();
    let mut info = stall_attempt(t0);
    let mut map = ReasoningStallMap::default();
    let child = acp::SessionId::new(CHILD);
    let parent = parent_sid();

    let at_start = stall_tick(&mut map, t0, &mut info, Some(0), false);
    assert_eq!(send_interject_count(&at_start, &child), 0);
    assert_eq!(kill_count(&at_start, &parent), 0);

    let t_nudge = t0 + NUDGE_AFTER;
    info.last_progress_at = t_nudge;
    let nudged = stall_tick(&mut map, t_nudge, &mut info, Some(0), false);
    assert_eq!(
        send_interject_count(&nudged, &child),
        1,
        "10-minute nudge stays SendInterject once"
    );
    assert_eq!(kill_count(&nudged, &parent), 0);
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "side map stays nudged after the 10-minute SendInterject"
    );
    let progress_at_nudge = map
        .get(SUBAGENT)
        .map(|entry| entry.last_real_progress_at)
        .expect("stall entry after nudge");

    // T+11: tool_call_count +1. Not real progress after the nudge.
    info.tool_call_count = Some(1);
    info.last_progress_at = t_nudge + Duration::from_secs(60);
    let after_tool = stall_tick(
        &mut map,
        t_nudge + Duration::from_secs(60),
        &mut info,
        Some(0),
        false,
    );
    assert_eq!(
        send_interject_count(&after_tool, &child),
        0,
        "a later tool call after the nudge must not SendInterject again"
    );
    assert_eq!(
        kill_count(&after_tool, &parent),
        0,
        "a later tool call after the nudge must not kill early"
    );
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "a later tool_call_count must not clear nudged"
    );
    assert_eq!(
        map.get(SUBAGENT)
            .map(|entry| entry.last_real_progress_at)
            .expect("stall entry after post-nudge tool call"),
        progress_at_nudge,
        "a later tool_call_count must not restart last_real_progress_at"
    );

    info.activity_label = Some("Thinking".into());
    let t_idle = t_nudge + Duration::from_secs(90);
    info.last_progress_at = t_idle;
    let idle = stall_tick(&mut map, t_idle, &mut info, Some(0), false);
    assert_eq!(
        send_interject_count(&idle, &child),
        0,
        "idle after a post-nudge tool call must not SendInterject again"
    );
    assert_eq!(
        kill_count(&idle, &parent),
        0,
        "idle after a post-nudge tool call must not kill before 15 minutes"
    );
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "idle after a post-nudge tool call must not clear nudged"
    );
    assert_eq!(
        map.get(SUBAGENT)
            .map(|entry| entry.last_real_progress_at)
            .expect("stall entry after post-nudge idle"),
        progress_at_nudge,
        "idle after a post-nudge tool call must not restart last_real_progress_at"
    );

    let t_kill = t0 + KILL_AFTER;
    info.last_progress_at = t_kill;
    let killed = stall_tick(&mut map, t_kill, &mut info, Some(0), false);
    assert_eq!(
        send_interject_count(&killed, &child),
        0,
        "kill must not send another nudge"
    );
    assert_eq!(
        kill_count(&killed, &parent),
        1,
        "kill stays at 15 minutes from last pre-nudge real progress after post-nudge tool then idle, got {killed:?}"
    );
    assert!(
        info.pending_kill,
        "kill stamps pending_kill like dispatch_kill_subagent"
    );
    assert_eq!(info.kill_requested_at, Some(t_kill));
    assert!(
        stall_parent_finish_is_cancelled_or_blocked(map.parent_finish(SUBAGENT)),
        "parent wait-tool finish after kill is cancelled or blocked, got {:?}",
        map.parent_finish(SUBAGENT)
    );
}

/// After the 10-minute nudge, `busy_with_work` must not clear `nudged` and
/// must not restart `last_real_progress_at`. Kill stays at 15 minutes from
/// last **pre-nudge** real progress. A child that has never been nudged
/// still skips nudge/kill while busy (see the never-nudged busy tests).
#[test]
fn reasoning_stall_after_nudge_busy_with_work_does_not_clear_nudged() {
    let t0 = Instant::now();
    let mut info = stall_attempt(t0);
    let mut map = ReasoningStallMap::default();
    let child = acp::SessionId::new(CHILD);
    let parent = parent_sid();

    let at_start = stall_tick(&mut map, t0, &mut info, Some(0), false);
    assert_eq!(send_interject_count(&at_start, &child), 0);
    assert_eq!(kill_count(&at_start, &parent), 0);

    let t_nudge = t0 + NUDGE_AFTER;
    info.last_progress_at = t_nudge;
    let nudged = stall_tick(&mut map, t_nudge, &mut info, Some(0), false);
    assert_eq!(
        send_interject_count(&nudged, &child),
        1,
        "10-minute nudge stays SendInterject once"
    );
    assert_eq!(kill_count(&nudged, &parent), 0);
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "side map stays nudged after the 10-minute SendInterject"
    );
    let progress_at_nudge = map
        .get(SUBAGENT)
        .map(|entry| entry.last_real_progress_at)
        .expect("stall entry after nudge");

    info.activity_label = Some("Running: cargo".into());
    info.last_progress_at = t_nudge + Duration::from_secs(30);
    let after_busy = stall_tick(
        &mut map,
        t_nudge + Duration::from_secs(30),
        &mut info,
        Some(0),
        true,
    );
    assert_eq!(
        send_interject_count(&after_busy, &child),
        0,
        "busy_with_work after the nudge must not SendInterject again"
    );
    assert_eq!(
        kill_count(&after_busy, &parent),
        0,
        "busy_with_work after the nudge must not kill early"
    );
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "busy_with_work after the nudge must not clear nudged"
    );
    assert_eq!(
        map.get(SUBAGENT)
            .map(|entry| entry.last_real_progress_at)
            .expect("stall entry after post-nudge busy_with_work"),
        progress_at_nudge,
        "busy_with_work after the nudge must not restart last_real_progress_at"
    );

    info.activity_label = Some("Thinking".into());
    let after_idle = stall_tick(
        &mut map,
        t_nudge + Duration::from_secs(60),
        &mut info,
        Some(0),
        false,
    );
    assert_eq!(
        send_interject_count(&after_idle, &child),
        0,
        "idle after busy_with_work must not SendInterject again"
    );
    assert_eq!(
        kill_count(&after_idle, &parent),
        0,
        "idle after busy_with_work must not kill early"
    );
    assert!(
        map.get(SUBAGENT).is_some_and(|entry| entry.nudged),
        "busy_with_work true then false must not clear nudged"
    );
    assert_eq!(
        map.get(SUBAGENT)
            .map(|entry| entry.last_real_progress_at)
            .expect("stall entry after post-nudge idle"),
        progress_at_nudge,
        "busy_with_work true then false must not restart last_real_progress_at"
    );

    let t_kill = t0 + KILL_AFTER;
    info.last_progress_at = t_kill;
    let killed = stall_tick(&mut map, t_kill, &mut info, Some(0), false);
    assert_eq!(
        send_interject_count(&killed, &child),
        0,
        "at most one SendInterject; kill is not a second nudge"
    );
    assert_eq!(
        kill_count(&killed, &parent),
        1,
        "kill stays at 15 minutes from last pre-nudge real progress even while busy_with_work, got {killed:?}"
    );
    assert!(
        info.pending_kill,
        "kill stamps pending_kill like dispatch_kill_subagent"
    );
    assert_eq!(info.kill_requested_at, Some(t_kill));
    assert!(
        stall_parent_finish_is_cancelled_or_blocked(map.parent_finish(SUBAGENT)),
        "parent wait-tool finish after kill is cancelled or blocked, got {:?}",
        map.parent_finish(SUBAGENT)
    );
}

/// GitHub #363: live L3 must not get `SendInterject` at 10 minutes; the 15-minute
/// kill still fires. L2 at depth 1 still gets the nudge. An L3 is depth >= 2 or
/// `parent_session_id` pointing at another live child L2.
#[test]
fn reasoning_stall_skips_send_interject_for_live_l3_and_still_kills_at_15m() {
    const L2: &str = "l2-child";
    const L3_DEPTH: &str = "l3-depth";
    const L2_HOST: &str = "l2-host";
    const L3_NESTED: &str = "l3-nested";
    const SA_L2: &str = "sa-l2-child";
    const SA_L3_DEPTH: &str = "sa-l3-depth";
    const SA_L2_HOST: &str = "sa-l2-host";
    const SA_L3_NESTED: &str = "sa-l3-nested";

    with_app_stall_map(|map| {
        map.forget(SA_L2);
        map.forget(SA_L3_DEPTH);
        map.forget(SA_L2_HOST);
        map.forget(SA_L3_NESTED);
    });

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let parent = parent_sid();
    let l2_sid = acp::SessionId::new(L2);
    let l3_depth_sid = acp::SessionId::new(L3_DEPTH);
    let l3_nested_sid = acp::SessionId::new(L3_NESTED);

    {
        let agent = app
            .agents
            .get_mut(&parent_id)
            .expect("test app has agent 0");
        agent.session.session_id = Some(parent.clone());
        agent.session.state = AgentState::TurnRunning;

        let mut l2 = running_subagent_info(L2);
        l2.attempt.depth = Some(1);
        l2.attempt.parent_session_id = Some(Arc::from("parent-session"));
        l2.attempt.activity_label = Some("Thinking".into());
        l2.attempt.turn_count = Some(0);
        l2.attempt.tool_call_count = Some(0);
        agent.subagent_sessions.insert(L2.to_owned(), l2);

        let mut l3_depth = running_subagent_info(L3_DEPTH);
        l3_depth.attempt.depth = Some(2);
        l3_depth.attempt.parent_session_id = Some(Arc::from("parent-session"));
        l3_depth.attempt.activity_label = Some("Thinking".into());
        l3_depth.attempt.turn_count = Some(0);
        l3_depth.attempt.tool_call_count = Some(0);
        agent
            .subagent_sessions
            .insert(L3_DEPTH.to_owned(), l3_depth);

        let mut l2_host = running_subagent_info(L2_HOST);
        l2_host.attempt.depth = Some(1);
        l2_host.attempt.parent_session_id = Some(Arc::from("parent-session"));
        l2_host.attempt.activity_label = Some("Thinking".into());
        l2_host.attempt.turn_count = Some(0);
        l2_host.attempt.tool_call_count = Some(0);
        agent.subagent_sessions.insert(L2_HOST.to_owned(), l2_host);

        let mut l3_nested = running_subagent_info(L3_NESTED);
        l3_nested.attempt.depth = Some(2);
        l3_nested.attempt.parent_session_id = Some(Arc::from(L2_HOST));
        l3_nested.attempt.activity_label = Some("Thinking".into());
        l3_nested.attempt.turn_count = Some(0);
        l3_nested.attempt.tool_call_count = Some(0);
        agent
            .subagent_sessions
            .insert(L3_NESTED.to_owned(), l3_nested);
    }

    let t0 = Instant::now();
    let at_start = app.apply_reasoning_stall(t0);
    assert_eq!(send_interject_count(&at_start, &l2_sid), 0);
    assert_eq!(send_interject_count(&at_start, &l3_depth_sid), 0);
    assert_eq!(send_interject_count(&at_start, &l3_nested_sid), 0);
    assert_eq!(kill_count_named(&at_start, &parent, SA_L3_DEPTH), 0);
    assert_eq!(kill_count_named(&at_start, &parent, SA_L3_NESTED), 0);

    let t_nudge = t0 + NUDGE_AFTER;
    let nudged = app.apply_reasoning_stall(t_nudge);
    assert_eq!(
        send_interject_count(&nudged, &l2_sid),
        1,
        "live L2 at depth 1 still gets SendInterject at 10 minutes, got {nudged:?}"
    );
    assert_eq!(
        send_interject_count(&nudged, &l3_depth_sid),
        0,
        "live L3 at depth 2 must not get SendInterject at 10 minutes, got {nudged:?}"
    );
    assert_eq!(
        send_interject_count(&nudged, &l3_nested_sid),
        0,
        "live L3 whose parent_session_id points to a child L2 must not get SendInterject at 10 minutes, got {nudged:?}"
    );
    assert_eq!(
        send_prompt_count(&nudged),
        0,
        "nudge must not be SendPrompt, got {nudged:?}"
    );

    let t_kill = t0 + KILL_AFTER;
    let killed = app.apply_reasoning_stall(t_kill);
    assert_eq!(
        send_interject_count(&killed, &l3_depth_sid),
        0,
        "15-minute stall must not SendInterject to L3, got {killed:?}"
    );
    assert_eq!(
        send_interject_count(&killed, &l3_nested_sid),
        0,
        "15-minute stall must not SendInterject to nested L3, got {killed:?}"
    );
    assert_eq!(
        kill_count_named(&killed, &parent, SA_L3_DEPTH),
        1,
        "wedged L3 at depth 2 still gets KillSubagent at 15 minutes, got {killed:?}"
    );
    assert_eq!(
        kill_count_named(&killed, &parent, SA_L3_NESTED),
        1,
        "wedged L3 whose parent_session_id points to a child L2 still gets KillSubagent at 15 minutes, got {killed:?}"
    );
}

/// GitHub #66 remaining screenshot: nested specialist stuck `Running: Edit` for
/// tens of minutes while L2 paints Thought with no reply.
///
/// `apply_reasoning_stall` sets `busy_with_work` from L3 `ToolRunning` Edit and
/// from L2 `nested_busy`. Pre-nudge `tick_reasoning_stall` treats that as
/// progress and resets `last_real_progress_at` every tick, so #363's 15-minute
/// L3 `KillSubagent` never fires. Hung nested Edit is not cargo: it must not
/// wedge the tree without recovery.
fn inject_thought_only_l2(view: &mut crate::app::agent_view::AgentView) {
    crate::appearance::cache::set_show_thinking_blocks(true);
    view.session.state = AgentState::TurnRunning;
    view.session.handle_update(
        acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new("planning the nested edit".to_string()),
        ))),
        &NotificationMeta::default(),
        &mut view.scrollback,
    );
}

fn inject_running_edit_l3(view: &mut crate::app::agent_view::AgentView) {
    view.session.state = AgentState::TurnRunning;
    view.session.handle_update(
        acp::SessionUpdate::ToolCall(
            acp::ToolCall::new(
                acp::ToolCallId::new(Arc::from("tc-edit")),
                "Edit dest.rs".to_string(),
            )
            .kind(acp::ToolKind::Edit)
            .status(acp::ToolCallStatus::InProgress),
        ),
        &NotificationMeta::default(),
        &mut view.scrollback,
    );
}

fn l2_paints_thought_without_reply(view: &crate::app::agent_view::AgentView) -> bool {
    let mut thought = false;
    let mut reply = false;
    for i in 0..view.scrollback.len() {
        let Some(entry) = view.scrollback.entry(i) else {
            continue;
        };
        match &entry.block {
            RenderBlock::Thinking(_) => thought = true,
            RenderBlock::AgentMessage(_) => reply = true,
            _ => {}
        }
    }
    thought && !reply
}

/// Nested `Running: Edit` plus L2 Thought cannot hang without recovery.
#[test]
fn nested_edit_plus_l2_thought_does_not_wedge_busy_with_work() {
    const L2: &str = "l2-thought";
    const L3: &str = "l3-edit";
    const SA_L2: &str = "sa-l2-thought";
    const SA_L3: &str = "sa-l3-edit";

    with_app_stall_map(|map| {
        map.forget(SA_L2);
        map.forget(SA_L3);
    });

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let parent = parent_sid();
    let l3_sid = acp::SessionId::new(L3);

    {
        let agent = app
            .agents
            .get_mut(&parent_id)
            .expect("test app has agent 0");
        agent.session.session_id = Some(parent.clone());
        agent.session.state = AgentState::TurnRunning;

        let mut l2 = running_subagent_info(L2);
        l2.subagent_id = Arc::from(SA_L2);
        l2.attempt.depth = Some(1);
        l2.attempt.turn_count = Some(1);
        l2.attempt.tool_call_count = Some(1);
        l2.attempt.activity_label = Some("Thinking".into());
        agent.subagent_sessions.insert(L2.into(), l2);
        let mut l2_view = make_agent();
        inject_thought_only_l2(&mut l2_view);
        assert!(
            l2_paints_thought_without_reply(&l2_view),
            "L2 must paint Thought with no reply"
        );
        agent.insert_test_child(L2.to_owned(), Box::new(l2_view));

        let mut l3 = running_subagent_info(L3);
        l3.subagent_id = Arc::from(SA_L3);
        l3.attempt.depth = Some(2);
        l3.attempt.parent_session_id = Some(Arc::from(L2));
        l3.attempt.turn_count = Some(1);
        l3.attempt.tool_call_count = Some(1);
        l3.attempt.activity_label = Some("Running: Edit dest.rs".into());
        agent.subagent_sessions.insert(L3.into(), l3);
        let mut l3_view = make_agent();
        inject_running_edit_l3(&mut l3_view);
        let activity = l3_view.resolve_turn_activity();
        assert!(
            matches!(
                activity,
                Some(TurnActivity::ToolRunning { ref title, .. }) if title.contains("Edit")
            ),
            "nested specialist must paint Running Edit, got {activity:?}"
        );
        agent.insert_test_child(L3.to_owned(), Box::new(l3_view));
    }

    let t0 = Instant::now();
    let at_start = app.apply_reasoning_stall(t0);
    assert_eq!(
        send_interject_count(&at_start, &l3_sid),
        0,
        "live L3 must not get SendInterject at start, got {at_start:?}"
    );
    assert_eq!(
        kill_count_named(&at_start, &parent, SA_L3),
        0,
        "kill is at 15 minutes, got {at_start:?}"
    );
    assert_eq!(
        send_prompt_count(&at_start),
        0,
        "thought-only L2 plus hung nested Edit must not SendPrompt, got {at_start:?}"
    );

    let t_nudge = t0 + NUDGE_AFTER;
    let nudged = app.apply_reasoning_stall(t_nudge);
    assert_eq!(
        send_interject_count(&nudged, &l3_sid),
        0,
        "live L3 with hung Edit must not get SendInterject at 10 minutes, got {nudged:?}"
    );
    assert_eq!(
        send_prompt_count(&nudged),
        0,
        "nudge must not be SendPrompt, got {nudged:?}"
    );

    let t_kill = t0 + KILL_AFTER;
    let killed = app.apply_reasoning_stall(t_kill);
    assert_eq!(
        send_interject_count(&killed, &l3_sid),
        0,
        "15-minute stall must not SendInterject to live L3, got {killed:?}"
    );
    assert_eq!(
        send_prompt_count(&killed),
        0,
        "kill path must not SendPrompt, got {killed:?}"
    );
    assert_eq!(
        kill_count_named(&killed, &parent, SA_L3),
        1,
        "hung nested Running Edit plus L2 Thought must KillSubagent the L3 at 15 minutes, got {killed:?}"
    );

    let agent = app.agents.get(&parent_id).expect("test app has agent 0");
    let l3_info = agent
        .subagent_sessions
        .get(L3)
        .expect("nested Edit child is registered");
    assert!(
        l3_info.attempt.pending_kill,
        "hung nested Edit must be pending_kill after 15 minutes"
    );
    assert_eq!(l3_info.attempt.kill_requested_at, Some(t_kill));
}

/// Same #66 contract at `tick_reasoning_stall`: `busy_with_work` from a hung
/// nested Edit must not reset the kill clock forever. Live L3 still skips
/// `SendInterject`.
#[test]
fn hung_nested_edit_busy_with_work_still_kills_live_l3_at_fifteen_minutes() {
    let t0 = Instant::now();
    let mut info = stall_attempt(t0);
    info.activity_label = Some("Running: Edit dest.rs".into());
    info.turn_count = Some(1);
    info.tool_call_count = Some(1);
    let mut map = ReasoningStallMap::default();
    let child = acp::SessionId::new(CHILD);
    let parent = parent_sid();

    let tick = |map: &mut ReasoningStallMap,
                now: Instant,
                info: &mut SubagentAttemptInfo|
     -> Vec<Effect> {
        tick_reasoning_stall(
            map,
            ReasoningStallTick {
                now,
                agent_id: AgentId(0),
                parent_session_id: parent.clone(),
                child_session_id: child.clone(),
                subagent_id: SUBAGENT,
                info,
                non_reasoning_output_len: Some(0),
                busy_with_work: true,
                allow_interject_nudge: false,
            },
        )
    };

    let started = tick(&mut map, t0, &mut info);
    assert_eq!(
        send_interject_count(&started, &child),
        0,
        "hung nested Edit must not SendInterject at start, got {started:?}"
    );
    assert_eq!(
        kill_count_named(&started, &parent, SUBAGENT),
        0,
        "kill is at 15 minutes, got {started:?}"
    );

    let nudged = tick(&mut map, t0 + NUDGE_AFTER, &mut info);
    assert_eq!(
        send_interject_count(&nudged, &child),
        0,
        "live L3 with hung Edit must not get SendInterject at 10 minutes, got {nudged:?}"
    );
    assert_eq!(
        kill_count_named(&nudged, &parent, SUBAGENT),
        0,
        "kill is at 15 minutes, got {nudged:?}"
    );

    let killed = tick(&mut map, t0 + KILL_AFTER, &mut info);
    assert_eq!(
        send_interject_count(&killed, &child),
        0,
        "15-minute stall must not SendInterject to live L3, got {killed:?}"
    );
    assert_eq!(
        kill_count_named(&killed, &parent, SUBAGENT),
        1,
        "hung nested Edit busy_with_work must still KillSubagent at 15 minutes, got {killed:?}"
    );
    assert!(info.pending_kill);
    assert_eq!(info.kill_requested_at, Some(t0 + KILL_AFTER));
}
