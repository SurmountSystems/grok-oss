//! B1 socket path and modes (0015 4.2). Unix-only.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, grok_oss_dir, socket_path,
};

fn unix_mode(path: &Path) -> u32 {
    fs::metadata(path).expect("stat").permissions().mode() & 0o777
}

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

#[test]
fn session_bus_socket_mode_is_0600_and_directory_is_0700() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let listener = bind_session_socket(l1_bind(xdg.path(), "sess-modes")).expect("bind L1");
    let dir = grok_oss_dir(xdg.path());
    assert_eq!(
        unix_mode(&dir),
        0o700,
        "directory $XDG_RUNTIME_DIR/grok-oss/ must be 0700, got {:o}",
        unix_mode(&dir)
    );
    let sock = listener.socket_path();
    assert_eq!(
        sock,
        socket_path(xdg.path(), "sess-modes"),
        "socket path must be $XDG_RUNTIME_DIR/grok-oss/<session>.sock"
    );
    assert_eq!(
        unix_mode(sock),
        0o600,
        "socket mode must be 0600, got {:o}",
        unix_mode(sock)
    );
}
