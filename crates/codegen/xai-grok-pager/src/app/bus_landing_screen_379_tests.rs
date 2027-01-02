//! GitHub #379 red tests: Session Bus connect chip on Welcome landing, then
//! exclusive `/plan` submit that dismisses landing. Isolated Preview leftover
//! is fail, not pass. Isolated Preview is not exclusive `/plan`.

use crate::app::agent::AgentId;
use crate::app::agent_view::ActivePane;
use crate::app::app_view::tests::test_app;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::dispatch::maybe_create_home_session;
use ratatui::buffer::Buffer;
use serial_test::serial;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::listen::{SessionLayer, send_connect};

const CLIENT: &str = "elephant";
const PLAN_SLASH: &str = "/plan update the auth gate please";
const FILLED_GLYPH: &str = "◉";
const HOLLOW_GLYPH: &str = "◎";
const FILLED_CHIP: &str = "◉ elephant";
const HOLLOW_CHIP: &str = "◎ elephant";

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

struct UnbindOnDrop(String);

impl Drop for UnbindOnDrop {
    fn drop(&mut self) {
        crate::app::bus_listen::unbind_live_session(&self.0);
    }
}

fn unique_session_id(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("e{tag}-{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn write_bus_config(home: &Path, allow_act: bool) {
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[bus]\nallow_act = {allow_act}\nallow_approve = false\nallow_plan_approve = false\n"
        ),
    )
    .unwrap();
}

fn write_leader_sock(runtime: &Path, session_id: &str) {
    let dir = runtime.join("grok").join("sessions").join(session_id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("leader.sock"), []).unwrap();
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

fn buffer_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

/// AppView Welcome (or the active pane after dismiss). Not AgentView::draw.
fn app_view_buffer_text(app: &mut AppView) -> String {
    let _theme = crate::theme::cache::pin_theme();
    let (mut terminal, _frame_rx) = crate::test_util::test_terminal();
    app.draw(&mut terminal);
    buffer_text(terminal.last_presented_buffer())
}

fn hidden_home_id(app: &AppView) -> AgentId {
    app.home_session_agent
        .expect("maybe_create_home_session must leave a hidden home session")
}

fn stamp_home_session_id(app: &mut AppView, session_id: &str) -> AgentId {
    let id = hidden_home_id(app);
    let agent = app.agents.get_mut(&id).expect("hidden home agent");
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        session_id,
    ));
    agent.active_pane = ActivePane::Prompt;
    id
}

fn bus_arm_chip(app: &AppView, id: AgentId) -> Option<String> {
    app.agents
        .get(&id)
        .expect("home agent")
        .bus_arm
        .painted_status_chip(0, Instant::now())
}

fn chip_is_visible(text: &str) -> bool {
    text.contains(FILLED_CHIP) || text.contains(HOLLOW_CHIP)
}

/// Welcome + hidden home + stamped session id + in-process Connect + poll.
fn welcome_home_connected(
    runtime: &Path,
    home: &Path,
    session_id: &str,
) -> (AppView, AgentId, UnbindOnDrop) {
    write_leader_sock(runtime, session_id);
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
    let home_id = stamp_home_session_id(&mut app, session_id);
    crate::app::bus_listen::publish_live_sessions(&app);
    let unbind = UnbindOnDrop(session_id.to_owned());
    send_connect(runtime, session_id, CLIENT).expect("in-process Connect");
    let start = Instant::now();
    loop {
        let _ = crate::app::bus_listen::poll_connects(&mut app);
        let _ = crate::app::bus_adapter::poll(&mut app);
        if bus_arm_chip(&app, home_id).is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(2) {
            panic!(
                "poll_connects / bus_adapter::poll must arm BusArm on the hidden home after Connect; view={:?}",
                app.active_view
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    (app, home_id, unbind)
}

/// Exclusive `/plan ...` via bus type then bus Enter. Not `/plan --soft`.
fn type_submit_exclusive_plan(
    runtime: &Path,
    home: &Path,
    state: &Path,
    session_id: &str,
    home_id: AgentId,
    app: &mut AppView,
) {
    let type_origin = format!("{session_id}-type");
    act::type_text(act_request(
        runtime,
        home,
        state,
        session_id,
        &type_origin,
        PLAN_SLASH,
    ))
    .expect("bus type exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(app),
        "poll must drain type_text of {PLAN_SLASH}"
    );
    let typed = app
        .agents
        .get(&home_id)
        .expect("home after type")
        .prompt
        .text()
        .to_string();
    assert!(
        typed.contains(PLAN_SLASH),
        "hidden home composer must hold exclusive /plan before Enter; got {typed:?}"
    );
    let key_origin = format!("{session_id}-key");
    act::key(act_request(
        runtime,
        home,
        state,
        session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus Enter after exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(app),
        "poll must drain Enter after exclusive /plan"
    );
}

/// Present path from exclusive `/plan` tests (`present_new_exit_plan_mode`
/// plus fullscreen covering). Isolated Preview leftover stays leftover.
fn present_exclusive_plan_overlay(app: &mut AppView, home_id: AgentId, body: &str) {
    let agent = app.agents.get_mut(&home_id).expect("home session");
    agent.clear_plan_loop_flags_for_new_present();
    let (tx, _rx) = tokio::sync::oneshot::channel();
    let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
        session_id: agent
            .session
            .session_id
            .as_ref()
            .map(|s| s.0.to_string())
            .unwrap_or_else(|| "sess-1".into()),
        tool_call_id: "create-plan-call".into(),
        plan_content: Some(body.into()),
        soft_plan_identity: None,
    };
    agent.plan_approval_view = Some(
        crate::views::plan_approval_view::PlanApprovalViewState::new(
            request,
            agent.prompt.stash(),
            tx,
        ),
    );
    agent.plan_mode_active = true;
    agent.plan_mode_pending = None;
    agent.isolated_preview_shows_secondary_plan = false;
    agent.show_plan_preview_if_available();
    let viewer = agent
        .line_viewer
        .as_mut()
        .expect("exclusive /plan present must open overlay");
    viewer.fullscreen = true;
    viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
}

/// GitHub #379 (a): `bus connect` paints `◉ <client>` on Welcome. Connect
/// must not dismiss landing. Drawing AgentView would false-green.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_connect_paints_armed_chip_while_welcome_landing_is_still_the_main_pane() {
    let runtime = TempDir::new("lnd-chip-run");
    let home = TempDir::new("lnd-chip-home");
    let state = TempDir::new("lnd-chip-state");
    let session_id = unique_session_id("lnda");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let (mut app, home_id, _unbind) = welcome_home_connected(&runtime, &home, &session_id);
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "connect must not reveal the home session; got {:?}",
        app.active_view
    );
    let hidden_chip = bus_arm_chip(&app, home_id);
    let text = app_view_buffer_text(&mut app);
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "Welcome draw must leave landing as the main pane; got {:?}",
        app.active_view
    );
    assert!(
        text.contains("New worktree"),
        "landing menu must still show New worktree after connect; got {text:?}"
    );
    assert!(
        chip_is_visible(&text)
            && (text.contains(FILLED_GLYPH) || text.contains(HOLLOW_GLYPH))
            && text.contains(CLIENT),
        "Welcome landing buffer must paint compact {FILLED_CHIP} (or {HOLLOW_CHIP} while pulsing); BusArm / act_armed on the hidden agent is not enough; hidden_chip={hidden_chip:?} got {text:?}"
    );
    assert!(
        !text.contains("bus: connected"),
        "must not paint the old bus: connected string, got {text:?}"
    );
}

/// GitHub #379 (b): exclusive `/plan ...` from Welcome dismisses landing and
/// shows the exclusive review overlay. Isolated Preview leftover is fail.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_submit_exclusive_plan_from_welcome_landing_dismisses_and_shows_plan_ready_overlay() {
    let runtime = TempDir::new("lnd-plan-run");
    let home = TempDir::new("lnd-plan-home");
    let state = TempDir::new("lnd-plan-state");
    let session_id = unique_session_id("lndb");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let (mut app, home_id, _unbind) = welcome_home_connected(&runtime, &home, &session_id);
    type_submit_exclusive_plan(&runtime, &home, &state, &session_id, home_id, &mut app);
    let text = app_view_buffer_text(&mut app);
    assert!(
        matches!(app.active_view, ActiveView::Agent(id) if id == home_id),
        "exclusive /plan from landing must dismiss Welcome and reveal the home session; Isolated Preview leftover is fail not pass; got {:?} landing={text:?}",
        app.active_view
    );
    assert!(
        !text.contains("New worktree"),
        "Welcome New worktree menu must be gone after exclusive /plan; got {text:?}"
    );
    {
        let agent = app
            .agents
            .get(&home_id)
            .expect("revealed home after exclusive /plan");
        assert!(
            !agent.is_plan_viewer() || agent.exclusive_covering_is_open(),
            "Isolated Preview leftover is fail not pass; exclusive /plan must not dock Isolated Preview; covering={} viewer={} plan_approval={} look_ready={}",
            agent.exclusive_covering_is_open(),
            agent.is_plan_viewer(),
            agent.plan_approval_view.is_some(),
            agent.look_reports_plan_ready()
        );
        let covering_body = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_feedback())
            .unwrap_or_default();
        assert!(
            !(agent.exclusive_covering_is_open() && covering_body.contains("No plan written yet")),
            "Leftover EMPTY_PLAN_PLACEHOLDER covering opened at submit is fail; covering={} body={covering_body:?}",
            agent.exclusive_covering_is_open()
        );
    }
    present_exclusive_plan_overlay(&mut app, home_id, "# Auth gate\n\nUpdate the auth gate.\n");
    let text = app_view_buffer_text(&mut app);
    let overlay_ctas = text.contains("Approve")
        && text.contains("Comment")
        && text.contains("Revise")
        && text.contains("Exit");
    let agent = app
        .agents
        .get(&home_id)
        .expect("revealed home after exclusive /plan present");
    assert!(
        !agent.is_plan_viewer() || agent.exclusive_covering_is_open(),
        "Isolated Preview leftover is fail not pass; exclusive /plan must not dock Isolated Preview; covering={} viewer={} plan_approval={} look_ready={}",
        agent.exclusive_covering_is_open(),
        agent.is_plan_viewer(),
        agent.plan_approval_view.is_some(),
        agent.look_reports_plan_ready()
    );
    let presented_body = agent
        .line_viewer
        .as_ref()
        .and_then(|v| v.markdown_content_for_feedback())
        .unwrap_or_default();
    let exclusive_ready = agent.exclusive_covering_is_open()
        && agent.plan_approval_view.is_some()
        && overlay_ctas
        && !presented_body.contains("No plan written yet");
    assert!(
        exclusive_ready,
        "exclusive /plan must present exclusive overlay (Approve / Comment / Revise / Exit); leftover EMPTY_PLAN_PLACEHOLDER covering opened at submit is fail; covering={} viewer={} plan_approval={} overlay_ctas={overlay_ctas} look_ready={} presented={presented_body:?} landing={text:?}",
        agent.exclusive_covering_is_open(),
        agent.is_plan_viewer(),
        agent.plan_approval_view.is_some(),
        agent.look_reports_plan_ready()
    );
}
