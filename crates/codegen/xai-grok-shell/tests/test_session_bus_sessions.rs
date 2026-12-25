//! B1 `bus sessions` versus `grok-oss running`, title and act_armed (0015 4.3 item 1).

#![cfg(unix)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::methods::{
    BusListContext, bus_sessions, grok_oss_running_sessions,
};

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

fn write_active_sessions(grok_home: &Path, session_id: &str, pid: u32, title: &str) {
    let body = format!(
        r#"[
  {{
    "session_id": "{session_id}",
    "pid": {pid},
    "cwd": "/tmp/bus-b1-cwd",
    "opened_at": "2026-12-10T00:00:00Z",
    "title": "{title}",
    "activity": "idle"
  }},
  {{
    "session_id": "sess-ghost",
    "pid": 4294967295,
    "cwd": "/tmp/dead",
    "opened_at": "2026-12-10T00:00:00Z",
    "title": "dead pid",
    "activity": "idle"
  }}
]"#
    );
    fs::write(grok_home.join("active_sessions.json"), body).expect("write active_sessions.json");
}

#[test]
fn grok_oss_bus_sessions_matches_grok_oss_running() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let session_id = "sess-alpha";
    let listener = bind_session_socket(l1_bind(xdg.path(), session_id)).expect("bind L1");
    write_active_sessions(
        grok_home.path(),
        session_id,
        std::process::id(),
        "Operator session",
    );
    let ctx = BusListContext {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    };
    let bus = bus_sessions(&ctx).expect("bus sessions");
    let running = grok_oss_running_sessions(&ctx).expect("grok-oss running");
    let bus_ids: BTreeSet<String> = bus.into_iter().map(|row| row.id).collect();
    let running_ids: BTreeSet<String> = running.into_iter().map(|row| row.id).collect();
    assert_eq!(
        bus_ids, running_ids,
        "grok-oss bus sessions must list the same live L1 ids as grok-oss running"
    );
    assert!(
        bus_ids.contains(session_id),
        "live bound L1 {session_id} must appear in both lists: {bus_ids:?}"
    );
    assert!(
        !bus_ids.contains("sess-ghost"),
        "a dead-pid registry row must not appear as a live L1"
    );
    drop(listener);
}

#[test]
fn bus_sessions_lists_title_and_act_armed() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut armed = bind_session_socket(l1_bind(xdg.path(), "sess-armed")).expect("bind armed");
    armed.set_title("Operator session");
    armed.set_act_armed(true);
    let mut idle = bind_session_socket(l1_bind(xdg.path(), "sess-idle")).expect("bind idle");
    idle.set_title("idle window");
    idle.set_act_armed(false);
    let ctx = BusListContext {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    };
    let rows = bus_sessions(&ctx).expect("bus sessions");
    let armed_row = rows
        .iter()
        .find(|row| row.id == "sess-armed")
        .expect("sess-armed");
    assert_eq!(armed_row.title.as_deref(), Some("Operator session"));
    assert!(
        armed_row.act_armed,
        "act_armed must be true after set_act_armed(true)"
    );
    let idle_row = rows
        .iter()
        .find(|row| row.id == "sess-idle")
        .expect("sess-idle");
    assert_eq!(idle_row.title.as_deref(), Some("idle window"));
    assert!(
        !idle_row.act_armed,
        "act_armed must be false when the session is not connected"
    );
}
