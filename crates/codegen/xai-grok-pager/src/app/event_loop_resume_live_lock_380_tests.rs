//! GitHub #380: `grok-oss --resume <id>` must not dispatch LoadSession while
//! another process holds that session's live Session Bus socket.

use crate::app::cli::PagerArgs;
use crate::app::session_startup::{
    MaterializeCtx, MaterializedStartup, materialize_startup_for_cwd,
};
use clap::Parser;
use std::os::unix::net::UnixStream;
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindError, BindRequest, SessionLayer, bind_session_socket, socket_path,
};
use xai_grok_test_support::EnvGuard;

fn parse(args: &[&str]) -> PagerArgs {
    PagerArgs::try_parse_from(args).unwrap()
}

fn short_xdg() -> TempDir {
    tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("xdg runtime dir")
}

fn l1_bind<'a>(xdg: &'a std::path::Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

/// Inclusive-start slice that never panics past `src.len()`.
fn bounded_slice(src: &'static str, start: usize, extra: usize) -> &'static str {
    let start = start.min(src.len());
    let end = start.saturating_add(extra).min(src.len());
    &src[start..end]
}

/// Region around the Resume arm that currently always emits `Action::LoadSession`.
fn resume_load_session_region() -> &'static str {
    let src = include_str!("event_loop.rs");
    let Some(load) = src.find("Some(Action::LoadSession(") else {
        return "";
    };
    let start = src[..load]
        .rfind("MaterializedStartup::Resume")
        .unwrap_or(load.saturating_sub(400));
    let prelude = start.saturating_sub(400);
    let end = load.saturating_add(160).min(src.len());
    if prelude >= end {
        return "";
    }
    &src[prelude..end]
}

fn event_loop_resume_load_session_is_gated() -> bool {
    let src = include_str!("event_loop.rs");
    if !src.contains("Some(Action::LoadSession(") {
        return true;
    }
    let region = resume_load_session_region();
    region.contains("BindError::LiveSocketLockHeld")
        || region.contains("LiveSocketLockHeld {")
        || (region.contains("lock_path")
            && (region.contains("try_acquire") || region.contains("SessionFileLock")))
        || region.contains("bind_session_socket")
}

fn session_startup_resume_materialize_is_gated() -> bool {
    let src = include_str!("session_startup.rs");
    let Some(idx) = src.find("async fn materialize_startup_for_cwd_inner") else {
        return false;
    };
    let body = bounded_slice(src, idx, 8000);
    body.contains("BindError::LiveSocketLockHeld")
        || body.contains("LiveSocketLockHeld {")
        || (body.contains("lock_path")
            && (body.contains("try_acquire") || body.contains("SessionFileLock")))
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

fn refuse_names_live_socket(msg: &str) -> bool {
    msg.contains("holds the file lock") || msg.contains(".sock")
}

/// Resume with a live session lock held must not dispatch `Action::LoadSession`.
#[serial_test::serial(GROK_HOME)]
#[tokio::test]
async fn resume_does_not_load_session_when_live_socket_lock_is_held() {
    let mut fx = crate::test_util::GrokHomeFixture::new();
    let cwd = fx.cwd_str();
    let session_id = uuid::Uuid::new_v4().to_string();
    fx.write_summary(
        &cwd,
        &session_id,
        serde_json::json!({
            "updated_at": "2026-07-01T00:00:00Z",
            "generated_title": "live lock held",
            "num_messages": 3,
        }),
    );

    let xdg = short_xdg();
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let first = bind_session_socket(l1_bind(xdg.path(), &session_id))
        .expect("first grok-oss process holds the live session bus socket");
    let dest = socket_path(xdg.path(), &session_id);
    let second = bind_session_socket(l1_bind(xdg.path(), &session_id))
        .expect_err("second bind must not steal a live socket");
    match &second {
        BindError::LiveSocketLockHeld { path } => assert_eq!(path, &dest),
        other => panic!("expected LiveSocketLockHeld, got {other:?}"),
    }
    let held_msg = second.to_string();
    assert!(
        held_msg.contains("holds the file lock"),
        "BindError Display must name the file lock, got {held_msg}"
    );
    UnixStream::connect(&dest).expect("first listener must still accept");

    let args = parse(&["grok-oss", "--resume", &session_id]);
    let intent = args.session_startup_intent().unwrap();
    let materialized =
        materialize_startup_for_cwd(MaterializeCtx::from_pager_args(&args), intent, &cwd).await;

    let would_load_session = match &materialized {
        Ok(MaterializedStartup::Resume { session_id: id, .. }) if *id == session_id => {
            !event_loop_resume_load_session_is_gated()
                && !session_startup_resume_materialize_is_gated()
        }
        Ok(MaterializedStartup::Resume { .. }) => true,
        Ok(_) => false,
        Err(err) => !refuse_names_live_socket(&err.to_string()),
    };
    assert!(
        !would_load_session,
        "resume must not dispatch LoadSession while the live session bus socket holds the file lock; materialized={materialized:?}"
    );
    drop(first);
}

/// Operator-facing refuse or attach: never a second detached grok-oss TUI.
#[serial_test::serial(GROK_HOME)]
#[tokio::test]
async fn resume_when_live_socket_lock_held_refuses_or_attaches_never_second_process() {
    let mut fx = crate::test_util::GrokHomeFixture::new();
    let cwd = fx.cwd_str();
    let session_id = uuid::Uuid::new_v4().to_string();
    fx.write_summary(
        &cwd,
        &session_id,
        serde_json::json!({
            "updated_at": "2026-07-01T00:00:00Z",
            "generated_title": "refuse or attach",
            "num_messages": 1,
        }),
    );

    let xdg = short_xdg();
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let first = bind_session_socket(l1_bind(xdg.path(), &session_id))
        .expect("first grok-oss process holds the live session bus socket");
    let dest = socket_path(xdg.path(), &session_id);
    let dest_str = dest.display().to_string();
    let second = bind_session_socket(l1_bind(xdg.path(), &session_id))
        .expect_err("second bind must not steal a live socket");
    let held_msg = second.to_string();
    assert!(
        held_msg.contains("holds the file lock"),
        "refuse must say the live socket holds the file lock, got {held_msg}"
    );
    assert!(
        held_msg.contains(&dest_str) || held_msg.contains(".sock"),
        "refuse must name the live socket path, got {held_msg}"
    );
    UnixStream::connect(&dest).expect("first listener must still accept");

    let args = parse(&["grok-oss", "--resume", &session_id]);
    let intent = args.session_startup_intent().unwrap();
    let materialized =
        materialize_startup_for_cwd(MaterializeCtx::from_pager_args(&args), intent, &cwd).await;

    let resume_loads = match &materialized {
        Ok(MaterializedStartup::Resume { session_id: id, .. }) if *id == session_id => {
            !event_loop_resume_load_session_is_gated()
                && !session_startup_resume_materialize_is_gated()
        }
        Ok(MaterializedStartup::Resume { .. }) => true,
        Ok(_) => false,
        Err(err) => !refuse_names_live_socket(&err.to_string()),
    };
    assert!(
        !resume_loads,
        "resume must refuse or attach as a bus client, never a second ACP LoadSession; materialized={materialized:?}"
    );
    assert!(
        live_socket_lock_held_is_not_swallowed(),
        "tracing warn plus continue is not the Operator message; bind LiveSocketLockHeld must not leave a second detached TUI"
    );
    drop(first);
}
