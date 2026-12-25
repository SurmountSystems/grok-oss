//! E2: bus act replies wait for the TUI, then report `applied` plus `effect`.
//!
//! Frozen F1 (`bus_press_control` / `bus_queue_act`) returns
//! `Result<Vec<Effect>, BusControlError>` with `BusControlError::NoSuchControl`
//! only (no F1 `UnknownKey`). The adapter maps those F1 results onto
//! `ActAccepted.applied` and the spec labels:
//! `typed`, `key_sent`, `cancel_needs_second_press`, `turn_cancelled`,
//! `queued`, `turn_started`, `interjected`, `unknown_key`, `not_applied_timeout`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serial_test::serial;
use xai_grok_shell::session_bus::act::{self, ActAccepted, ActEffect, ActError, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, SessionLookState, bind_session_socket,
};

use crate::app::actions::Effect;
use crate::app::agent::{AgentId, AgentState};
use crate::app::agent_view::ActivePane;
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView};

const CLIENT: &str = "elephant";

/// Spec labels `ActAccepted.effect` must be able to report.
const ACT_REPLY_LABELS: &[&str] = &[
    "typed",
    "key_sent",
    "cancel_needs_second_press",
    "turn_cancelled",
    "queued",
    "turn_started",
    "interjected",
    "unknown_key",
    "not_applied_timeout",
];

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

fn active_agent_id(app: &AppView) -> AgentId {
    match app.active_view {
        ActiveView::Agent(id) => id,
        _ => panic!("E2 act-reply tests need an agent view"),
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

fn origin_id(session_id: &str, verb: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("{session_id}-{verb}-{}", N.fetch_add(1, Ordering::Relaxed))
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
fn wait_act<F>(app: &mut AppView, f: F) -> Result<ActAccepted, ActError>
where
    F: FnOnce() -> Result<ActAccepted, ActError> + Send,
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

struct LiveActFixture {
    home: TempDir,
    xdg: TempDir,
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
        xdg,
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

fn cloned_paths(fx: &LiveActFixture) -> (PathBuf, PathBuf, PathBuf, String) {
    (
        fx.xdg.to_path_buf(),
        fx.home.to_path_buf(),
        fx.state.to_path_buf(),
        fx.session_id.clone(),
    )
}

fn assert_applied_effect(accepted: &ActAccepted, expected: &str, contract: &str) {
    assert!(
        ACT_REPLY_LABELS.contains(&accepted.effect.as_str()),
        "{contract} effect {} is not a spec ActAccepted label",
        accepted.effect.as_str()
    );
    assert!(
        accepted.applied,
        "{contract} got applied=false effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(
        accepted.effect.as_str(),
        expected,
        "{contract} got effect={}",
        accepted.effect.as_str()
    );
    assert_ne!(
        accepted.effect.as_str(),
        "not_applied_timeout",
        "{contract} a live apply must not report not_applied_timeout"
    );
}

/// Named effects the act reply must be able to report. Exhaustiveness is the list.
#[test]
fn named_act_reply_effects_use_the_spec_labels() {
    assert_eq!(ActEffect::Typed.as_str(), "typed");
    assert_eq!(ActEffect::KeySent.as_str(), "key_sent");
    assert_eq!(
        ActEffect::CancelNeedsSecondPress.as_str(),
        "cancel_needs_second_press"
    );
    assert_eq!(ActEffect::TurnCancelled.as_str(), "turn_cancelled");
    assert_eq!(ActEffect::Queued.as_str(), "queued");
    assert_eq!(ActEffect::TurnStarted.as_str(), "turn_started");
    assert_eq!(ActEffect::Interjected.as_str(), "interjected");
    assert_eq!(ActEffect::UnknownKey.as_str(), "unknown_key");
    assert_eq!(ActEffect::NotAppliedTimeout.as_str(), "not_applied_timeout");
    let labels: Vec<&str> = [
        ActEffect::Typed,
        ActEffect::KeySent,
        ActEffect::CancelNeedsSecondPress,
        ActEffect::TurnCancelled,
        ActEffect::Queued,
        ActEffect::TurnStarted,
        ActEffect::Interjected,
        ActEffect::UnknownKey,
        ActEffect::NotAppliedTimeout,
    ]
    .into_iter()
    .map(ActEffect::as_str)
    .collect();
    assert_eq!(labels, ACT_REPLY_LABELS);
}

/// E2: after the live TUI applies a bus key, the act reply reports applied + key_sent.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_key_reply_reports_effect_after_tui_applies_it() {
    const CONTRACT: &str = "act::key waits until the live TUI applies the key and replies ActAccepted applied plus key_sent.";
    let mut fx = live_act_fixture("kr");
    let origin = origin_id(&fx.session_id, "key");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let accepted = wait_act(&mut fx.app, || {
        act::key(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "a",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} key must be accepted when armed: {err:?}"));
    assert_applied_effect(&accepted, "key_sent", CONTRACT);
}

/// E2: one Escape is applied and reports cancel_needs_second_press, not turn_cancelled.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_single_escape_reports_cancel_needs_second_press() {
    const CONTRACT: &str =
        "A single Escape via act::key replies ActAccepted applied plus cancel_needs_second_press.";
    let mut fx = live_act_fixture("esc");
    let id = active_agent_id(&fx.app);
    fx.app.agents.get_mut(&id).expect("agent").session.state = AgentState::TurnRunning;
    let origin = origin_id(&fx.session_id, "esc");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let accepted = wait_act(&mut fx.app, || {
        act::key(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "Escape",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} first Escape must be accepted: {err:?}"));
    assert_applied_effect(&accepted, "cancel_needs_second_press", CONTRACT);
    assert_ne!(
        accepted.effect.as_str(),
        "turn_cancelled",
        "{CONTRACT} one Escape must not report turn_cancelled"
    );
    assert!(
        fx.app
            .agents
            .get(&id)
            .expect("agent")
            .session
            .state
            .is_turn_running(),
        "{CONTRACT} a single Escape must not cancel the turn"
    );
}

/// E2: an unknown key name is refused before TUI apply.
///
/// Unknown keys are `ActError::UnknownKey` (wire `unknown_key`), not a frozen
/// F1 `BusControlError` variant.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_unknown_key_name_is_refused() {
    const CONTRACT: &str =
        "act::key refuses an unknown key name with ActError::UnknownKey (unknown_key).";
    let fx = live_act_fixture("unk");
    let origin = origin_id(&fx.session_id, "unk");
    let err = act::key(act_request(
        &fx.xdg,
        &fx.home,
        &fx.state,
        &fx.session_id,
        &origin,
        "NotAKey",
    ))
    .expect_err(CONTRACT);
    assert!(
        matches!(err, ActError::UnknownKey { .. }),
        "{CONTRACT} expected ActError::UnknownKey, got {err:?}"
    );
    assert_eq!(err.code(), "unknown_key", "{CONTRACT} wire code {err:?}");
}

/// E2: interject while nested agents run replies applied plus interjected.
///
/// When L1 is children_running and the text does not uniquely name a live L2,
/// Action::Interject targets the L1 session. Wait miss is not_applied_timeout.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_interject_while_children_running_reports_its_effect() {
    const CONTRACT: &str = "act::interject while nested L2s run replies ActAccepted applied plus interjected (or not_applied_timeout).";
    let mut fx = live_act_fixture("inj");
    let id = active_agent_id(&fx.app);
    {
        let agent = fx.app.agents.get_mut(&id).expect("agent");
        let child_sid = format!("{}-l2", fx.session_id);
        let mut child = make_agent();
        child.session.state = AgentState::TurnRunning;
        child.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
            child_sid.as_str(),
        ));
        agent.insert_test_child(child_sid, Box::new(child));
    }
    let origin = origin_id(&fx.session_id, "inj");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let text = "bus-interject-while-children";
    let accepted = wait_act(&mut fx.app, || {
        act::interject(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} interject must be accepted: {err:?}"));
    let label = accepted.effect.as_str();
    assert!(
        ACT_REPLY_LABELS.contains(&label),
        "{CONTRACT} effect {label} is not a spec ActAccepted label"
    );
    assert!(
        label == "interjected" || label == "not_applied_timeout",
        "{CONTRACT} got applied={} effect={label}",
        accepted.applied
    );
    if label == "interjected" {
        assert!(
            accepted.applied,
            "{CONTRACT} interjected must set applied=true"
        );
        let agent = fx.app.agents.get(&id).expect("agent");
        assert!(
            !agent.self_interjection_ids.is_empty(),
            "{CONTRACT} bus interject must be a real Interject dispatch, not only local paint"
        );
        assert!(
            fx.app.pending_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendInterject { session_id: sid, .. }
                    if sid.0.as_ref() == fx.session_id
            )),
            "{CONTRACT} SendInterject must target the L1 session when the text does not uniquely name a live L2; got {:?}",
            fx.app.pending_effects
        );
    }
}

/// E2: queue on an idle L1 starts a turn (applied plus turn_started).
#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_on_idle_l1_starts_a_turn() {
    const CONTRACT: &str =
        "act::queue on an idle L1 replies ActAccepted applied plus turn_started.";
    let mut fx = live_act_fixture("qid");
    let id = active_agent_id(&fx.app);
    assert!(
        fx.app
            .agents
            .get(&id)
            .expect("agent")
            .session
            .state
            .is_idle(),
        "{CONTRACT} fixture L1 must start idle"
    );
    let origin = origin_id(&fx.session_id, "qid");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let text = "bus-queue-idle-start";
    let accepted = wait_act(&mut fx.app, || {
        act::queue(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} queue on idle L1 must be accepted: {err:?}"));
    assert_applied_effect(&accepted, "turn_started", CONTRACT);
    assert!(
        fx.app
            .agents
            .get(&id)
            .expect("agent")
            .session
            .state
            .is_turn_running(),
        "{CONTRACT} queue on idle L1 must drain into a started turn"
    );
}

/// E2: queue while a turn is running waits for turn end (applied plus queued).
#[test]
#[serial(eyes_live_grok_home)]
fn bus_queue_while_turn_running_waits_for_turn_end() {
    const CONTRACT: &str = "act::queue while a turn is running replies ActAccepted applied plus queued and does not start a second turn.";
    let mut fx = live_act_fixture("qrun");
    let id = active_agent_id(&fx.app);
    fx.app.agents.get_mut(&id).expect("agent").session.state = AgentState::TurnRunning;
    let origin = origin_id(&fx.session_id, "qrun");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let text = "bus-queue-while-running";
    let accepted = wait_act(&mut fx.app, || {
        act::queue(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            text,
        ))
    })
    .unwrap_or_else(|err| {
        panic!("{CONTRACT} queue while a turn is running must be accepted: {err:?}")
    });
    assert_applied_effect(&accepted, "queued", CONTRACT);
    assert_ne!(
        accepted.effect.as_str(),
        "turn_started",
        "{CONTRACT} must wait for turn end, not start a turn"
    );
    let agent = fx.app.agents.get(&id).expect("agent");
    assert!(
        agent.session.state.is_turn_running(),
        "{CONTRACT} queue while running must not start a second turn"
    );
    assert!(
        agent
            .session
            .pending_prompts
            .iter()
            .any(|p| p.text.contains(text)),
        "{CONTRACT} queued text must wait on pending_prompts until turn end"
    );
}
