//! B1 subscriber cap: eight accepted, ninth rejected (0015 4.2).

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, MAX_SUBSCRIBERS, SessionLayer, SubscribeError, bind_session_socket, grok_oss_dir,
};

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

#[test]
fn session_bus_ninth_subscriber_is_rejected() {
    assert_eq!(MAX_SUBSCRIBERS, 8);
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg.path(),
        session_id: "sess-subs",
        layer: SessionLayer::L1,
    })
    .expect("bind L1");
    for i in 0..MAX_SUBSCRIBERS {
        listener
            .subscribe()
            .unwrap_or_else(|err| panic!("subscriber {i} of 8 must be accepted, got {err:?}"));
    }
    let err = listener
        .subscribe()
        .expect_err("the ninth subscriber must be rejected");
    match err {
        SubscribeError::TooManySubscribers { limit } => assert_eq!(limit, 8),
    }
}
