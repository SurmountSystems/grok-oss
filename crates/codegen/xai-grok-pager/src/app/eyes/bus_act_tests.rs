//! S5 red tests: eyes type and key reach the live TUI when allow_act is true.
//!
//! Connect records the client; disconnect clears it. Plan-panel Approve has
//! no bus path. Eyes type and key append to
//! `$XDG_STATE_HOME/grok-oss/bus-audit.jsonl`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use xai_grok_shell::session_bus::audit::{bus_audit_log_path, load_audit_records};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, SessionLookState, bind_session_socket,
};

use super::SessionUiState;
use super::live_leader::run_in;
use crate::app::agent_view::ActivePane;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::cli::EyesCommand;

const CLIENT: &str = "elephant";
const TYPED: &str = "hello-from-eyes";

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
    prev: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<OsStr>) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: tests that set this key take serial_test::serial(eyes_live_grok_home).
        unsafe { std::env::set_var(key, value) };
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: same exclusive serial as set.
        unsafe {
            match &self.prev {
                Some(prev) => std::env::set_var(self.key, prev),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn unique_session_id(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("{tag}{}", N.fetch_add(1, Ordering::Relaxed))
}

fn write_bus_config(home: &Path, allow_act: bool) {
    fs::write(
        home.join("config.toml"),
        format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n"),
    )
    .unwrap();
}

fn bind_l1(xdg: &Path, session_id: &str) -> SessionListener {
    let bind_temp = xdg
        .join("grok-oss")
        .join(format!("{session_id}.sock.{}.tmp", std::process::id()));
    let bind_bytes = bind_temp.as_os_str().len();
    assert!(
        bind_bytes < 108,
        "fixture bind temp path is {bind_bytes} bytes, Linux sun_path is 108: {bind_temp:?}"
    );
    let mut listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1");
    listener.set_look_state(SessionLookState::default());
    listener.set_act_armed(true);
    listener
}

fn active_agent_id(app: &AppView) -> crate::app::agent::AgentId {
    match app.active_view {
        ActiveView::Agent(id) => id,
        _ => panic!("S5 eyes tests need an agent view"),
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

struct LiveActFixture {
    home: TempDir,
    _xdg: TempDir,
    state: TempDir,
    _g1: EnvGuard,
    _g2: EnvGuard,
    _g3: EnvGuard,
    _g4: EnvGuard,
    _listener: SessionListener,
    session_id: String,
    app: AppView,
}

fn live_act_fixture(tag: &str) -> LiveActFixture {
    let home = TempDir::new(tag);
    let xdg = TempDir::new(&format!("{tag}x"));
    let state = TempDir::new(&format!("{tag}s"));
    let g1 = EnvGuard::set("GROK_HOME", &*home);
    let g2 = EnvGuard::set("XDG_RUNTIME_DIR", &*xdg);
    let g3 = EnvGuard::set("XDG_STATE_HOME", &*state);
    let g4 = EnvGuard::set("GROK_BUS_CLIENT", CLIENT);
    write_bus_config(&home, true);
    let cfg = load_bus_config(&home);
    assert!(cfg.allow_act, "fixture allow_act must be true: {cfg:?}");
    let session_id = unique_session_id(tag);
    let listener = bind_l1(&xdg, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    LiveActFixture {
        home,
        _xdg: xdg,
        state,
        _g1: g1,
        _g2: g2,
        _g3: g3,
        _g4: g4,
        _listener: listener,
        session_id,
        app,
    }
}

/// S5: eyes type inserts into the live composer when allow_act is true.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_type_inserts_into_live_composer_when_allow_act() {
    const CONTRACT: &str =
        "When allow_act is true, eyes type inserts into the live TUI composer without Enter.";
    let mut fx = live_act_fixture("t");
    assert!(
        !fx.app.composer_text().contains(TYPED),
        "{CONTRACT} fixture composer must not already contain the typed text; composer={:?}",
        fx.app.composer_text()
    );

    run_in(
        &fx.home,
        &EyesCommand::Type {
            text: vec![TYPED.to_string()],
        },
    )
    .unwrap_or_else(|err| panic!("{CONTRACT} eyes type must succeed when allow_act: {err}"));
    assert!(
        crate::app::bus_adapter::poll(&mut fx.app),
        "{CONTRACT} poll must drain eyes type into the live composer"
    );
    assert!(
        fx.app.composer_text().contains(TYPED),
        "{CONTRACT} composer={:?} session={}",
        fx.app.composer_text(),
        fx.session_id
    );
    assert!(
        fx.app.queued_prompts().is_empty(),
        "{CONTRACT} type must not submit; queued={:?}",
        fx.app.queued_prompts()
    );
}

/// S5: eyes key Enter reaches the live TUI when allow_act is true.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_key_enter_reaches_live_tui_when_allow_act() {
    const CONTRACT: &str =
        "When allow_act is true, eyes key Enter reaches the live TUI and submits the composer.";
    let mut fx = live_act_fixture("k");
    let id = active_agent_id(&fx.app);
    fx.app
        .agents
        .get_mut(&id)
        .expect("agent")
        .prompt
        .set_text(TYPED);
    assert!(
        fx.app.composer_text().contains(TYPED),
        "{CONTRACT} fixture must seed the live composer"
    );

    run_in(
        &fx.home,
        &EyesCommand::Key {
            key: "Enter".to_string(),
        },
    )
    .unwrap_or_else(|err| panic!("{CONTRACT} eyes key Enter must succeed when allow_act: {err}"));
    assert!(
        crate::app::bus_adapter::poll(&mut fx.app),
        "{CONTRACT} poll must drain eyes key Enter into the live TUI"
    );
    assert!(
        !fx.app.composer_text().contains(TYPED),
        "{CONTRACT} Enter must leave the composer (submit); composer={:?}",
        fx.app.composer_text()
    );
    assert!(
        fx.app.queued_prompts().iter().any(|p| p.contains(TYPED)),
        "{CONTRACT} queued={:?}",
        fx.app.queued_prompts()
    );
}

/// S5: eyes type and key append to the bus audit log.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_type_and_key_append_to_bus_audit_log() {
    const CONTRACT: &str = "eyes type and key append JSONL rows to $XDG_STATE_HOME/grok-oss/bus-audit.jsonl with method, client, and origin_id.";
    let fx = live_act_fixture("a");
    run_in(
        &fx.home,
        &EyesCommand::Type {
            text: vec![TYPED.to_string()],
        },
    )
    .unwrap_or_else(|err| panic!("{CONTRACT} eyes type must succeed so it can audit: {err}"));
    run_in(
        &fx.home,
        &EyesCommand::Key {
            key: "a".to_string(),
        },
    )
    .unwrap_or_else(|err| panic!("{CONTRACT} eyes key must succeed so it can audit: {err}"));

    let path = bus_audit_log_path(&fx.state);
    assert_eq!(
        path,
        fx.state.join("grok-oss").join("bus-audit.jsonl"),
        "{CONTRACT} audit path is $XDG_STATE_HOME/grok-oss/bus-audit.jsonl"
    );
    let records = load_audit_records(&fx.state)
        .unwrap_or_else(|err| panic!("{CONTRACT} load bus-audit.jsonl: {err}"));
    let type_row = records
        .iter()
        .find(|row| row.method == "type")
        .unwrap_or_else(|| panic!("{CONTRACT} missing method type, got {records:?}"));
    let key_row = records
        .iter()
        .find(|row| row.method == "key")
        .unwrap_or_else(|| panic!("{CONTRACT} missing method key, got {records:?}"));
    assert_eq!(
        type_row.client, CLIENT,
        "{CONTRACT} type client must be the connected client"
    );
    assert_eq!(
        key_row.client, CLIENT,
        "{CONTRACT} key client must be the connected client"
    );
    assert!(
        type_row.origin_id.as_ref().is_some_and(|id| !id.is_empty()),
        "{CONTRACT} type origin_id must be present: {type_row:?}"
    );
    assert!(
        key_row.origin_id.as_ref().is_some_and(|id| !id.is_empty()),
        "{CONTRACT} key origin_id must be present: {key_row:?}"
    );
}
