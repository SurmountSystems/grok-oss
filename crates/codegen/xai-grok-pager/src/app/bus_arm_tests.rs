//! S6 red tests: Connect records the client; disconnect clears it. There is no `/bus arm` or `/bus off`.
//!
//! These tests call `BusArm` only. They do not go through `bus_cmd`, CLI, or
//! render. Wired from `bus_arm.rs` via `#[path]` so `app/mod.rs` is unchanged.

use super::{BUS_CHIP_PULSE, BusArm, BusArmError};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const HOLLOW_CHIP: &str = "◎ e2e";

const SESSION: &str = "sess-e2e-1";
const CLIENT: &str = "e2e";
const CONNECTED_CHIP: &str = "◉ e2e";

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press_mods(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn takeback_chord() -> KeyEvent {
    press_mods(
        KeyCode::Char('b'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

fn takeback_chord_upper() -> KeyEvent {
    press_mods(
        KeyCode::Char('B'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}

fn with_kind(code: KeyCode, kind: KeyEventKind) -> KeyEvent {
    let mut key = KeyEvent::new(code, KeyModifiers::NONE);
    key.kind = kind;
    key
}

fn connect_armed() -> BusArm {
    let mut arm = BusArm::default();
    arm.connect(SESSION, CLIENT, true)
        .expect("connect with allow_act must succeed");
    arm
}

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
fn operator_same_key_twice_disarms_until_next_connect() {
    let mut arm = connect_armed();
    assert!(
        arm.is_armed(),
        "connect must arm before the Operator keystroke"
    );
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(
        !arm.on_operator_keystroke(&key, base),
        "first press stays armed"
    );
    assert!(
        !arm.on_operator_keystroke(&key, base + Duration::from_secs(1)),
        "second same ordinary press within 2s must not disarm"
    );
    assert!(
        arm.is_armed(),
        "ordinary keys do not disarm until Ctrl+Shift+B takeback"
    );
    assert!(
        arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(2)),
        "Ctrl+Shift+B takeback must disarm"
    );
    assert!(
        !arm.is_armed(),
        "Ctrl+Shift+B takeback disarms until the next connect"
    );
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act after Operator takeover must be refused until the next connect");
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
fn operator_same_key_twice_clears_the_status_bar() {
    let mut arm = connect_armed();
    assert_eq!(
        arm.status_chip().as_deref(),
        Some(CONNECTED_CHIP),
        "status bar shows connected before the Operator keystroke"
    );
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(!arm.on_operator_keystroke(&key, base + Duration::from_secs(1)));
    assert!(arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(2)));
    assert_eq!(
        arm.status_chip(),
        None,
        "Ctrl+Shift+B takeback must clear the status bar"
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
    let mut arm = connect_armed();
    assert!(
        arm.last_activity_at.is_some(),
        "connect counts as activity before the Operator keystroke"
    );
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(!arm.on_operator_keystroke(&key, base + Duration::from_secs(1)));
    assert!(arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(2)));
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
    let mut arm = connect_armed();
    let at = arm
        .last_activity_at
        .expect("connect sets pulse-dirty via note_activity");
    assert!(
        arm.tick_pulse(at),
        "pulse-dirty is set on connect before Operator preemption"
    );
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(!arm.on_operator_keystroke(&key, base + Duration::from_secs(1)));
    assert!(arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(2)));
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

#[test]
fn operator_one_press_keeps_connection() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(
        !arm.on_operator_keystroke(&key, base),
        "one press must not disarm"
    );
    assert!(arm.is_armed(), "one press keeps the connection");
    assert_eq!(arm.connected_client(), Some(CLIENT));
    assert_eq!(arm.status_chip().as_deref(), Some(CONNECTED_CHIP));
    arm.refuse_act_if_not_armed()
        .expect("act stays allowed after one press");
}

#[test]
fn ctrl_shift_b_disarms_and_ordinary_keys_do_not() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let mut ordinary = vec![
        press(KeyCode::Char('a')),
        press(KeyCode::Char('a')),
        press(KeyCode::Char('j')),
        press(KeyCode::Char('k')),
        press(KeyCode::Char('b')),
        press(KeyCode::Char('/')),
        press(KeyCode::Esc),
        press(KeyCode::Enter),
        press(KeyCode::Tab),
        press(KeyCode::Up),
        press(KeyCode::Down),
        press(KeyCode::Left),
        press(KeyCode::Right),
        press(KeyCode::PageUp),
        press(KeyCode::PageDown),
        press_mods(KeyCode::Char('b'), KeyModifiers::CONTROL),
        press_mods(KeyCode::Char('b'), KeyModifiers::SHIFT),
        press_mods(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
    ];
    let mut takeback_repeat = takeback_chord();
    takeback_repeat.kind = KeyEventKind::Repeat;
    ordinary.push(takeback_repeat);
    let mut takeback_release = takeback_chord();
    takeback_release.kind = KeyEventKind::Release;
    ordinary.push(takeback_release);
    for (i, key) in ordinary.iter().enumerate() {
        let at = base + Duration::from_millis(10 * (i as u64 + 1));
        assert!(
            !arm.on_operator_keystroke(key, at),
            "ordinary key {key:?} must not disarm"
        );
        assert!(
            arm.is_armed(),
            "ordinary keys, arrows, j/k, Escape, Enter, Tab, scrolling, and /limits keep the bus armed"
        );
        assert_eq!(
            arm.status_chip().as_deref(),
            Some(CONNECTED_CHIP),
            "status bar chip stays visible while connected"
        );
        arm.refuse_act_if_not_armed()
            .expect("acts stay allowed after ordinary keys");
    }
    assert!(
        arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(1)),
        "Ctrl+Shift+B takeback must disarm"
    );
    assert!(
        !arm.is_armed(),
        "Ctrl+Shift+B takeback disarms until the next connect"
    );
    assert_eq!(
        arm.status_chip(),
        None,
        "takeback leaves the chip empty until the next connect"
    );
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act after Ctrl+Shift+B takeback must be refused until the next connect");
    assert_eq!(err, BusArmError::Preempted);
    assert_eq!(err.code(), "preempted");
    arm.connect(SESSION, CLIENT, true)
        .expect("next connect re-arms");
    assert!(arm.is_armed());
    assert_eq!(arm.status_chip().as_deref(), Some(CONNECTED_CHIP));
    assert!(
        arm.on_operator_keystroke(&takeback_chord_upper(), Instant::now()),
        "Ctrl+Shift+B with uppercase B must also takeback"
    );
    assert!(!arm.is_armed());
    assert_eq!(arm.status_chip(), None);
}

#[test]
fn operator_same_instant_replay_does_not_disarm() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let key = press(KeyCode::Char('j'));
    assert!(
        !arm.on_operator_keystroke(&key, base),
        "first press must not disarm"
    );
    assert!(
        !arm.on_operator_keystroke(&key, base),
        "ActionThenForward replay at the same Instant is the same physical key"
    );
    assert!(arm.is_armed(), "one real Operator j leaves the chip");
    assert_eq!(arm.status_chip().as_deref(), Some(CONNECTED_CHIP));
    assert!(
        !arm.on_operator_keystroke(&key, base + Duration::from_millis(80)),
        "a later matching ordinary press must not disarm"
    );
    assert!(arm.is_armed());
    assert!(
        arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(1)),
        "Ctrl+Shift+B takeback must disarm after ordinary j"
    );
    assert!(!arm.is_armed());
}

#[test]
fn operator_same_key_twice_within_2s_disarms() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(
        !arm.on_operator_keystroke(&key, base + Duration::from_secs(1)),
        "same ordinary key twice within 2s must not disarm"
    );
    assert!(arm.is_armed());
    assert_eq!(arm.connected_client(), Some(CLIENT));
    assert!(arm.on_operator_keystroke(&takeback_chord(), base + Duration::from_secs(2)));
    assert!(!arm.is_armed());
    assert_eq!(arm.connected_client(), None);
}

#[test]
fn operator_same_key_exactly_2s_disarms() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_2s = base + Duration::from_secs(2);
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(
        !arm.on_operator_keystroke(&key, at_2s),
        "same ordinary key at exactly 2s must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

#[test]
fn operator_same_key_more_than_2s_does_not_disarm() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let after_window = base + Duration::from_secs(2) + Duration::from_nanos(1);
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(
        !arm.on_operator_keystroke(&key, after_window),
        "delay over 2s must not disarm; that press is the new first"
    );
    assert!(arm.is_armed(), "stays armed after a late same-key press");
    assert_eq!(arm.connected_client(), Some(CLIENT));
    assert!(
        !arm.on_operator_keystroke(&key, after_window + Duration::from_secs(1)),
        "a later matching ordinary press must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), after_window + Duration::from_secs(2)));
    assert!(!arm.is_armed());
}

#[test]
fn operator_different_key_resets_pending() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let a = press(KeyCode::Char('a'));
    let b = press(KeyCode::Char('b'));
    assert!(!arm.on_operator_keystroke(&a, base));
    assert!(
        !arm.on_operator_keystroke(&b, at_1s),
        "a different key must not disarm; it becomes the new first"
    );
    assert!(arm.is_armed());
    assert!(
        !arm.on_operator_keystroke(&b, at_2s),
        "a second matching ordinary press of the new key must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

#[test]
fn operator_different_modifiers_reset_pending() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let plain = press(KeyCode::Char('a'));
    let shifted = press_mods(KeyCode::Char('a'), KeyModifiers::SHIFT);
    assert!(!arm.on_operator_keystroke(&plain, base));
    assert!(
        !arm.on_operator_keystroke(&shifted, at_1s),
        "different modifiers must not disarm; that press is the new first"
    );
    assert!(arm.is_armed());
    assert!(
        !arm.on_operator_keystroke(&shifted, at_2s),
        "a second ordinary press with those modifiers must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

#[test]
fn operator_repeat_is_ignored() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let down = press(KeyCode::Char('a'));
    let repeat = with_kind(KeyCode::Char('a'), KeyEventKind::Repeat);
    assert!(!arm.on_operator_keystroke(&repeat, base));
    assert!(
        arm.is_armed(),
        "Repeat before any Press must not arm pending"
    );
    assert!(!arm.on_operator_keystroke(&down, base));
    assert!(
        !arm.on_operator_keystroke(&repeat, at_1s),
        "Repeat must not disarm and must not change pending"
    );
    assert!(arm.is_armed());
    assert!(
        !arm.on_operator_keystroke(&down, at_2s),
        "a later matching ordinary Press after Repeat must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

#[test]
fn operator_release_is_ignored() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let down = press(KeyCode::Char('a'));
    let up = with_kind(KeyCode::Char('a'), KeyEventKind::Release);
    assert!(!arm.on_operator_keystroke(&up, base));
    assert!(
        arm.is_armed(),
        "Release before any Press must not arm pending"
    );
    assert!(!arm.on_operator_keystroke(&down, base));
    assert!(
        !arm.on_operator_keystroke(&up, at_1s),
        "Release must not disarm and must not change pending"
    );
    assert!(arm.is_armed());
    assert!(
        !arm.on_operator_keystroke(&down, at_2s),
        "a later matching ordinary Press after Release must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

#[test]
fn connect_after_first_press_clears_pending() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(arm.is_armed());
    arm.connect(SESSION, CLIENT, true)
        .expect("connect after a first press must succeed");
    assert!(
        !arm.on_operator_keystroke(&key, at_1s),
        "connect clears pending so the next press is a new first and does not disarm"
    );
    assert!(arm.is_armed());
    assert_eq!(arm.connected_client(), Some(CLIENT));
}

#[test]
fn disconnect_after_first_press_clears_pending() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let key = press(KeyCode::Char('a'));
    assert!(!arm.on_operator_keystroke(&key, base));
    assert!(arm.is_armed());
    assert!(
        arm.pending.is_none(),
        "ordinary first press must not store pending after Ctrl+Shift+B takeback"
    );
    arm.disconnect();
    assert!(
        arm.pending.is_none(),
        "disconnect after a first press must leave pending clear"
    );
    arm.connect(SESSION, CLIENT, true)
        .expect("connect after disconnect must succeed");
    assert!(
        !arm.on_operator_keystroke(&key, at_1s),
        "ordinary press after reconnect must not disarm"
    );
    assert!(arm.is_armed());
    assert_eq!(arm.connected_client(), Some(CLIENT));
    assert!(
        arm.on_operator_keystroke(&takeback_chord(), at_2s),
        "Ctrl+Shift+B takeback after reconnect must disarm"
    );
    assert!(!arm.is_armed());
}

#[test]
fn operator_modifier_is_ignored() {
    let mut arm = connect_armed();
    let base = Instant::now();
    let at_1s = base + Duration::from_secs(1);
    let at_2s = base + Duration::from_secs(2);
    let down = press(KeyCode::Char('a'));
    let modifier = press(KeyCode::Modifier(ModifierKeyCode::LeftShift));
    assert!(!arm.on_operator_keystroke(&modifier, base));
    assert!(
        arm.is_armed(),
        "Modifier before any Press must not arm pending"
    );
    assert!(!arm.on_operator_keystroke(&down, base));
    assert!(
        !arm.on_operator_keystroke(&modifier, at_1s),
        "Modifier must not disarm and must not change pending"
    );
    assert!(arm.is_armed());
    assert!(
        !arm.on_operator_keystroke(&down, at_2s),
        "a later matching ordinary Press after Modifier must not disarm"
    );
    assert!(arm.is_armed());
    assert!(arm.on_operator_keystroke(&takeback_chord(), at_2s + Duration::from_millis(1)));
    assert!(!arm.is_armed());
}

fn unique_session(tag: &str) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "rbr-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn restore_path(xdg: &std::path::Path, session: &str) -> PathBuf {
    xdg.join("grok-oss")
        .join(format!("rebuild-bus-restore-{session}"))
}

#[test]
#[serial_test::serial]
fn rebuild_bus_restore_roundtrip_preserves_client_id_and_label() {
    let xdg = tempfile::TempDir::new().expect("xdg");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _reexec = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let session = unique_session("roundtrip");
    let identity = PathBuf::from("/tmp/rebuild-restore-identity.json");
    let mut live = BusArm::default();
    live.connect_identity(&session, "e2e", "Elephant", Some(identity.clone()), true)
        .expect("connect");
    assert!(
        restore_path(xdg.path(), &session).is_file(),
        "successful connect writes the restore file"
    );

    let mut restored = BusArm::default();
    assert!(
        restored.try_restore_rebuild(&session, true),
        "matching session restores the arm"
    );
    assert_eq!(restored.connected_client_id(), Some("e2e"));
    assert_eq!(restored.connected_client(), Some("Elephant"));
    assert_eq!(restored.identity_file(), Some(identity.as_path()));
    assert_eq!(restored.connected_session(), Some(session.as_str()));
}

#[test]
#[serial_test::serial]
fn rebuild_bus_restore_ignores_different_session_id() {
    let xdg = tempfile::TempDir::new().expect("xdg");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _reexec = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let session = unique_session("match");
    let other = unique_session("other");
    let mut live = BusArm::default();
    live.connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");
    let path = restore_path(xdg.path(), &session);
    assert!(path.is_file());

    let mut restored = BusArm::default();
    assert!(
        !restored.try_restore_rebuild(&other, true),
        "a different session id must not restore"
    );
    assert!(!restored.is_armed());
    assert!(
        path.is_file(),
        "ignored restore must leave the matching session file"
    );
}

#[test]
#[serial_test::serial]
fn rebuild_restore_survives_second_rebuild() {
    let xdg = tempfile::TempDir::new().expect("xdg");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _reexec = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let session = unique_session("twice");
    let mut live = BusArm::default();
    live.connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");
    let path = restore_path(xdg.path(), &session);
    assert!(path.is_file(), "successful connect writes the restore file");

    let mut first = BusArm::default();
    assert!(
        first.try_restore_rebuild(&session, true),
        "first /rebuild restores the arm"
    );
    assert!(first.is_armed());
    assert_eq!(first.connected_client_id(), Some("e2e"));
    assert_eq!(first.connected_client(), Some("Elephant"));
    assert!(
        path.is_file(),
        "restore must leave the file so a later /rebuild of the same session can restore again"
    );

    let mut second = BusArm::default();
    assert!(
        second.try_restore_rebuild(&session, true),
        "a second /rebuild of the same session must restore again"
    );
    assert!(second.is_armed(), "second restore must re-arm");
    assert_eq!(second.connected_client_id(), Some("e2e"));
    assert_eq!(second.connected_client(), Some("Elephant"));
    assert!(
        path.is_file(),
        "the restore file still exists after the second restore"
    );
}

#[test]
#[serial_test::serial]
fn rebuild_bus_restore_does_not_override_preempted_takeback() {
    let xdg = tempfile::TempDir::new().expect("xdg");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _reexec = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let session = unique_session("takeback");
    let mut arm = BusArm::default();
    arm.connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");
    let now = Instant::now();
    assert!(
        arm.on_operator_keystroke(&takeback_chord(), now),
        "Ctrl+Shift+B takeback must disarm"
    );
    assert!(!arm.is_armed());
    assert_eq!(arm.refuse_act_if_not_armed(), Err(BusArmError::Preempted));
    let path = restore_path(xdg.path(), &session);
    assert!(!path.exists(), "takeback deletes the restore file");

    let mut other = BusArm::default();
    other
        .connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("rewrite");
    assert!(path.is_file());
    assert!(
        !arm.try_restore_rebuild(&session, true),
        "restore must not re-arm a preempted takeback"
    );
    assert!(!arm.is_armed());
    assert_eq!(arm.refuse_act_if_not_armed(), Err(BusArmError::Preempted));
}

#[test]
#[serial_test::serial]
fn rebuild_reexec_restores_act_armed_on_matching_session() {
    let src = include_str!("dispatch/session/load.rs");
    let announce = src
        .find("announce_rebuild_relaunch_identity")
        .expect("announce_rebuild_relaunch_identity in load.rs");
    let restore = src
        .find("restore_rebuild_bus_after_announce")
        .expect("restore_rebuild_bus_after_announce after announce");
    assert!(
        restore > announce,
        "load.rs restores after announce_rebuild_relaunch_identity"
    );

    let xdg = tempfile::TempDir::new().expect("xdg");
    let grok_home = tempfile::TempDir::new().expect("grok_home");
    std::fs::write(
        grok_home.path().join("config.toml"),
        "[bus]\nallow_act = true\n",
    )
    .expect("config");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _reexec = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
    let session = unique_session("reexec");
    let mut live = BusArm::default();
    live.connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");

    let mut restored = BusArm::default();
    super::restore_rebuild_bus_after_announce(&mut restored, &session);
    assert!(
        restored.is_armed(),
        "re-exec restores act on the matching session"
    );
    assert_eq!(restored.connected_client_id(), Some("e2e"));
    assert_eq!(restored.connected_client(), Some("Elephant"));
    assert_eq!(
        restored.status_chip().as_deref(),
        Some("◉ Elephant"),
        "chip stays visible after restore_rebuild_bus_after_announce"
    );
}

#[test]
#[serial_test::serial]
fn slash_disconnect_clears_arm_and_restore_file() {
    use crate::acp::model_state::ModelState;
    use crate::app::app_view::tests::test_app_with_agent;
    use crate::slash::command::CommandResult;
    use crate::slash::commands::builtin_commands;

    let xdg = tempfile::TempDir::new().expect("xdg");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let session = unique_session("slash-disconnect");
    let mut app = test_app_with_agent();
    let id = *app.agents.keys().next().expect("fixture agent");
    app.agents
        .get_mut(&id)
        .expect("fixture agent")
        .bus_arm
        .connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");
    let path = restore_path(xdg.path(), &session);
    assert!(
        path.is_file(),
        "connect writes the restore file before /disconnect"
    );
    assert!(
        app.agents
            .get(&id)
            .expect("fixture agent")
            .bus_arm
            .is_armed()
    );

    let models = ModelState::default();
    let mut ctx = crate::slash::commands::tests::make_ctx(&models);
    let cmd = builtin_commands()
        .into_iter()
        .find(|command| command.name() == "disconnect")
        .expect("/disconnect must be registered");
    let CommandResult::Action(action) = cmd.run(&mut ctx, "") else {
        panic!("/disconnect must dispatch an Action");
    };
    crate::app::dispatch::dispatch(action, &mut app);

    let arm = &app.agents.get(&id).expect("fixture agent").bus_arm;
    assert!(!arm.is_armed(), "/disconnect must disarm");
    assert_eq!(arm.status_chip(), None, "/disconnect clears the status bar");
    let err = arm
        .refuse_act_if_not_armed()
        .expect_err("act after /disconnect must be refused");
    assert_eq!(
        err,
        BusArmError::NotArmed,
        "/disconnect is not_armed, not preempted"
    );
    assert_eq!(err.code(), "not_armed");
    assert!(!path.exists(), "/disconnect must delete the restore file");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn publish_live_sessions_syncs_restored_bus_arm_into_live_meta() {
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::app_view::tests::test_app;
    use crate::app::bus_listen::{publish_live_sessions, unbind_live_session};
    use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};

    let xdg = tempfile::TempDir::new().expect("xdg");
    let grok_home = tempfile::TempDir::new().expect("grok_home");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
    let session = unique_session("live-meta");
    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        session.clone(),
    ));
    agent
        .bus_arm
        .connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("connect");
    app.agents.insert(agent.session.id, agent);
    publish_live_sessions(&app);
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("sessions");
    let row = rows.iter().find(|row| row.id == session).expect("live row");
    assert!(row.act_armed, "restored bus_arm sets LiveMeta.act_armed");
    assert_eq!(row.connected_client.as_deref(), Some("Elephant"));
    unbind_live_session(&session);
}

/// Socket bound while unarmed, then session-load restore, then disconnect poll.
/// The arm and restore file must stay. A real bus disconnect still clears both.
#[cfg(unix)]
#[test]
#[serial_test::serial]
fn rebuild_restore_after_socket_bind_keeps_arm_and_restore_file() {
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::app_view::tests::test_app;
    use crate::app::bus_listen::{poll_connects, publish_live_sessions, unbind_live_session};
    use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};

    let xdg = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("xdg");
    let grok_home = tempfile::Builder::new()
        .prefix("e")
        .tempdir_in("/tmp")
        .expect("grok_home");
    std::fs::write(
        grok_home.path().join("config.toml"),
        "[bus]\nallow_act = true\n",
    )
    .expect("write bus config");
    let _xdg = xai_grok_test_support::EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
    let _relaunch = xai_grok_test_support::EnvGuard::set("GROK_REBUILD_RELAUNCH", "1");
    let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
    let session = unique_session("bind-rst");
    let path = restore_path(xdg.path(), &session);

    let mut live = BusArm::default();
    live.connect_identity(&session, "e2e", "Elephant", None, true)
        .expect("write restore file");
    assert!(path.is_file(), "live connect writes the restore file");

    let mut app = test_app();
    let mut agent = make_agent();
    agent.session.session_id = Some(agent_client_protocol::v1::schema::SessionId::new(
        session.clone(),
    ));
    let agent_id = agent.session.id;
    assert!(
        !agent.bus_arm.is_armed(),
        "bind must happen while bus_arm is unarmed"
    );
    app.agents.insert(agent_id, agent);

    publish_live_sessions(&app);
    let ctx = BusListContext {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    };
    let start = Instant::now();
    let mut saw_unconnected = false;
    while start.elapsed() < Duration::from_secs(2) {
        if let Ok(rows) = bus_sessions(&ctx)
            && rows
                .iter()
                .any(|row| row.id == session && !row.act_armed && row.connected_client.is_none())
        {
            saw_unconnected = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_unconnected,
        "bind while unarmed must publish a socket with no connected client"
    );

    {
        let agent = app.agents.get_mut(&agent_id).expect("agent");
        super::restore_rebuild_bus_after_announce(&mut agent.bus_arm, &session);
        assert!(
            agent.bus_arm.is_armed(),
            "session-load restore must arm bus_arm"
        );
        assert_eq!(agent.bus_arm.connected_client(), Some("Elephant"));
    }
    assert!(
        path.is_file(),
        "restore must leave the file so a later /rebuild can restore again"
    );

    poll_connects(&mut app);

    let arm = &app.agents.get(&agent_id).expect("agent").bus_arm;
    assert!(
        arm.is_armed(),
        "restore after bind must keep the arm after the disconnect poll"
    );
    assert_eq!(arm.connected_client(), Some("Elephant"));
    assert!(
        path.is_file(),
        "restore file must stay after the disconnect poll"
    );
    unbind_live_session(&session);
}
