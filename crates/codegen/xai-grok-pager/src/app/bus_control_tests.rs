//! S5 red tests: bus type / key / touch / scroll drive the real TUI.
//!
//! `bus_injected_keys_do_not_trip_operator_preemption` lives in
//! `bus_origin_tests.rs` (S0 inject). Do not duplicate it here.
//! Connecting is the arm. Plan-panel Approve has no bus path.

use crate::app::agent::AgentId;
use crate::app::agent_view::ActivePane;
use crate::app::app_view::tests::test_app_with_agent;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::cli::PagerArgs;
use crate::app::eyes::SessionUiState;
use crate::scrollback::RenderBlock;
use crate::views::file_search::line_viewer::SelectedPlanCta;
use clap::Parser;
use serial_test::serial;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket,
};

const CLIENT: &str = "elephant";
const TYPED: &str = "hello-from-bus";
/// Composer text for the `/plan` slash live-submit contract. Not `/plan --soft`.
const PLAN_SLASH: &str = "/plan update the auth gate please";
const PLAN_DESC: &str = "update the auth gate please";

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("grok-s5-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
    std::fs::write(
        home.join("config.toml"),
        format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n"),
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

fn arm_named_agent(app: &mut AppView, id: AgentId, session_id: &str) {
    let agent = app.agents.get_mut(&id).expect("agent");
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        session_id,
    ));
    agent
        .bus_arm
        .connect(session_id, CLIENT, true)
        .expect("Connecting is the arm");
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
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("t");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    assert!(
        app.composer_text().is_empty(),
        "fixture composer must start empty"
    );

    let origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime.0,
        &home.0,
        &state.0,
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

/// S5: bus key Enter submits the real prompt when armed. Connecting is the arm.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_key_enter_submits_the_real_prompt_when_armed() {
    let home = TempDir::new("key-home");
    let runtime = TempDir::new("key-run");
    let state = TempDir::new("key-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("k");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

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
        &runtime.0,
        &home.0,
        &state.0,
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
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("t");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime.0,
        &home.0,
        &state.0,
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
        &runtime.0,
        &home.0,
        &state.0,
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

/// `/plan ...` plus bus Enter must take the live submit path, not sit queued with prompt ack and no handle_prompt.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_type_plan_slash_then_enter_takes_live_submit_not_ack_stall_without_handle_prompt() {
    let home = TempDir::new("plan-enter-home");
    let runtime = TempDir::new("plan-enter-run");
    let state = TempDir::new("plan-enter-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("p");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);

    let type_origin = origin_id(&session_id, "type");
    act::type_text(act_request(
        &runtime.0,
        &home.0,
        &state.0,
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
        &runtime.0,
        &home.0,
        &state.0,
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

/// S5: bus touch Revise / Comment / Exit drive the real plan panel.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_touch_revise_comment_exit_drive_the_real_plan_panel() {
    for label in ["revise", "comment", "exit"] {
        let home = TempDir::new(&format!("touch-{label}-home"));
        let runtime = TempDir::new(&format!("touch-{label}-run"));
        let state = TempDir::new(&format!("touch-{label}-state"));
        let _g1 = EnvGuard::set("GROK_HOME", &home.0);
        let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
        let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
        write_bus_config(&home.0, true);
        let session_id = unique_session_id("r");
        let _listener = bind_l1(&runtime.0, &home.0, &session_id);

        let mut app = test_app_with_agent();
        arm_app(&mut app, &session_id);
        park_isolated_preview(&mut app);

        let origin = origin_id(&session_id, label);
        act::touch(act_request(
            &runtime.0,
            &home.0,
            &state.0,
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

/// S5: bus touch Approve is rejected; plan Approve has no bus path.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_touch_approve_is_rejected_and_plan_approve_has_no_bus_path() {
    let clap_err = PagerArgs::try_parse_from(["grok-oss", "eyes", "touch", "approve"]);
    assert!(
        clap_err.is_err(),
        "eyes touch approve must not parse; plan Approve has no bus path"
    );
    let bus_clap = PagerArgs::try_parse_from(["grok-oss", "bus", "touch", "approve"]);
    assert!(
        bus_clap.is_err(),
        "bus touch approve must not parse; plan Approve has no bus path"
    );

    let home = TempDir::new("approve-home");
    let runtime = TempDir::new("approve-run");
    let state = TempDir::new("approve-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("a");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

    let mut app = test_app_with_agent();
    arm_app(&mut app, &session_id);
    park_isolated_preview(&mut app);

    let origin = origin_id(&session_id, "approve");
    let err = act::touch(act_request(
        &runtime.0,
        &home.0,
        &state.0,
        &session_id,
        &origin,
        "approve",
    ))
    .expect_err("bus touch Approve must be rejected; plan Approve has no bus path");
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
        msg.contains("approve"),
        "rejection must name Approve, not a generic miss: {err}"
    );
    assert!(
        !crate::app::bus_adapter::poll(&mut app),
        "poll must not apply plan Approve"
    );
    let agent = app.active_agent().expect("agent");
    assert!(
        !agent.plan_decision_resolved,
        "plan Approve has no bus path"
    );
    assert!(
        agent.plan_approval_view.is_some(),
        "rejected Approve must leave Isolated Preview parked"
    );
}

/// S5: bus scroll moves the real transcript and the plan body.
#[test]
#[serial(eyes_live_grok_home)]
fn bus_scroll_moves_the_real_transcript_and_plan_body() {
    let home = TempDir::new("scroll-home");
    let runtime = TempDir::new("scroll-run");
    let state = TempDir::new("scroll-state");
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("s");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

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
        &runtime.0,
        &home.0,
        &state.0,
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
    let _g1 = EnvGuard::set("GROK_HOME", &home.0);
    let _g2 = EnvGuard::set("XDG_RUNTIME_DIR", &runtime.0);
    let _g3 = EnvGuard::set("XDG_STATE_HOME", &state.0);
    write_bus_config(&home.0, true);
    let session_id = unique_session_id("nf");
    let _listener = bind_l1(&runtime.0, &home.0, &session_id);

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
        &runtime.0,
        &home.0,
        &state.0,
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
    let chip_before = agent.bus_arm.status_chip().map(str::to_owned);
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
    let chip_after = app
        .agents
        .get(&id)
        .expect("agent 0")
        .bus_arm
        .status_chip()
        .map(str::to_owned);
    assert_eq!(
        chip_after, chip_before,
        "a bus read stamps last_activity_at without changing the chip string"
    );
    assert!(
        crate::app::bus_adapter::poll(&mut app),
        "a bus read on an armed session must make poll request a redraw; poll_connects returning pulsing must not be discarded"
    );
}
