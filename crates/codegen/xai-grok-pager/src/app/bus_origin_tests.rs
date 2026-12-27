//! Bus-injected keys skip `on_operator_tui_key`.
//!
//! `PasteProvenance` stays clipboard-only (`Terminal` / `X11Primary`). A
//! `PasteProvenance::Bus` variant is not the tag: a non-paste `Event::Key`
//! with a non-Terminal paste origin trips the existing debug assert.
//! Extract lands `crate::app::bus_origin::InputOrigin` as a sibling argument
//! on `AppView::handle_input_at_with_paste_provenance`. `InputOrigin::Bus`
//! skips Operator takeback. `InputOrigin::Terminal` still trips Ctrl+Shift+B
//! takeback. Public `handle_input` stays Operator/terminal origin.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::app::app_view::PasteProvenance;
use crate::app::bus_origin::InputOrigin;

const CONTRACT: &str = "A bus-origin key through handle_input_at_with_paste_provenance never disarms: ordinary keys do not disarm, and bus-origin Ctrl+Shift+B does not takeback.";
const TERMINAL_CONTRACT: &str = "An Operator terminal-origin Ctrl+Shift+B through handle_input_at_with_paste_provenance disarms: ordinary keys do not disarm; Ctrl+Shift+B takeback disarms and acts fail with preempted.";

struct TempHome(PathBuf);

impl TempHome {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "grok-bus-origin-{name}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(path.join("eyes")).unwrap();
        Self(path)
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct GrokHomeGuard {
    prev: Option<std::ffi::OsString>,
}

impl GrokHomeGuard {
    fn set(path: &Path) -> Self {
        let prev = std::env::var_os("GROK_HOME");
        // Safety: this test is serialized on eyes_live_grok_home and Drop restores.
        unsafe { std::env::set_var("GROK_HOME", path) };
        Self { prev }
    }
}

impl Drop for GrokHomeGuard {
    fn drop(&mut self) {
        // Safety: paired with `set`.
        unsafe {
            match self.prev.take() {
                Some(prev) => std::env::set_var("GROK_HOME", prev),
                None => std::env::remove_var("GROK_HOME"),
            }
        }
    }
}

fn press_key() -> Event {
    Event::Key(crossterm::event::KeyEvent::new_with_kind(
        KeyCode::Char('1'),
        KeyModifiers::NONE,
        KeyEventKind::Press,
    ))
}

fn takeback_key() -> Event {
    Event::Key(crossterm::event::KeyEvent::new_with_kind(
        KeyCode::Char('b'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        KeyEventKind::Press,
    ))
}

/// Same Press key the Operator preemption test uses, tagged bus origin.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn bus_injected_keys_do_not_trip_operator_preemption() {
    let home = TempHome::new("bus-key");
    let _grok_home = GrokHomeGuard::set(&home.0);
    let mut app = crate::app::app_view::tests::test_app_with_agent();
    app.agents
        .values_mut()
        .next()
        .expect("fixture agent")
        .bus_arm
        .connect("sess-bus", "test-client", true)
        .expect("connect records the client");
    let now = Instant::now();
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        now,
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    assert!(
        app.agents
            .values()
            .next()
            .expect("fixture agent")
            .bus_arm
            .is_armed(),
        "{CONTRACT} first bus-origin press disarmed"
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        now + crate::app::bus_arm::OPERATOR_TAKEOVER_WINDOW,
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &takeback_key(),
        now + crate::app::bus_arm::OPERATOR_TAKEOVER_WINDOW + std::time::Duration::from_millis(1),
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    let arm = &app.agents.values().next().expect("fixture agent").bus_arm;
    assert!(
        arm.is_armed(),
        "{CONTRACT} second same bus-origin press or bus-origin Ctrl+Shift+B disarmed"
    );
    arm.refuse_act_if_not_armed()
        .expect("bus-origin presses must leave acts allowed");
}

/// Terminal-origin keys disarm only on Ctrl+Shift+B takeback.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn terminal_origin_keys_still_trip_operator_preemption() {
    let home = TempHome::new("terminal-key");
    let _grok_home = GrokHomeGuard::set(&home.0);
    let mut app = crate::app::app_view::tests::test_app_with_agent();
    app.agents
        .values_mut()
        .next()
        .expect("fixture agent")
        .bus_arm
        .connect("sess-terminal", "test-client", true)
        .expect("connect records the client");
    let now = Instant::now();
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        now,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    assert!(
        app.agents
            .values()
            .next()
            .expect("fixture agent")
            .bus_arm
            .is_armed(),
        "{TERMINAL_CONTRACT} ordinary terminal press disarmed"
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        now + crate::app::bus_arm::OPERATOR_TAKEOVER_WINDOW,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    assert!(
        app.agents
            .values()
            .next()
            .expect("fixture agent")
            .bus_arm
            .is_armed(),
        "{TERMINAL_CONTRACT} second same ordinary press disarmed"
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &takeback_key(),
        now + crate::app::bus_arm::OPERATOR_TAKEOVER_WINDOW + std::time::Duration::from_millis(1),
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    let arm = &app.agents.values().next().expect("fixture agent").bus_arm;
    assert!(
        !arm.is_armed(),
        "{TERMINAL_CONTRACT} Ctrl+Shift+B takeback left the arm live"
    );
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("terminal-origin Ctrl+Shift+B must refuse acts");
    assert_eq!(
        err,
        crate::app::bus_arm::BusArmError::Preempted,
        "{TERMINAL_CONTRACT} Ctrl+Shift+B takeback must be preempted, not not_armed"
    );
}

/// Operator keystroke emits a preemption event so subscribed clients learn immediately.
#[cfg(unix)]
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn operator_keystroke_emits_preemption_event_for_subscribers() {
    use std::time::Duration;
    use xai_grok_shell::session_bus::events::{self, SubscribeRequest};
    use xai_grok_shell::session_bus::listen::{BindRequest, SessionLayer, bind_session_socket};

    let mut app = crate::app::app_view::tests::test_app_with_agent();
    // Bind temp is `{xdg}/grok-oss/{session_id}.sock.{pid}.tmp`. Linux
    // sun_path is 108 bytes. Pin under `/tmp` with prefix `e` so a long
    // `$TMPDIR` cannot overflow SUN_LEN. `as_nanos()` session ids overflowed.
    let xdg = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("short xdg runtime dir");
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let session_id = format!("epreem-{tick:x}");
    let bind_temp = xdg
        .path()
        .join("grok-oss")
        .join(format!("{session_id}.sock.{}.tmp", std::process::id()));
    assert!(
        bind_temp.as_os_str().len() < 108,
        "fixture bind temp path is {} bytes, Linux sun_path is 108: {bind_temp:?}",
        bind_temp.as_os_str().len()
    );
    let _listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: &session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1 so the event ring exists");

    let agent = app.agents.values_mut().next().expect("fixture agent");
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        &*session_id,
    ));
    agent
        .bus_arm
        .connect(&session_id, "test-client", true)
        .expect("Connect records the client; disconnect clears it");

    let home = TempHome::new("preempt-event");
    let sub = events::subscribe(SubscribeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: &home.0,
        session_id: &session_id,
        since_seq: None,
        max_tokens_per_min: Some(10_000),
    })
    .expect("subscribe before the Operator keystroke");

    let now = Instant::now();
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        now,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    assert!(
        sub.recv_timeout(Duration::from_millis(200)).is_err(),
        "ordinary Operator press must not emit a preemption event"
    );
    let _ = app.handle_input_at_with_paste_provenance(
        &takeback_key(),
        now + crate::app::bus_arm::OPERATOR_TAKEOVER_WINDOW,
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    let event = sub
        .recv_timeout(Duration::from_millis(200))
        .unwrap_or_else(|_| {
            panic!(
                "Operator Ctrl+Shift+B takeback must emit a preemption event immediately for subscribed clients"
            )
        });
    assert_eq!(
        event.kind, "error",
        "0015 4.10 preemption event kind is error, got {:?}",
        event.kind
    );
    assert_eq!(
        event.session, session_id,
        "preemption event must name the armed session"
    );
    assert!(
        event.summary.contains("preempted"),
        "preemption event summary must name the preempted code so subscribers can learn immediately, got {:?}",
        event.summary
    );
}
