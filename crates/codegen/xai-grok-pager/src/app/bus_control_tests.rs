//! S5 red tests: bus type / key / touch / scroll drive the real TUI.
//!
//! Connect records the client; disconnect clears it. Plan-panel Approve is
//! gated by `allow_plan_approve` (default false).

use crate::app::actions::{Action, Effect, TaskResult};
use crate::app::agent::{AgentCommand, AgentId, AgentState, QueueEntryKind};
use crate::app::agent_view::{ActivePane, PromptMode};
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView, PasteProvenance};
use crate::app::bus_controls::{
    BusControlError, BusQueueAct, bus_press_control, bus_queue_act, bus_queue_rows,
    bus_visible_controls, look_paused, look_queue_count, look_queue_rows, look_soft_stop,
};
use crate::app::bus_origin::InputOrigin;
use crate::app::cli::{BusCommand, Command, PagerArgs};
use crate::app::eyes::SessionUiState;
use crate::scrollback::RenderBlock;
use crate::scrollback::blocks::SessionEvent;
use crate::views::file_search::line_viewer::{LineViewerKind, SelectedPlanCta};
use crate::views::plan_approval_view::SECONDARY_PLAN_DRAFTING_PLACEHOLDER;
use clap::Parser;
use crossterm::event::{Event, KeyCode, KeyModifiers};
use serial_test::serial;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use xai_grok_shell::session_bus::act::{self, ActError, ActRequest};
use xai_grok_shell::session_bus::listen::{
    AcceptedBus, BindRequest, SendActError, SessionLayer, SessionListener, bind_session_socket,
    send_type,
};
use xai_grok_shell::session_bus::look_contract::normalize_look_state;
use xai_grok_shell::session_bus::methods::{LookRequest, look as bus_look};

const CLIENT: &str = "elephant";
const SESSION: &str = "sess-e2e-1";
const TYPED: &str = "hello-from-bus";
/// Blank line, CRLF, tab, trailing space, and a literal two-char backslash-n.
const NEWLINE_TYPED: &str = "line1\n\nline2\r\ncol\tcol\\n trailing ";
/// Composer text for the `/plan` slash live-submit contract. Not `/plan --soft`.
const PLAN_SLASH: &str = "/plan update the auth gate please";
const PLAN_DESC: &str = "update the auth gate please";
/// `/plan --soft` stdin whose first word is `Read` (mints `read-...-<ULID>.md`).
const PLAN_SOFT: &str = "/plan --soft Read the auth module";
const PLAN_SOFT_DESC: &str = "Read the auth module";
/// Local-only slash: `/rebuild` parks `RunRebuild` and must not mint a fake turn.
const REBUILD_SLASH: &str = "/rebuild";
/// Local compact slash: `/compact` starts `CommandRunning { Compact }` and must not mint a fake turn.
const COMPACT_SLASH: &str = "/compact";

/// Short temp root. Bind temp path is `$XDG_RUNTIME_DIR/grok-oss/{id}.sock.{pid}.tmp`.
/// Linux `sockaddr_un.sun_path` is 108 bytes. Pin under `/tmp`.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(_name: &str) -> Self {
        Self(
            tempfile::Builder::new()
                .prefix("e")
                .tempdir_in("/tmp")
                .expect("short temp dir"),
        )
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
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

fn unique_session_id(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("e{tag}-{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn origin_id(session_id: &str, verb: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("{session_id}-{verb}-{}", N.fetch_add(1, Ordering::Relaxed))
}

fn write_bus_config(home: &Path, allow_act: bool) {
    write_bus_config_flags(home, allow_act, false, false);
}

fn write_bus_config_flags(
    home: &Path,
    allow_act: bool,
    allow_approve: bool,
    allow_plan_approve: bool,
) {
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[bus]\nallow_act = {allow_act}\nallow_approve = {allow_approve}\nallow_plan_approve = {allow_plan_approve}\n"
        ),
    )
    .unwrap();
}

fn shared_wire(id: &str, text: &str) -> crate::app::prompt_queue::QueueEntryWire {
    crate::app::prompt_queue::QueueEntryWire {
        id: id.into(),
        version: 1,
        owner: None,
        last_editor: None,
        kind: "prompt".into(),
        text: text.into(),
        combined_texts: None,
        position: 0,
    }
}

fn write_leader_sock(runtime: &Path, session_id: &str) {
    let dir = runtime.join("grok").join("sessions").join(session_id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("leader.sock"), []).unwrap();
}

fn bind_l1(runtime: &Path, _home: &Path, session_id: &str) -> SessionListener {
    write_leader_sock(runtime, session_id);
    let mut listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: runtime,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1");
    listener.set_act_armed(true);
    listener
}

fn act_request<'a>(
    runtime: &'a Path,
    home: &'a Path,
    state: &'a Path,
    session_id: &'a str,
    origin_id: &'a str,
    text: &'a str,
) -> ActRequest<'a> {
    ActRequest {
        xdg_runtime_dir: runtime,
        grok_home: home,
        xdg_state_home: state,
        session_id,
        client: CLIENT,
        origin_id,
        text,
        target_layer: SessionLayer::L1,
    }
}

fn active_agent_id(app: &AppView) -> crate::app::agent::AgentId {
    match app.active_view {
        ActiveView::Agent(id) => id,
        _ => panic!("S5 tests need an agent view"),
    }
}

fn pending_copies(app: &AppView, needle: &str) -> usize {
    app.queued_prompts()
        .iter()
        .filter(|p| p.contains(needle))
        .count()
}

fn session_events(app: &AppView) -> Vec<SessionEvent> {
    let agent = app.active_agent().expect("agent");
    (0..agent.scrollback.len())
        .filter_map(|i| match agent.scrollback.entry(i).map(|e| &e.block) {
            Some(RenderBlock::SessionEvent(ev)) => Some(ev.event.clone()),
            _ => None,
        })
        .collect()
}

/// Pager-side live submit: drain armed a prompt id, in-flight text, prompt ack, and a running turn.
fn live_submit_holds(app: &AppView, needle: &str) -> bool {
    app.agents.values().any(|agent| {
        agent.session.current_prompt_id.is_some()
            && agent.prompt_ack.is_some()
            && agent.session.state.is_turn_running()
            && agent
                .session
                .in_flight_prompt
                .as_ref()
                .is_some_and(|p| p.text.contains(needle))
    })
}

fn assert_bus_enter_submitted_once(app: &AppView, submitted: &str, live_needle: &str) {
    assert!(
        app.composer_text().trim().is_empty(),
        "Enter must leave the composer empty after live submit; composer={:?}",
        app.composer_text()
    );
    let queued = pending_copies(app, submitted);
    assert_eq!(
        queued,
        0,
        "pending_prompts must not hold a duplicate of the submitted text after a successful live submit; queued={:?}",
        app.queued_prompts()
    );
    assert!(
        live_submit_holds(app, live_needle),
        "bus Enter must take the live submit path (in_flight_prompt, prompt_ack, current_prompt_id, turn running) so the shell can handle_prompt; queued={:?} composer={:?}",
        app.queued_prompts(),
        app.composer_text()
    );
    let live = usize::from(live_submit_holds(app, live_needle));
    assert_eq!(
        queued + live,
        1,
        "bus type plus bus key Enter must submit exactly once; queued={:?} live={}",
        app.queued_prompts(),
        live
    );
}

fn arm_app(app: &mut AppView, session_id: &str) {
    arm_named_agent(app, active_agent_id(app), session_id);
}

fn terminal_char_event(ch: char) -> Event {
    Event::Key(crossterm::event::KeyEvent::new(
        KeyCode::Char(ch),
        KeyModifiers::NONE,
    ))
}

fn send_terminal_char(app: &mut AppView, ch: char, at: Instant) {
    let _ = app.handle_input_at_with_paste_provenance(
        &terminal_char_event(ch),
        at,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
}

fn terminal_takeback_event() -> Event {
    Event::Key(crossterm::event::KeyEvent::new(
        KeyCode::Char('b'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ))
}

fn send_terminal_takeback(app: &mut AppView, at: Instant) {
    let _ = app.handle_input_at_with_paste_provenance(
        &terminal_takeback_event(),
        at,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
}

fn bus_is_armed(app: &AppView) -> bool {
    app.agents
        .get(&active_agent_id(app))
        .expect("agent")
        .bus_arm
        .is_armed()
}

fn arm_named_agent(app: &mut AppView, id: AgentId, session_id: &str) {
    let agent = app.agents.get_mut(&id).expect("agent");
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        session_id,
    ));
    agent
        .bus_arm
        .connect(session_id, CLIENT, true)
        .expect("Connect records the client; disconnect clears it");
    agent.active_pane = ActivePane::Prompt;
}

/// Second agent kept out of `active_view` so poll cannot wait for focus.
fn insert_unfocused_agent(app: &mut AppView) -> AgentId {
    let focused = active_agent_id(app);
    let id = AgentId(1);
    let mut agent = crate::test_util::make_agent_view(None, "/tmp");
    agent.session.id = id;
    agent.active_pane = ActivePane::Prompt;
    app.agents.insert(id, agent);
    app.next_agent_id = app.next_agent_id.max(2);
    app.active_view = ActiveView::Agent(focused);
    id
}

fn park_isolated_preview(app: &mut AppView) {
    let id = active_agent_id(app);
    let agent = app.agents.get_mut(&id).expect("agent");
    agent.plan_approval_view =
        Some(crate::app::agent_view::test_fixtures::make_plan_approval_view_state());
    if let Some(view) = agent.plan_approval_view.as_mut() {
        view.plan_content = Some(
            (0..40)
                .map(|i| format!("plan-line-{i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    agent.show_plan_preview();
    let viewer = agent
        .line_viewer
        .as_mut()
        .expect("plan preview opens the line viewer");
    viewer.prepare_layout(80, 24);
}

fn fill_transcript(app: &mut AppView) {
    let id = active_agent_id(app);
    let agent = app.agents.get_mut(&id).expect("agent");
    for n in 0..24 {
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt(format!("transcript-line-{n}")));
    }
    agent.scrollback.scroll_to_entry_top(0);
    agent.scrollback.prepare_layout(80, 24);
}

/// S5: bus type inserts into the real composer without Enter.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_inserts_into_the_real_composer_without_enter() {
    let home = TempDir::new("type-home");
    let runtime = TempDir::new("type-run");
    let state = TempDir::new("type-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("t");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    assert!(
        app.composer_text().is_empty(),
        "fixture composer must start empty"
    );

    let origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin,
        TYPED,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain the type act into the real composer"
    );
    assert!(
        app.composer_text().contains(TYPED),
        "bus type must insert into the real composer without Enter; composer={:?}",
        app.composer_text()
    );
    assert!(
        app.queued_prompts().is_empty(),
        "type must not submit; queued={:?}",
        app.queued_prompts()
    );
}

/// S5: bus key Enter submits the real prompt when armed. Connect records the client; disconnect clears it.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_key_enter_submits_the_real_prompt_when_armed() {
    let home = TempDir::new("key-home");
    let runtime = TempDir::new("key-run");
    let state = TempDir::new("key-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("k");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let id = active_agent_id(&app);
    app.agents
        .get_mut(&id)
        .expect("agent")
        .prompt
        .set_text(TYPED);

    let origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin,
        "Enter",
    ))
    .expect("bus key must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );
    assert_bus_enter_submitted_once(&app, TYPED, TYPED);
}

/// `bus type` then `bus key Enter` must live-submit once. A queued copy after drain is a duplicate.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_then_enter_submits_exactly_once_with_no_queued_duplicate() {
    let home = TempDir::new("type-enter-home");
    let runtime = TempDir::new("type-enter-run");
    let state = TempDir::new("type-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("t");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        TYPED,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain type into the composer"
    );
    assert!(
        app.composer_text().contains(TYPED),
        "bus type must land in the composer before Enter; composer={:?}",
        app.composer_text()
    );

    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );
    assert_bus_enter_submitted_once(&app, TYPED, TYPED);
}

fn live_submit_text(app: &AppView) -> Option<String> {
    app.agents.values().find_map(|agent| {
        agent
            .session
            .in_flight_prompt
            .as_ref()
            .map(|prompt| prompt.text.clone())
    })
}

fn last_user_prompt_text(app: &AppView) -> Option<String> {
    let agent = app.active_agent()?;
    match agent.scrollback.last().map(|entry| &entry.block) {
        Some(RenderBlock::UserPrompt(block)) => Some(block.text.clone()),
        _ => None,
    }
}

fn assert_no_paste_chip(text: &str) {
    assert!(
        !text.contains("[Pasted:"),
        "submitted or composer text must not be the paste-chip placeholder, got {text:?}"
    );
}

/// Stream F: bus type --stdin keeps newlines in the composer; Enter submits those bytes once.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_stdin_keeps_newlines_in_the_composer() {
    let home = TempDir::new("type-nl-home");
    let runtime = TempDir::new("type-nl-run");
    let state = TempDir::new("type-nl-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("tnl");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        NEWLINE_TYPED,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain the type act into the real composer"
    );
    let composer = app.composer_text();
    assert_eq!(
        composer, NEWLINE_TYPED,
        "composer must hold the typed bytes including a blank line, CRLF, a tab, a trailing space, and a literal backslash-n"
    );
    assert_no_paste_chip(&composer);

    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );
    let submitted = live_submit_text(&app).expect("live submit must hold the typed bytes");
    assert_eq!(
        submitted, NEWLINE_TYPED,
        "Enter through the bus must submit the typed bytes once, including trailing space"
    );
    assert_no_paste_chip(&submitted);
    assert_eq!(
        pending_copies(&app, NEWLINE_TYPED),
        0,
        "pending_prompts must not hold a duplicate of the submitted text; queued={:?}",
        app.queued_prompts()
    );
    assert_bus_enter_submitted_once(&app, NEWLINE_TYPED, NEWLINE_TYPED);
}

/// Stream F: interject and queue keep newlines the same way as type --stdin.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_interject_and_queue_keep_newlines() {
    let home = TempDir::new("iq-nl-home");
    let runtime = TempDir::new("iq-nl-run");
    let state = TempDir::new("iq-nl-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("iqnl");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let interject_origin = origin_id(&session_id, "interject");
    act::interject(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &interject_origin,
        NEWLINE_TYPED,
    ))
    .expect("bus interject must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain interject into the real TUI"
    );
    let interjected = last_user_prompt_text(&app).expect("interject paints a user prompt");
    assert_eq!(
        interjected, NEWLINE_TYPED,
        "interject must keep a blank line, CRLF, a tab, a trailing space, and a literal backslash-n"
    );
    assert_no_paste_chip(&interjected);

    let queue_origin = origin_id(&session_id, "queue");
    act::queue(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &queue_origin,
        NEWLINE_TYPED,
    ))
    .expect("bus queue must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain queue into pending_prompts"
    );
    let queued = app.queued_prompts();
    assert!(
        queued.iter().any(|text| text == NEWLINE_TYPED),
        "queue must keep the typed bytes including newlines; queued={queued:?}"
    );
    for text in &queued {
        assert_no_paste_chip(text);
    }
}

/// `/plan ...` plus bus Enter must take the live submit path, not sit queued with prompt ack and no handle_prompt.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_plan_slash_then_enter_takes_live_submit_not_ack_stall_without_handle_prompt() {
    let home = TempDir::new("plan-enter-home");
    let runtime = TempDir::new("plan-enter-run");
    let state = TempDir::new("plan-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("p");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        PLAN_SLASH,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain /plan into the composer"
    );
    assert!(
        app.composer_text().contains(PLAN_SLASH),
        "bus type must land /plan in the composer before Enter; composer={:?}",
        app.composer_text()
    );

    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );

    assert_eq!(
        pending_copies(&app, PLAN_SLASH),
        0,
        "/plan slash Enter must not leave the composer line in pending_prompts; queued={:?}",
        app.queued_prompts()
    );
    let (in_flight, prompt_ack, current_prompt_id, state) = {
        let agent = app.active_agent().expect("agent");
        (
            agent
                .session
                .in_flight_prompt
                .as_ref()
                .map(|p| p.text.clone()),
            agent.prompt_ack.is_some(),
            agent.session.current_prompt_id.clone(),
            format!("{:?}", agent.session.state),
        )
    };
    assert!(
        live_submit_holds(&app, PLAN_DESC) || live_submit_holds(&app, PLAN_SLASH),
        "/plan slash Enter must take the live submit path (same as terminal Enter), not sit on prompt.ack_soft_notice without handle_prompt; queued={:?} composer={:?} in_flight={in_flight:?} prompt_ack={prompt_ack} current_prompt_id={current_prompt_id:?} state={state}",
        app.queued_prompts(),
        app.composer_text(),
    );
    assert_bus_enter_submitted_once(&app, PLAN_SLASH, PLAN_DESC);
}

/// `/rebuild` plus bus Enter must run locally and must not mint a fake model turn.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_rebuild_slash_then_enter_does_not_start_fake_turn() {
    let home = TempDir::new("rebuild-enter-home");
    let runtime = TempDir::new("rebuild-enter-run");
    let state = TempDir::new("rebuild-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("rb");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        REBUILD_SLASH,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain /rebuild into the composer"
    );
    assert!(
        app.composer_text().contains(REBUILD_SLASH),
        "bus type must land /rebuild in the composer before Enter; composer={:?}",
        app.composer_text()
    );

    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );

    let (in_flight, prompt_ack, current_prompt_id, idle) = {
        let agent = app.active_agent().expect("agent");
        (
            agent
                .session
                .in_flight_prompt
                .as_ref()
                .map(|prompt| prompt.text.clone()),
            agent.prompt_ack.is_some(),
            agent.session.current_prompt_id.clone(),
            agent.session.state.is_idle(),
        )
    };
    let dump = format!(
        "pending={:?} queued={:?} in_flight={in_flight:?} prompt_ack={prompt_ack} current_prompt_id={current_prompt_id:?} idle={idle} composer={:?}",
        app.pending_effects,
        app.queued_prompts(),
        app.composer_text()
    );
    assert!(
        app.pending_effects
            .iter()
            .any(|effect| matches!(effect, Effect::RunRebuild { .. })),
        "bus /rebuild Enter must park RunRebuild without applying it; {dump}"
    );
    assert!(
        idle && !prompt_ack && current_prompt_id.is_none(),
        "bus /rebuild Enter must stay idle with no prompt_ack and no current_prompt_id; {dump}"
    );
    assert!(
        in_flight.is_none(),
        "bus /rebuild Enter must not leave an in-flight /rebuild prompt; {dump}"
    );
    assert!(
        !live_submit_holds(&app, REBUILD_SLASH),
        "bus /rebuild Enter must not paint a live submit; {dump}"
    );
    assert_eq!(
        pending_copies(&app, REBUILD_SLASH),
        0,
        "bus /rebuild Enter must not leave /rebuild queued; {dump}"
    );
}

/// `/compact` plus bus Enter must keep CommandRunning Compact, not mint a fake model turn.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_compact_enter_keeps_command_running_compact() {
    let home = TempDir::new("compact-enter-home");
    let runtime = TempDir::new("compact-enter-run");
    let state = TempDir::new("compact-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("cp");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        COMPACT_SLASH,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain /compact into the composer"
    );
    assert!(
        app.composer_text().contains(COMPACT_SLASH),
        "bus type must land /compact in the composer before Enter; composer={:?}",
        app.composer_text()
    );

    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );

    let id = active_agent_id(&app);
    let (in_flight, prompt_ack, current_prompt_id, state, compact_running) = {
        let agent = app.active_agent().expect("agent");
        (
            agent
                .session
                .in_flight_prompt
                .as_ref()
                .map(|prompt| prompt.text.clone()),
            agent.prompt_ack.is_some(),
            agent.session.current_prompt_id.clone(),
            format!("{:?}", agent.session.state),
            matches!(
                agent.session.state,
                AgentState::CommandRunning {
                    command: AgentCommand::Compact,
                    ..
                }
            ),
        )
    };
    let dump = format!(
        "pending={:?} queued={:?} in_flight={in_flight:?} prompt_ack={prompt_ack} current_prompt_id={current_prompt_id:?} state={state} composer={:?}",
        app.pending_effects,
        app.queued_prompts(),
        app.composer_text()
    );
    assert!(
        app.pending_effects
            .iter()
            .any(|effect| matches!(effect, Effect::Compact { .. })),
        "bus /compact Enter must park Effect::Compact; {dump}"
    );
    assert!(
        compact_running && !prompt_ack && current_prompt_id.is_none(),
        "bus /compact Enter must keep CommandRunning Compact with no prompt_ack and no current_prompt_id; {dump}"
    );
    assert!(
        in_flight.is_none(),
        "bus /compact Enter must not leave an in-flight /compact prompt; {dump}"
    );
    assert!(
        !live_submit_holds(&app, COMPACT_SLASH),
        "bus /compact Enter must not paint a live submit; {dump}"
    );
    assert_eq!(
        pending_copies(&app, COMPACT_SLASH),
        0,
        "bus /compact Enter must not leave /compact queued; {dump}"
    );
    assert!(
        session_events(&app)
            .iter()
            .any(|event| matches!(event, SessionEvent::CompactStarted)),
        "bus /compact Enter must start compact; events={:?} {dump}",
        session_events(&app)
    );

    crate::app::dispatch::dispatch(
        Action::TaskComplete(TaskResult::CompactComplete {
            agent_id: id,
            result: Ok(()),
        }),
        &mut app,
    );
    let (after_state, after_idle) = {
        let agent = app.active_agent().expect("agent");
        (
            format!("{:?}", agent.session.state),
            agent.session.state.is_idle(),
        )
    };
    let after_dump = format!(
        "after CompactComplete state={after_state} idle={after_idle} events={:?}",
        session_events(&app)
    );
    assert!(
        after_idle,
        "CompactComplete while CommandRunning Compact must finish the command; {after_dump}"
    );
    assert!(
        session_events(&app)
            .iter()
            .any(|event| matches!(event, SessionEvent::CompactCompleted { .. })),
        "CompactComplete while CommandRunning Compact must paint CompactCompleted; {after_dump}"
    );
}

/// A late CompactComplete during a normal prompt TurnRunning must not end that turn.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_compact_late_completion_does_not_end_normal_turn() {
    let home = TempDir::new("compact-late-home");
    let runtime = TempDir::new("compact-late-run");
    let state = TempDir::new("compact-late-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("cl");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        TYPED,
    ))
    .expect("bus type must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain the prompt into the composer"
    );
    let key_origin = origin_id(&session_id, "key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus key Enter must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain Enter into the real TUI"
    );
    assert!(
        live_submit_holds(&app, TYPED),
        "normal bus Enter must start a live prompt turn; queued={:?} composer={:?} state={:?}",
        app.queued_prompts(),
        app.composer_text(),
        app.active_agent().expect("agent").session.state
    );

    let id = active_agent_id(&app);
    crate::app::dispatch::dispatch(
        Action::TaskComplete(TaskResult::CompactComplete {
            agent_id: id,
            result: Ok(()),
        }),
        &mut app,
    );

    let (turn_running, state) = {
        let agent = app.active_agent().expect("agent");
        (
            agent.session.state.is_turn_running(),
            format!("{:?}", agent.session.state),
        )
    };
    let dump = format!(
        "state={state} events={:?} live={}",
        session_events(&app),
        live_submit_holds(&app, TYPED)
    );
    assert!(
        turn_running,
        "CompactComplete during a normal TurnRunning must leave that turn running; {dump}"
    );
    assert!(
        live_submit_holds(&app, TYPED),
        "CompactComplete during a normal TurnRunning must not drop the live submit; {dump}"
    );
    assert!(
        session_events(&app)
            .iter()
            .all(|event| !matches!(event, SessionEvent::CompactCompleted { .. })),
        "CompactComplete during a normal TurnRunning must not paint CompactCompleted; {dump}"
    );
}

/// S5: bus touch Revise / Comment / Exit drive the real plan panel.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_touch_revise_comment_exit_drive_the_real_plan_panel() {
    for label in ["revise", "comment", "exit"] {
        let home = TempDir::new(&format!("touch-{label}-home"));
        let runtime = TempDir::new(&format!("touch-{label}-run"));
        let state = TempDir::new(&format!("touch-{label}-state"));
        let _g1 = EnvGuard::set("GROK_HOME", &home);
        let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
        let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
        write_bus_config(&home, true);
        let session_id = unique_session_id("r");
        let _listener = bind_l1(&runtime, &home, &session_id);

        let mut app = test_app_with_agent();
        arm_app(&mut app, &session_id);
        park_isolated_preview(&mut app);

        let origin = origin_id(&session_id, label);
        act::touch(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            label,
        ))
        .expect("bus touch revise/comment/exit must be accepted");
        assert!(
            crate::app::bus_adapter::poll(&mut app),
            "poll must drain bus touch {label} into the real plan panel"
        );

        let agent = app.active_agent().expect("agent");
        match label {
            "revise" => {
                assert!(
                    agent.plan_approval_view.is_some(),
                    "Revise must keep Isolated Preview open"
                );
                assert_eq!(
                    agent.selected_plan_cta(),
                    Some(SelectedPlanCta::Revise),
                    "bus touch Revise must select Revise on the real plan panel"
                );
            }
            "comment" => {
                assert!(
                    agent.plan_approval_view.is_some(),
                    "Comment must keep Isolated Preview open"
                );
                assert_eq!(
                    agent.selected_plan_cta(),
                    Some(SelectedPlanCta::Comment),
                    "bus touch Comment must select Comment on the real plan panel"
                );
            }
            "exit" => {
                assert!(
                    agent.plan_approval_view.is_none(),
                    "bus touch Exit must leave Isolated Preview"
                );
                assert!(!agent.plan_decision_resolved, "Exit is not plan Approve");
            }
            _ => unreachable!(),
        }
    }
}

/// Eyes clap rejects `approve`. Bus clap accepts `approve`. Runtime flag-false
/// is `PlanApproveHasNoBusPath`.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_touch_approve_is_rejected_and_plan_approve_has_no_bus_path() {
    let clap_err = PagerArgs::try_parse_from(["grok-oss", "eyes", "touch", "approve"]);
    assert!(clap_err.is_err(), "eyes touch approve must not parse");
    let bus_clap = PagerArgs::try_parse_from([
        "grok-oss", "bus", "touch", "sess", "approve", "--client", "e2e",
    ]);
    let bus = bus_clap.expect("bus touch approve must parse");
    match bus.command.and_then(Command::into_bus_args) {
        Some(args) => match args.command {
            BusCommand::Touch { label, .. } => assert_eq!(label, "approve"),
            other => panic!("expected Bus Touch, got {other:?}"),
        },
        other => panic!("expected Bus, got {other:?}"),
    }

    let home = TempDir::new("approve-home");
    let runtime = TempDir::new("approve-run");
    let state = TempDir::new("approve-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    std::fs::write(
        home.join("config.toml"),
        "[bus]\nallow_act = true\nallow_approve = false\nallow_plan_approve = false\n",
    )
    .unwrap();
    let session_id = unique_session_id("a");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    park_isolated_preview(&mut app);

    let origin = origin_id(&session_id, "approve");
    let err = act::touch(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin,
        "approve",
    ))
    .expect_err("bus touch Approve with allow_plan_approve false must fail");
    assert!(
        matches!(err, ActError::PlanApproveHasNoBusPath),
        "flag-false touch approve must be PlanApproveHasNoBusPath, got {err:?}"
    );
    assert!(
        !crate::app::bus_adapter::poll(&mut app),
        "poll must not apply plan Approve"
    );
    let agent = app.active_agent().expect("agent");
    assert!(
        !agent.plan_decision_resolved,
        "flag-false touch approve must not resolve the plan"
    );
    assert!(
        agent.plan_approval_view.is_some(),
        "rejected Approve must leave Isolated Preview parked"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_touch_approve_approves_parked_plan_when_allow_plan_approve_is_true() {
    let home = TempDir::new("approve-on-home");
    let runtime = TempDir::new("approve-on-run");
    let state = TempDir::new("approve-on-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    std::fs::write(
        home.join("config.toml"),
        "[bus]\nallow_act = true\nallow_approve = true\nallow_plan_approve = true\n",
    )
    .unwrap();
    let session_id = unique_session_id("approve-on");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    park_isolated_preview(&mut app);
    let id = active_agent_id(&app);
    app.agents.get_mut(&id).expect("agent").plan_approval_view = None;
    assert!(
        app.agents.get(&id).expect("agent").is_plan_viewer(),
        "fixture is Isolated Preview without a live waiter, like /view-plan"
    );

    act::touch(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin_id(&session_id, "approve-on"),
        "approve",
    ))
    .expect("allow_plan_approve true must accept bus touch approve");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "touch approve must drain"
    );
    let agent = app.agents.get(&id).expect("agent");
    assert!(
        agent.plan_decision_resolved,
        "bus touch approve must Approve the parked Isolated Preview"
    );
    assert!(
        !agent.is_plan_viewer(),
        "Approve must leave Isolated Preview"
    );
    let dump = format!("{:?} {:?}", app.pending_effects, app.queued_prompts());
    assert!(
        dump.contains("The user approved the plan"),
        "Approve must send the implement sentence, got {dump}"
    );
}

/// S5: bus scroll moves the real transcript and the plan body.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_scroll_moves_the_real_transcript_and_plan_body() {
    let home = TempDir::new("scroll-home");
    let runtime = TempDir::new("scroll-run");
    let state = TempDir::new("scroll-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("s");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    park_isolated_preview(&mut app);
    fill_transcript(&mut app);

    let id = active_agent_id(&app);
    let before_transcript = app
        .agents
        .get(&id)
        .expect("agent")
        .scrollback
        .scroll_info()
        .0;
    let before_plan = app
        .agents
        .get(&id)
        .expect("agent")
        .line_viewer
        .as_ref()
        .expect("plan viewer")
        .list_state
        .scroll_offset();

    let origin = origin_id(&session_id, "scroll");
    act::scroll(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin,
        "3",
    ))
    .expect("bus scroll must be accepted when armed");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain scroll into the real TUI"
    );

    let agent = app.active_agent().expect("agent");
    let after_transcript = agent.scrollback.scroll_info().0;
    let after_plan = agent
        .line_viewer
        .as_ref()
        .expect("plan viewer")
        .list_state
        .scroll_offset();
    assert_ne!(
        after_transcript, before_transcript,
        "bus scroll must move the real transcript"
    );
    assert_ne!(
        after_plan, before_plan,
        "bus scroll must move the real plan body"
    );
}

/// Acts targeting a non-focused agent drain rather than wait for that agent to become focused.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_act_on_non_focused_agent_is_drained() {
    let home = TempDir::new("non-focused-home");
    let runtime = TempDir::new("non-focused-run");
    let state = TempDir::new("non-focused-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("nf");
    let _listener = bind_l1(&runtime, &home, &session_id);

    let mut app = test_app_with_agent();
    let focused = active_agent_id(&app);
    let background = insert_unfocused_agent(&mut app);
    arm_named_agent(&mut app, background, &session_id);
    assert_eq!(
        app.active_view,
        ActiveView::Agent(focused),
        "fixture must keep the armed agent out of focus"
    );
    assert!(
        app.agents
            .get(&background)
            .expect("background")
            .prompt
            .text()
            .is_empty(),
        "background composer must start empty"
    );

    let origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &origin,
        TYPED,
    ))
    .expect("bus type must be accepted when the targeted agent is armed");
    let _ = crate::app::bus_adapter::poll(&mut app);
    let leftover = xai_grok_shell::session_bus::act_inbox::take(&session_id);
    let background_text = app
        .agents
        .get(&background)
        .expect("background")
        .prompt
        .text()
        .to_string();
    assert!(
        leftover.is_empty(),
        "acts targeting a non-focused agent must drain rather than wait for focus; leftover={leftover:?}"
    );
    assert!(
        background_text.contains(TYPED),
        "the type act must land in the targeted agent's composer while that agent is not focused; composer={background_text:?}"
    );
    assert!(
        !app.composer_text().contains(TYPED),
        "the type act must not land in the focused agent's composer; composer={:?}",
        app.composer_text()
    );
    assert_eq!(
        app.active_view,
        ActiveView::Agent(focused),
        "drain must not steal focus to apply the act"
    );
}

#[test]
fn bus_adapter_poll_requests_redraw_after_note_activity_without_chip_string_change() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let id = AgentId(0);
    let agent = app.agents.get_mut(&id).expect("agent 0");
    agent.bus_arm.clear_last_activity();
    let chip_before = agent.bus_arm.status_chip();
    assert_eq!(chip_before.as_deref(), Some("◉ elephant"));
    assert!(
        !crate::app::bus_adapter::poll(&mut app),
        "idle armed with no activity must not request a redraw from poll"
    );
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .note_activity();
    let chip_after = app.agents.get(&id).expect("agent 0").bus_arm.status_chip();
    assert_eq!(
        chip_after, chip_before,
        "a bus read stamps last_activity_at without changing the chip string"
    );
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "a bus read on an armed session must make poll request a redraw; poll_connects returning pulsing must not be discarded"
    );
}

#[test]
fn one_operator_press_keeps_the_bus_armed() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let at = Instant::now();
    send_terminal_char(&mut app, 'a', at);
    assert!(
        bus_is_armed(&app),
        "one Operator press must keep the bus armed"
    );
}

#[test]
fn ordinary_same_key_twice_stays_armed_ctrl_shift_b_disarms() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let at = Instant::now();
    send_terminal_char(&mut app, 'a', at);
    assert!(
        bus_is_armed(&app),
        "one Operator press must keep the bus armed"
    );
    send_terminal_char(&mut app, 'a', at + Duration::from_secs(1));
    assert!(
        bus_is_armed(&app),
        "ordinary same Operator key twice within 2s must keep the bus armed"
    );
    send_terminal_takeback(&mut app, at + Duration::from_secs(2));
    let id = active_agent_id(&app);
    let arm = &app.agents.get(&id).expect("agent").bus_arm;
    assert!(!arm.is_armed(), "Ctrl+Shift+B takeback must disarm");
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("Ctrl+Shift+B takeback must refuse acts");
    assert_eq!(err, crate::app::bus_arm::BusArmError::Preempted);
}

#[test]
fn different_operator_key_stays_armed() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let at = Instant::now();
    send_terminal_char(&mut app, 'a', at);
    send_terminal_char(&mut app, 'b', at + Duration::from_secs(1));
    assert!(
        bus_is_armed(&app),
        "a different Operator key must keep the bus armed"
    );
}

#[test]
fn bus_origin_same_key_twice_within_2s_stays_armed() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let at = Instant::now();
    let ev = terminal_char_event('a');
    let _ = app.handle_input_at_with_paste_provenance(
        &ev,
        at,
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    assert!(
        bus_is_armed(&app),
        "first bus-origin press must keep the bus armed"
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &ev,
        at + Duration::from_secs(1),
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    assert!(
        bus_is_armed(&app),
        "same bus-origin key twice within 2s must keep the bus armed"
    );
}

#[test]
fn operator_j_action_then_forward_same_instant_leaves_chip() {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let id = active_agent_id(&app);
    app.agents.get_mut(&id).expect("agent").active_pane = ActivePane::Scrollback;
    let at = Instant::now();
    send_terminal_char(&mut app, 'j', at);
    send_terminal_char(&mut app, 'j', at);
    assert!(
        bus_is_armed(&app),
        "one Operator j plus ActionThenForward replay at the same Instant must leave the chip"
    );
    send_terminal_char(&mut app, 'j', at + Duration::from_millis(80));
    let arm = &app.agents.get(&id).expect("agent").bus_arm;
    assert!(
        arm.is_armed(),
        "ordinary same Operator key twice within 2s must keep the bus armed"
    );
}

fn f1_seed_local_and_shared(app: &mut AppView, agent: AgentId) {
    let av = app.agents.get_mut(&agent).unwrap();
    av.session.enqueue_prompt("first queued prompt".into());
    av.shared_queue
        .push(shared_wire("q-shared-1", "shared queued prompt"));
}

fn f1_armed(home: &Path, allow_act: bool) -> AppView {
    write_bus_config(home, allow_act);
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    app
}

fn f1_click_action(action: Action) -> Vec<Effect> {
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    crate::app::dispatch::dispatch(action, &mut app)
}

fn f1_assert_same_action_as_click(effects: &[Effect], action: Action) {
    let click = f1_click_action(action);
    assert_eq!(
        format!("{effects:?}"),
        format!("{click:?}"),
        "bus must dispatch the same Action as a click (never simulated keys); bus={effects:?} click={click:?}"
    );
}

#[test]
fn bus_queue_list_shows_local_and_shared_rows_in_display_order() {
    let mut app = test_app_with_agent();
    let agent = active_agent_id(&app);
    let long: String = "L".repeat(200);
    let local_id;
    {
        let av = app.agents.get_mut(&agent).unwrap();
        av.shared_queue.push(shared_wire("q-shared-1", &long));
        av.shared_queue
            .push(shared_wire("q-shared-2", "shared queued prompt"));
        local_id = av.session.enqueue_prompt("first queued prompt".into());
        av.prompt_mode = PromptMode::EditingQueued {
            id: 0,
            original: long.clone(),
            server_id: Some("q-shared-1".into()),
            kind: QueueEntryKind::Prompt,
        };
    }
    let rows = bus_queue_rows(&app, agent);
    assert_eq!(
        rows.len(),
        3,
        "TUI display order lists shared rows then local"
    );
    assert!(
        rows.iter().all(|r| r.index >= 1),
        "queue indices are 1-based"
    );
    assert!(
        rows.iter()
            .all(|r| r.source == "local" || r.source == "shared")
    );
    assert!(
        rows.iter().all(|r| r.preview.chars().count() <= 120),
        "preview is at most 120 chars"
    );
    let expected_preview: String = long.chars().take(120).collect();
    assert_eq!(rows[0].index, 1);
    assert_eq!(rows[0].id, "q-shared-1");
    assert_eq!(rows[0].source, "shared");
    assert!(
        rows[0].held_for_edit,
        "held shared row must set held_for_edit"
    );
    assert_eq!(rows[0].preview, expected_preview);
    assert_eq!(rows[1].index, 2);
    assert_eq!(rows[1].id, "q-shared-2");
    assert_eq!(rows[1].source, "shared");
    assert!(!rows[1].held_for_edit);
    assert_eq!(rows[1].preview, "shared queued prompt");
    assert_eq!(rows[2].index, 3);
    assert_eq!(rows[2].id, local_id.to_string());
    assert_eq!(rows[2].source, "local");
    assert!(!rows[2].held_for_edit);
    assert_eq!(rows[2].preview, "first queued prompt");
}

#[test]
#[serial(eyes_live_grok_home)]
fn look_shows_queue_rows_and_count() {
    let home = TempDir::new("f1-look");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    {
        let av = app.agents.get_mut(&agent).unwrap();
        for i in 0..12 {
            av.session.enqueue_prompt(format!("local-{i}"));
        }
    }
    let rows = look_queue_rows(&app, agent);
    assert!(
        rows.len() <= 10,
        "look lists at most 10 rows, got {}",
        rows.len()
    );
    assert_eq!(rows.len(), 10);
    assert_eq!(look_queue_count(&app, agent), 12);
    assert!(!look_paused(&app), "paused look starts false");
    let soft = look_soft_stop(&app).as_str();
    assert!(
        matches!(soft, "off" | "on" | "holding"),
        "soft_stop look is off|on|holding, got {soft:?}"
    );
    assert_eq!(soft, "off");
    let _ = bus_press_control(&mut app, agent, "pause.on").unwrap();
    assert!(look_paused(&app), "look_paused must track SET pause.on");
    let _ = bus_press_control(&mut app, agent, "soft_stop.on").unwrap();
    let after = look_soft_stop(&app).as_str();
    assert!(
        matches!(after, "on" | "holding"),
        "look_soft_stop after SET on is on|holding, got {after:?}"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_cancel_removes_the_row_like_the_cancel_button() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .shared_queue
        .push(shared_wire("q-shared-1", "shared queued prompt"));
    let effects = bus_queue_act(&mut app, agent, BusQueueAct::Cancel("q-shared-1".into())).unwrap();
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::QueueRemove {
                id,
                expected_version: 1,
                ..
            } if id == "q-shared-1"
        )),
        "cancel must dispatch QueueRemoveShared like the cancel button, got {effects:?}"
    );
    f1_assert_same_action_as_click(
        &effects,
        Action::QueueRemoveShared {
            id: "q-shared-1".into(),
            expected_version: 1,
        },
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_edit_replaces_text_like_the_edit_button() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .shared_queue
        .push(shared_wire("q-shared-1", "old text"));
    let effects = bus_queue_act(
        &mut app,
        agent,
        BusQueueAct::Edit("q-shared-1".into(), "rewritten".into()),
    )
    .unwrap();
    let id = "q-shared-1".to_string();
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::QueueHoldEdit { id: hid, .. } if hid == &id)),
        "edit hold must dispatch QueueHoldEditShared like the edit button, got {effects:?}"
    );
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::QueueEdit { id: eid, new_text, .. }
            if eid == &id && new_text == "rewritten"
        )),
        "edit must dispatch QueueEditShared with the new text, got {effects:?}"
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::QueueReleaseEdit { id: rid, .. } if rid == &id)),
        "edit release must dispatch QueueReleaseEditShared like the edit button, got {effects:?}"
    );
    let mut click_app = test_app_with_agent();
    arm_app(&mut click_app, SESSION);
    let mut click = crate::app::dispatch::dispatch(
        Action::QueueHoldEditShared { id: id.clone() },
        &mut click_app,
    );
    click.extend(crate::app::dispatch::dispatch(
        Action::QueueEditShared {
            id: id.clone(),
            new_text: "rewritten".into(),
        },
        &mut click_app,
    ));
    click.extend(crate::app::dispatch::dispatch(
        Action::QueueReleaseEditShared { id },
        &mut click_app,
    ));
    assert_eq!(
        format!("{effects:?}"),
        format!("{click:?}"),
        "edit must dispatch hold+edit+release like the edit button"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_send_now_interjects_like_the_send_now_button() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .shared_queue
        .push(shared_wire("q-shared-1", "shared queued prompt"));
    let effects =
        bus_queue_act(&mut app, agent, BusQueueAct::SendNow("q-shared-1".into())).unwrap();
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::QueueInterject {
                id,
                expected_version: 1,
                new_text: None,
                ..
            } if id == "q-shared-1"
        )),
        "send-now must dispatch QueueInterjectShared like the send-now button, got {effects:?}"
    );
    f1_assert_same_action_as_click(
        &effects,
        Action::QueueInterjectShared {
            id: "q-shared-1".into(),
            expected_version: 1,
            new_text: None,
        },
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_move_reorders_rows() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    {
        let av = app.agents.get_mut(&agent).unwrap();
        av.shared_queue.push(shared_wire("q-shared-1", "first"));
        av.shared_queue.push(shared_wire("q-shared-2", "second"));
    }
    let effects =
        bus_queue_act(&mut app, agent, BusQueueAct::Move("q-shared-1".into(), 2)).unwrap();
    let expected_ids = vec!["q-shared-2".to_string(), "q-shared-1".to_string()];
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::QueueReorder { ordered_ids, .. } if ordered_ids == &expected_ids
        )),
        "move dest is 1-based and must dispatch QueueReorderShared, got {effects:?}"
    );
    f1_assert_same_action_as_click(
        &effects,
        Action::QueueReorderShared {
            ordered_ids: expected_ids,
        },
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_clear_empties_the_queue() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    f1_seed_local_and_shared(&mut app, agent);
    let effects = bus_queue_act(&mut app, agent, BusQueueAct::Clear).unwrap();
    let want_session = agent_client_protocol::v1::schema::SessionId::new(SESSION);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::QueueClear { session_id } if session_id == &want_session)),
        "clear must dispatch QueueClearShared like the clear button, got {effects:?}"
    );
    f1_assert_same_action_as_click(&effects, Action::QueueClearShared);
    assert!(
        bus_queue_rows(&app, agent).is_empty(),
        "clear must empty local and shared rows"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_act_refuses_a_stale_index() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .shared_queue
        .push(shared_wire("q-shared-1", "shared queued prompt"));
    assert_eq!(bus_queue_rows(&app, agent)[0].index, 1);
    bus_queue_act(&mut app, agent, BusQueueAct::Cancel("q-shared-1".into())).unwrap();
    let stale = bus_queue_act(&mut app, agent, BusQueueAct::Cancel("q-shared-1".into()))
        .expect_err("acting on a removed row is a stale index");
    assert_eq!(stale, BusControlError::QueueChanged);
    let missing = bus_queue_act(&mut app, agent, BusQueueAct::Cancel("gone".into())).unwrap_err();
    assert_eq!(missing, BusControlError::QueueChanged);
    let bad_dest = bus_queue_act(&mut app, agent, BusQueueAct::Move("gone".into(), 1)).unwrap_err();
    assert_eq!(bad_dest, BusControlError::QueueChanged);
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_acts_need_allow_act() {
    let home = TempDir::new("f1-no-act");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, false);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .shared_queue
        .push(shared_wire("q-shared-1", "shared"));
    let err = bus_queue_act(&mut app, agent, BusQueueAct::Cancel("q-shared-1".into())).unwrap_err();
    assert_eq!(
        err,
        BusControlError::Disabled,
        "queue acts need [bus] allow_act"
    );
    let edit = bus_queue_act(
        &mut app,
        agent,
        BusQueueAct::Edit("q-shared-1".into(), "x".into()),
    )
    .unwrap_err();
    assert_eq!(edit, BusControlError::Disabled);
    let send =
        bus_queue_act(&mut app, agent, BusQueueAct::SendNow("q-shared-1".into())).unwrap_err();
    assert_eq!(send, BusControlError::Disabled);
    let mv = bus_queue_act(&mut app, agent, BusQueueAct::Move("q-shared-1".into(), 1)).unwrap_err();
    assert_eq!(mv, BusControlError::Disabled);
    let clear = bus_queue_act(&mut app, agent, BusQueueAct::Clear).unwrap_err();
    assert_eq!(clear, BusControlError::Disabled);
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_pause_on_twice_changes_nothing_the_second_time() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    assert!(!look_paused(&app));
    let first = bus_press_control(&mut app, agent, "pause.on").unwrap();
    assert!(look_paused(&app), "pause.on SETS pause");
    f1_assert_same_action_as_click(&first, Action::ToggleGlobalPause);
    let second = bus_press_control(&mut app, agent, "pause.on").unwrap();
    assert!(look_paused(&app), "second identical SET must stay paused");
    assert!(
        second.is_empty(),
        "second identical pause.on SET changes nothing, got {second:?}"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_soft_stop_sets_state_and_look_shows_it() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    assert_eq!(look_soft_stop(&app).as_str(), "off");
    let first = bus_press_control(&mut app, agent, "soft_stop.on").unwrap();
    let on = look_soft_stop(&app).as_str();
    assert!(
        matches!(on, "on" | "holding"),
        "soft_stop.on SETS on|holding, got {on:?}"
    );
    f1_assert_same_action_as_click(&first, Action::ToggleSoftStop);
    let second = bus_press_control(&mut app, agent, "soft_stop.on").unwrap();
    assert_eq!(look_soft_stop(&app).as_str(), on);
    assert!(
        second.is_empty(),
        "second identical soft_stop.on SET changes nothing, got {second:?}"
    );
    let _ = bus_press_control(&mut app, agent, "soft_stop.off").unwrap();
    assert_eq!(look_soft_stop(&app).as_str(), "off");
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_press_dispatches_the_same_action_as_a_click() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    app.agents.get_mut(&agent).unwrap().session.state = AgentState::TurnRunning;
    let mut click_app = test_app_with_agent();
    arm_app(&mut click_app, SESSION);
    click_app.agents.get_mut(&agent).unwrap().session.state = AgentState::TurnRunning;
    let press = bus_press_control(&mut app, agent, "pause.on").unwrap();
    let click = crate::app::dispatch::dispatch(Action::ToggleGlobalPause, &mut click_app);
    assert_eq!(
        format!("{press:?}"),
        format!("{click:?}"),
        "press must dispatch the same Action as a click"
    );
    assert!(look_paused(&app));
    assert!(click_app.global_work_pause.is_active());
    let visible = crate::app::bus_controls::bus_visible_controls(&app, agent);
    assert!(
        visible
            .iter()
            .any(|c| c.id == "pause.off" && c.area == "session"),
        "frozen area is &'static str session"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_press_plan_approve_needs_allow_plan_approve() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    write_bus_config_flags(&home, true, false, false);
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let agent = active_agent_id(&app);
    park_isolated_preview(&mut app);
    assert!(
        crate::app::bus_controls::bus_visible_controls(&app, agent)
            .iter()
            .any(|c| c.id == "plan.approve"),
        "plan.approve must be visible so the gate is NeedsAllowPlanApprove not NoSuchControl"
    );
    let err = bus_press_control(&mut app, agent, "plan.approve").unwrap_err();
    assert_eq!(err, BusControlError::NeedsAllowPlanApprove);
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_press_tool_permission_needs_allow_approve() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    write_bus_config_flags(&home, true, false, false);
    let mut app = test_app_with_agent();
    arm_app(&mut app, SESSION);
    let agent = active_agent_id(&app);
    app.agents
        .get_mut(&agent)
        .unwrap()
        .permission_queue
        .push_back(crate::app::agent_view::test_fixtures::make_followup_permission_state());
    assert!(
        crate::app::bus_controls::bus_visible_controls(&app, agent)
            .iter()
            .any(|c| c.id == "permission.approve"),
        "permission.approve must be visible so the gate is NeedsAllowApprove not NoSuchControl"
    );
    let err = bus_press_control(&mut app, agent, "permission.approve").unwrap_err();
    assert_eq!(err, BusControlError::NeedsAllowApprove);
}

#[test]
#[serial(eyes_live_grok_home)]
fn operator_keystroke_still_preempts_press() {
    let home = TempDir::new("f1-home");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let mut app = f1_armed(&home, true);
    let agent = active_agent_id(&app);
    let at = Instant::now();
    send_terminal_char(&mut app, 'x', at);
    send_terminal_char(&mut app, 'x', at + Duration::from_secs(1));
    assert!(
        app.agents.get(&agent).unwrap().bus_arm.is_armed(),
        "ordinary same Operator key twice within 2s must keep the bus armed"
    );
    send_terminal_takeback(&mut app, at + Duration::from_secs(2));
    assert!(
        !app.agents.get(&agent).unwrap().bus_arm.is_armed(),
        "Ctrl+Shift+B takeback must preempt the bus"
    );
    let err = bus_press_control(&mut app, agent, "pause.on").unwrap_err();
    assert_eq!(
        err,
        BusControlError::Disabled,
        "Ctrl+Shift+B takeback still preempts bus control"
    );
}

fn serve_one_socket_act(listener: &SessionListener, app: &AppView, session_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match listener.try_accept_bus() {
            Some(AcceptedBus::Act(pending)) => {
                act::with_skip_apply_wait(|| {
                    crate::app::bus_listen::handle_socket_act(app, session_id, pending);
                });
                return;
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("no act frame reached the live socket");
}

fn send_socket_cancel(
    listener: &SessionListener,
    app: &AppView,
    runtime: &Path,
    session_id: &str,
    child: &str,
) -> Result<(), SendActError> {
    let runtime_path = runtime.to_path_buf();
    let sid = session_id.to_string();
    let origin = origin_id(session_id, "cancel");
    let child = child.to_string();
    let client = std::thread::spawn(move || {
        send_type(&runtime_path, &sid, "cancel", CLIENT, &origin, &child)
    });
    serve_one_socket_act(listener, app, session_id);
    client.join().expect("client thread")
}

fn assert_cancel_replies_not_found(result: Result<(), SendActError>, child: &str) {
    match result {
        Err(SendActError::Refused { code }) => assert_eq!(
            code, "not_found",
            "cancel of {child} must reply error: not_found"
        ),
        other => panic!("cancel of {child} must be refused with not_found, got {other:?}"),
    }
}

/// Socket `type` of `/new`, `/fork`, and `/resume` replies `error: slash_blocked_over_bus`.
#[test]
#[serial(eyes_live_grok_home)]
fn handle_socket_act_refuses_new_fork_resume_over_bus_type() {
    let home = TempDir::new("slash-type-home");
    let runtime = TempDir::new("slash-type-run");
    let state = TempDir::new("slash-type-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("st");
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    for slash in ["/new", "/fork", "/resume"] {
        let runtime_path = runtime.to_path_buf();
        let sid = session_id.clone();
        let origin = origin_id(&session_id, "type");
        let client = std::thread::spawn(move || {
            send_type(&runtime_path, &sid, "type", CLIENT, &origin, slash)
        });
        serve_one_socket_act(&listener, &app, &session_id);
        match client.join().expect("client thread") {
            Err(SendActError::Refused { code }) => assert_eq!(
                code, "slash_blocked_over_bus",
                "bus type {slash} must reply error: slash_blocked_over_bus"
            ),
            other => panic!(
                "bus type {slash} must be refused with slash_blocked_over_bus, got {other:?}"
            ),
        }
        assert!(
            !app.composer_text().contains(slash.trim_start_matches('/')),
            "refused slash must not land in the composer; composer={:?} slash={slash}",
            app.composer_text()
        );
    }
}

/// Socket `key Enter` while the composer is `/new`, `/fork`, or `/resume` is refused.
#[test]
#[serial(eyes_live_grok_home)]
fn handle_socket_act_refuses_composer_slash_on_key_enter() {
    let home = TempDir::new("slash-enter-home");
    let runtime = TempDir::new("slash-enter-run");
    let state = TempDir::new("slash-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("se");
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let id = active_agent_id(&app);

    for slash in ["/new", "/fork", "/resume"] {
        app.agents
            .get_mut(&id)
            .expect("agent")
            .prompt
            .set_text(slash);
        let runtime_path = runtime.to_path_buf();
        let sid = session_id.clone();
        let origin = origin_id(&session_id, "key");
        let client = std::thread::spawn(move || {
            send_type(&runtime_path, &sid, "key", CLIENT, &origin, "Enter")
        });
        serve_one_socket_act(&listener, &app, &session_id);
        match client.join().expect("client thread") {
            Err(SendActError::Refused { code }) => assert_eq!(
                code, "slash_blocked_over_bus",
                "key Enter on composer {slash} must reply error: slash_blocked_over_bus"
            ),
            other => panic!(
                "key Enter on composer {slash} must be refused with slash_blocked_over_bus, got {other:?}"
            ),
        }
        assert_eq!(
            app.composer_text(),
            slash,
            "refused Enter must leave the composer slash unsubmitted"
        );
        assert!(
            app.queued_prompts().is_empty(),
            "refused Enter must not queue the slash; queued={:?}",
            app.queued_prompts()
        );
    }
}

/// Socket `cancel` is an accepted method and `act::cancel` keeps `request.text`.
#[test]
#[serial(eyes_live_grok_home)]
fn handle_socket_act_accepts_cancel() {
    let home = TempDir::new("cancel-home");
    let runtime = TempDir::new("cancel-run");
    let state = TempDir::new("cancel-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("cn");
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let cancel_text = "l2-child-id";
    let id = active_agent_id(&app);
    app.agents
        .get_mut(&id)
        .expect("agent")
        .subagent_sessions
        .insert(
            cancel_text.to_string(),
            crate::app::agent_view::test_fixtures::running_subagent_info(cancel_text),
        );
    let runtime_path = runtime.to_path_buf();
    let sid = session_id.clone();
    let origin = origin_id(&session_id, "cancel");
    let client = std::thread::spawn(move || {
        send_type(&runtime_path, &sid, "cancel", CLIENT, &origin, cancel_text)
    });
    serve_one_socket_act(&listener, &app, &session_id);
    client
        .join()
        .expect("client thread")
        .unwrap_or_else(|err| panic!("socket cancel must be accepted, got {err:?}"));
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain the accepted cancel act"
    );
}

/// Socket `cancel` of a child that is unknown, finished, or owned by another parent replies `error: not_found`.
/// Skip-wait `turn_cancelled` must not look like success for those ids.
#[test]
#[serial(eyes_live_grok_home)]
fn handle_socket_act_unknown_child_replies_not_found() {
    let home = TempDir::new("cancel-nf-home");
    let runtime = TempDir::new("cancel-nf-run");
    let state = TempDir::new("cancel-nf-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let session_id = unique_session_id("cnf");
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let id = active_agent_id(&app);

    assert_cancel_replies_not_found(
        send_socket_cancel(&listener, &app, &runtime, &session_id, "unknown-child-id"),
        "unknown-child-id",
    );

    let finished_id = "finished-child-id";
    let mut finished = crate::app::agent_view::test_fixtures::running_subagent_info(finished_id);
    finished.finished = true;
    app.agents
        .get_mut(&id)
        .expect("agent")
        .subagent_sessions
        .insert(finished_id.to_string(), finished);
    assert_cancel_replies_not_found(
        send_socket_cancel(&listener, &app, &runtime, &session_id, finished_id),
        finished_id,
    );

    let other_child = "other-parent-child";
    let other = insert_unfocused_agent(&mut app);
    arm_named_agent(&mut app, other, "other-l1-session");
    app.agents
        .get_mut(&other)
        .expect("other parent")
        .subagent_sessions
        .insert(
            other_child.to_string(),
            crate::app::agent_view::test_fixtures::running_subagent_info(other_child),
        );
    assert_cancel_replies_not_found(
        send_socket_cancel(&listener, &app, &runtime, &session_id, other_child),
        other_child,
    );
}
