//! B1 SO_PEERCRED reject of a peer uid that is not the socket owner (0015 4.2).

#![cfg(unix)]

use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindError, BindRequest, SessionLayer, bind_session_socket,
};

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

#[test]
fn session_bus_so_peercred_rejects_other_uid() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let listener = bind_session_socket(l1_bind(xdg.path(), "sess-peercred")).expect("bind L1");
    let owner = listener.socket_owner_uid();
    let other = if owner == u32::MAX {
        owner - 1
    } else {
        owner + 1
    };
    assert_ne!(other, owner);
    let err = listener
        .accept_peercred(other)
        .expect_err("SO_PEERCRED must reject a peer uid that is not the socket owner");
    match err {
        BindError::PeerUidMismatch {
            peer_uid,
            owner_uid,
        } => {
            assert_eq!(peer_uid, other);
            assert_eq!(owner_uid, owner);
        }
        other_err => panic!("expected PeerUidMismatch, got {other_err:?}"),
    }
    listener
        .accept_peercred(owner)
        .expect("same uid as the socket owner must be accepted");
}
