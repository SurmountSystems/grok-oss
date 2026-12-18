//! E2 act reply contract: wait for the TUI to apply, then report `applied` + `effect`.

use crate::app::agent::{AgentId, AgentState};
use crate::app::app_view::AppView;
use crate::app::app_view::tests::test_app_with_agent;
use agent_client_protocol::v1::schema as acp;
use serial_test::serial;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use xai_grok_shell::session_bus::act::{self, ActError, ActRequest};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket,
};

const CLIENT: &str = "e2-act";

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "grok-oss-bus-act-reply-{prefix}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

static NEXT: AtomicU32 = AtomicU32::new(0);

struct EnvGuard {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: tests are `#[serial]`; one writer of this env var at a time.
        unsafe { std::env::set_var(key, value) };
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: tests are `#[serial]`; restore or unset this env var.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn write_bus_config(home: &Path, allow_act: bool) {
    std::fs::write(
        home.join("config.toml"),
        format!("[bus]\nallow_act = {allow_act}\n"),
    )
    .expect("config.toml");
}

fn unique_session_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn bind_l1(runtime: &Path, grok_home: &Path, session_id: &str) -> SessionListener {
    bind_session_socket(BindRequest {
        xdg_runtime_dir: runtime,
        grok_home,
        session_id,
        layer: SessionLayer::L1,
        parent_session_id: None,
    })
    .expect("bind L1")
}

fn arm_app(app: &mut AppView, session_id: &str) {
    let id = AgentId(0);
    if let Some(agent) = app.agents.get_mut(&id) {
        agent.session.session_id = Some(acp::SessionId(Arc::from(session_id)));
        agent.bus_arm.connect(session_id, CLIENT);
    }
}

fn origin_id(session_id: &str, verb: &str) -> String {
    format!(
        "{session_id}-{verb}-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn act_request<'a>(
    runtime: &'a Path,
    home: &'a Path,
    state: &'a Path,
    session_id: &'a str,
    origin: &'a str,
    text: &'a str,
) -> ActRequest<'a> {
    ActRequest {
        xdg_runtime_dir: runtime,
        grok_home: home,
        xdg_state_home: state,
        session_id,
        client: CLIENT,
        origin_id: origin,
        text,
        target_layer: SessionLayer::L1,
    }
}

/// `accept` waits for TUI apply, so poll on this thread while the act runs on another.
fn wait_act<F>(app: &mut AppView, f: F) -> Result<act::ActAccepted, ActError>
where
    F: FnOnce() -> Result<act::ActAccepted, ActError> + Send,
{
    std::thread::scope(|s| {
        let handle = s.spawn(f);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !handle.is_finished() {
            let _ = crate::app::bus_adapter::poll(app);
            if Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = crate::app::bus_adapter::poll(app);
        handle.join().expect("act thread joined")
    })
}

struct ArmedBus {
    _home: TempDir,
    _runtime: TempDir,
    _state: TempDir,
    _g1: EnvGuard,
    _g2: EnvGuard,
    _g3: EnvGuard,
    _listener: SessionListener,
    runtime: PathBuf,
    home: PathBuf,
    state: PathBuf,
    session_id: String,
    app: AppView,
}

fn arm_bus(prefix: &str) -> ArmedBus {
    let home = TempDir::new(&format!("{prefix}-home"));
    let runtime = TempDir::new(&format!("{prefix}-run"));
    let state = TempDir::new(&format!("{prefix}-state"));
    let g1 = EnvGuard::set("GROK_HOME", &home.0);
    let g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id(prefix);
    let listener = bind_l1(&runtime.0, &home.0, &session_id);
    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    ArmedBus {
        runtime: runtime.0.clone(),
        home: home.0.clone(),
        state: state.0.clone(),
        session_id,
        app,
        _home: home,
        _runtime: runtime,
        _state: state,
        _g1: g1,
        _g2: g2,
        _g3: g3,
        _listener: listener,
    }
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_key_reply_reports_effect_after_tui_applies_it() {
    let mut bus = arm_bus("key");
    let origin = origin_id(&bus.session_id, "key");
    let runtime = bus.runtime.clone();
    let home = bus.home.clone();
    let state = bus.state.clone();
    let session_id = bus.session_id.clone();
    let accepted = wait_act(&mut bus.app, || {
        act::key(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "a",
        ))
    })
    .expect("bus key must be accepted when armed");
    assert!(
        accepted.applied,
        "key reply must wait until the TUI applies it, got applied=false effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "key_sent");
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_single_escape_reports_cancel_needs_second_press() {
    let mut bus = arm_bus("esc");
    bus.app
        .agents
        .get_mut(&AgentId(0))
        .expect("agent")
        .session
        .state = AgentState::TurnRunning;
    let origin = origin_id(&bus.session_id, "esc");
    let runtime = bus.runtime.clone();
    let home = bus.home.clone();
    let state = bus.state.clone();
    let session_id = bus.session_id.clone();
    let accepted = wait_act(&mut bus.app, || {
        act::key(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "Escape",
        ))
    })
    .expect("first Escape must be accepted");
    assert!(
        accepted.applied,
        "first Escape must apply, got effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "cancel_needs_second_press");
    assert!(
        bus.app
            .agents
            .get(&AgentId(0))
            .expect("agent")
            .session
            .state
            .is_turn_running(),
        "a single Escape must not cancel the turn"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_unknown_key_name_is_refused() {
    let bus = arm_bus("unk");
    let origin = origin_id(&bus.session_id, "unk");
    let err = act::key(act_request(
        &bus.runtime,
        &bus.home,
        &bus.state,
        &bus.session_id,
        &origin,
        "not-a-key",
    ))
    .expect_err("unknown key names must be refused before TUI apply");
    assert!(
        matches!(err, ActError::UnknownKey { .. }),
        "expected UnknownKey, got {err:?}"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_interject_while_children_running_reports_its_effect() {
    let mut bus = arm_bus("inj");
    {
        let agent = bus.app.agents.get_mut(&AgentId(0)).expect("agent");
        agent.session.state = AgentState::TurnRunning;
        // A live child pane is what look reports as children_running.
        agent.subagent_views.insert(
            format!("{}-l2", bus.session_id),
            crate::app::subagent::SubagentView::default(),
        );
    }
    let origin = origin_id(&bus.session_id, "inj");
    let runtime = bus.runtime.clone();
    let home = bus.home.clone();
    let state = bus.state.clone();
    let session_id = bus.session_id.clone();
    let text = "bus-interject-while-children";
    let accepted = wait_act(&mut bus.app, || {
        act::interject(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .expect("interject must be accepted while children run");
    assert!(
        accepted.applied,
        "interject reply must wait until TUI apply, got effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "interjected");
    let agent = bus.app.agents.get(&AgentId(0)).expect("agent");
    assert!(
        !agent.self_interjection_ids.is_empty(),
        "bus interject must be a real Interject dispatch, not only local paint"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_on_idle_l1_starts_a_turn() {
    let mut bus = arm_bus("qidle");
    assert!(
        bus.app
            .agents
            .get(&AgentId(0))
            .expect("agent")
            .session
            .state
            .is_idle(),
        "fixture L1 must start idle"
    );
    let origin = origin_id(&bus.session_id, "qidle");
    let runtime = bus.runtime.clone();
    let home = bus.home.clone();
    let state = bus.state.clone();
    let session_id = bus.session_id.clone();
    let text = "bus-queue-idle-start";
    let accepted = wait_act(&mut bus.app, || {
        act::queue(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .expect("queue on idle L1 must be accepted");
    assert!(
        accepted.applied,
        "queue reply must wait until TUI apply, got effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "turn_started");
    let agent = bus.app.agents.get(&AgentId(0)).expect("agent");
    assert!(
        agent.session.state.is_turn_running(),
        "queue on idle L1 must drain into a started turn"
    );
}

#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_while_turn_running_waits_for_turn_end() {
    let mut bus = arm_bus("qrun");
    bus.app
        .agents
        .get_mut(&AgentId(0))
        .expect("agent")
        .session
        .state = AgentState::TurnRunning;
    let origin = origin_id(&bus.session_id, "qrun");
    let runtime = bus.runtime.clone();
    let home = bus.home.clone();
    let state = bus.state.clone();
    let session_id = bus.session_id.clone();
    let text = "bus-queue-while-running";
    let accepted = wait_act(&mut bus.app, || {
        act::queue(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .expect("queue while a turn is running must be accepted");
    assert!(
        accepted.applied,
        "queue reply must wait until TUI apply, got effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "queued");
    let agent = bus.app.agents.get(&AgentId(0)).expect("agent");
    assert!(
        agent.session.state.is_turn_running(),
        "queue while running must not start a second turn"
    );
    assert!(
        agent
            .session
            .pending_prompts
            .iter()
            .any(|p| p.text.contains(text)),
        "queued text must wait on pending_prompts until turn end"
    );
}
