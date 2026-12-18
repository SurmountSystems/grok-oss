//! B6 red tests: session-bus `approve` / `deny` gates and `bus.readonly`.
//!
//! Product the implementer must land (do not stub here):
//! `approve` and `deny` on `session_bus::act`, plus honoring `[bus]
//! allow_approve` and `[bus] readonly` (`bus.readonly` in specification
//! 0015 Clause 4.4). Plan-panel Approve is not this path.
//!
//! Public API these tests call:
//! - `ActRequest` with `xdg_runtime_dir`, `grok_home`, `xdg_state_home`,
//!   `session_id`, `client`, `origin_id`, `text`, `target_layer`
//!   (`text` is the pending permission prompt id)
//! - `approve` and `deny`
//! - `interject` and `queue` (act-tier methods for the readonly test)
//! - `look` (look-tier; allowed when `bus.readonly` is true)
//! - `ActError::code()`: `act_disabled` when `allow_approve` is false or
//!   when `allow_act` is false; `readonly` when `[bus] readonly` is true
//!
//! `[bus] allow_act`, `[bus] allow_approve`, and `[bus] readonly` are read
//! from `$GROK_HOME/config.toml` via `grok_home`. Tests use temp dirs.
//! They must not write the operator home. Connecting is the arm: fixtures
//! bind an armed L1 so a reject is the named gate, not `not_armed`.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::act::{ActError, ActRequest, approve, deny, interject, queue};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::methods::{LookRequest, SessionLookState, TurnSummary, look};

const CONTRACT_ALLOW_APPROVE: &str = "Approve is rejected when allow_approve is false.";
const CONTRACT_ALLOW_ACT: &str =
    "Approve is rejected when allow_act is false even if allow_approve is true.";
const CONTRACT_DENY_GATES: &str =
    "Deny uses the same gates as approve (same rejection when those flags are false).";
const CONTRACT_READONLY: &str =
    "Bus readonly rejects act-tier operations and still allows look-tier operations.";

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

/// `[bus] readonly` is specification `bus.readonly` (0015 Clause 4.4 item 2).
fn write_bus_config(grok_home: &Path, allow_act: bool, allow_approve: bool, readonly: bool) {
    let body = format!(
        "[bus]\nallow_act = {allow_act}\nallow_approve = {allow_approve}\nreadonly = {readonly}\n"
    );
    fs::write(grok_home.join("config.toml"), body).expect("write temp GROK_HOME config.toml");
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
    listener.set_look_state(SessionLookState {
        turns: vec![TurnSummary {
            id: "turn-b6".into(),
            summary: "pending permission".into(),
            started_at: None,
        }],
        goal: Some("gate approve and deny".into()),
        plan: Some("B6 red tests".into()),
        pending_approval: Some("tool-permission-b6".into()),
        state: "idle".into(),
        todos: vec!["write B6 red tests".into()],
        ..SessionLookState::default()
    });
    listener
}

struct GateFixture {
    xdg: TempDir,
    grok_home: TempDir,
    state: TempDir,
    listener: SessionListener,
    session_id: &'static str,
}

fn gate_fixture(
    session_id: &'static str,
    allow_act: bool,
    allow_approve: bool,
    readonly: bool,
) -> GateFixture {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("temp GROK_HOME");
    let state = TempDir::new().expect("temp XDG_STATE_HOME");
    write_bus_config(grok_home.path(), allow_act, allow_approve, readonly);
    let listener = bind_armed_l1(xdg.path(), session_id);
    GateFixture {
        xdg,
        grok_home,
        state,
        listener,
        session_id,
    }
}

fn request<'a>(
    fx: &'a GateFixture,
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

fn assert_act_disabled(err: ActError, contract: &str, verb: &str) {
    assert_eq!(
        err.code(),
        "act_disabled",
        "{contract} {verb} error code must be act_disabled, got {err:?}"
    );
}

fn assert_readonly(err: ActError, verb: &str) {
    assert_eq!(
        err.code(),
        "readonly",
        "{CONTRACT_READONLY} {verb} error code must be readonly, got {err:?}"
    );
}

#[test]
fn approve_rejected_when_allow_approve_is_false() {
    let fx = gate_fixture("sess-b6-approve-no-allow-approve", true, false, false);
    let _ = &fx.listener;
    let err = approve(request(
        &fx,
        "elephant",
        "origin-approve-no-allow-approve",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_ALLOW_APPROVE);
    assert_act_disabled(err, CONTRACT_ALLOW_APPROVE, "approve");
}

#[test]
fn approve_rejected_when_allow_act_is_false_even_if_allow_approve_is_true() {
    let fx = gate_fixture("sess-b6-approve-no-allow-act", false, true, false);
    let _ = &fx.listener;
    let err = approve(request(
        &fx,
        "elephant",
        "origin-approve-no-allow-act",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_ALLOW_ACT);
    assert_act_disabled(err, CONTRACT_ALLOW_ACT, "approve");
}

#[test]
fn deny_same_gates() {
    let no_approve = gate_fixture("sess-b6-deny-no-allow-approve", true, false, false);
    let _ = &no_approve.listener;
    let err = deny(request(
        &no_approve,
        "elephant",
        "origin-deny-no-allow-approve",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_DENY_GATES);
    assert_act_disabled(err, CONTRACT_DENY_GATES, "deny");

    let no_act = gate_fixture("sess-b6-deny-no-allow-act", false, true, false);
    let _ = &no_act.listener;
    let err = deny(request(
        &no_act,
        "elephant",
        "origin-deny-no-allow-act",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_DENY_GATES);
    assert_act_disabled(err, CONTRACT_DENY_GATES, "deny");
}

#[test]
fn bus_readonly_rejects_act_tier_and_allows_look() {
    let fx = gate_fixture("sess-b6-readonly", true, true, true);
    let _ = &fx.listener;

    let err = interject(request(
        &fx,
        "elephant",
        "origin-readonly-interject",
        "must not land",
    ))
    .expect_err(CONTRACT_READONLY);
    assert_readonly(err, "interject");

    let err = queue(request(
        &fx,
        "elephant",
        "origin-readonly-queue",
        "must not land",
    ))
    .expect_err(CONTRACT_READONLY);
    assert_readonly(err, "queue");

    let err = approve(request(
        &fx,
        "elephant",
        "origin-readonly-approve",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_READONLY);
    assert_readonly(err, "approve");

    let err = deny(request(
        &fx,
        "elephant",
        "origin-readonly-deny",
        "tool-permission-b6",
    ))
    .expect_err(CONTRACT_READONLY);
    assert_readonly(err, "deny");

    let snap = look(LookRequest {
        xdg_runtime_dir: fx.xdg.path(),
        grok_home: fx.grok_home.path(),
        session_id: fx.session_id,
    })
    .expect(CONTRACT_READONLY);
    assert_eq!(
        snap.pending_approval.as_deref(),
        Some("tool-permission-b6"),
        "{CONTRACT_READONLY} look must still return the pending approval"
    );
    assert_eq!(
        snap.turns.len(),
        1,
        "{CONTRACT_READONLY} look must still return turn summaries"
    );
}
