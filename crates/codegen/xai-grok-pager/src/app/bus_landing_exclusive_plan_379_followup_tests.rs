//! GitHub #379 follow-up: exclusive `/plan` from Welcome via two IPC acts
//! (`bus type --stdin --submit` is type then Enter). Isolated Preview leftover
//! is fail. Do not call `present_exclusive_plan_overlay`.

use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::ActivePane;
use crate::app::app_view::tests::test_app;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::dispatch::maybe_create_home_session;
use crate::scrollback::RenderBlock;
use crate::views::file_search::line_viewer::SelectedPlanCta;
use crate::views::plan_approval_view::{
    EMPTY_PLAN_PLACEHOLDER, PlanApprovalFocus, PlanPromptIntent,
};
use agent_client_protocol::v1::schema as acp;
use ratatui::buffer::Buffer;
use serial_test::serial;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use xai_acp_lib::AcpClientMessage;
use xai_grok_shell::grok_oss::{GROK_OSS_DB_FILE, SESSION_PLAN_IDENTITY, open_at};
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::listen::{SessionLayer, send_connect};
use xai_grok_shell::session_bus::methods::{LookRequest, plan_inventory};
use xai_grok_shell::token_economy::{
    TokenEconomyConfig, reset_token_economy_live_to_defaults, set_token_economy_live,
};

const CLIENT: &str = "elephant";
const PLAN_SLASH: &str = "/plan update the auth gate please";
const PLAN_DESC: &str = "update the auth gate please";
const PLAN_BODY: &str = "# Auth gate\n\nUpdate the auth gate.\n";
/// Ordinary prompt. Not exclusive `/plan`. Isolated Preview leftover stays leftover.
const NON_PLAN_PROMPT: &str = "update the auth gate please";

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

/// Product `try_open_from_token_economy_config` skips in tests unless this is set.
struct ResetTokenEconomy;

impl Drop for ResetTokenEconomy {
    fn drop(&mut self) {
        reset_token_economy_live_to_defaults();
    }
}

fn write_bus_and_token_economy_config(home: &Path, db: &Path) {
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[bus]\nallow_act = true\nallow_approve = false\nallow_plan_approve = false\n\n[token_economy]\ngrok_oss_database_path = \"{}\"\n",
            db.display()
        ),
    )
    .unwrap();
}

fn arm_grok_oss_store(home: &Path) -> (PathBuf, ResetTokenEconomy) {
    let db = home.join(GROK_OSS_DB_FILE);
    drop(open_at(&db).expect("create grok_oss.db"));
    write_bus_and_token_economy_config(home, &db);
    set_token_economy_live(TokenEconomyConfig {
        grok_oss_database_path: Some(db.clone()),
        ..TokenEconomyConfig::default()
    });
    (db, ResetTokenEconomy)
}

fn isolated_preview_open_marker(cwd: &str, session_id: &str) -> PathBuf {
    xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(cwd, session_id)
        .expect("session dir for isolated_preview_open")
        .parent()
        .expect("session dir")
        .join("isolated_preview_open")
}

fn isolated_preview_touch_dump(app: &AppView, id: AgentId, session_id: &str) -> String {
    let agent = app.agents.get(&id).expect("agent");
    let pav = agent.plan_approval_view.as_ref();
    let last = stored_text(session_id);
    let bus = crate::app::bus_listen::last_presented_buffer_for(session_id)
        .map(|buf| bus_screen_rows(&buf))
        .unwrap_or_default();
    format!(
        "viewer={} covering={} cta={:?} focus={:?} intent={:?} composer={:?} last={:?} bus={:?}",
        agent.is_plan_viewer(),
        agent.exclusive_covering_is_open(),
        agent.selected_plan_cta(),
        pav.map(|p| p.focus),
        pav.map(|p| p.prompt_intent),
        agent.prompt.text(),
        last,
        bus,
    )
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

fn last_rows_text(buf: &Buffer, n: u16) -> String {
    let height = buf.area.height;
    let start = height.saturating_sub(n);
    let mut out = String::new();
    for y in start..height {
        for x in 0..buf.area.width {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

fn bus_screen_rows(buf: &Buffer) -> String {
    crate::app::bus_screen::viewport_from_buffer_inner(buf, false, false)
        .rows
        .join("\n")
}

fn paint_and_publish(app: &mut AppView, session_id: &str) -> (Buffer, String) {
    let _theme = crate::theme::cache::pin_theme();
    let (mut terminal, _frame_rx) = crate::test_util::test_terminal();
    app.draw(&mut terminal);
    let buf = terminal.last_presented_buffer().clone();
    crate::app::bus_listen::publish_last_presented_from_app(app, &buf);
    let text = buffer_text(&buf);
    let _ = session_id;
    (buf, text)
}

fn stored_text(session_id: &str) -> String {
    crate::app::bus_listen::last_presented_buffer_for(session_id)
        .map(|buf| buffer_text(&buf))
        .unwrap_or_default()
}

fn stored_buffer(session_id: &str) -> Buffer {
    crate::app::bus_listen::last_presented_buffer_for(session_id)
        .expect("bus screen last-presented must store a grid after the type IPC snapshot")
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

/// Welcome plus hidden home plus bus connect. Same fixture as Test B, not weaker.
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
    assert!(
        crate::app::bus_listen::has_bound_listeners(),
        "session-bus listener must stay bound so last-presented can store"
    );
    (app, home_id, unbind)
}

/// Live `exit_plan_mode` park. Not `present_exclusive_plan_overlay`.
fn present_via_handle_exit_plan_mode(app: &mut AppView, session_id: &str, body: &str) {
    let (tx, _rx) = tokio::sync::oneshot::channel();
    let ext_req = crate::views::plan_approval_view::ExitPlanModeExtRequest {
        session_id: session_id.into(),
        tool_call_id: "create-plan-call".into(),
        plan_content: Some(body.into()),
        soft_plan_identity: None,
    };
    let raw = serde_json::value::to_raw_value(&ext_req).unwrap();
    crate::app::acp_handler::handle(
        AcpClientMessage::ExtMethod(xai_acp_lib::AcpArgs {
            request: acp::ExtRequest::new("x.ai/exit_plan_mode", raw.into()),
            response_tx: tx,
        }),
        app,
    );
}

fn user_prompt_texts(app: &AppView, id: AgentId) -> Vec<String> {
    let agent = app.agents.get(&id).expect("agent");
    (0..agent.scrollback.len())
        .filter_map(|i| match agent.scrollback.entry(i).map(|e| &e.block) {
            Some(RenderBlock::UserPrompt(b)) => Some(b.text.clone()),
            _ => None,
        })
        .collect()
}

fn overlay_ctas_painted(text: &str) -> bool {
    text.contains("Approve")
        && text.contains("Comment")
        && text.contains("Revise")
        && text.contains("Exit")
}

fn footer_plan_not_only_always_approve(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("plan") && !(lower.contains("always-approve") && !lower.contains("plan"))
}

fn assert_four_surfaces(
    app: &AppView,
    id: AgentId,
    session_id: &str,
    draw: &str,
    draw_buf: &Buffer,
    stored: &str,
    stored_buf: &Buffer,
) {
    let agent = app.agents.get(&id).expect("home after exclusive present");
    let composer = agent.prompt.text().to_string();
    let mode = agent.prompt_row_mode_label();
    let prompts = user_prompt_texts(app, id);
    let covering = agent.exclusive_covering_is_open();
    let viewer = agent.is_plan_viewer();
    let look_ready = agent.look_reports_plan_ready();
    let covering_body = agent
        .line_viewer
        .as_ref()
        .and_then(|v| v.markdown_content_for_feedback())
        .unwrap_or_default();
    let stored_rows = bus_screen_rows(stored_buf);
    let stored_composer = last_rows_text(stored_buf, 6);
    let draw_composer = last_rows_text(draw_buf, 6);
    let dump = format!(
        "composer={composer:?} mode={mode:?} covering={covering} viewer={viewer} look_ready={look_ready} prompts={prompts:?} covering_body={covering_body:?} draw={draw:?} stored={stored:?} stored_rows={stored_rows:?} stored_composer={stored_composer:?} draw_composer={draw_composer:?}"
    );

    assert!(
        !composer.contains(PLAN_SLASH),
        "composer must not still hold {PLAN_SLASH}; {dump}"
    );
    assert!(
        !draw_composer.contains(PLAN_SLASH),
        "painted composer rows must not still hold {PLAN_SLASH}; {dump}"
    );
    assert!(
        !stored_composer.contains(PLAN_SLASH),
        "last-presented composer rows must not still hold {PLAN_SLASH}; {dump}"
    );

    assert_eq!(
        mode,
        Some("plan"),
        "footer prompt_row_mode_label must be plan, not leftover always-approve as the only mode; {dump}"
    );
    assert!(
        footer_plan_not_only_always_approve(draw),
        "AppView footer must paint plan, not leftover always-approve as the only mode; {dump}"
    );
    assert!(
        footer_plan_not_only_always_approve(stored)
            && footer_plan_not_only_always_approve(&stored_rows),
        "last-presented / bus screen footer must paint plan, not leftover always-approve as the only mode; {dump}"
    );

    let transcript_ok = prompts.iter().any(|t| t.contains(PLAN_DESC))
        && draw.contains(PLAN_DESC)
        && stored.contains(PLAN_DESC);
    assert!(
        transcript_ok,
        "transcript must not be blank; UserPrompt / buffer must contain {PLAN_DESC}; {dump}"
    );

    assert!(
        look_ready,
        "look_reports_plan_ready must be true after live exit_plan_mode present; {dump}"
    );
    assert!(
        covering,
        "Isolated Preview leftover is fail; exclusive covering must be open when plan_ready; {dump}"
    );
    assert!(
        !viewer || covering,
        "Isolated Preview leftover (is_plan_viewer without covering) is fail; {dump}"
    );
    assert!(
        !(covering && covering_body.contains("No plan written yet")),
        "covering opened at submit with EMPTY_PLAN_PLACEHOLDER is leftover fail; {dump}"
    );
    assert!(
        !covering_body.contains(EMPTY_PLAN_PLACEHOLDER) || !covering,
        "covering body must not be EMPTY_PLAN_PLACEHOLDER leftover; {dump}"
    );
    assert!(
        overlay_ctas_painted(draw),
        "Approve / Comment / Revise / Exit must paint on exclusive covering, not JSON-only; {dump}"
    );
    assert!(
        overlay_ctas_painted(stored) && overlay_ctas_painted(&stored_rows),
        "last-presented / bus screen must paint Approve / Comment / Revise / Exit on exclusive covering; {dump}"
    );
}

/// GitHub #379 follow-up: two-IPC `bus type --stdin --submit` from Welcome
/// must paint composer, footer, transcript, and exclusive overlay.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_stdin_submit_exclusive_plan_from_welcome_paints_composer_footer_transcript_and_plan_ready_overlay()
 {
    let runtime = TempDir::new("379f-run");
    let home = TempDir::new("379f-home");
    let state = TempDir::new("379f-state");
    let session_id = unique_session_id("379f");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let (mut app, home_id, _unbind) = welcome_home_connected(&runtime, &home, &session_id);

    let type_origin = format!("{session_id}-type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        PLAN_SLASH,
    ))
    .expect("bus type exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "first IPC: poll must drain type_text of {PLAN_SLASH} only"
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
    let (_type_buf, _type_text) = paint_and_publish(&mut app, &session_id);
    assert!(
        crate::app::bus_listen::last_presented_buffer_for(&session_id).is_some(),
        "first last-presented snapshot must store after type IPC"
    );

    let key_origin = format!("{session_id}-key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus Enter after exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "second IPC: poll must drain Enter after exclusive /plan"
    );

    present_via_handle_exit_plan_mode(&mut app, &session_id, PLAN_BODY);
    {
        let agent = app.agents.get_mut(&home_id).expect("home after present");
        if !agent.session.state.is_turn_running() {
            agent.session.state = AgentState::TurnRunning;
        }
    }
    let (draw_buf, draw) = paint_and_publish(&mut app, &session_id);
    let stored_buf = stored_buffer(&session_id);
    let stored = stored_text(&session_id);
    assert_four_surfaces(
        &app,
        home_id,
        &session_id,
        &draw,
        &draw_buf,
        &stored,
        &stored_buf,
    );
}

/// GitHub #379 follow-up: exclusive `/plan` from Welcome stamps `dock_open`
/// and Isolated Preview `bus touch revise` must not be a CLI `ok` no-op.
#[test]
#[serial(eyes_live_grok_home)]
#[serial(TOKEN_ECONOMY_LIVE)]
fn bus_type_stdin_submit_exclusive_plan_from_welcome_stamps_dock_open_and_touch_revise_is_not_noop()
{
    let runtime = TempDir::new("379d-run");
    let home = TempDir::new("379d-home");
    let state = TempDir::new("379d-state");
    let session_id = unique_session_id("379d");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    let (_db, _reset_token_economy) = arm_grok_oss_store(&home);
    let (mut app, home_id, _unbind) = welcome_home_connected(&runtime, &home, &session_id);
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "must stay on Welcome landing, not a revealed Agent session; got {:?}",
        app.active_view
    );

    let type_origin = format!("{session_id}-type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        PLAN_SLASH,
    ))
    .expect("bus type exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "first IPC: poll must drain type_text of {PLAN_SLASH} only"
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
    let (_type_buf, _type_text) = paint_and_publish(&mut app, &session_id);
    assert!(
        crate::app::bus_listen::last_presented_buffer_for(&session_id).is_some(),
        "first last-presented snapshot must store after type IPC"
    );

    let key_origin = format!("{session_id}-key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus Enter after exclusive /plan");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "second IPC: poll must drain Enter after exclusive /plan"
    );

    present_via_handle_exit_plan_mode(&mut app, &session_id, PLAN_BODY);
    {
        let agent = app.agents.get_mut(&home_id).expect("home after present");
        if !agent.session.state.is_turn_running() {
            agent.session.state = AgentState::TurnRunning;
        }
    }
    let (draw_buf, draw) = paint_and_publish(&mut app, &session_id);
    let stored_buf = stored_buffer(&session_id);
    let stored = stored_text(&session_id);
    let stored_rows = bus_screen_rows(&stored_buf);
    let cwd;
    let overlay_body;
    {
        let agent = app
            .agents
            .get(&home_id)
            .expect("home after exclusive present");
        cwd = agent.session.cwd.to_string_lossy().into_owned();
        overlay_body = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_feedback())
            .unwrap_or_default();
        let composer = agent.prompt.text().to_string();
        let dump = format!(
            "composer={composer:?} viewer={} covering={} body={overlay_body:?} draw={draw:?} stored={stored:?}",
            agent.is_plan_viewer(),
            agent.exclusive_covering_is_open(),
        );
        assert!(
            agent.is_plan_viewer(),
            "Isolated Preview must paint with a real plan after exclusive present; {dump}"
        );
        assert!(
            overlay_body.contains("Update the auth gate"),
            "Isolated Preview overlay body must be the real plan, not leftover empty covering; {dump}"
        );
        assert!(
            overlay_ctas_painted(&draw)
                && overlay_ctas_painted(&stored)
                && overlay_ctas_painted(&stored_rows),
            "Approve / Comment / Revise / Exit must paint; {dump}"
        );
        assert!(
            !composer.contains(PLAN_SLASH)
                && !last_rows_text(&draw_buf, 6).contains(PLAN_SLASH)
                && !last_rows_text(&stored_buf, 6).contains(PLAN_SLASH),
            "composer must not still hold {PLAN_SLASH}; {dump}"
        );
    }
    let marker = isolated_preview_open_marker(&cwd, &session_id);
    let marker_text = std::fs::read_to_string(&marker).unwrap_or_default();
    assert!(
        marker.is_file() && marker_text.trim() == "1",
        "isolated_preview_open sidecar must be 1 after Isolated Preview present; path={} contents={marker_text:?}",
        marker.display()
    );

    let inventory = plan_inventory(LookRequest {
        xdg_runtime_dir: &runtime,
        grok_home: &home,
        session_id: &session_id,
    });
    let exclusive = inventory
        .iter()
        .find(|entry| entry.identity == SESSION_PLAN_IDENTITY)
        .unwrap_or_else(|| {
            panic!(
                "exclusive plan.md inventory row must exist after Isolated Preview present; inventory={inventory:?}"
            )
        });
    assert!(
        exclusive.dock_open,
        "exclusive plan.md inventory row must stamp dock_open true; inventory={inventory:?}"
    );
    assert!(
        exclusive.path.is_file(),
        "exclusive inventory path must be a file; path={} inventory={inventory:?}",
        exclusive.path.display()
    );
    assert!(
        exclusive.path.ends_with(&exclusive.identity),
        "exclusive inventory path must end with identity {}; path={} inventory={inventory:?}",
        exclusive.identity,
        exclusive.path.display()
    );

    let before_touch = isolated_preview_touch_dump(&app, home_id, &session_id);
    let touch_origin = format!("{session_id}-touch-revise");
    act::touch(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &touch_origin,
        "revise",
    ))
    .expect("bus touch revise must be accepted");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "poll must drain bus touch revise into Isolated Preview"
    );
    let (_after_buf, _after_draw) = paint_and_publish(&mut app, &session_id);
    {
        let agent = app.agents.get(&home_id).expect("home after touch revise");
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("Isolated Preview must keep the parked plan after touch revise");
        assert_eq!(
            agent.selected_plan_cta(),
            Some(SelectedPlanCta::Revise),
            "bus touch revise must select Revise; dump={}",
            isolated_preview_touch_dump(&app, home_id, &session_id)
        );
        assert_eq!(
            pav.focus,
            PlanApprovalFocus::Prompt,
            "bus touch revise must focus Isolated Preview Prompt; dump={}",
            isolated_preview_touch_dump(&app, home_id, &session_id)
        );
        assert_eq!(
            pav.prompt_intent,
            PlanPromptIntent::Revise,
            "bus touch revise must set prompt_intent Revise; dump={}",
            isolated_preview_touch_dump(&app, home_id, &session_id)
        );
    }
    let after_touch = isolated_preview_touch_dump(&app, home_id, &session_id);
    assert_ne!(
        before_touch, after_touch,
        "ok plus unchanged Isolated Preview is FAIL; last-presented / bus screen / composer must change after touch revise; before={before_touch} after={after_touch}"
    );
}

/// HB-14: `bus type --stdin --submit` of a non-`/plan` prompt from Welcome
/// must refresh last-presented / `bus screen` to the live transcript /
/// thinking frame, not the pre-submit composer. Isolated Preview leftover
/// stays leftover. Isolated Preview is not exclusive `/plan`. Do not reverse
/// GitHub #379 / #381 dock_open + revise.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_stdin_submit_non_plan_from_welcome_refreshes_bus_screen_to_thinking_not_pre_submit_paint()
 {
    let runtime = TempDir::new("hb14-run");
    let home = TempDir::new("hb14-home");
    let state = TempDir::new("hb14-state");
    let session_id = unique_session_id("hb14");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let (mut app, home_id, _unbind) = welcome_home_connected(&runtime, &home, &session_id);
    assert!(
        matches!(app.active_view, ActiveView::Welcome),
        "must start on Welcome landing, got {:?}",
        app.active_view
    );

    let type_origin = format!("{session_id}-type");
    act::type_text(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &type_origin,
        NON_PLAN_PROMPT,
    ))
    .expect("bus type non-/plan prompt");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "first IPC: poll must drain type_text of {NON_PLAN_PROMPT} only"
    );
    let typed = app
        .agents
        .get(&home_id)
        .expect("home after type")
        .prompt
        .text()
        .to_string();
    assert!(
        typed.contains(NON_PLAN_PROMPT),
        "hidden home composer must hold the non-/plan prompt before Enter; got {typed:?}"
    );
    let (_type_buf, type_text) = paint_and_publish(&mut app, &session_id);
    assert!(
        crate::app::bus_listen::last_presented_buffer_for(&session_id).is_some(),
        "first last-presented snapshot must store after type IPC"
    );
    let frozen = stored_text(&session_id);
    assert!(
        frozen.contains(NON_PLAN_PROMPT) || type_text.contains(NON_PLAN_PROMPT),
        "pre-submit last-presented / draw must hold the typed prompt; frozen={frozen:?}"
    );

    let key_origin = format!("{session_id}-key");
    act::key(act_request(
        &runtime,
        &home,
        &state,
        &session_id,
        &key_origin,
        "Enter",
    ))
    .expect("bus Enter after non-/plan type --submit");
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "second IPC: poll must drain Enter after non-/plan type"
    );
    {
        let agent = app.agents.get_mut(&home_id).expect("home after Enter");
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
        !crate::app::bus_listen::last_presented_store_blocked(&app),
        "bus type --stdin --submit of a non-/plan prompt must request last_presented refresh so bus screen is not frozen on the pre-submit paint"
    );

    let (draw_buf, draw) = paint_and_publish(&mut app, &session_id);
    let stored_buf = stored_buffer(&session_id);
    let stored = stored_text(&session_id);
    let composer = app
        .agents
        .get(&home_id)
        .expect("home after submit")
        .prompt
        .text()
        .to_string();
    let dump = format!("composer={composer:?} draw={draw:?} frozen={frozen:?} stored={stored:?}");
    assert!(
        composer.trim().is_empty(),
        "composer must clear after type --submit / key Enter; {dump}"
    );
    assert_ne!(
        stored, frozen,
        "bus screen must refresh off the pre-submit paint to the live transcript / thinking frame; {dump}"
    );
    assert!(
        !last_rows_text(&stored_buf, 4).contains(NON_PLAN_PROMPT),
        "bus screen footer must show the cleared composer, not the pre-submit typed prompt; {dump}"
    );
    let _ = draw_buf;
}
