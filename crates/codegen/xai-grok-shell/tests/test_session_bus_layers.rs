//! B1 L2 and L3 get no session socket (0015 4.2).

#![cfg(unix)]

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindError, BindRequest, SessionLayer, bind_session_socket, lock_path, socket_path,
};

#[test]
fn session_bus_l2_and_l3_get_no_socket() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    for layer in [SessionLayer::L2, SessionLayer::L3] {
        let session_id = match layer {
            SessionLayer::L2 => "sess-l2",
            SessionLayer::L3 => "sess-l3",
            SessionLayer::L1 => unreachable!("L1 is not this contract"),
        };
        let dest = socket_path(xdg.path(), session_id);
        let err = bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg.path(),
            session_id,
            layer,
        })
        .expect_err("L2 and L3 must not get a session socket");
        match err {
            BindError::LayerHasNoSocket { layer: got } => assert_eq!(got, layer),
            other_err => panic!("expected LayerHasNoSocket for {layer:?}, got {other_err:?}"),
        }
        assert!(
            !dest.exists(),
            "{layer:?} bind must not create {}",
            dest.display()
        );
        assert!(
            !lock_path(xdg.path(), session_id).exists(),
            "{layer:?} bind must not create a session file lock"
        );
    }
}
