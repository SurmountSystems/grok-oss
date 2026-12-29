//! CLI mapping for `grok-oss bus look` errors.

use super::{look_cli_error_code, look_reply_fields, run_look};
use crate::test_util::EnvVarGuard;
use serde_json::Value;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{SessionLookState, grok_oss_dir};

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

/// Bind temp is `$XDG_RUNTIME_DIR/grok-oss/{id}.sock.{pid}.tmp`.
/// Linux `sockaddr_un.sun_path` is 108 bytes. Pin under `/tmp` with prefix `e`.
fn short_temp(expect: &'static str) -> TempDir {
    tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect(expect)
}

fn unique_session_id(tag: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!("e{:.6}-{:x}", tag, N.fetch_add(1, Ordering::Relaxed))
}

fn prepare_runtime(xdg: &Path, grok_home: &Path) {
    let dir = grok_oss_dir(xdg);
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    fs::write(grok_home.join("config.toml"), "[bus]\nallow_act = true\n")
        .expect("write config.toml");
}

fn capture_stdout(f: impl FnOnce() -> anyhow::Result<()>) -> (anyhow::Result<()>, String) {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::io::AsRawFd;
    let mut tmp = tempfile::tempfile().expect("stdout capture file");
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let _ = handle.flush();
    let stdout_fd = handle.as_raw_fd();
    let saved = unsafe { libc::dup(stdout_fd) };
    assert!(saved >= 0, "dup stdout");
    let rc = unsafe { libc::dup2(tmp.as_raw_fd(), stdout_fd) };
    assert!(rc >= 0, "dup2 capture file onto stdout");
    drop(handle);
    let result = f();
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let _ = handle.flush();
    let rc = unsafe { libc::dup2(saved, stdout_fd) };
    assert!(rc >= 0, "restore stdout");
    unsafe {
        libc::close(saved);
    }
    drop(handle);
    tmp.seek(SeekFrom::Start(0)).expect("rewind capture");
    let mut buf = String::new();
    tmp.read_to_string(&mut buf).expect("read capture");
    (result, buf)
}

#[test]
#[serial_test::serial(bus_b1c_cli)]
fn bus_look_cli_prints_look_too_large_and_missing_session_prints_no_session() {
    let too_large = io::Error::new(io::ErrorKind::FileTooLarge, "look_too_large");
    assert_eq!(
        look_cli_error_code(&too_large),
        Some("look_too_large"),
        "FileTooLarge look_too_large must map to look_too_large"
    );
    assert_eq!(
        look_cli_error_code(&io::Error::new(
            io::ErrorKind::InvalidData,
            "look_too_large"
        )),
        None,
        "other kinds keep the look() fallback"
    );
    assert_eq!(
        look_cli_error_code(&io::Error::new(io::ErrorKind::FileTooLarge, "other")),
        None,
        "FileTooLarge without look_too_large keeps the look() fallback"
    );

    let truncated = look_reply_fields("sess", &SessionLookState::default())
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    assert!(!truncated, "default look reply truncated is false");
    let truncated = look_reply_fields(
        "sess",
        &SessionLookState {
            truncated: true,
            ..SessionLookState::default()
        },
    )
    .get("truncated")
    .and_then(Value::as_bool)
    .unwrap_or(false);
    assert!(
        truncated,
        "fitted look reply truncated follows snap.truncated"
    );

    let xdg = short_temp("xdg runtime dir");
    let grok_home = short_temp("grok home");
    prepare_runtime(xdg.path(), grok_home.path());
    let session_id = unique_session_id("look-ns");
    let sock = grok_oss_dir(xdg.path()).join(format!("{session_id}.sock"));
    std::os::unix::fs::symlink("/no/such/session-bus.sock", &sock).expect("dangling sock");
    let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());

    let (result, stdout) = capture_stdout(|| run_look(Some(&session_id), 0));
    assert!(
        result.is_err(),
        "missing session must fail, stdout {stdout:?}"
    );
    assert!(
        stdout.contains("error: no_session"),
        "missing live socket and missing live meta must print error: no_session, got {stdout:?}"
    );
}
