//! S6 red tests: connecting is the arm. There is no `/bus arm` or `/bus off`.
//!
//! These tests call `BusArm` only. They do not go through `bus_cmd`, CLI, or
//! render. Wired from `bus_arm.rs` via `#[path]` so `app/mod.rs` is unchanged.

use super::{BUS_CHIP_PULSE, BusArm, BusArmError};
use std::time::{Duration, Instant};

const HOLLOW_CHIP: &str = "◎ e2e";

const SESSION: &str = "sess-e2e-1";
const CLIENT: &str = "e2e";
const CONNECTED_CHIP: &str = "◉ e2e";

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
    assert_eq!(
        arm.last_activity_at, None,
        "a rejected connect must not record last_activity_at"
    );
}

#[test]
fn status_chip_is_filled_modem_light_when_armed_and_none_when_disarmed() {
    let mut arm = BusArm::default();
    assert_eq!(arm.status_chip(), None, "disarmed paints no chip");
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert_eq!(
        arm.status_chip().as_deref(),
        Some(CONNECTED_CHIP),
        "status_chip formats ◉ {{client}} while armed; pulse glyphs live in render"
    );
    arm.disconnect();
    assert_eq!(arm.status_chip(), None, "disconnect returns None");
}

#[test]
fn connect_counts_as_activity() {
    let mut arm = BusArm::default();
    assert_eq!(arm.last_activity_at, None);
    let before = Instant::now();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect counts as activity and records last_activity_at");
    assert!(
        at >= before,
        "connect must stamp last_activity_at at connect time"
    );
}

#[test]
fn note_activity_sets_last_activity_at() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    arm.last_activity_at = None;
    let before = Instant::now();
    arm.note_activity();
    let at = arm
        .last_activity_at
        .expect("note_activity records last_activity_at");
    assert!(
        at >= before,
        "note_activity must stamp last_activity_at to now"
    );
}

#[test]
fn disconnect_clears_last_activity_at() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert!(
        arm.last_activity_at.is_some(),
        "connect counts as activity before disconnect"
    );
    arm.disconnect();
    assert_eq!(
        arm.last_activity_at, None,
        "disconnect must clear last_activity_at so a dead chip cannot keep pulsing"
    );
    assert_eq!(arm.status_chip(), None);
}

#[test]
fn operator_preemption_clears_last_activity_at() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    assert!(
        arm.last_activity_at.is_some(),
        "connect counts as activity before the Operator keystroke"
    );
    arm.on_operator_keystroke();
    assert_eq!(
        arm.last_activity_at, None,
        "Operator preemption must clear last_activity_at"
    );
    assert_eq!(arm.status_chip(), None);
}

#[test]
fn tick_pulse_is_true_throughout_500ms_true_once_after_expiry_then_false() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect sets pulse-dirty via note_activity");
    for elapsed in [0_u64, 100, 200, 300, 400, 499] {
        assert!(
            arm.tick_pulse(at + Duration::from_millis(elapsed)),
            "tick_pulse must stay true throughout the 500 ms pulse window, elapsed={elapsed} ms"
        );
    }
    let after = at + BUS_CHIP_PULSE;
    assert!(
        arm.tick_pulse(after),
        "tick_pulse must return true exactly once after expiry so the chip can settle"
    );
    assert!(
        !arm.tick_pulse(after),
        "the settle frame must not repeat; a second post-expiry tick_pulse is idle"
    );
    assert!(
        !arm.tick_pulse(after + Duration::from_millis(1)),
        "idle after settle must request zero further redraws"
    );
    assert!(
        !arm.tick_pulse(after + Duration::from_millis(100)),
        "idle after settle must request zero further redraws"
    );
}

#[test]
fn tick_pulse_false_after_disconnect_with_no_settle_redraw() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect sets pulse-dirty via note_activity");
    assert!(
        arm.tick_pulse(at),
        "pulse-dirty is set on connect before disconnect"
    );
    arm.disconnect();
    assert!(
        !arm.tick_pulse(at),
        "disconnect must clear pulse-dirty immediately"
    );
    assert!(
        !arm.tick_pulse(at + BUS_CHIP_PULSE),
        "disconnect must not leave a settle redraw after the old stamp expires"
    );
}

#[test]
fn tick_pulse_false_after_operator_preemption_with_no_settle_redraw() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect sets pulse-dirty via note_activity");
    assert!(
        arm.tick_pulse(at),
        "pulse-dirty is set on connect before Operator preemption"
    );
    arm.on_operator_keystroke();
    assert!(
        !arm.tick_pulse(at),
        "Operator preemption must clear pulse-dirty immediately"
    );
    assert!(
        !arm.tick_pulse(at + BUS_CHIP_PULSE),
        "Operator preemption must not leave a settle redraw after the old stamp expires"
    );
}

#[test]
fn tick_pulse_false_after_connect_reject_with_no_settle_redraw() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect sets pulse-dirty via note_activity");
    assert!(
        arm.tick_pulse(at),
        "pulse-dirty is set on connect before connect-reject"
    );
    let err = arm
        .connect(SESSION, CLIENT, false)
        .expect_err("allow_act false is connect-reject");
    assert_eq!(err, BusArmError::ActDisabled);
    assert!(
        !arm.tick_pulse(at),
        "connect-reject must clear pulse-dirty immediately"
    );
    assert!(
        !arm.tick_pulse(at + BUS_CHIP_PULSE),
        "connect-reject must not leave a settle redraw after the old stamp expires"
    );
}

#[test]
fn painted_status_chip_phase_is_elapsed_ms_over_100_mod_2_not_animation_tick() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect stamps last_activity_at");
    assert_eq!(
        arm.painted_status_chip(0, at).as_deref(),
        Some(CONNECTED_CHIP),
        "elapsed 0 ms: (0 / 100) % 2 == 0 must paint filled ◉ e2e even when animation_tick is 0"
    );
    assert_eq!(
        arm.painted_status_chip(1, at).as_deref(),
        Some(CONNECTED_CHIP),
        "elapsed 0 ms must stay filled ◉ e2e when animation_tick is 1; phase is elapsed time, not tick % 2"
    );
    assert_eq!(
        arm.painted_status_chip(0, at + Duration::from_millis(99))
            .as_deref(),
        Some(CONNECTED_CHIP),
        "elapsed 99 ms: (99 / 100) % 2 == 0 must stay filled ◉ e2e"
    );
    assert_eq!(
        arm.painted_status_chip(0, at + Duration::from_millis(100))
            .as_deref(),
        Some(HOLLOW_CHIP),
        "elapsed 100 ms: (100 / 100) % 2 == 1 must paint hollow ◎ e2e even when animation_tick is 0"
    );
    assert_eq!(
        arm.painted_status_chip(0, at + Duration::from_millis(199))
            .as_deref(),
        Some(HOLLOW_CHIP),
        "elapsed 199 ms must stay hollow ◎ e2e"
    );
    assert_eq!(
        arm.painted_status_chip(1, at + Duration::from_millis(200))
            .as_deref(),
        Some(CONNECTED_CHIP),
        "elapsed 200 ms: (200 / 100) % 2 == 0 must paint filled ◉ e2e even when animation_tick is 1"
    );
}

#[test]
fn painted_status_chip_settles_to_solid_filled_after_pulse_window() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    let at = arm
        .last_activity_at
        .expect("connect stamps last_activity_at");
    let after = at + BUS_CHIP_PULSE;
    assert_eq!(
        arm.painted_status_chip(1, after).as_deref(),
        Some(CONNECTED_CHIP),
        "post-window frame must settle to solid filled ◉ e2e even when animation_tick is odd"
    );
    assert_eq!(
        arm.painted_status_chip(999, after + Duration::from_millis(50))
            .as_deref(),
        Some(CONNECTED_CHIP),
        "idle after expiry must stay solid filled ◉ e2e"
    );
}

#[test]
fn armed_idle_chip_is_solid_filled_and_tick_pulse_is_false() {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    arm.last_activity_at = None;
    let now = Instant::now();
    assert_eq!(
        arm.painted_status_chip(1, now).as_deref(),
        Some(CONNECTED_CHIP),
        "an armed session with no activity must paint solid filled ◉ e2e"
    );
    assert!(
        !arm.tick_pulse(now),
        "an armed session with no activity must not request pulse redraws"
    );
    assert!(
        !arm.tick_pulse(now + BUS_CHIP_PULSE),
        "idle armed must not request a settle redraw"
    );
}
