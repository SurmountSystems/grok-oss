//! B3 red tests: session-bus audit log.
//!
//! Product the implementer must land (do not stub here):
//! `xai-grok-shell/src/session_bus/audit.rs` exported as `session_bus::audit`,
//! plus ACT verbs `type_text`, `key`, `touch`, `scroll` on `session_bus::act`.
//!
//! Audit path is `$XDG_STATE_HOME/grok-oss/bus-audit.jsonl`
//! (operator default `~/.local/state/grok-oss/bus-audit.jsonl`).
//! Directory mode 0700, file mode 0600.
//! Tests pass a temp `xdg_state_home` and must not write the operator home.
//!
//! Public API these tests call:
//! - `audit::bus_audit_log_path(xdg_state_home)`
//! - `audit::load_audit_records(xdg_state_home)` -> `Vec<AuditRecord>`
//! - `AuditRecord { method, client, origin_id, time }`
//! - `audit::record_connect` / `audit::record_disconnect`
//! - ACT methods append one JSONL row with client, origin_id, and RFC 3339 time

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::act::{
    ActRequest, interject, key, queue, scroll, touch, type_text,
};
use xai_grok_shell::session_bus::audit::{
    AuditRecord, bus_audit_log_path, load_audit_records, record_connect, record_disconnect,
};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket, grok_oss_dir,
};

const CONTRACT_ACT_AUDIT: &str =
    "The audit log appends every ACT with client, origin_id, and time.";
const CONTRACT_MODE: &str =
    "The bus audit directory mode is 0700 and the bus-audit.jsonl file mode is 0600.";
const CONTRACT_INPUT: &str =
    "The audit log records type, key, touch, and scroll with client and origin.";
const CONTRACT_CONNECT: &str =
    "Connecting is the arm. The audit log records connect and disconnect with client and time.";

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

fn write_bus_config(grok_home: &Path, allow_act: bool) {
    let body = format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n");
    fs::write(grok_home.join("config.toml"), body).expect("write temp GROK_HOME config.toml");
}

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

fn bind_armed_l1(xdg: &Path, session_id: &str) -> SessionListener {
    let dir = grok_oss_dir(xdg);
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener = bind_session_socket(l1_bind(xdg, session_id)).expect("bind L1");
    listener.set_act_armed(true);
    listener
}

struct AuditFixture {
    xdg: TempDir,
    grok_home: TempDir,
    state: TempDir,
    listener: SessionListener,
    session_id: &'static str,
}

fn audit_fixture(session_id: &'static str) -> AuditFixture {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("temp GROK_HOME");
    let state = TempDir::new().expect("temp XDG_STATE_HOME");
    write_bus_config(grok_home.path(), true);
    let listener = bind_armed_l1(xdg.path(), session_id);
    AuditFixture {
        xdg,
        grok_home,
        state,
        listener,
        session_id,
    }
}

fn request<'a>(
    fx: &'a AuditFixture,
    client: &'a str,
    origin_id: &'a str,
    text: &'a str,
) -> ActRequest<'a> {
    ActRequest {
        xdg_runtime_dir: fx.xdg.path(),
        grok_home: fx.grok_home.path(),
        xdg_state_home: fx.state.path(),
        session_id: fx.session_id,
        client,
        origin_id,
        text,
        target_layer: SessionLayer::L1,
    }
}

fn assert_rfc3339_time(time: &str, method: &str) {
    assert!(!time.is_empty(), "{method} audit time must not be empty");
    assert!(
        time.contains('T'),
        "{method} audit time must be RFC 3339 with a T separator, got {time:?}"
    );
    assert!(
        time.starts_with("20"),
        "{method} audit time must be a 20xx RFC 3339 timestamp, got {time:?}"
    );
}

fn record_by_method<'a>(records: &'a [AuditRecord], method: &str) -> &'a AuditRecord {
    records
        .iter()
        .find(|row| row.method == method)
        .unwrap_or_else(|| panic!("audit log must contain method {method}, got {records:?}"))
}

#[test]
fn bus_audit_log_appends_every_act_with_client_origin_id_and_time() {
    let fx = audit_fixture("sess-audit-act");
    let client = "elephant";
    interject(request(
        &fx,
        client,
        "origin-audit-interject",
        "interject for the audit log",
    ))
    .expect("interject must land so the audit log can append it");
    queue(request(
        &fx,
        client,
        "origin-audit-queue",
        "queue for the audit log",
    ))
    .expect("queue must land so the audit log can append it");
    let path = bus_audit_log_path(fx.state.path());
    assert_eq!(
        path,
        fx.state.path().join("grok-oss").join("bus-audit.jsonl"),
        "audit path is $XDG_STATE_HOME/grok-oss/bus-audit.jsonl"
    );
    assert!(
        path.is_file(),
        "{CONTRACT_ACT_AUDIT} missing {}",
        path.display()
    );
    let records = load_audit_records(fx.state.path()).expect("load bus-audit.jsonl");
    let interject_row = record_by_method(&records, "interject");
    assert_eq!(interject_row.client, client, "{CONTRACT_ACT_AUDIT}");
    assert_eq!(
        interject_row.origin_id.as_deref(),
        Some("origin-audit-interject"),
        "{CONTRACT_ACT_AUDIT}"
    );
    assert_rfc3339_time(&interject_row.time, "interject");
    let queue_row = record_by_method(&records, "queue");
    assert_eq!(queue_row.client, client, "{CONTRACT_ACT_AUDIT}");
    assert_eq!(
        queue_row.origin_id.as_deref(),
        Some("origin-audit-queue"),
        "{CONTRACT_ACT_AUDIT}"
    );
    assert_rfc3339_time(&queue_row.time, "queue");
    let _ = &fx.listener;
}

#[test]
fn bus_audit_log_is_mode_0600() {
    let fx = audit_fixture("sess-audit-mode");
    record_connect(fx.state.path(), "elephant", fx.session_id)
        .expect("connect audit must create the log file");
    let path = bus_audit_log_path(fx.state.path());
    let dir = path.parent().expect("grok-oss state dir");
    assert!(
        dir.is_dir(),
        "{CONTRACT_MODE} missing directory {}",
        dir.display()
    );
    assert_eq!(
        unix_mode(dir),
        0o700,
        "{CONTRACT_MODE} directory {} mode",
        dir.display()
    );
    assert!(path.is_file(), "{CONTRACT_MODE} missing {}", path.display());
    assert_eq!(
        unix_mode(&path),
        0o600,
        "{CONTRACT_MODE} file {} mode",
        path.display()
    );
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if let Some(home) = home {
        let operator_log = home
            .join(".local")
            .join("state")
            .join("grok-oss")
            .join("bus-audit.jsonl");
        assert_ne!(
            path, operator_log,
            "tests must use temp XDG_STATE_HOME, not the operator home audit log"
        );
    }
    let _ = &fx.listener;
}

#[test]
fn bus_audit_log_records_type_key_touch_scroll_with_client_and_origin() {
    let fx = audit_fixture("sess-audit-input");
    let client = "elephant";
    type_text(request(&fx, client, "origin-type", "typed from the bus")).expect("type must land");
    key(request(&fx, client, "origin-key", "enter")).expect("key must land");
    touch(request(&fx, client, "origin-touch", "revise")).expect("touch must land");
    scroll(request(&fx, client, "origin-scroll", "down")).expect("scroll must land");
    let records = load_audit_records(fx.state.path()).expect("load bus-audit.jsonl");
    for (method, origin) in [
        ("type", "origin-type"),
        ("key", "origin-key"),
        ("touch", "origin-touch"),
        ("scroll", "origin-scroll"),
    ] {
        let row = record_by_method(&records, method);
        assert_eq!(row.client, client, "{CONTRACT_INPUT} {method} client");
        assert_eq!(
            row.origin_id.as_deref(),
            Some(origin),
            "{CONTRACT_INPUT} {method} origin_id"
        );
        assert_rfc3339_time(&row.time, method);
    }
    let _ = &fx.listener;
}

#[test]
fn bus_audit_log_records_connect_and_disconnect_with_client_and_time() {
    let fx = audit_fixture("sess-audit-connect");
    let client = "elephant";
    record_connect(fx.state.path(), client, fx.session_id).expect("audit must record connect");
    record_disconnect(fx.state.path(), client, fx.session_id)
        .expect("audit must record disconnect");
    let records = load_audit_records(fx.state.path()).expect("load bus-audit.jsonl");
    let connect = record_by_method(&records, "connect");
    assert_eq!(connect.client, client, "{CONTRACT_CONNECT}");
    assert_rfc3339_time(&connect.time, "connect");
    let disconnect = record_by_method(&records, "disconnect");
    assert_eq!(disconnect.client, client, "{CONTRACT_CONNECT}");
    assert_rfc3339_time(&disconnect.time, "disconnect");
    let connect_pos = records
        .iter()
        .position(|row| row.method == "connect")
        .expect("connect row");
    let disconnect_pos = records
        .iter()
        .position(|row| row.method == "disconnect")
        .expect("disconnect row");
    assert!(
        connect_pos < disconnect_pos,
        "{CONTRACT_CONNECT} connect must be appended before disconnect"
    );
    let _ = &fx.listener;
}
