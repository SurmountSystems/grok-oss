//! B1 bind, world-readable dir, symlink, stale versus live file lock (0015 4.2).

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindError, BindRequest, SessionFileLock, SessionLayer, bind_session_socket, grok_oss_dir,
    lock_path, send_connect, socket_path,
};

fn unix_mode(path: &Path) -> u32 {
    fs::metadata(path).expect("stat").permissions().mode() & 0o777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

#[test]
fn session_bus_world_readable_runtime_dir_is_refused() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod(&dir, 0o755);
    assert_eq!(unix_mode(&dir), 0o755);
    let err = bind_session_socket(l1_bind(xdg.path(), "sess-world"))
        .expect_err("world-readable grok-oss dir must be refused");
    match err {
        BindError::WorldReadableRuntimeDir { path, mode } => {
            assert_eq!(path, dir);
            assert_eq!(mode, 0o755);
        }
        other_err => panic!("expected WorldReadableRuntimeDir, got {other_err:?}"),
    }
    assert_eq!(
        unix_mode(&dir),
        0o755,
        "refuse must not chmod the world-readable dir down as a substitute"
    );
}

#[test]
fn session_bus_symlinked_socket_path_is_refused() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod(&dir, 0o700);
    let dest = socket_path(xdg.path(), "sess-symlink");
    let target = dir.join("sess-symlink.target");
    fs::write(&target, b"").expect("target file");
    std::os::unix::fs::symlink(&target, &dest).expect("symlink socket path");
    assert!(
        dest.symlink_metadata()
            .expect("lstat")
            .file_type()
            .is_symlink()
    );
    let err = bind_session_socket(l1_bind(xdg.path(), "sess-symlink"))
        .expect_err("a symlinked socket path must be refused");
    match err {
        BindError::SymlinkedSocketPath { path } => assert_eq!(path, dest),
        other_err => panic!("expected SymlinkedSocketPath, got {other_err:?}"),
    }
    assert!(
        dest.symlink_metadata()
            .expect("lstat after refuse")
            .file_type()
            .is_symlink(),
        "refuse must leave the symlink in place"
    );
}

#[test]
fn session_bus_bind_temp_then_rename_does_not_unlink_a_live_socket() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod(&dir, 0o700);
    let session_id = "sess-rename";
    let dest = socket_path(xdg.path(), session_id);
    let planted = UnixListener::bind(&dest).expect("plant live socket");
    let ino = fs::metadata(&dest).expect("stat planted").ino();
    // Session-bus live file lock named in 0015 (libc flock(2)).
    let held = SessionFileLock::try_acquire(&lock_path(xdg.path(), session_id))
        .expect("take the session file lock");
    let err = bind_session_socket(l1_bind(xdg.path(), session_id))
        .expect_err("bind must not replace a live socket");
    match err {
        BindError::LiveSocketLockHeld { path } => assert_eq!(path, dest),
        other_err => panic!("expected LiveSocketLockHeld, got {other_err:?}"),
    }
    assert_eq!(
        fs::metadata(&dest).expect("stat after refused bind").ino(),
        ino,
        "bind temp then rename must not unlink a live socket"
    );
    UnixStream::connect(&dest).expect("planted listener must still accept");
    drop(held);
    drop(planted);
}

#[test]
fn session_bus_stale_socket_is_removed_when_lock_can_be_taken() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod(&dir, 0o700);
    let session_id = "sess-stale";
    let dest = socket_path(xdg.path(), session_id);
    let leftover = UnixListener::bind(&dest).expect("stale leftover socket");
    let stale_ino = fs::metadata(&dest).expect("stat leftover").ino();
    drop(leftover);
    assert!(
        dest.exists(),
        "dropping the leftover listener leaves the sock file"
    );
    // ext4 hands a freed inode number straight back to the next file created in the
    // directory, so a replacement socket can carry the stale socket's inode number.
    // A hard link keeps the stale inode allocated after bind unlinks the stale name.
    let stale_ref = dir.join("stale-ref.sock");
    fs::hard_link(&dest, &stale_ref).expect("hard link to the stale socket");
    assert_eq!(fs::metadata(&stale_ref).expect("stat hard link").nlink(), 2);
    let listener = bind_session_socket(l1_bind(xdg.path(), session_id))
        .expect("stale socket must be removed when the file lock can be taken");
    assert_eq!(listener.socket_path(), dest.as_path());
    UnixStream::connect(&dest).expect("replacement socket must listen");
    let new_ino = fs::metadata(&dest).expect("stat replacement").ino();
    assert_ne!(
        new_ino, stale_ino,
        "stale sock inode must be replaced, not reused as a dead file"
    );
    assert_eq!(
        fs::metadata(&stale_ref)
            .expect("stat hard link after bind")
            .nlink(),
        1,
        "bind must unlink the stale sock name"
    );
}

#[test]
fn session_bus_live_socket_is_not_unlinked_while_lock_is_held() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let first = bind_session_socket(l1_bind(xdg.path(), "sess-live"))
        .expect("first L1 bind holds the file lock");
    let dest = first.socket_path().to_path_buf();
    let ino = fs::metadata(&dest).expect("stat live").ino();
    let err = bind_session_socket(l1_bind(xdg.path(), "sess-live"))
        .expect_err("second bind must not steal a live socket");
    match err {
        BindError::LiveSocketLockHeld { path } => assert_eq!(path, dest),
        other_err => panic!("expected LiveSocketLockHeld, got {other_err:?}"),
    }
    assert_eq!(
        fs::metadata(&dest).expect("stat after second bind").ino(),
        ino,
        "live socket must not be unlinked while the file lock is held"
    );
    UnixStream::connect(&dest).expect("first listener must still accept");
    drop(first);
}

#[test]
fn session_bus_send_connect_is_accepted_with_matching_peer_uid() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod(&dir, 0o700);
    let listener =
        bind_session_socket(l1_bind(xdg.path(), "sess-connect")).expect("bind for live connect");
    send_connect(xdg.path(), "sess-connect", "e2e").expect("notify live TUI of connect");
    // The serve thread queues the frame after send_connect returns; the TUI polls for it each
    // tick, so poll here too, with a deadline, instead of racing that thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let client = loop {
        if let Some(client) = listener.try_accept_connect() {
            break client;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "TUI must observe the live connect"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(client, "e2e");
}
