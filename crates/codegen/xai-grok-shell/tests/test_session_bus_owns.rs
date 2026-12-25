//! B2 owns: the layer that holds the write set for a path.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::methods::{
    LookRequest, OwnsRequest, SessionLookState, look, owns,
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

#[test]
fn owns_returns_the_layer_that_holds_the_write_set_for_a_path() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-owns")).expect("bind L1");
    listener.set_look_state(SessionLookState {
        dirty_files: vec!["src/foo.rs".into(), "src/lib.rs".into()],
        ..SessionLookState::default()
    });
    listener.set_write_paths(SessionLayer::L1, &["src/lib.rs"]);
    listener.set_write_paths(SessionLayer::L2, &["src/foo.rs"]);
    listener.set_write_paths(SessionLayer::L3, &["tests/bar.rs"]);
    let look_snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-owns",
    })
    .expect("look");
    assert_eq!(look_snap.dirty_files, ["src/foo.rs", "src/lib.rs"]);
    let l2_path = Path::new("src/foo.rs");
    let l3_path = Path::new("tests/bar.rs");
    let l1_path = Path::new("src/lib.rs");
    let foo = owns(OwnsRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-owns",
        path: l2_path,
    })
    .expect("owns src/foo.rs");
    assert_eq!(
        foo,
        SessionLayer::L2,
        "owns must return L2 for a path in the L2 write set, not look dirty_files as L1"
    );
    let bar = owns(OwnsRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-owns",
        path: l3_path,
    })
    .expect("owns tests/bar.rs");
    assert_eq!(
        bar,
        SessionLayer::L3,
        "owns must return L3 for a path in the L3 write set"
    );
    let lib = owns(OwnsRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-owns",
        path: l1_path,
    })
    .expect("owns src/lib.rs");
    assert_eq!(
        lib,
        SessionLayer::L1,
        "owns must return L1 for a path in the L1 write set"
    );
    drop(listener);
}
