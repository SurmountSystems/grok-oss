//! S6 red tests: connecting is the arm. There is no `/bus arm` or `/bus off`.
//!
//! These tests call `BusArm` only. They do not go through `bus_cmd`, CLI, or
//! render. Wired from `bus_arm.rs` via `#[path]` so `app/mod.rs` is unchanged.

use super::{BusArm, BusArmError};

const SESSION: &str = "sess-e2e-1";
const CLIENT: &str = "e2e";
const CONNECTED_CHIP: &str = "bus: connected e2e";

#[test]
fn bus_connect_arms_the_named_session_and_status_bar_shows_connected() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert_eq!(
        arm.connected_session(),
        Some(SESSION),
        "connect arms the named session"
    );
    assert_eq!(arm.connected_client(), Some(CLIENT));
    assert!(arm.is_armed(), "connect is the arm");
    assert_eq!(
        arm.status_chip().as_deref(),
        Some(CONNECTED_CHIP),
        "status bar shows connected"
    );
    arm.refuse_act_if_not_armed()
        .expect("act is allowed while connected");
}

#[test]
fn bus_act_without_connect_is_refused_with_not_armed() {
    let arm = BusArm::default();
    assert!(
        !arm.is_armed(),
        "not_armed means not connected; default is not connected"
    );
    assert_eq!(arm.status_chip(), None);
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act without connect must be refused");
    assert_eq!(err, BusArmError::NotArmed, "not_armed means not connected");
    assert_eq!(err.code(), "not_armed");
}

#[test]
fn operator_first_keystroke_disarms_until_next_connect() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert!(
        arm.is_armed(),
        "connect must arm before the Operator keystroke"
    );
    arm.on_operator_keystroke();
    assert!(
        !arm.is_armed(),
        "first Operator keystroke disarms until the next connect"
    );
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act after Operator keystroke must be refused until the next connect");
    assert_eq!(err, BusArmError::Preempted);
    assert_eq!(err.code(), "preempted");
    arm.connect(SESSION, CLIENT, true)
        .expect("next connect re-arms");
    assert!(
        arm.is_armed(),
        "next connect arms again; no auto re-arm before that"
    );
    assert_eq!(arm.status_chip().as_deref(), Some(CONNECTED_CHIP));
    arm.refuse_act_if_not_armed()
        .expect("act is allowed after the next connect");
}

#[test]
fn connect_persists_arm_and_wrong_client_is_not_armed() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    arm.refuse_act_for_client(CLIENT)
        .expect("connected client may act");
    let err = arm
        .refuse_act_for_client("other")
        .expect_err("other client must be not_armed");
    assert_eq!(err, BusArmError::NotArmed);
    assert!(arm.is_armed(), "wrong client does not drop the live arm");
    assert_eq!(arm.connected_client(), Some(CLIENT));
}

#[test]
fn bus_disconnect_disarms_and_clears_the_status_bar() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert_eq!(
        arm.status_chip().as_deref(),
        Some(CONNECTED_CHIP),
        "status bar shows connected before disconnect"
    );
    assert!(arm.is_armed());
    arm.disconnect();
    assert!(!arm.is_armed(), "disconnect disarms");
    assert_eq!(arm.status_chip(), None, "disconnect clears the status bar");
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act after disconnect must be refused");
    assert_eq!(err.code(), "not_armed");
}

#[test]
fn operator_first_keystroke_clears_the_status_bar() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert_eq!(
        arm.status_chip().as_deref(),
        Some(CONNECTED_CHIP),
        "status bar shows connected before the Operator keystroke"
    );
    arm.on_operator_keystroke();
    assert_eq!(
        arm.status_chip(),
        None,
        "first Operator keystroke clears the status bar"
    );
}

#[test]
fn bus_connect_is_rejected_when_allow_act_is_false() {
    let mut arm = BusArm::default();
    let err = arm
        .connect(SESSION, CLIENT, false)
        .expect_err("connect must be rejected when allow_act is false");
    assert_eq!(err, BusArmError::ActDisabled);
    assert_eq!(err.code(), "act_disabled");
    assert!(
        !arm.is_armed(),
        "a rejected connect must not arm the session"
    );
    assert_eq!(arm.status_chip(), None);
    assert_eq!(arm.connected_session(), None);
    assert_eq!(arm.connected_client(), None);
}
