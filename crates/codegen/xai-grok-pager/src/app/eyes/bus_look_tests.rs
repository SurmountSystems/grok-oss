//! Wave E contracts: eyes look is a session-bus client.
//!
//! When an L1 socket exists, look must read live L1 through the session bus.
//! It must not treat "leader sock exists" as the live path and must not use
//! `eyes/live.json` as the live source. PTY remains labeled simulation only
//! when no L1 socket exists.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use serde_json::json;
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, SessionLookState, bind_session_socket,
};
use xai_grok_shell::session_bus::methods::{LookRequest, look as bus_look};

use super::live_leader::{LIVE_KIND, SpawnProbe, run_in, run_in_with_probe};
use super::session::pty_session_path;
use super::{SessionUiState, short_toon_look, take_printed_eyes_output};
use crate::app::cli::EyesCommand;

const LIVE_COMPOSER: &str = "bus-live-tui-composer-token";
const LIVE_PLAN: &str = "bus-live-tui-plan-token";
const LIVE_QUEUE: &str = "bus-live-tui-queue-token";
const STALE_COMPOSER: &str = "stale-live-json-composer-token";
const STALE_PLAN: &str = "stale-live-json-plan-token";
const STALE_QUEUE: &str = "stale-live-json-queue-token";

/// Short temp root. Sock B1 binds with `tempfile::TempDir::new()`.
///
/// Bind temp path is `$XDG_RUNTIME_DIR/grok-oss/{session_id}.sock.{pid}.tmp`.
/// Linux `sockaddr_un.sun_path` is 108 bytes; the path must be shorter than
/// SUN_LEN. Pin under `/tmp` so a long `$TMPDIR` cannot overflow that.
struct TempDir(tempfile::TempDir);

impl TempDir {
    fn new(_name: &str) -> Self {
        // B1 (`test_session_bus_bind.rs`): `TempDir::new().expect("xdg runtime dir")`.
        // `/tmp/e` + 6 rand bytes = `/tmp/eXXXXXX` (12 bytes).
        Self(
            tempfile::Builder::new()
                .prefix("e")
                .tempdir_in("/tmp")
                .expect("short temp dir"),
        )
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

struct EnvGuard {
    key: &'static str,
    prev: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: tests that set this key take serial_test::serial(eyes_live_grok_home).
        unsafe { std::env::set_var(key, value) };
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: same exclusive serial as set.
        unsafe {
            match &self.prev {
                Some(prev) => std::env::set_var(self.key, prev),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

/// Live TUI composer, plan, and queue. Eyes look TOON must print these rows.
struct LiveTuiSurfaces {
    status: String,
    composer: String,
    composer_focused: bool,
    composer_caret: bool,
    queue: Vec<String>,
    plan: Option<String>,
}

impl LiveTuiSurfaces {
    fn live() -> Self {
        Self {
            status: "Idle".to_string(),
            composer: LIVE_COMPOSER.to_string(),
            composer_focused: true,
            composer_caret: true,
            queue: vec![LIVE_QUEUE.to_string()],
            plan: Some(LIVE_PLAN.to_string()),
        }
    }
}

impl SessionUiState for LiveTuiSurfaces {
    fn status_text(&self) -> String {
        self.status.clone()
    }

    fn composer_text(&self) -> String {
        self.composer.clone()
    }

    fn composer_focused(&self) -> bool {
        self.composer_focused
    }

    fn composer_caret(&self) -> bool {
        self.composer_caret
    }

    fn queued_prompts(&self) -> Vec<String> {
        self.queue.clone()
    }

    fn transcript_lines(&self) -> Vec<String> {
        Vec::new()
    }

    fn plan_line(&self) -> Option<String> {
        self.plan.clone()
    }
}

fn unique_session_id(tag: &str) -> String {
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    // B1 bind tests use short ids (`sess-world`, `sess-noleader`). `as_nanos()`
    // was 19 digits and overflowed sun_path. Truncated tag + hex tick: max
    // `ewithou-ffffffff` = 16 bytes (`without-leader-sock`).
    format!("e{:.6}-{tick:x}", tag)
}

fn write_leader_sock(home: &Path) {
    fs::write(home.join("leader.sock"), b"leader").unwrap();
}

fn write_stale_live_json(home: &Path) {
    let eyes = home.join("eyes");
    fs::create_dir_all(&eyes).unwrap();
    let body = json!({
        "kind": LIVE_KIND,
        "status": "Idle",
        "composer": STALE_COMPOSER,
        "composer_focused": true,
        "composer_caret": true,
        "queue": [STALE_QUEUE],
        "transcript": [],
        "plan": STALE_PLAN,
        "eyes_live": true,
        "generation": 1
    });
    fs::write(
        eyes.join("live.json"),
        serde_json::to_string_pretty(&body).unwrap(),
    )
    .unwrap();
}

fn write_bus_config(home: &Path, allow_act: bool) {
    fs::write(
        home.join("config.toml"),
        format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n"),
    )
    .unwrap();
}

/// SessionLookState has no composer/queue fields yet. `goal` carries the live
/// TUI composer, `todos` the live TUI queue, `plan` the live TUI plan so the
/// bus fixture holds those tokens. Eyes look TOON must print `composer:`,
/// `queue:`, and `plan:` of the live TUI, not live.json.
fn inject_live_tui_on_bus(listener: &mut SessionListener, tui: &LiveTuiSurfaces) {
    listener.set_look_state(SessionLookState {
        goal: Some(tui.composer.clone()),
        plan: tui.plan.clone(),
        todos: tui.queue.clone(),
        ..SessionLookState::default()
    });
}

fn bind_l1(xdg: &Path, session_id: &str, tui: &LiveTuiSurfaces) -> SessionListener {
    // listen.rs binds `{xdg}/grok-oss/{session_id}.sock.{pid}.tmp` then rename.
    // Linux sun_path is 108 bytes (path must be shorter than SUN_LEN).
    // Budget: `/tmp/eXXXXXX` (12) + `/grok-oss/` (10) + session (16) +
    // `.sock.{pid}.tmp` (17 at 7-digit pid) = 55 < 108.
    let bind_temp = xdg
        .join("grok-oss")
        .join(format!("{session_id}.sock.{}.tmp", std::process::id()));
    let bind_bytes = bind_temp.as_os_str().len();
    assert!(
        bind_bytes < 108,
        "fixture bind temp path is {bind_bytes} bytes, Linux sun_path is 108: {bind_temp:?}"
    );
    let mut listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1 session bus socket");
    inject_live_tui_on_bus(&mut listener, tui);
    assert!(
        listener.socket_path().exists(),
        "L1 session bus socket must exist"
    );
    listener
}

fn capture_look(home: &Path) -> Result<(String, SpawnProbe), super::EyesError> {
    let _ = take_printed_eyes_output();
    let mut probe = SpawnProbe::default();
    run_in_with_probe(home, &EyesCommand::Look, &mut probe)?;
    let printed = take_printed_eyes_output().expect("eyes look printed a snapshot");
    Ok((printed, probe))
}

fn assert_look_is_toon(look: &str, contract: &str) {
    let trimmed = look.trim_start();
    assert!(
        !trimmed.starts_with('{'),
        "{contract} look dumped JSON, not TOON: {look}"
    );
    assert!(
        !look.contains("\"kind\""),
        "{contract} look dumped live.json JSON: {look}"
    );
    assert!(
        look.contains("status:"),
        "{contract} look is missing TOON status: {look}"
    );
    assert!(
        look.contains("composer:"),
        "{contract} look is missing TOON composer: {look}"
    );
    let rows = look.lines().filter(|line| !line.is_empty()).count();
    assert!(
        rows <= 10,
        "{contract} look has {rows} logical rows, cap is 10: {look}"
    );
}

fn assert_look_from_bus_not_live_json(look: &str, contract: &str) {
    assert!(
        !look.contains(STALE_COMPOSER),
        "{contract} look still used live.json composer: {look}"
    );
    assert!(
        !look.contains(STALE_PLAN),
        "{contract} look still used live.json plan: {look}"
    );
    assert!(
        !look.contains(STALE_QUEUE),
        "{contract} look still used live.json queue: {look}"
    );
    assert!(
        !look.contains(&format!("\"kind\": \"{LIVE_KIND}\"")),
        "{contract} look dumped live.json as the live L1 snapshot: {look}"
    );
    assert!(
        look.contains(&format!("composer: {LIVE_COMPOSER}")),
        "{contract} look did not print live TUI composer from the session bus: {look}"
    );
    assert!(
        look.contains(&format!("plan: {LIVE_PLAN}")),
        "{contract} look did not print live TUI plan from the session bus: {look}"
    );
    assert!(
        look.contains(&format!("queue: {LIVE_QUEUE}")),
        "{contract} look did not print live TUI queue from the session bus: {look}"
    );
}

/// When an L1 socket exists, look reads live L1 through the session bus.
/// Leader sock exists is not the live path. live.json is not the live source.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_look_reads_live_l1_through_session_bus_not_leader_sock_exists() {
    const CONTRACT: &str = "When an L1 session bus socket exists, look reads live L1 through the session bus, not leader.sock exists, and not live.json.";
    let tui = LiveTuiSurfaces::live();
    for (tag, write_leader) in [("with-leader-sock", true), ("without-leader-sock", false)] {
        let home = TempDir::new(&format!("look-src-{tag}"));
        let xdg = TempDir::new(&format!("look-xdg-{tag}"));
        let _grok_home = EnvGuard::set("GROK_HOME", &home);
        let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", &xdg);
        write_stale_live_json(&home);
        if write_leader {
            write_leader_sock(&home);
            assert!(
                home.join("leader.sock").exists(),
                "{CONTRACT} fixture: leader.sock must exist so the test can reject that path"
            );
        }
        let session_id = unique_session_id(tag);
        let listener = bind_l1(&xdg, &session_id, &tui);
        let bus = bus_look(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &home,
            session_id: &session_id,
        })
        .expect("session bus look fixture");
        assert_eq!(
            bus.plan.as_deref(),
            Some(LIVE_PLAN),
            "{CONTRACT} bus look fixture lost the live TUI plan"
        );
        assert_eq!(
            bus.goal.as_deref(),
            Some(LIVE_COMPOSER),
            "{CONTRACT} bus look fixture lost the live TUI composer token"
        );

        let (printed, probe) = capture_look(&home).expect("eyes look");
        assert_eq!(
            probe.pty_opens, 0,
            "{CONTRACT} {tag}: PTY is not the live L1 path when an L1 socket exists. look={printed}"
        );
        assert_eq!(
            probe.grok_oss_spawns, 0,
            "{CONTRACT} {tag}: look must not start a second grok-oss"
        );
        assert_look_from_bus_not_live_json(&printed, CONTRACT);
        drop(listener);
    }
}

/// Look over the bus matches the live TUI composer, plan, and queue.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_look_over_bus_matches_live_tui_composer_plan_and_queue() {
    const CONTRACT: &str = "Look over the bus matches the live TUI composer, plan, and queue, not a stale live.json file.";
    let home = TempDir::new("look-tui");
    let xdg = TempDir::new("look-tui-xdg");
    let _grok_home = EnvGuard::set("GROK_HOME", &home);
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", &xdg);
    write_leader_sock(&home);
    write_stale_live_json(&home);
    let tui = LiveTuiSurfaces::live();
    let session_id = unique_session_id("tui");
    let listener = bind_l1(&xdg, &session_id, &tui);
    let expected = short_toon_look(&tui);

    let (printed, probe) = capture_look(&home).expect("eyes look");
    assert_eq!(probe.pty_opens, 0, "{CONTRACT} look used PTY: {printed}");
    assert_look_from_bus_not_live_json(&printed, CONTRACT);
    for row in expected.lines().filter(|line| !line.is_empty()) {
        assert!(
            printed.contains(row),
            "{CONTRACT} missing live TUI TOON row {row:?}. look={printed} expected={expected}"
        );
    }

    run_in(
        &home,
        &EyesCommand::Expect {
            text: vec![LIVE_COMPOSER.to_string()],
        },
    )
    .unwrap_or_else(|err| {
        panic!("{CONTRACT} expect must match live TUI composer over the bus: {err}")
    });
    run_in(
        &home,
        &EyesCommand::Expect {
            text: vec![STALE_COMPOSER.to_string()],
        },
    )
    .expect_err("expect must not match stale live.json composer");
    drop(listener);
}

/// Look prints TOON (not a JSON dump of live.json).
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_look_prints_toon() {
    const CONTRACT: &str = "Look stdout is TOON through xai_grok_tools::util::toon (the json_to_toon helper) and still at most ten logical rows. A look does not call the model.";
    let tui = LiveTuiSurfaces::live();
    let encoded = short_toon_look(&tui);
    assert_look_is_toon(&encoded, CONTRACT);
    let composer_toon = xai_grok_tools::util::toon::encode(&json!({ "composer": LIVE_COMPOSER }))
        .expect("json_to_toon helper encodes composer");
    assert!(
        encoded.contains(composer_toon.trim()),
        "{CONTRACT} composer row must be the json_to_toon helper output. look={encoded} expected={composer_toon}"
    );

    let home = TempDir::new("look-toon");
    let xdg = TempDir::new("look-toon-xdg");
    let _grok_home = EnvGuard::set("GROK_HOME", &home);
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", &xdg);
    write_leader_sock(&home);
    write_stale_live_json(&home);
    let session_id = unique_session_id("toon");
    let listener = bind_l1(&xdg, &session_id, &tui);
    let (printed, _) = capture_look(&home).expect("eyes look");
    assert_look_is_toon(&printed, CONTRACT);
    drop(listener);
}

/// Type and key fail closed when allow_act is false.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_type_and_key_fail_closed_when_allow_act_is_false() {
    const CONTRACT: &str = "type and key fail closed when allow_act is false.";
    let home = TempDir::new("act-closed");
    let xdg = TempDir::new("act-closed-xdg");
    let _grok_home = EnvGuard::set("GROK_HOME", &home);
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", &xdg);
    write_bus_config(&home, false);
    write_leader_sock(&home);
    write_stale_live_json(&home);
    let tui = LiveTuiSurfaces::live();
    let session_id = unique_session_id("act");
    let listener = bind_l1(&xdg, &session_id, &tui);
    let cfg = load_bus_config(&home);
    assert!(
        !cfg.allow_act,
        "{CONTRACT} fixture allow_act must be false: {cfg:?}"
    );

    let type_err = run_in(
        &home,
        &EyesCommand::Type {
            text: vec!["hello from eyes".to_string()],
        },
    )
    .expect_err("type succeeded while allow_act is false");
    let type_msg = type_err.to_string();
    assert!(
        type_msg.contains("act_disabled"),
        "{CONTRACT} type error must name act_disabled: {type_msg}"
    );

    let key_err = run_in(
        &home,
        &EyesCommand::Key {
            key: "a".to_string(),
        },
    )
    .expect_err("key succeeded while allow_act is false");
    let key_msg = key_err.to_string();
    assert!(
        key_msg.contains("act_disabled"),
        "{CONTRACT} key error must name act_disabled: {key_msg}"
    );
    drop(listener);
}

/// PTY is allowed only as labeled simulation when no L1 socket exists.
#[test]
#[serial_test::serial(eyes_live_grok_home)]
fn eyes_look_pty_path_is_named_simulation_when_no_l1_socket_exists() {
    const CONTRACT: &str =
        "When no L1 socket exists, PTY is allowed only as labeled simulation, not as live L1.";
    let home = TempDir::new("pty-sim");
    let xdg = TempDir::new("pty-sim-xdg");
    let _grok_home = EnvGuard::set("GROK_HOME", &home);
    let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", &xdg);
    assert!(
        !home.join("leader.sock").exists(),
        "{CONTRACT} fixture must not have leader.sock"
    );
    let grok_oss = xdg.join("grok-oss");
    assert!(
        !grok_oss.exists()
            || fs::read_dir(&grok_oss)
                .map(|entries| entries.count() == 0)
                .unwrap_or(true),
        "{CONTRACT} fixture must not have an L1 session bus socket"
    );

    let (printed, probe) = capture_look(&home).expect("eyes look on PTY simulation path");
    assert!(
        probe.pty_opens >= 1,
        "{CONTRACT} look did not use the PTY path when no L1 socket exists. look={printed}"
    );
    assert!(
        !printed.contains(LIVE_KIND),
        "{CONTRACT} PTY look claimed live-leader: {printed}"
    );
    let session_path = pty_session_path(&home);
    let session_body = fs::read_to_string(&session_path).unwrap_or_default();
    assert!(
        !session_body.contains(LIVE_KIND),
        "{CONTRACT} PTY session.json claimed live-leader: {session_body}"
    );
    let labeled = printed.to_ascii_lowercase().contains("simulation")
        || session_body.to_ascii_lowercase().contains("simulation");
    assert!(
        labeled,
        "{CONTRACT} PTY path must be labeled simulation. look={printed} session={session_body}"
    );
}
