//! Session Bus quit and plan-review focus contracts (issues #312 and #314).
//!
//! #312: the bus can quit an L1 gracefully. `bus quit` and `bus key` with
//! Ctrl+C, Ctrl+Shift+C or Ctrl+Q go through the act gate and the reply
//! says the session is exiting.
//! #314: `bus type` must not land silently in the plan comment box while
//! the plan review screen has focus. It is refused with `plan_review_open`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serial_test::serial;
use xai_grok_shell::session_bus::act::{self, ActAccepted, ActError, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    AcceptedBus, BindRequest, SendActError, SessionLayer, SessionListener, SessionLookState,
    bind_session_socket, send_type,
};

use crate::acp::model_state::ModelState;
use crate::acp::tracker::AcpUpdateTracker;
use crate::app::actions::Effect;
use crate::app::agent::{AgentId, AgentSession, AgentState};
use crate::app::agent_view::ActivePane;
use crate::app::agent_view::AgentView;
use crate::app::agent_view::test_fixtures::make_plan_approval_view_state;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView};
use crate::scrollback::state::ScrollbackState;
use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};

const CLIENT: &str = "elephant";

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

fn composer(app: &AppView) -> String {
    let id = active_agent_id(app);
    app.agents
        .get(&id)
        .map(|agent| agent.prompt.text().to_string())
        .unwrap_or_default()
}

fn has_quit_effect(app: &AppView) -> bool {
    app.pending_effects
        .iter()
        .any(|effect| matches!(effect, Effect::Quit))
}

fn open_plan_review(app: &mut AppView) {
    let id = active_agent_id(app);
    let agent = app.agents.get_mut(&id).expect("agent");
    agent.plan_approval_view = Some(make_plan_approval_view_state());
    assert_eq!(
        agent.plan_approval_view.as_ref().map(|pav| pav.focus),
        Some(PlanApprovalFocus::Preview),
        "fixture: a freshly opened plan review has the plan preview focused"
    );
}

fn insert_second_tab(app: &mut AppView) -> AgentId {
    let other_id = AgentId(1);
    let mut other = AgentView::new(
        AgentSession {
            id: other_id,
            acp_tx: app.acp_tx.clone(),
            session_id: Some("other-session".into()),
            models: ModelState::default(),
            state: AgentState::Idle,
            tracker: AcpUpdateTracker::new(),
            cwd: std::path::PathBuf::from("/tmp"),
            is_worktree: false,
            forked_from: None,
            pending_prompts: std::collections::VecDeque::new(),
            next_queue_id: 0,
            yolo_mode: false,
            auto_mode: false,
            prompt_history: Vec::new(),
            prompt_history_loading: false,
            loading_replay: false,
            restore_degree: None,
            rate_limited: false,
            model_incompatible: false,
            credit_limit_blocked: false,
            free_usage_blocked: false,
            available_commands: Vec::new(),
            available_commands_generation: 0,
            available_tools: None,
            model_switch_pending: false,
            hook_block_hold: false,
            blocked_prompt: None,
            user_model_preference: None,
            deferred_model_switch: None,
            bg_tasks: std::collections::BTreeMap::new(),
            bg_tool_call_to_task: std::collections::HashMap::new(),
            scheduled_tasks: std::collections::HashMap::new(),
            in_flight_prompt: None,
            compact_held_prompt: None,
            current_prompt_id: None,
            last_prompt_id: None,
            created_via_new: false,
            session_notes: crate::app::agent::SessionNotes::default(),
        },
        ScrollbackState::new(),
    );
    other.active_pane = ActivePane::Prompt;
    app.agents.insert(other_id, other);
    other_id
}

/// #312: `bus quit` quits the live L1 the same way the pager's own quit does,
/// and the reply names the effect `session_exiting`.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_quit_reports_session_exiting_and_quits_the_tui() {
    const CONTRACT: &str =
        "bus quit is accepted when allow_act is true, quits the TUI, and replies session_exiting.";
    let mut fx = live_act_fixture("q");
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "quit");
    let accepted = wait_act(&mut fx.app, || {
        act::quit(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} quit must be accepted: {err}"));
    assert!(
        accepted.applied,
        "{CONTRACT} applied=false effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "session_exiting", "{CONTRACT}");
    assert!(
        has_quit_effect(&fx.app),
        "{CONTRACT} effects={:?}",
        fx.app.pending_effects
    );
}

/// #312: with two tabs, `bus quit` closes only the addressed tab.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_quit_with_two_tabs_closes_only_the_addressed_tab() {
    const CONTRACT: &str =
        "bus quit with two tabs closes only the addressed tab and replies tab_closed.";
    let mut fx = live_act_fixture("qt");
    let addressed = active_agent_id(&fx.app);
    let other = insert_second_tab(&mut fx.app);
    assert_eq!(fx.app.agents.len(), 2);
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "quit");
    let accepted = wait_act(&mut fx.app, || {
        act::quit(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} quit must be accepted: {err}"));
    assert!(
        accepted.applied,
        "{CONTRACT} applied=false effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "tab_closed", "{CONTRACT}");
    assert!(
        !has_quit_effect(&fx.app),
        "{CONTRACT} closing one tab must not quit the TUI; effects={:?}",
        fx.app.pending_effects
    );
    assert!(
        !fx.app.agents.contains_key(&addressed),
        "{CONTRACT} addressed tab must be gone"
    );
    assert!(
        fx.app.agents.contains_key(&other),
        "{CONTRACT} the other tab must remain"
    );
    assert_eq!(fx.app.agents.len(), 1, "{CONTRACT}");
}

/// #312: `bus quit` with all-tabs quits the whole TUI even when two tabs are open.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_quit_all_tabs_exits_the_process() {
    const CONTRACT: &str = "bus quit with all-tabs exits the process and replies session_exiting.";
    let mut fx = live_act_fixture("qa");
    let _other = insert_second_tab(&mut fx.app);
    assert_eq!(fx.app.agents.len(), 2);
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "quit");
    let accepted = wait_act(&mut fx.app, || {
        act::quit(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "all-tabs",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} quit must be accepted: {err}"));
    assert!(
        accepted.applied,
        "{CONTRACT} applied=false effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "session_exiting", "{CONTRACT}");
    assert!(
        has_quit_effect(&fx.app),
        "{CONTRACT} effects={:?}",
        fx.app.pending_effects
    );
}

/// #312: Hunter's pager quit keys are Ctrl+C, Ctrl+Shift+C and Ctrl+Q. Every one
/// of them must quit over `bus key`, not return unknown_key.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_key_ctrl_c_ctrl_shift_c_and_ctrl_q_each_quit_the_session() {
    for name in ["ctrl+c", "ctrl+shift+c", "ctrl+q", "Ctrl+Q", "C-q"] {
        let contract = format!("bus key {name} must quit the session and reply session_exiting.");
        let mut fx = live_act_fixture("kq");
        let (runtime, home, state, session_id) = cloned_paths(&fx);
        let origin = origin_id(&session_id, "key");
        let accepted = wait_act(&mut fx.app, || {
            act::key(act_request(
                &runtime,
                &home,
                &state,
                &session_id,
                &origin,
                name,
            ))
        })
        .unwrap_or_else(|err| panic!("{contract} got error {}: {err}", err.code()));
        assert!(
            accepted.applied,
            "{contract} applied=false effect={}",
            accepted.effect.as_str()
        );
        assert_eq!(accepted.effect.as_str(), "session_exiting", "{contract}");
        assert!(
            has_quit_effect(&fx.app),
            "{contract} effects={:?}",
            fx.app.pending_effects
        );
    }
}

/// #312: quit is an act. With allow_act false it is refused like every other act.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_quit_is_refused_when_act_is_disabled() {
    let mut fx = live_act_fixture("qd");
    write_bus_config(&fx.home, false);
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "quit");
    let err = wait_act(&mut fx.app, || {
        act::quit(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "",
        ))
    })
    .expect_err("quit with allow_act false must be refused");
    assert_eq!(err.code(), "act_disabled");
    assert!(
        !has_quit_effect(&fx.app),
        "a refused quit must not quit the TUI"
    );
}

/// #314: with the plan review screen focused on the plan, `bus type` is refused
/// with plan_review_open. The text must not reach the composer or a comment box.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_while_plan_review_has_focus_is_refused_with_plan_review_open() {
    const CONTRACT: &str = "bus type while the plan review screen has the plan focused must not land anywhere and must report plan_review_open.";
    const TYPED: &str = "Restart wave 2 from the approved plan.\n\nSecond paragraph.";
    let mut fx = live_act_fixture("pr");
    open_plan_review(&mut fx.app);
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "type");
    let accepted = wait_act(&mut fx.app, || {
        act::type_text(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            TYPED,
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} in-process type returns a reply, got {err}"));
    assert!(
        !accepted.applied,
        "{CONTRACT} got applied=true effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "plan_review_open", "{CONTRACT}");
    assert!(
        !composer(&fx.app).contains("Restart wave 2"),
        "{CONTRACT} composer={:?}",
        composer(&fx.app)
    );
    let id = active_agent_id(&fx.app);
    let agent = fx.app.agents.get(&id).expect("agent");
    let pav = agent
        .plan_approval_view
        .as_ref()
        .expect("review stays open");
    assert_eq!(
        pav.focus,
        PlanApprovalFocus::Preview,
        "{CONTRACT} focus moved"
    );
    assert!(
        pav.commenting_range.is_none(),
        "{CONTRACT} a comment was opened"
    );
}

/// #314: after `bus touch revise` the plan text box has focus, so typing is allowed.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_after_touch_revise_types_into_the_plan_box() {
    const CONTRACT: &str = "After touch revise focuses the plan text box, bus type is not refused.";
    let mut fx = live_act_fixture("pv");
    open_plan_review(&mut fx.app);
    let id = active_agent_id(&fx.app);
    let _ = fx
        .app
        .agents
        .get_mut(&id)
        .expect("agent")
        .focus_plan_prompt(PlanPromptIntent::Revise);
    let (runtime, home, state, session_id) = cloned_paths(&fx);
    let origin = origin_id(&session_id, "type");
    let accepted = wait_act(&mut fx.app, || {
        act::type_text(act_request(
            &runtime,
            &home,
            &state,
            &session_id,
            &origin,
            "tighten step 1",
        ))
    })
    .unwrap_or_else(|err| panic!("{CONTRACT} {err}"));
    assert!(
        accepted.applied,
        "{CONTRACT} effect={}",
        accepted.effect.as_str()
    );
    assert_eq!(accepted.effect.as_str(), "typed", "{CONTRACT}");
    assert!(composer(&fx.app).contains("tighten step 1"), "{CONTRACT}");
}

/// Accept one act frame from `listener` and hand it to the live socket handler.
fn serve_one_socket_act(listener: &SessionListener, app: &AppView, session_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match listener.try_accept_bus() {
            Some(AcceptedBus::Act(pending)) => {
                act::with_skip_apply_wait(|| {
                    crate::app::bus_listen::handle_socket_act(app, session_id, pending)
                });
                return;
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("no act frame reached the live socket");
}

/// #314: the CLI path. `grok-oss bus type` goes over the session socket. While
/// the plan review has the plan focused the reply is `error: plan_review_open`,
/// so `--submit` never presses Enter after it.
#[test]
#[serial(eyes_live_grok_home)]
fn socket_bus_type_replies_plan_review_open_while_plan_review_has_focus() {
    let mut fx = live_act_fixture("sp");
    open_plan_review(&mut fx.app);
    let (runtime, _home, _state, session_id) = cloned_paths(&fx);
    let sid = session_id.clone();
    let client = std::thread::spawn(move || {
        send_type(
            &runtime,
            &sid,
            "type",
            CLIENT,
            "sock-type-1",
            "Restart wave 2",
        )
    });
    serve_one_socket_act(&fx._listener, &fx.app, &session_id);
    match client.join().expect("client thread") {
        Err(SendActError::Refused { code }) => assert_eq!(code, "plan_review_open"),
        other => panic!("socket type with the plan review focused must be refused, got {other:?}"),
    }
}

/// #312: the CLI path for `grok-oss bus quit`. The live socket accepts the
/// `quit` method, replies ok, and the drain quits the TUI.
#[test]
#[serial(eyes_live_grok_home)]
fn socket_bus_quit_is_accepted_and_quits_the_tui() {
    let mut fx = live_act_fixture("sq");
    let (runtime, _home, _state, session_id) = cloned_paths(&fx);
    let sid = session_id.clone();
    let client =
        std::thread::spawn(move || send_type(&runtime, &sid, "quit", CLIENT, "sock-quit-1", ""));
    serve_one_socket_act(&fx._listener, &fx.app, &session_id);
    client
        .join()
        .expect("client thread")
        .unwrap_or_else(|err| panic!("socket quit must be accepted, got {err:?}"));
    let _ = crate::app::bus_adapter::poll(&mut fx.app);
    assert!(
        has_quit_effect(&fx.app),
        "effects={:?}",
        fx.app.pending_effects
    );
}

/// Issue #320: with a fake server returning 401 and an expired login, plain
/// `bus type` still replies ok, while the `--submit` Enter step replies
/// `error: auth_expired` instead of `io` (or silently succeeding).
#[test]
#[serial(eyes_live_grok_home)]
fn socket_bus_type_submit_replies_auth_expired_after_401_on_expired_login() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let mut fx = live_act_fixture("ae");
    let (runtime, home, _state, session_id) = cloned_paths(&fx);

    // Seed an expired OIDC login in the isolated GROK_HOME.
    let expired_auth = serde_json::json!({
        "key": "expired-test-token",
        "auth_mode": "oidc",
        "expires_at": "2020-01-01T00:00:00Z"
    });
    std::fs::write(
        home.join("auth.json"),
        serde_json::to_string(&expired_auth).expect("serialize expired auth"),
    )
    .expect("write expired auth.json");

    // Start a fake HTTP server that rejects the expired bearer with HTTP 401.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake 401 server");
    let addr = listener.local_addr().expect("fake 401 server addr");
    let server = std::thread::spawn(move || {
        if let Ok((mut conn, _)) = listener.accept() {
            let mut req_buf = [0u8; 512];
            let _ = conn.read(&mut req_buf);
            let body = r#"{"error":"Your session has expired"}"#;
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = conn.write_all(resp.as_bytes());
        }
    });

    // Hit the fake server with the expired login and confirm it returns 401.
    let mut probe = TcpStream::connect(addr).expect("connect fake 401 server");
    probe
        .write_all(b"POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer expired-test-token\r\nContent-Length: 0\r\n\r\n")
        .expect("write probe request");
    let mut resp_text = String::new();
    probe
        .read_to_string(&mut resp_text)
        .expect("read 401 response");
    server.join().expect("join fake 401 server");
    assert!(
        resp_text.starts_with("HTTP/1.1 401"),
        "expected 401, got {resp_text}"
    );

    // Surface the 401 terminal auth failure on the L1 session (ReAuthRequired banner).
    for agent in fx.app.agents.values_mut() {
        if agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
        {
            agent
                .scrollback
                .push_block(crate::scrollback::RenderBlock::session_event(
                    crate::scrollback::blocks::SessionEvent::ReAuthRequired,
                ));
        }
    }

    // Plain `bus type` without --submit must still succeed (`ok: type`).
    let rt_type = runtime.clone();
    let sid_type = session_id.clone();
    let type_client = std::thread::spawn(move || {
        send_type(
            &rt_type,
            &sid_type,
            "type",
            CLIENT,
            "sock-type-auth-1",
            "Restart wave 2",
        )
    });
    serve_one_socket_act(&fx._listener, &fx.app, &session_id);
    type_client
        .join()
        .expect("type client thread")
        .expect("plain bus type must still succeed when sign-in is expired");

    // The `--submit` Enter step must refuse with `auth_expired`, never `io` or Ok.
    let rt_key = runtime.clone();
    let sid_key = session_id.clone();
    let key_client = std::thread::spawn(move || {
        send_type(&rt_key, &sid_key, "key", CLIENT, "sock-key-auth-1", "Enter")
    });
    serve_one_socket_act(&fx._listener, &fx.app, &session_id);
    match key_client.join().expect("key client thread") {
        Err(SendActError::Refused { code }) => assert_eq!(code, "auth_expired"),
        other => panic!(
            "bus type --submit on an auth-expired session must reply auth_expired, got {other:?}"
        ),
    }
}
