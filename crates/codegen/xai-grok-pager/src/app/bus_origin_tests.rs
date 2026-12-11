//! Bus-injected keys skip `on_operator_tui_key`.
//!
//! `PasteProvenance` stays clipboard-only (`Terminal` / `X11Primary`). A
//! `PasteProvenance::Bus` variant is not the tag: a non-paste `Event::Key`
//! with a non-Terminal paste origin trips the existing debug assert.
//! Extract lands `crate::app::bus_origin::InputOrigin` as a sibling argument
//! on `AppView::handle_input_at_with_paste_provenance`. `InputOrigin::Bus`
//! skips first-keystroke preemption. `InputOrigin::Terminal` still trips it.
//! Public `handle_input` stays Operator/terminal origin.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::app::agent_view::ActivePane;
use crate::app::app_view::{ActiveView, AppView, PasteProvenance};
use crate::app::bus_origin::InputOrigin;

const CONTRACT: &str = "A bus-origin key through handle_input_at_with_paste_provenance does not trip on_operator_tui_key, does not drop eyes attach, and does not restore the Operator box.";
const TERMINAL_CONTRACT: &str = "An Operator terminal-origin key through handle_input_at_with_paste_provenance still trips on_operator_tui_key, drops eyes attach, and restores the Operator box.";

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

fn attached_path(home: &Path) -> PathBuf {
    home.join("eyes").join("attached")
}

fn live_path(home: &Path) -> PathBuf {
    home.join("eyes").join("live.json")
}

fn mark_attached(home: &Path) {
    std::fs::write(attached_path(home), b"1").unwrap();
}

fn write_leader_socket(home: &Path) {
    std::fs::write(home.join("leader.sock"), b"leader").unwrap();
}

fn write_live_look(home: &Path) {
    let body = serde_json::json!({
        "kind": "eyes-live-leader",
        "status": "Idle",
        "composer": "draft in the Operator box",
        "composer_focused": false,
        "composer_caret": false,
        "queue": [],
        "transcript": [],
        "plan": null,
        "eyes_live": true,
        "generation": 1,
    });
    std::fs::write(
        live_path(home),
        serde_json::to_vec_pretty(&body).expect("live look json"),
    )
    .unwrap();
}

fn live_eyes_flag(home: &Path) -> bool {
    let body = std::fs::read_to_string(live_path(home)).expect("live look remains");
    let snap: serde_json::Value = serde_json::from_str(&body).expect("live look json");
    snap.get("eyes_live")
        .and_then(serde_json::Value::as_bool)
        .expect("eyes_live bool")
}

fn press_key() -> Event {
    Event::Key(crossterm::event::KeyEvent::new_with_kind(
        KeyCode::Char('1'),
        KeyModifiers::NONE,
        KeyEventKind::Press,
    ))
}

fn focused_operator_pane(app: &AppView) -> Option<ActivePane> {
    let ActiveView::Agent(id) = app.active_view else {
        return None;
    };
    app.agents.get(&id).map(|agent| agent.active_pane)
}

fn live_eyes_fixture(name: &str) -> (TempHome, GrokHomeGuard, AppView) {
    let home = TempHome::new(name);
    let grok_home = GrokHomeGuard::set(&home.0);
    write_leader_socket(&home.0);
    write_live_look(&home.0);
    mark_attached(&home.0);
    assert!(
        attached_path(&home.0).is_file(),
        "eyes attach fixture must start live"
    );
    let app = crate::app::app_view::tests::test_app_with_agent();
    assert_eq!(
        focused_operator_pane(&app),
        Some(ActivePane::Scrollback),
        "eyes attach fixture must start off the Operator box"
    );
    (home, grok_home, app)
}

/// Same Press key the Operator preemption test uses, tagged bus origin.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn bus_injected_keys_do_not_trip_operator_preemption() {
    let (home, _grok_home, mut app) = live_eyes_fixture("bus-key");
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        Instant::now(),
        PasteProvenance::Terminal,
        InputOrigin::Bus,
    );
    assert!(
        attached_path(&home.0).is_file(),
        "{CONTRACT} bus origin dropped eyes attach"
    );
    assert!(
        live_eyes_flag(&home.0),
        "{CONTRACT} bus origin cleared live eyes_live"
    );
    assert_eq!(
        focused_operator_pane(&app),
        Some(ActivePane::Scrollback),
        "{CONTRACT} bus origin restored the Operator box"
    );
}

/// Same Press key with terminal origin must keep first-keystroke preemption.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn terminal_origin_keys_still_trip_operator_preemption() {
    let (home, _grok_home, mut app) = live_eyes_fixture("terminal-key");
    let _ = app.handle_input_at_with_paste_provenance(
        &press_key(),
        Instant::now(),
        PasteProvenance::Terminal,
        InputOrigin::Terminal,
    );
    assert!(
        !attached_path(&home.0).is_file(),
        "{TERMINAL_CONTRACT} terminal origin left eyes attached"
    );
    assert!(
        !live_eyes_flag(&home.0),
        "{TERMINAL_CONTRACT} terminal origin left live eyes_live true"
    );
    assert_eq!(
        focused_operator_pane(&app),
        Some(ActivePane::Prompt),
        "{TERMINAL_CONTRACT} terminal origin did not restore the Operator box"
    );
}
