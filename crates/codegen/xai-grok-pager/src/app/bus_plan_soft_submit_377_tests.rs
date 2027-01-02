//! GitHub #377 red tests: Isolated Preview after bus type+submit of `/plan --soft`.
//! Isolated Preview is not exclusive `/plan`. Assert after submit, before drain_touch.

use crate::app::agent::AgentId;
use crate::app::agent_view::ActivePane;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::bus_controls::bus_visible_controls;
use crate::app::eyes::SessionUiState;
use crate::views::file_search::line_viewer::{LineViewerKind, SelectedPlanCta};
use crate::views::plan_approval_view::SECONDARY_PLAN_DRAFTING_PLACEHOLDER;
use serial_test::serial;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket,
};
use xai_grok_shell::session_bus::look_contract::normalize_look_state;
use xai_grok_shell::session_bus::methods::{
    LookRequest, controls as bus_cli_controls, look as bus_look,
};

const CLIENT: &str = "elephant";
const PLAN_SOFT: &str = "/plan --soft Read the auth module";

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

fn active_agent_id(app: &AppView) -> AgentId {
    match app.active_view {
        ActiveView::Agent(id) => id,
        _ => panic!("#377 tests need an agent view"),
    }
}

fn arm_app(app: &mut AppView, session_id: &str) {
    let id = active_agent_id(app);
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

/// `/plan --soft Read …` via bus type then bus Enter. Same path as
/// `bus_type_plan_slash_then_enter_takes_live_submit_not_ack_stall_without_handle_prompt`.
fn type_submit_plan_soft(
    runtime: &Path,
    home: &Path,
    state: &Path,
    session_id: &str,
    app: &mut AppView,
) {
    let type_origin = format!("{session_id}-type");
    act::type_text(act_request(
        runtime,
        home,
        state,
        session_id,
        &type_origin,
        PLAN_SOFT,
    ))
    .expect("bus type /plan --soft Read");
    assert!(
        crate::app::bus_adapter::poll(app),
        "poll must drain type_text of {PLAN_SOFT}"
    );
    assert!(
        app.composer_text().contains(PLAN_SOFT),
        "composer must hold the /plan --soft line before Enter; got {:?}",
        app.composer_text()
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
    .expect("bus Enter after /plan --soft Read");
    assert!(
        crate::app::bus_adapter::poll(app),
        "poll must drain Enter after /plan --soft Read"
    );
}

fn published_look_after_listener(
    listener: SessionListener,
    app: &AppView,
    runtime: &Path,
    home: &Path,
    session_id: &str,
) -> xai_grok_shell::session_bus::methods::SessionLookState {
    drop(listener);
    crate::app::bus_listen::publish_live_sessions(app);
    bus_look(LookRequest {
        xdg_runtime_dir: runtime,
        grok_home: home,
        session_id,
    })
    .expect("published look after Isolated Preview type+submit")
}

/// GitHub #377: after `/plan --soft Read` submit, Isolated Preview is not
/// exclusive `/plan`. Look must not be `plan_ready` while L1 is TurnRunning
/// with descendants n: 0. Assert after submit, before drain_touch / plan.exit.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_submit_plan_soft_look_is_not_plan_ready_while_l1_turn_running_with_no_subagents() {
    let runtime = TempDir::new("psoft-look-run");
    let home = TempDir::new("psoft-look-home");
    let state = TempDir::new("psoft-look-state");
    let session_id = unique_session_id("psoft1");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let id = active_agent_id(&app);
    type_submit_plan_soft(&runtime, &home, &state, &session_id, &mut app);
    let look = published_look_after_listener(listener, &app, &runtime, &home, &session_id);
    let agent = app
        .agents
        .get(&id)
        .expect("agent after /plan --soft submit");
    let turn_running = agent.session.state.is_turn_running();
    let subagents = agent
        .subagent_sessions
        .values()
        .filter(|session| !session.finished)
        .count();
    let look_state = normalize_look_state(&look.state);
    let dump = format!(
        "look={} turn_running={turn_running} descendants={} subagents={subagents} viewer={} queued={:?} composer={:?}",
        look.state,
        look.descendants.len(),
        agent.is_plan_viewer(),
        app.queued_prompts(),
        app.composer_text()
    );
    assert!(
        agent.is_plan_viewer(),
        "Isolated Preview must dock after /plan --soft Read; {dump}"
    );
    assert!(
        turn_running,
        "L1 must be TurnRunning after /plan --soft Read submit; {dump}"
    );
    assert_eq!(
        subagents, 0,
        "subagents n: 0 after Isolated Preview submit; {dump}"
    );
    assert!(
        look.descendants.is_empty(),
        "look descendants n: 0 after Isolated Preview submit; {dump}"
    );
    assert_ne!(
        look_state, "plan_ready",
        "look must not be plan_ready while L1 is TurnRunning with n: 0 Isolated Preview; {dump}"
    );
    assert!(
        look_state == "thinking" || look_state == "tool_running",
        "look must be thinking or tool_running while L1 drafts Isolated Preview; {dump}"
    );
    crate::app::bus_listen::unbind_live_session(&session_id);
}

/// GitHub #377: Isolated Preview is not exclusive `/plan`. After
/// `/plan --soft Read` submit, do not full-screen the drafting placeholder
/// and do not arm Comment on a missing slugged file. Before drain_touch.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_submit_plan_soft_does_not_open_fullscreen_drafting_placeholder_or_arm_comment_on_missing_file()
 {
    let runtime = TempDir::new("psoft-cta-run");
    let home = TempDir::new("psoft-cta-home");
    let state = TempDir::new("psoft-cta-state");
    let session_id = unique_session_id("psoft2");
    let _g1 = EnvGuard::set("GROK_HOME", &home);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state);
    write_bus_config(&home, true);
    let listener = bind_l1(&runtime, &home, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    let id = active_agent_id(&app);
    type_submit_plan_soft(&runtime, &home, &state, &session_id, &mut app);
    let look = published_look_after_listener(listener, &app, &runtime, &home, &session_id);
    let agent = app
        .agents
        .get(&id)
        .expect("agent after /plan --soft submit");
    let viewer = agent
        .line_viewer
        .as_ref()
        .expect("Isolated Preview line viewer after /plan --soft Read");
    let preview = viewer.markdown_content_for_test().unwrap_or("");
    let covering = viewer.kind == LineViewerKind::PlanPreview
        && viewer.fullscreen
        && !viewer.is_soft_plan_side_pane();
    let selected = viewer.plan_ref().and_then(|plan| plan.selected_cta);
    let comment_armed =
        selected == Some(SelectedPlanCta::Comment) || agent.casual_commenting_range.is_some();
    let identity = agent
        .docked_soft_plan_identity()
        .expect("minted Isolated Preview identity");
    let cwd = agent.session.cwd.to_string_lossy();
    let session_slug = xai_grok_shell::util::grok_home::sessions_cwd_dir(&cwd)
        .join(&session_id)
        .join(&identity);
    let docs_slug = agent
        .session
        .cwd
        .join("docs")
        .join("features")
        .join(&identity);
    let slug_missing = !session_slug.is_file() && !docs_slug.is_file();
    let visible = bus_visible_controls(&app, id);
    let visible_plan: Vec<String> = visible
        .iter()
        .filter(|control| control.id.starts_with("plan."))
        .map(|control| control.id.clone())
        .collect();
    let cli = bus_cli_controls(LookRequest {
        xdg_runtime_dir: &runtime,
        grok_home: &home,
        session_id: &session_id,
    })
    .unwrap_or_default();
    let cli_ids: Vec<String> = cli.iter().map(|control| control.id.clone()).collect();
    let dump = format!(
        "covering={covering} fullscreen={} side_pane={} selected={selected:?} comment_armed={comment_armed} identity={identity} slug_missing={slug_missing} session_slug={} docs_slug={} visible_plan={visible_plan:?} cli={cli_ids:?} preview={preview:?} look={}",
        viewer.fullscreen,
        viewer.is_soft_plan_side_pane(),
        session_slug.display(),
        docs_slug.display(),
        look.state
    );
    assert!(
        !covering,
        "Isolated Preview must not be covering exclusive present after /plan --soft Read; {dump}"
    );
    assert!(
        !covering || !preview.contains(SECONDARY_PLAN_DRAFTING_PLACEHOLDER),
        "must not open fullscreen drafting placeholder; {dump}"
    );
    assert!(
        !comment_armed,
        "Comment must not be armed on Isolated Preview after /plan --soft Read; {dump}"
    );
    assert!(
        slug_missing,
        "fixture: slugged Isolated Preview file must be missing after first /plan --soft Read; {dump}"
    );
    assert!(
        !visible_plan.iter().any(|id| id == "plan.comment") || !slug_missing,
        "must not arm Comment on a missing slugged file; {dump}"
    );
    assert!(
        (visible_plan.is_empty() && cli_ids.is_empty()) || visible_plan == cli_ids,
        "visible Isolated Preview CTAs and CLI controls must agree (both empty, or the same four ids); {dump}"
    );
    crate::app::bus_listen::unbind_live_session(&session_id);
}
