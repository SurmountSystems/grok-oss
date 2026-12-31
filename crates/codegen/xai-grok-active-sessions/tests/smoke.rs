//! Runs the full session flow in one temp directory: register, clean unregister, then a register
//! that drops the entry whose PID is dead and keeps the live one.

use jiff::Timestamp;
use tempfile::TempDir;
use xai_grok_active_sessions::{
    ActiveSession, is_pid_alive, list_in, register_in, session_held_by_other_live_process,
    try_unregister_in,
};

fn session(id: &str, pid: u32) -> ActiveSession {
    ActiveSession::new(
        agent_client_protocol::v1::schema::SessionId::new(id),
        pid,
        "/tmp/test",
        Timestamp::now(),
    )
}

#[test]
fn full_lifecycle() {
    let dir = TempDir::new().unwrap();
    let r = dir.path();
    let pid = std::process::id();
    let sid = |s: &str| agent_client_protocol::v1::schema::SessionId::new(s);

    register_in(r, session("s1", pid)).unwrap();
    assert_eq!(1, list_in(r).unwrap().len());

    assert!(try_unregister_in(r, &sid("s1")).unwrap());
    assert!(list_in(r).unwrap().is_empty());

    register_in(r, session("crashed", 2_000_000_000)).unwrap();
    register_in(r, session("alive", pid)).unwrap();
    let ids: Vec<_> = list_in(r)
        .unwrap()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(vec![sid("alive")], ids);
}

#[test]
fn occupancy_keeps_live_holder_and_names_other_process() {
    let dir = TempDir::new().unwrap();
    let r = dir.path();
    let other = 1;
    assert!(is_pid_alive(other), "pid 1 must be live on the builder");
    assert_ne!(other, std::process::id());
    register_in(r, session("s1", other)).unwrap();
    assert!(session_held_by_other_live_process(r, "s1"));
    register_in(r, session("s1", std::process::id())).unwrap();
    let rows = list_in(r).unwrap();
    assert_eq!(2, rows.len());
    assert!(rows.iter().any(|s| s.pid == other));
    assert!(rows.iter().any(|s| s.pid == std::process::id()));
    assert!(session_held_by_other_live_process(r, "s1"));
}
