//! B1 look: last three turns, goal, plan, pending approval. No leader.sock. No live.json.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::methods::{LookRequest, SessionLookState, TurnSummary, look};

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

fn four_turns_look_state() -> SessionLookState {
    SessionLookState {
        turns: vec![
            TurnSummary {
                id: "turn-a".into(),
                summary: "first".into(),
            },
            TurnSummary {
                id: "turn-b".into(),
                summary: "second".into(),
            },
            TurnSummary {
                id: "turn-c".into(),
                summary: "third".into(),
            },
            TurnSummary {
                id: "turn-d".into(),
                summary: "fourth".into(),
            },
        ],
        goal: Some("ship the session bus".into()),
        plan: Some("bind the L1 socket then look".into()),
        pending_approval: Some("tool-permission-1".into()),
        state: "idle".into(),
        todos: vec!["write B1 red tests".into()],
        dirty_files: vec!["src/foo.rs".into()],
    }
}

#[test]
fn bus_works_with_no_leader_sock_and_leaves_no_live_json() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let leader_sock = grok_home.path().join("leader.sock");
    let live_json = grok_home.path().join("eyes").join("live.json");
    assert!(
        !leader_sock.exists(),
        "fixture must not start with leader.sock"
    );
    assert!(!live_json.exists(), "fixture must not start with live.json");
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-noleader")).expect("bind L1");
    listener.set_look_state(four_turns_look_state());
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-noleader",
    })
    .expect("look must work with no leader.sock");
    assert_eq!(snap.turns.len(), 3);
    assert!(
        !leader_sock.exists(),
        "bus look must not create leader.sock"
    );
    assert!(
        !live_json.exists(),
        "bus look must not write $GROK_HOME/eyes/live.json"
    );
    drop(listener);
}

#[test]
fn grok_oss_bus_look_returns_last_three_turns_goal_plan_and_pending_approval() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-look")).expect("bind L1");
    listener.set_look_state(four_turns_look_state());
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-look",
    })
    .expect("look");
    let turn_ids: Vec<&str> = snap.turns.iter().map(|turn| turn.id.as_str()).collect();
    assert_eq!(
        turn_ids,
        ["turn-b", "turn-c", "turn-d"],
        "look must return the last 3 turns, not the full session"
    );
    assert_eq!(snap.goal.as_deref(), Some("ship the session bus"));
    assert_eq!(snap.plan.as_deref(), Some("bind the L1 socket then look"));
    assert_eq!(snap.pending_approval.as_deref(), Some("tool-permission-1"));
    assert_eq!(snap.todos, ["write B1 red tests"]);
    assert_eq!(snap.dirty_files, ["src/foo.rs"]);
    drop(listener);
}
