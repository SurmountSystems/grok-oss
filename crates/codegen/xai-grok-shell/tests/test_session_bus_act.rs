//! B3 red tests: session-bus ACT (`interject`, `queue`).
//!
//! Product the implementer must land (do not stub here):
//! `xai-grok-shell/src/session_bus/act.rs` exported as `session_bus::act`.
//!
//! Public API these tests call:
//! - `ActRequest` with `xdg_runtime_dir`, `grok_home`, `xdg_state_home`,
//!   `session_id`, `client`, `origin_id`, `text`, `target_layer`
//! - `ActAccepted { tui_attribution, text, client, origin_id }`
//!   where `tui_attribution` is `[bus: <client>]` then a space then the act text
//! - `ActError::code()`: `ActDisabled` -> `act_disabled`,
//!   `OriginReused { origin_id }` -> `origin_reused`,
//!   `AddressesL3` -> `addresses_l3`
//! - `interject` and `queue`
//!
//! `[bus] allow_act` is read from `$GROK_HOME/config.toml` via `grok_home`.
//! Tests use temp dirs. They must not write the operator home.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::act::{ActError, ActRequest, interject, queue};
use xai_grok_shell::session_bus::frames::{act_from_frame, encode_act_frame};
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket, grok_oss_dir,
};

const CONTRACT_ALLOW_ACT: &str =
    "When allow_act is false, interject is rejected and queue is rejected.";
const CONTRACT_ROUND_TRIP: &str = "Successful interject round-trips and the TUI shows bus-client attribution as [bus: <client>] followed by the act text.";
const CONTRACT_ORIGIN: &str = "Acts MUST carry an origin id. The bus MUST refuse a further act with the same origin. The origin bound is 1.";
const CONTRACT_L3: &str = "Interject must not address an L3. Acts MUST NOT address an L3.";

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

fn write_bus_config(grok_home: &Path, allow_act: bool) {
    let body = format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n");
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
    listener
}

struct ActFixture {
    xdg: TempDir,
    grok_home: TempDir,
    state: TempDir,
    listener: SessionListener,
    session_id: &'static str,
}

fn act_fixture(session_id: &'static str, allow_act: bool) -> ActFixture {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("temp GROK_HOME");
    let state = TempDir::new().expect("temp XDG_STATE_HOME");
    write_bus_config(grok_home.path(), allow_act);
    let listener = bind_armed_l1(xdg.path(), session_id);
    ActFixture {
        xdg,
        grok_home,
        state,
        listener,
        session_id,
    }
}

fn request<'a>(
    fx: &'a ActFixture,
    client: &'a str,
    origin_id: &'a str,
    text: &'a str,
    target_layer: SessionLayer,
) -> ActRequest<'a> {
    ActRequest {
        xdg_runtime_dir: fx.xdg.path(),
        grok_home: fx.grok_home.path(),
        xdg_state_home: fx.state.path(),
        session_id: fx.session_id,
        client,
        origin_id,
        text,
        target_layer,
    }
}

#[test]
fn interject_rejected_when_allow_act_is_false() {
    let fx = act_fixture("sess-act-interject-disabled", false);
    let err = interject(request(
        &fx,
        "elephant",
        "origin-interject-disabled",
        "this must not land",
        SessionLayer::L1,
    ))
    .expect_err(CONTRACT_ALLOW_ACT);
    assert_eq!(
        err.code(),
        "act_disabled",
        "{CONTRACT_ALLOW_ACT} interject error code must be act_disabled, got {err:?}"
    );
    assert!(
        matches!(err, ActError::ActDisabled),
        "{CONTRACT_ALLOW_ACT} interject must be ActError::ActDisabled, got {err:?}"
    );
    let _ = &fx.listener;
}

#[test]
fn queue_rejected_when_allow_act_is_false() {
    let fx = act_fixture("sess-act-queue-disabled", false);
    let err = queue(request(
        &fx,
        "elephant",
        "origin-queue-disabled",
        "this must not queue",
        SessionLayer::L1,
    ))
    .expect_err(CONTRACT_ALLOW_ACT);
    assert_eq!(
        err.code(),
        "act_disabled",
        "{CONTRACT_ALLOW_ACT} queue error code must be act_disabled, got {err:?}"
    );
    assert!(
        matches!(err, ActError::ActDisabled),
        "{CONTRACT_ALLOW_ACT} queue must be ActError::ActDisabled, got {err:?}"
    );
    let _ = &fx.listener;
}

#[test]
fn interject_round_trips_and_tui_shows_bus_client_attribution() {
    let fx = act_fixture("sess-act-interject-roundtrip", true);
    let client = "elephant";
    let text = "steer the turn";
    let accepted = interject(request(
        &fx,
        client,
        "origin-interject-roundtrip",
        text,
        SessionLayer::L1,
    ))
    .expect(CONTRACT_ROUND_TRIP);
    let expected = format!("[bus: {client}] {text}");
    assert_eq!(
        accepted.tui_attribution, expected,
        "{CONTRACT_ROUND_TRIP} got {:?}",
        accepted.tui_attribution
    );
    assert_eq!(
        accepted.text, text,
        "{CONTRACT_ROUND_TRIP} text must round-trip"
    );
    assert_eq!(
        accepted.client, client,
        "{CONTRACT_ROUND_TRIP} client must round-trip"
    );
    let _ = &fx.listener;
}

#[test]
fn act_with_reused_origin_id_is_refused() {
    let fx = act_fixture("sess-act-origin-bound", true);
    let origin = "origin-bound-once";
    let first = interject(request(
        &fx,
        "elephant",
        origin,
        "first act with this origin",
        SessionLayer::L1,
    ))
    .expect("the first act with an origin id is allowed");
    assert_eq!(first.origin_id, origin);
    let err = interject(request(
        &fx,
        "elephant",
        origin,
        "second act with the same origin",
        SessionLayer::L1,
    ))
    .expect_err(CONTRACT_ORIGIN);
    assert_eq!(
        err.code(),
        "origin_reused",
        "{CONTRACT_ORIGIN} reused origin error code must be origin_reused, got {err:?}"
    );
    match &err {
        ActError::OriginReused { origin_id } => {
            assert_eq!(origin_id, origin, "{CONTRACT_ORIGIN}")
        }
        other => panic!("{CONTRACT_ORIGIN} expected OriginReused, got {other:?}"),
    }
    let second_origin = interject(request(
        &fx,
        "elephant",
        "origin-bound-other",
        "a different origin still lands",
        SessionLayer::L1,
    ))
    .expect("the origin bound is 1 per origin id, not one act for the whole session");
    assert_eq!(second_origin.origin_id, "origin-bound-other");
    let _ = &fx.listener;
}

#[test]
fn interject_must_not_address_an_l3() {
    let fx = act_fixture("sess-act-no-l3", true);
    let err = interject(request(
        &fx,
        "elephant",
        "origin-address-l3",
        "do not inject into an L3",
        SessionLayer::L3,
    ))
    .expect_err(CONTRACT_L3);
    assert_eq!(
        err.code(),
        "addresses_l3",
        "{CONTRACT_L3} error code must be addresses_l3, got {err:?}"
    );
    assert!(
        matches!(err, ActError::AddressesL3),
        "{CONTRACT_L3} must be ActError::AddressesL3, got {err:?}"
    );
    let _ = &fx.listener;
}

#[test]
fn encode_act_frame_round_trips_escaped_multiline_acts() {
    let text = "line1\n\nline2\r\ncol\tcol\\n trailing ";
    for method in ["type", "interject", "queue"] {
        let bytes = encode_act_frame(method, "elephant", "origin-ml-act", text);
        let parsed = act_from_frame(&bytes).expect("escaped multiline act frame");
        assert_eq!(parsed.method, method);
        assert_eq!(parsed.text, text);
    }
}
