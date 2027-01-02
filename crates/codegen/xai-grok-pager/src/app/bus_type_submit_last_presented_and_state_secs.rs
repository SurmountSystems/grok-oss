//! HB-14: generic `bus type --stdin --submit` refreshes last-presented from
//! Welcome, and `bus look` `state_secs` ticks in the current look state.
//! Isolated Preview leftover stays leftover. Not exclusive `/plan`.
//! Do not reverse GitHub #379 / #381.

use super::{
    BindRequest, LISTENERS, SessionLayer, bind_session_socket, last_presented_store_blocked,
    look_state_from_agent, publish_last_presented_from_app, unbind_live_session,
};
use crate::acp::tracker::TurnActivity;
use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::ActivePane;
use crate::app::agent_view::AgentView;
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::tests::test_app;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::dispatch::maybe_create_home_session;
use crate::app::subagent::{SubagentAttemptInfo, SubagentInfo, SubagentLifecycleState};
use agent_client_protocol::v1::schema as acp;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use serial_test::serial;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use xai_grok_shell::session_bus::act_inbox::{self, PendingAct};
use xai_grok_shell::session_bus::listen::{send_screen, set_session_connected_client};

/// Ordinary prompt. Not exclusive `/plan`. Isolated Preview leftover stays leftover.
const NON_PLAN_PROMPT: &str = "update the auth gate please";

fn instant_ago(secs: u64) -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(secs))
        .expect("instant")
}

fn elapsed_near(actual: u64, started: Instant) {
    let expected = started.elapsed().as_secs();
    assert!(
        actual.abs_diff(expected) <= 2,
        "state_secs {actual} is not within 2s of {expected}"
    );
}

fn short_temp(expect: &'static str) -> TempDir {
    tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect(expect)
}

fn unique_session_id(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "e{:.6}-{}-{:x}",
        tag,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

struct EnvGuard {
    key: &'static str,
    previous: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let previous = std::env::var(key).ok();
        // SAFETY: tests that set this key take serial(eyes_live_grok_home).
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: same exclusive serial as set.
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

struct WelcomeArmed {
    app: AppView,
    session_id: String,
    agent_id: AgentId,
    xdg: TempDir,
    _home: TempDir,
    _g_home: EnvGuard,
    _g_xdg: EnvGuard,
}

impl Drop for WelcomeArmed {
    fn drop(&mut self) {
        unbind_live_session(&self.session_id);
    }
}

fn stamp_home_session_id(app: &mut AppView, session_id: &str) -> AgentId {
    let id = app
        .home_session_agent
        .expect("maybe_create_home_session must leave a hidden home session");
    let agent = app.agents.get_mut(&id).expect("hidden home agent");
    agent.session.session_id = Some(acp::SessionId::new(session_id));
    agent.active_pane = ActivePane::Prompt;
    id
}

fn welcome_armed(tag: &str) -> WelcomeArmed {
    let xdg = short_temp("xdg temp");
    let home = short_temp("grok home");
    let g_home = EnvGuard::set("GROK_HOME", home.path());
    let g_xdg = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let session_id = unique_session_id(tag);
    let listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: &session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1 bus socket");
    set_session_connected_client(&session_id, "e2e").expect("LiveMeta connected_client");
    LISTENERS.with(|cell| {
        cell.borrow_mut().insert(session_id.clone(), listener);
    });
    let mut app = test_app();
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "test_app starts on Welcome landing"
    );
    maybe_create_home_session(&mut app);
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "maybe_create_home_session must not reveal the home session, got {:?}",
        app.active_view
    );
    assert_eq!(app.agents.len(), 1, "hidden home session");
    let agent_id = stamp_home_session_id(&mut app, &session_id);
    app.agents
        .get_mut(&agent_id)
        .expect("hidden home")
        .bus_arm
        .connect(&session_id, "e2e", true)
        .expect("arm chip");
    WelcomeArmed {
        app,
        session_id,
        agent_id,
        xdg,
        _home: home,
        _g_home: g_home,
        _g_xdg: g_xdg,
    }
}

fn enqueue_type(session_id: &str, text: &str) {
    act_inbox::enqueue(
        session_id,
        PendingAct {
            method: "type".into(),
            text: text.into(),
            client: "e2e".into(),
            origin_id: format!("{session_id}-type"),
        },
    );
}

fn enqueue_enter(session_id: &str) {
    act_inbox::enqueue(
        session_id,
        PendingAct {
            method: "key".into(),
            text: "Enter".into(),
            client: "e2e".into(),
            origin_id: format!("{session_id}-key"),
        },
    );
}

fn idle_agent(session_id: &str) -> AgentView {
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(session_id));
    agent
}

fn thinking_agent(session_id: &str) -> AgentView {
    let mut agent = idle_agent(session_id);
    agent.session.state = AgentState::TurnRunning;
    agent
}

fn tool_agent(session_id: &str, title: &str) -> AgentView {
    let mut agent = thinking_agent(session_id);
    agent
        .session
        .set_compaction_activity(Some(TurnActivity::ToolRunning {
            title: title.to_string(),
            description: None,
        }));
    agent
}

fn nested_info(
    child: &str,
    parent: Option<&str>,
    depth: Option<u32>,
    started_at: Instant,
) -> SubagentInfo {
    SubagentInfo {
        subagent_id: Arc::from(format!("sa-{child}")),
        child_session_id: Arc::from(child),
        description: Arc::from(child),
        subagent_type: Arc::from("general-purpose"),
        finished: false,
        status: None,
        from_occupancy_restore: false,
        attempt: SubagentAttemptInfo {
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
            parent_session_id: parent.map(Arc::from),
            depth,
            tokens_past: 0,
            started_at,
            last_progress_at: started_at,
            status: None,
            error: None,
            duration_ms: None,
            tool_calls: None,
            turns: None,
            turn_count: None,
            tool_call_count: None,
            tokens_used: None,
            context_window_tokens: None,
            context_usage_pct: None,
            tools_used: Vec::new(),
            error_count: None,
            activity_label: None,
            is_background: false,
            pending_kill: false,
            kill_requested_at: None,
            scrollback_entry_id: None,
            terminal_entry_id: None,
        },
        completed_attempt_tokens: 0,
        sealed_attempt_tokens: Default::default(),
        prompt: None,
        child_cwd: None,
        worktree_path: None,
        transcript: Default::default(),
    }
}

fn attach(parent: &mut AgentView, info: SubagentInfo, child: AgentView) {
    let id = info.child_session_id.to_string();
    parent.subagent_sessions.insert(id.clone(), info);
    parent.insert_test_child(id, Box::new(child));
}

fn inject_clocks(agent: &mut AgentView, elapsed_secs: u64) -> Instant {
    let started = instant_ago(elapsed_secs);
    agent.turn_started_at = Some(started);
    agent.activity_started_at = Some(started);
    started
}

fn assert_state_secs_advances(agent: &mut AgentView, state: &str, elapsed: &[u64]) {
    let mut prev_secs = 0_u64;
    for &secs in elapsed {
        let started = inject_clocks(agent, secs);
        let look = look_state_from_agent(agent);
        assert_eq!(
            look.state, state,
            "look must stay {state} at injected {secs}s"
        );
        if secs > 0 {
            assert!(
                look.state_secs > 0,
                "state_secs must not stay 0 mid-turn in {state} after {secs}s; got {}",
                look.state_secs
            );
            assert!(
                look.state_secs >= prev_secs,
                "state_secs must not rewind in {state}; prev {prev_secs} now {}",
                look.state_secs
            );
        }
        elapsed_near(look.state_secs, started);
        prev_secs = look.state_secs;
    }
    if elapsed.iter().any(|&s| s > 0) {
        assert!(
            prev_secs > 0,
            "state_secs must not report 0 throughout {state} with an injected clock"
        );
    }
}

/// `bus type --stdin --submit` of a non-`/plan` prompt from Welcome (or frozen
/// last_presented) refreshes `bus screen` to the live transcript / thinking
/// frame, not the pre-submit paint. Keep-green: type --stdin --submit /
/// `bus key Enter` (non-`/plan`) refreshes last_presented so `bus screen`
/// shows the cleared composer. Isolated Preview leftover stays leftover.
/// Not exclusive `/plan`. Do not reverse GitHub #379 / #381.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_stdin_submit_non_plan_prompt_refreshes_last_presented_from_welcome() {
    let mut armed = welcome_armed("hb14-welcome");
    assert!(
        matches!(armed.app.active_view, ActiveView::Welcome),
        "must start on Welcome landing, got {:?}",
        armed.app.active_view
    );

    let mut frozen = Buffer::empty(Rect::new(0, 0, 48, 4));
    frozen.set_string(0, 0, "WELCOME_PRE_SUBMIT_PAINT", Style::default());
    frozen.set_string(0, 1, NON_PLAN_PROMPT, Style::default());
    publish_last_presented_from_app(&armed.app, &frozen);
    let before = send_screen(armed.xdg.path(), &armed.session_id)
        .expect("bus screen from Welcome / frozen last-presented");
    let before_rows = before.rows.join("\n");
    assert!(
        before_rows.contains("WELCOME_PRE_SUBMIT_PAINT"),
        "pre-submit bus screen must be the Welcome / frozen paint; got {before_rows:?}"
    );

    enqueue_type(&armed.session_id, NON_PLAN_PROMPT);
    assert!(
        crate::app::bus_adapter::poll(&mut armed.app),
        "first IPC: poll must drain type of {NON_PLAN_PROMPT} only"
    );
    assert!(
        !matches!(armed.app.active_view, ActiveView::Welcome),
        "type from Welcome must reveal the hidden home session, got {:?}",
        armed.app.active_view
    );
    let typed = armed
        .app
        .agents
        .get(&armed.agent_id)
        .expect("home after type")
        .prompt
        .text()
        .to_string();
    assert!(
        typed.contains(NON_PLAN_PROMPT),
        "hidden home composer must hold the non-/plan prompt before Enter; got {typed:?}"
    );

    enqueue_enter(&armed.session_id);
    assert!(
        crate::app::bus_adapter::poll(&mut armed.app),
        "second IPC: poll must drain bus key Enter after type (type --stdin --submit)"
    );
    {
        let agent = armed
            .app
            .agents
            .get_mut(&armed.agent_id)
            .expect("home after Enter");
        if !agent.session.state.is_turn_running() {
            agent.session.state = AgentState::TurnRunning;
        }
        assert!(
            !agent.exclusive_covering_is_open(),
            "generic type --submit is not exclusive /plan; Isolated Preview leftover stays leftover"
        );
        assert!(
            !agent.look_reports_plan_ready(),
            "generic type --submit must not report plan_ready; Isolated Preview leftover stays leftover"
        );
    }
    assert!(
        !last_presented_store_blocked(&armed.app),
        "bus type --stdin --submit of a non-/plan prompt from Welcome must request last_presented refresh so bus screen is not frozen on the pre-submit paint"
    );

    let mut live = Buffer::empty(Rect::new(0, 0, 48, 4));
    live.set_string(0, 0, "LIVE_THINKING_FRAME", Style::default());
    live.set_string(0, 1, NON_PLAN_PROMPT, Style::default());
    live.set_string(0, 2, "CLEARED_COMPOSER", Style::default());
    publish_last_presented_from_app(&armed.app, &live);
    let after = send_screen(armed.xdg.path(), &armed.session_id)
        .expect("bus screen after generic type --submit from Welcome");
    let after_rows = after.rows.join("\n");
    let composer = armed
        .app
        .agents
        .get(&armed.agent_id)
        .expect("home after submit")
        .prompt
        .text()
        .to_string();
    assert!(
        composer.trim().is_empty(),
        "composer must clear after type --submit / key Enter; composer={composer:?} after={after_rows:?}"
    );
    assert!(
        after_rows.contains("LIVE_THINKING_FRAME"),
        "bus screen must refresh to the live transcript / thinking frame, got {after_rows:?}"
    );
    assert!(
        after_rows.contains("CLEARED_COMPOSER"),
        "bus screen must show the cleared composer after type --submit / key Enter, got {after_rows:?}"
    );
    assert!(
        !after_rows.contains("WELCOME_PRE_SUBMIT_PAINT"),
        "bus screen must not stay the Welcome / pre-submit paint, got {after_rows:?}"
    );
}

/// After look enters `thinking` / `children_running` / `tool_running`,
/// `state_secs` increases with elapsed time in the **current** look state.
/// Injected Instant. No 10s wall sleep. Must not stay 0 mid-turn.
#[test]
fn look_state_secs_advances_while_thinking_with_injected_clock() {
    let mut thinking = thinking_agent("hb14-think");
    thinking.activity_started_at = None;
    let thinking_started = instant_ago(7);
    thinking.turn_started_at = Some(thinking_started);
    let look = look_state_from_agent(&thinking);
    assert_eq!(look.state, "thinking");
    assert!(
        look.state_secs > 0,
        "state_secs must not stay 0 while thinking with activity_started_at unset; got {}",
        look.state_secs
    );
    elapsed_near(look.state_secs, thinking_started);

    assert_state_secs_advances(&mut thinking, "thinking", &[0, 8, 21]);

    let mut tool = tool_agent("hb14-tool", "read");
    let tool_started = inject_clocks(&mut tool, 4);
    let tool_look = look_state_from_agent(&tool);
    assert_eq!(tool_look.state, "tool_running");
    assert!(
        tool_look.state_secs > 0,
        "state_secs must not stay 0 while tool_running; got {}",
        tool_look.state_secs
    );
    elapsed_near(tool_look.state_secs, tool_started);
    assert!(
        tool_look.state_secs.abs_diff(21) > 2,
        "state_secs must track current tool_running, not leftover thinking clock; got {}",
        tool_look.state_secs
    );
    assert_state_secs_advances(&mut tool, "tool_running", &[0, 8, 15]);

    let mut children = idle_agent("hb14-children");
    let child_started = inject_clocks(&mut children, 12);
    attach(
        &mut children,
        nested_info("l2-idle", None, Some(1), child_started),
        idle_agent("l2-idle"),
    );
    let children_look = look_state_from_agent(&children);
    assert_eq!(children_look.state, "children_running");
    assert!(
        children_look.state_secs > 0,
        "state_secs must not stay 0 while children_running; got {}",
        children_look.state_secs
    );
    elapsed_near(children_look.state_secs, child_started);
    assert!(
        children_look.state_secs.abs_diff(15) > 2,
        "state_secs must track current children_running, not leftover tool_running clock; got {}",
        children_look.state_secs
    );
    let mut prev_secs = 0_u64;
    for &secs in &[0_u64, 9, 18] {
        let started = instant_ago(secs);
        children.turn_started_at = Some(started);
        children.activity_started_at = Some(started);
        if let Some(info) = children.subagent_sessions.get_mut("l2-idle") {
            info.attempt.started_at = started;
            info.attempt.last_progress_at = started;
        }
        let look = look_state_from_agent(&children);
        assert_eq!(look.state, "children_running");
        if secs > 0 {
            assert!(
                look.state_secs > 0,
                "state_secs must not stay 0 while children_running after {secs}s; got {}",
                look.state_secs
            );
            assert!(
                look.state_secs >= prev_secs,
                "state_secs must not rewind in children_running; prev {prev_secs} now {}",
                look.state_secs
            );
        }
        elapsed_near(look.state_secs, started);
        prev_secs = look.state_secs;
    }
    assert!(
        prev_secs > 0,
        "state_secs must not report 0 throughout children_running with an injected clock"
    );
}
