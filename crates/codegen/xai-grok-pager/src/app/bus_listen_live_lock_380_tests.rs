//! GitHub #380: bind `LiveSocketLockHeld` must not continue as a split-brain TUI.

use super::{LISTENERS, bind_session_socket, publish_live_sessions, unbind_live_session};
use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::tests::test_app;
use agent_client_protocol::v1::schema as acp;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{BindError, BindRequest, SessionLayer, socket_path};
use xai_grok_test_support::EnvGuard;

fn short_temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("xdg runtime dir")
}

fn unique_session() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "e380-{}-{:x}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Inclusive-start slice that never panics past `src.len()`.
fn bounded_slice(src: &'static str, start: usize, extra: usize) -> &'static str {
    let start = start.min(src.len());
    let end = start.saturating_add(extra).min(src.len());
    &src[start..end]
}

fn publish_bind_err_arm() -> &'static str {
    let src = include_str!("bus_listen.rs");
    let Some(fn_idx) = src.find("pub(crate) fn publish_live_sessions") else {
        return "";
    };
    let body = bounded_slice(src, fn_idx, 2400);
    let Some(err_idx) = body.find("Err(err) =>") else {
        return body;
    };
    bounded_slice(body, err_idx, 500)
}

fn live_socket_lock_held_is_not_swallowed() -> bool {
    let arm = publish_bind_err_arm();
    let names =
        arm.contains("BindError::LiveSocketLockHeld") || arm.contains("LiveSocketLockHeld {");
    if !names {
        return false;
    }
    let held_at = arm.find("LiveSocketLockHeld").expect("named");
    let after: String = arm[held_at..]
        .lines()
        .take(12)
        .collect::<Vec<_>>()
        .join("\n");
    let generic_continue = after.contains("continue")
        && !after.contains("return")
        && !after.contains("break")
        && !after.contains("Quit");
    !generic_continue
}

/// Bind `LiveSocketLockHeld` must not be swallowed into a continuing TUI.
#[test]
#[serial_test::serial(GROK_HOME)]
fn publish_live_sessions_live_socket_lock_held_does_not_continue_split_brain() {
    let xdg = short_temp();
    let _env = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let session = unique_session();

    let first = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: &session,
        layer: SessionLayer::L1,
    })
    .expect("first grok-oss process holds the live session bus socket");
    let dest = first.socket_path().to_path_buf();
    assert_eq!(dest, socket_path(xdg.path(), &session));

    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(acp::SessionId::new(session.clone()));
    let agent_id = agent.session.id;
    app.agents.insert(agent_id, agent);

    publish_live_sessions(&app);

    let bound = LISTENERS.with(|cell| cell.borrow().contains_key(&session));
    assert!(
        !bound,
        "the second process must not steal the live session bus socket"
    );
    UnixStream::connect(&dest).expect("first listener must still accept");

    let second = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: &session,
        layer: SessionLayer::L1,
    })
    .expect_err("live lock must still be held");
    match &second {
        BindError::LiveSocketLockHeld { path } => {
            assert_eq!(path, &dest);
            let msg = second.to_string();
            assert!(
                msg.contains("holds the file lock"),
                "BindError Display must name the file lock, got {msg}"
            );
        }
        other => panic!("expected LiveSocketLockHeld, got {other:?}"),
    }

    let session_still_loaded = app.agents.values().any(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session)
    });
    assert!(
        live_socket_lock_held_is_not_swallowed(),
        "bind LiveSocketLockHeld must not be swallowed into a continuing split-brain TUI (session_loaded={session_still_loaded})"
    );

    unbind_live_session(&session);
    drop(first);
}
