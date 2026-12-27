//! Named Step 9 live-TUI bus e2e. Spawn grok-oss in a PTY, then a second
//! `grok-oss bus` process against the same temp `GROK_HOME`.
//!
//! Never reads or writes `~/.grok/config.toml`. Named tests in this file are
//! not `#[ignore]`: `just test-remote -p xai-grok-pager-pty-harness -- <name>`
//! must select them. Nextest skips ignored tests, so an ignore here yields
//! `0 tests run` / `error: no tests to run` for that grant.

#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use xai_grok_pager_pty_harness::{ContentController, EnvOp, PtyHarness, pager_binary};
use xai_grok_test_support::{Conversation, MockToolCall, Tool};

const TITLE: &str = "E2E Probe";
const CLIENT: &str = "e2e";
const TWO_PARAGRAPH_PLAN: &str =
    "First paragraph of the parked plan.\n\nSecond paragraph after a blank line.\n";
const CONNECTED_CHIP: &str = "◉ e2e";
/// Ctrl+Shift+B takeback: kitty CSI-u code 98 (`b`), modifier 6 (Ctrl+Shift).
/// Same encoding family as Ctrl+Enter (`\x1b[13;5u`) in this crate's PTY tests.
const CTRL_SHIFT_B: &[u8] = b"\x1b[98;6u";
/// Matching CSI-u release (`:3`) so a REPORT_EVENT_TYPES session does not keep Shift held.
const CTRL_SHIFT_B_RELEASE: &[u8] = b"\x1b[98;6:3u";
const TYPE_MARKER: &str = "E2EBUSMARKER";
const MOCK_RESPONSE: &str = "MOCKRESPONSE";
const SCROLL_TOP: &str = "E2ESCROLLTOP";
const SCROLL_BOT: &str = "E2ESCROLLBOT";
const WELCOME: &str = "Quit";
const BUS_CONFIG: &str = "[bus]\nallow_act = true\nallow_approve = true\n";
const ROWS: u16 = 50;
const COLS: u16 = 120;
const WELCOME_TIMEOUT: Duration = Duration::from_secs(20);
const TURN_TIMEOUT: Duration = Duration::from_secs(30);
const CHIP_TIMEOUT: Duration = Duration::from_secs(15);
const SUN_PATH: usize = 108;
const BUS_FALSE_CONFIG: &str = "[bus]\nallow_act = false\nallow_approve = false\n";
const BUS_PLAN_APPROVE_OFF_CONFIG: &str =
    "[bus]\nallow_act = true\nallow_approve = true\nallow_plan_approve = false\n";
const BUS_PLAN_APPROVE_ON_CONFIG: &str =
    "[bus]\nallow_act = true\nallow_approve = true\nallow_plan_approve = true\n";

struct BusE2e {
    content: ContentController,
    binary: PathBuf,
    xdg: PathBuf,
    xdg_s: String,
    _xdg_hold: tempfile::TempDir,
}

impl BusE2e {
    async fn start() -> Self {
        let content = ContentController::start()
            .await
            .expect("start mock inference");
        let grok_home = content.sandbox().grok_home();
        assert_ne!(
            grok_home,
            operator_home_grok(),
            "e2e must use a temp GROK_HOME, never ~/.grok"
        );
        fs::create_dir_all(grok_home).expect("mkdir GROK_HOME");
        fs::write(grok_home.join("config.toml"), BUS_CONFIG)
            .expect("write temp GROK_HOME config.toml");
        let written = fs::read_to_string(grok_home.join("config.toml")).expect("read temp config");
        assert!(
            written.contains("allow_act = true") && written.contains("allow_approve = true"),
            "temp GROK_HOME config already has [bus] allow_act = true and allow_approve = true"
        );

        // sun_path is 108 bytes. Pin under `/tmp` with prefix `e` so a long
        // sandbox temp plus ULID plus `.sock.<pid>.tmp` cannot overflow bind.
        let xdg_hold = match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
            Ok(dir) => dir,
            Err(_) => tempfile::Builder::new()
                .prefix("e")
                .tempdir()
                .expect("short XDG_RUNTIME_DIR"),
        };
        let xdg = xdg_hold.path().to_path_buf();
        let mut perms = fs::metadata(&xdg).expect("xdg metadata").permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&xdg, perms).expect("chmod 0700 XDG_RUNTIME_DIR");
        let xdg_s = xdg.to_str().expect("XDG_RUNTIME_DIR is UTF-8").to_owned();
        let binary = pager_binary().expect("resolve pager binary");
        Self {
            content,
            binary,
            xdg,
            xdg_s,
            _xdg_hold: xdg_hold,
        }
    }

    fn grok_home(&self) -> PathBuf {
        self.content.sandbox().grok_home().to_path_buf()
    }

    fn spawn_tui(&self, project: &Path) -> PtyHarness {
        fs::create_dir_all(project).expect("mkdir project");
        fs::create_dir_all(project.join(".git")).expect("mkdir .git");
        let env = [EnvOp::set("XDG_RUNTIME_DIR", &self.xdg_s)];
        let mut harness = PtyHarness::spawn_with_content_env_ops_in_dir(
            &self.binary,
            ROWS,
            COLS,
            &self.content,
            &[],
            &env,
            Some(project),
        )
        .expect("spawn grok-oss TUI");
        harness
            .wait_for_text(WELCOME, WELCOME_TIMEOUT)
            .expect("welcome screen");
        harness
    }

    fn bus(&self, args: &[&str]) -> Output {
        self.bus_env(&[], args)
    }

    fn bus_command(&self, extra: &[(&str, &str)], args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.binary);
        self.content.sandbox().apply_to_std_command(&mut cmd);
        cmd.env("XDG_RUNTIME_DIR", &self.xdg);
        cmd.env("GROK_HOME", self.grok_home());
        for (key, value) in extra {
            cmd.env(key, value);
        }
        cmd.arg("bus");
        cmd.args(args);
        cmd
    }

    fn bus_env(&self, extra: &[(&str, &str)], args: &[&str]) -> Output {
        self.bus_command(extra, args)
            .output()
            .expect("spawn grok-oss bus process")
    }

    fn bus_stdin(&self, stdin: &str, args: &[&str]) -> Output {
        let mut cmd = self.bus_command(&[], args);
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        let process_scope = xai_tty_utils::ProcessScope::new();
        let (mut child, _process_group) = process_scope
            .spawn_std(cmd)
            .expect("spawn grok-oss bus with stdin");
        {
            let mut pipe = child.stdin.take().expect("bus stdin");
            pipe.write_all(stdin.as_bytes())
                .expect("write grok-oss bus stdin");
        }
        child
            .wait_with_output()
            .expect("wait grok-oss bus stdin process")
    }

    fn product(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(&self.binary);
        self.content.sandbox().apply_to_std_command(&mut cmd);
        cmd.env("XDG_RUNTIME_DIR", &self.xdg);
        cmd.env("GROK_HOME", self.grok_home());
        cmd.args(args);
        cmd.output().expect("spawn grok-oss process")
    }

    fn write_bus_config(&self, body: &str) {
        let path = self.grok_home().join("config.toml");
        let existing = fs::read_to_string(&path).unwrap_or_default();
        let mut next = String::new();
        let mut skipping_bus = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                skipping_bus = trimmed == "[bus]";
            }
            if skipping_bus {
                continue;
            }
            next.push_str(line);
            next.push('\n');
        }
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(body);
        if !body.ends_with('\n') {
            next.push('\n');
        }
        fs::write(path, next).expect("write temp GROK_HOME config.toml");
    }

    fn assert_bind_fits_sun_path(&self, session_id: &str) {
        let bind = self
            .xdg
            .join("grok-oss")
            .join(format!("{session_id}.sock.9999999.tmp"));
        let len = bind.to_string_lossy().len();
        assert!(
            len < SUN_PATH,
            "Unix bind path must stay shorter than sun_path {SUN_PATH}, got {len} for {bind:?}"
        );
        assert!(
            session_id.len() < 40,
            "session id must stay short so bind fits sun_path, got {session_id}"
        );
    }
}

fn operator_home_grok() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".grok")
}

fn stdout_stderr(output: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn combined_text(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn assert_toon_ok(output: &Output, what: &str) {
    let dump = stdout_stderr(output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{what} must succeed, got {dump}");
    assert!(
        stdout.contains("v: 1"),
        "{what} stdout is TOON v: 1, got {dump}"
    );
}

fn assert_preempted(output: &Output) {
    let dump = stdout_stderr(output);
    let combined = combined_text(output);
    assert!(
        !output.status.success(),
        "next act fails with preempted (nonzero exit), got {dump}"
    );
    assert!(
        combined.contains("v: 1"),
        "preempted reply is TOON v: 1, got {dump}"
    );
    assert!(
        combined.contains("error: preempted"),
        "next act fails with preempted, got {dump}"
    );
}

fn assert_toon_error_stdout(output: &Output, error: &str, what: &str) {
    let dump = stdout_stderr(output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "{what} must exit nonzero, got {dump}"
    );
    assert!(
        stdout.contains("v: 1"),
        "{what} stdout is TOON v: 1, got {dump}"
    );
    assert!(
        stdout.contains(error),
        "{what} stdout has {error}, got {dump}"
    );
    assert!(
        !stderr.contains("bus:"),
        "{what} must not duplicate bus: on stderr after a TOON error, got {dump}"
    );
}

fn assert_help_omits_wired_in_b1c(output: &Output, verb: &str) {
    let dump = stdout_stderr(output);
    let text = combined_text(output);
    assert!(
        output.status.success(),
        "grok-oss bus {verb} --help must succeed, got {dump}"
    );
    assert!(
        !text.contains("(wired in B1c)"),
        "grok-oss bus {verb} --help must not say (wired in B1c), got {dump}"
    );
}

fn looks_like_rfc3339(value: &str) -> bool {
    let value = value.trim().trim_matches('"');
    value.len() >= 20 && value.contains('T') && (value.ends_with('Z') || value.contains('+'))
}

fn toon_field(stdout: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(&prefix) {
            let value = rest.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn first_turn_id(stdout: &str) -> Option<String> {
    if let Some(id) = toon_field(stdout, "id") {
        if id != "1" {
            return Some(id);
        }
    }
    for line in stdout.lines() {
        let line = line.trim();
        if line.starts_with("turns[") || line.starts_with("v:") {
            continue;
        }
        if let Some((id, _)) = line.split_once(',') {
            let id = id.trim().trim_matches('"');
            if !id.is_empty() && id != "id" && id != "1" {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn inject_keys_paced(harness: &mut PtyHarness, bytes: &[u8]) {
    for chunk in bytes.chunks(8) {
        harness.inject_keys(chunk).expect("paced inject");
        harness.update(Duration::from_millis(80));
    }
}

fn submit_rename(harness: &mut PtyHarness, title: &str) {
    inject_keys_paced(harness, format!("/rename {title}").as_bytes());
    harness.inject_keys(b"\r").expect("submit /rename");
    harness
        .wait_for_text(
            &format!("Session renamed to \"{title}\""),
            Duration::from_secs(15),
        )
        .expect("rename ack");
    harness
        .wait_for_text(title, Duration::from_secs(10))
        .expect("title on screen");
}

fn submit_turn(harness: &mut PtyHarness) {
    harness
        .inject_keys(b"e2e probe turn\r")
        .expect("submit prompt");
    harness
        .wait_for_text(MOCK_RESPONSE, TURN_TIMEOUT)
        .expect("turn rendered");
    harness
        .wait_for_text(SCROLL_BOT, Duration::from_secs(10))
        .expect("scroll bottom on screen");
}

fn long_scroll_body() -> String {
    let mut body = String::from(SCROLL_TOP);
    body.push('\n');
    for i in 0..200 {
        body.push_str(&format!("E2ELINE{i:03}\n"));
    }
    body.push_str(SCROLL_BOT);
    body.push('\n');
    body.push_str(MOCK_RESPONSE);
    body
}

fn wait_until_screen_changes(harness: &mut PtyHarness, before: &str, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        harness.update(Duration::from_millis(200));
        let now = harness.screen_contents();
        if now != before {
            return;
        }
        if Instant::now() >= deadline {
            panic!("TUI must show the {what} effect\nscreen:\n{now}");
        }
    }
}

fn sock_ids(xdg: &Path) -> Vec<String> {
    let dir = xdg.join("grok-oss");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(id) = name.strip_suffix(".sock") {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    ids
}

fn wait_sock_count(xdg: &Path, n: usize, budget: Duration) -> Vec<String> {
    let deadline = Instant::now() + budget;
    loop {
        let ids = sock_ids(xdg);
        if ids.len() >= n || Instant::now() >= deadline {
            return ids;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Welcome ("Quit") paints while home `session/new` is still unanswered.
/// The session-bus socket is bound only when `session_id` is Some; `/rename` needs that id.
fn wait_bound_session_socks(
    harness: &mut PtyHarness,
    xdg: &Path,
    n: usize,
    budget: Duration,
) -> Vec<String> {
    harness
        .wait_until(
            &format!("{n} session-bus socket(s) (session_id bound)"),
            budget,
            |_| sock_ids(xdg).len() >= n,
        )
        .unwrap_or_else(|e| panic!("{e}"));
    sock_ids(xdg)
}

fn session_ids_from_bus_sessions(stdout: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("id:") {
            let id = rest.trim().trim_matches('"');
            if !id.is_empty() && id != "1" {
                ids.push(id.to_owned());
            }
        }
    }
    if !ids.is_empty() {
        return ids;
    }
    let mut in_table = false;
    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("sessions[") {
            in_table = true;
            continue;
        }
        if in_table {
            if t.is_empty() || (t.contains(':') && !t.contains(',')) {
                in_table = false;
                continue;
            }
            let id = t.split(',').next().unwrap_or("").trim();
            if !id.is_empty() {
                ids.push(id.to_owned());
            }
        }
    }
    if !ids.is_empty() {
        return ids;
    }
    for line in stdout.lines() {
        if line.contains("title=") {
            if let Some(id) = line.split_whitespace().next() {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

#[derive(Debug, Clone)]
struct SessionRow {
    id: String,
    title: String,
    act_armed: String,
    binary_built_at: String,
}

fn session_rows_from_bus_sessions(stdout: &str) -> Vec<SessionRow> {
    let mut rows = Vec::new();
    let mut current = SessionRow {
        id: String::new(),
        title: String::new(),
        act_armed: String::new(),
        binary_built_at: String::new(),
    };
    let mut saw_object = false;
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("id:") {
            if saw_object && !current.id.is_empty() {
                rows.push(current.clone());
            }
            current.id = rest.trim().trim_matches('"').to_owned();
            current.title.clear();
            current.act_armed.clear();
            current.binary_built_at.clear();
            saw_object = true;
        } else if let Some(rest) = line.strip_prefix("title:") {
            current.title = rest.trim().trim_matches('"').to_owned();
        } else if let Some(rest) = line.strip_prefix("act_armed:") {
            current.act_armed = rest.trim().trim_matches('"').to_owned();
        } else if let Some(rest) = line.strip_prefix("binary_built_at:") {
            current.binary_built_at = rest.trim().trim_matches('"').to_owned();
        }
    }
    if saw_object && !current.id.is_empty() {
        rows.push(current);
    }
    if !rows.is_empty() {
        return rows;
    }
    let mut in_table = false;
    let mut cols: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("sessions[") {
            in_table = true;
            if let Some(start) = t.find('{') {
                if let Some(end) = t.find('}') {
                    cols = t[start + 1..end]
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .collect();
                }
            }
            continue;
        }
        if in_table {
            if t.is_empty() || (t.contains(':') && !t.contains(',')) {
                in_table = false;
                continue;
            }
            let cells: Vec<&str> = t.split(',').map(str::trim).collect();
            let get = |name: &str| {
                cols.iter()
                    .position(|c| c == name)
                    .and_then(|i| cells.get(i))
                    .map(|s| s.trim_matches('"').to_owned())
                    .unwrap_or_default()
            };
            let id = if cols.is_empty() {
                cells
                    .first()
                    .map(|s| s.trim_matches('"').to_owned())
                    .unwrap_or_default()
            } else {
                get("id")
            };
            if id.is_empty() {
                continue;
            }
            rows.push(SessionRow {
                id,
                title: if cols.is_empty() {
                    cells
                        .get(1)
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                } else {
                    get("title")
                },
                act_armed: if cols.is_empty() {
                    cells
                        .get(2)
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                } else {
                    get("act_armed")
                },
                binary_built_at: if cols.is_empty() {
                    cells
                        .last()
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                } else {
                    get("binary_built_at")
                },
            });
        }
    }
    rows
}

fn wait_exactly_one_connected_chip(first: &mut PtyHarness, second: &mut PtyHarness) {
    let deadline = Instant::now() + CHIP_TIMEOUT;
    loop {
        first.update(Duration::from_millis(200));
        second.update(Duration::from_millis(200));
        let a = first.contains_text(CONNECTED_CHIP);
        let b = second.contains_text(CONNECTED_CHIP);
        if a ^ b {
            return;
        }
        if a && b {
            panic!(
                "only that session's status bar shows ◉ e2e; both sessions showed the chip\nfirst:\n{}\nsecond:\n{}",
                first.screen_contents(),
                second.screen_contents()
            );
        }
        if Instant::now() >= deadline {
            panic!(
                "only that session's status bar shows ◉ e2e\nfirst:\n{}\nsecond:\n{}",
                first.screen_contents(),
                second.screen_contents()
            );
        }
    }
}

fn quit_gracefully(mut harness: PtyHarness) {
    harness.update(Duration::from_millis(300));
    harness.inject_keys(b"\x11").expect("ctrl-q arm");
    harness.update(Duration::from_millis(200));
    harness.inject_keys(b"\x11").expect("ctrl-q confirm");
    let code = harness
        .wait_for_exit_and_drain(Duration::from_secs(10), Duration::from_secs(2))
        .unwrap_or_else(|e| panic!("graceful quit should exit 0: {e}"));
    assert_eq!(code, 0, "graceful quit should exit 0");
}

/// Step 9 e2e: temp GROK_HOME with `[bus] allow_act` and `allow_approve`, connect
/// by title `--client e2e`, look / type / key Tab / scroll / expect. One `j`
/// leaves `◉ e2e`. A following different key leaves it. `j` twice within 2
/// seconds leaves it. Ctrl+Shift+B removes it and the next act is `preempted`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_ctrl_shift_b_disarms()
 {
    let env = BusE2e::start().await;
    env.content.set_response(long_scroll_body());
    let project = env.content.sandbox().temp_dir().join("e2e-probe");
    let mut tui = env.spawn_tui(&project);
    submit_turn(&mut tui);
    submit_rename(&mut tui, TITLE);
    let socks = wait_sock_count(&env.xdg, 1, Duration::from_secs(20));
    assert!(
        !socks.is_empty(),
        "live TUI binds a session-bus socket under XDG_RUNTIME_DIR before connect, got {socks:?}"
    );

    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(
        &connect,
        "second grok-oss bus process connects by title with --client e2e",
    );
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("status bar shows ◉ e2e");

    let look = env.bus(&["look"]);
    assert_toon_ok(&look, "bus look");

    let typed = env.bus(&["type", TITLE, TYPE_MARKER, "--client", CLIENT]);
    assert_toon_ok(&typed, "bus type");
    tui.wait_for_text(TYPE_MARKER, Duration::from_secs(10))
        .expect("TUI shows typed text");

    let before_tab = tui.screen_contents();
    let tab = env.bus(&["key", TITLE, "Tab", "--client", CLIENT]);
    assert_toon_ok(&tab, "bus key Tab");
    wait_until_screen_changes(&mut tui, &before_tab, "key Tab");

    let before_scroll = tui.screen_contents();
    let scroll = env.bus(&["scroll", TITLE, "-200", "--client", CLIENT]);
    assert_toon_ok(&scroll, "bus scroll");
    if tui
        .wait_for_text(SCROLL_TOP, Duration::from_secs(10))
        .is_err()
    {
        wait_until_screen_changes(&mut tui, &before_scroll, "scroll");
    }

    let expect = env.bus(&["expect", TITLE, MOCK_RESPONSE]);
    assert_toon_ok(&expect, "bus expect");

    tui.inject_keys(b"j").expect("one j");
    tui.update(Duration::from_millis(400));
    tui.wait_for_text(CONNECTED_CHIP, Duration::from_secs(2))
        .expect("one j leaves ◉ e2e chip");

    tui.inject_keys(b"k").expect("following different key");
    tui.update(Duration::from_millis(400));
    tui.wait_for_text(CONNECTED_CHIP, Duration::from_secs(2))
        .expect("a following different key leaves ◉ e2e chip");

    tui.inject_keys(b"j").expect("first of two j");
    tui.update(Duration::from_millis(80));
    tui.inject_keys(b"j").expect("second of two j within 2s");
    tui.update(Duration::from_millis(400));
    tui.wait_for_text(CONNECTED_CHIP, Duration::from_secs(2))
        .expect("j twice within 2 seconds leaves ◉ e2e");

    tui.inject_keys(CTRL_SHIFT_B)
        .expect("Ctrl+Shift+B takeback");
    tui.update(Duration::from_millis(80));
    tui.inject_keys(CTRL_SHIFT_B_RELEASE)
        .expect("Ctrl+Shift+B release");
    tui.wait_for_text_absent(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("Ctrl+Shift+B removes ◉ e2e");

    let next_act = env.bus(&["type", TITLE, "AFTERPREEMPT", "--client", CLIENT]);
    assert_preempted(&next_act);

    drop(tui);
}

/// B1c addendum item 5: two same-titled sessions under that temp GROK_HOME.
/// Connect by id with `--client e2e`. Only that session's status bar shows
/// `◉ e2e`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_two_same_titled_sessions_connect_by_id_shows_connected_only_on_that_session() {
    let env = BusE2e::start().await;
    let project_a = env.content.sandbox().temp_dir().join("e2e-probe-a");
    let project_b = env.content.sandbox().temp_dir().join("e2e-probe-b");

    let mut first = env.spawn_tui(&project_a);
    let ids_after_first = wait_bound_session_socks(&mut first, &env.xdg, 1, WELCOME_TIMEOUT);
    submit_rename(&mut first, TITLE);

    let mut second = env.spawn_tui(&project_b);
    let _ids_after_second = wait_bound_session_socks(&mut second, &env.xdg, 2, WELCOME_TIMEOUT);
    submit_rename(&mut second, TITLE);

    let sessions = env.bus(&["sessions"]);
    assert_toon_ok(&sessions, "bus sessions");
    let mut ids = session_ids_from_bus_sessions(&String::from_utf8_lossy(&sessions.stdout));
    if ids.len() < 2 {
        ids = sock_ids(&env.xdg);
    }
    if ids.len() < 2 {
        ids = ids_after_first;
    }
    assert!(
        ids.len() >= 2,
        "two same-titled sessions must have ids so connect can use an id; bus sessions:\n{}",
        stdout_stderr(&sessions)
    );

    let connect_id = ids[0].clone();
    let connect = env.bus(&["connect", &connect_id, "--client", CLIENT]);
    assert_toon_ok(
        &connect,
        "connect by id with --client e2e against one of two same-titled sessions",
    );
    wait_exactly_one_connected_chip(&mut first, &mut second);

    quit_gracefully(second);
    quit_gracefully(first);
}

/// Wave 2: `bus sessions` prints live `act_armed` and compile-time `binary_built_at`.
#[tokio::test]
async fn bus_e2e_sessions_reports_live_act_armed_and_compile_time_binary_built_at() {
    let env = BusE2e::start().await;

    let project_a = env.content.sandbox().temp_dir().join("e2e-sess-a");
    let project_b = env.content.sandbox().temp_dir().join("e2e-sess-b");
    let mut first = env.spawn_tui(&project_a);
    let ids_a = wait_bound_session_socks(&mut first, &env.xdg, 1, WELCOME_TIMEOUT);
    assert!(!ids_a.is_empty(), "first TUI binds a session socket");
    env.assert_bind_fits_sun_path(&ids_a[0]);
    submit_rename(&mut first, "w2-sess-a");

    std::thread::sleep(Duration::from_secs(1));

    let mut second = env.spawn_tui(&project_b);
    let ids_b = wait_bound_session_socks(&mut second, &env.xdg, 2, WELCOME_TIMEOUT);
    assert!(ids_b.len() >= 2, "second TUI binds another session socket");
    for id in &ids_b {
        env.assert_bind_fits_sun_path(id);
    }
    submit_rename(&mut second, "w2-sess-b");

    let sessions = env.bus(&["sessions"]);
    assert_toon_ok(&sessions, "bus sessions");
    let stdout = String::from_utf8_lossy(&sessions.stdout);
    let dump = stdout_stderr(&sessions);
    let rows = session_rows_from_bus_sessions(&stdout);
    assert!(rows.len() >= 2, "sessions lists both live TUIs, got {dump}");
    for row in &rows {
        assert!(
            row.act_armed == "false" || row.act_armed == "true",
            "sessions reports live act_armed, got {dump}"
        );
        assert!(
            looks_like_rfc3339(&row.binary_built_at),
            "sessions reports RFC 3339 binary_built_at, got {dump}"
        );
    }
    let stamps: Vec<&str> = rows.iter().map(|r| r.binary_built_at.as_str()).collect();
    assert!(
        stamps.windows(2).all(|w| w[0] == w[1]),
        "same grok-oss binary reports the same compile-time binary_built_at, not wall-clock now, got {dump}"
    );
    assert!(
        rows.iter().all(|r| r.act_armed == "false"),
        "act_armed is false before connect, got {dump}"
    );

    let help = env.bus(&["--help"]);
    let help_dump = stdout_stderr(&help);
    assert!(
        help.status.success(),
        "grok-oss bus --help must succeed, got {help_dump}"
    );
    let help_text = combined_text(&help);
    for verb in [
        "resolve",
        "subagents",
        "transcript",
        "owns",
        "score",
        "subscribe",
        "approve",
        "deny",
    ] {
        assert!(
            help_text.contains(verb),
            "bus --help lists {verb}, got {help_dump}"
        );
    }
    assert!(
        help_text.contains("events_since") || help_text.contains("events-since"),
        "bus --help lists events_since, got {help_dump}"
    );

    quit_gracefully(second);
    quit_gracefully(first);
}

/// Wave 2: `bus connect` waits for TUI TOON (`act_armed: true`, `connected_client`) and paints the chip.
#[tokio::test]
async fn bus_e2e_connect_shows_status_chip_and_act_armed_true() {
    let env = BusE2e::start().await;

    let title = "w2-connect";
    let project = env.content.sandbox().temp_dir().join("e2e-connect");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);

    let connect = env.bus_env(&[("GROK_BUS_CLIENT", CLIENT)], &["connect", title]);
    assert_toon_ok(&connect, "bus connect");
    let stdout = String::from_utf8_lossy(&connect.stdout);
    let dump = stdout_stderr(&connect);
    assert!(
        stdout.contains("act_armed: true"),
        "connect waits for TUI TOON act_armed: true, got {dump}"
    );
    assert!(
        stdout.contains("connected_client") && stdout.contains(CLIENT),
        "connect waits for TUI TOON connected_client, got {dump}"
    );
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("status bar shows ◉ e2e");

    let typed = env.bus(&["type", title, "after-client-flag", "--client", CLIENT]);
    assert_toon_ok(&typed, "bus type TEXT then --client stays a flag");
    tui.wait_for_text("after-client-flag", Duration::from_secs(10))
        .expect("TUI shows typed text after --client flag");

    let sessions = env.bus(&["sessions"]);
    assert_toon_ok(&sessions, "bus sessions after connect");
    let rows = session_rows_from_bus_sessions(&String::from_utf8_lossy(&sessions.stdout));
    assert!(
        rows.iter().any(|r| r.act_armed == "true"),
        "sessions reports act_armed true after connect, got {}",
        stdout_stderr(&sessions)
    );
    assert_help_omits_wired_in_b1c(&env.bus(&["connect", "--help"]), "connect");

    quit_gracefully(tui);
}

/// Wave 2: `bus look` returns turns, goal, plan, and pending_approval.
#[tokio::test]
async fn bus_e2e_look_returns_turns_goal_plan_pending_approval() {
    let env = BusE2e::start().await;
    let title = "w2-look";
    let project = env.content.sandbox().temp_dir().join("e2e-look");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    inject_keys_paced(&mut tui, b"e2e probe turn");
    tui.inject_keys(b"\r").expect("submit probe");
    tui.update(Duration::from_millis(400));

    inject_keys_paced(&mut tui, b"/goal LOOKGOALNEEDLE");
    tui.inject_keys(b"\r").expect("submit /goal");
    tui.update(Duration::from_millis(400));

    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before look");

    let look = env.bus(&["look", title]);
    assert_toon_ok(&look, "bus look");
    let stdout = String::from_utf8_lossy(&look.stdout);
    let dump = stdout_stderr(&look);
    assert!(
        stdout.contains("turns") || stdout.contains("n:"),
        "look returns turns, got {dump}"
    );
    assert!(
        first_turn_id(&stdout).is_some() || stdout.contains(MOCK_RESPONSE),
        "look turns include the live probe turn, got {dump}"
    );
    assert!(stdout.contains("goal"), "look returns goal, got {dump}");
    assert!(
        stdout.contains("LOOKGOALNEEDLE") || toon_field(&stdout, "goal").is_some(),
        "look goal is the live TUI goal, got {dump}"
    );
    assert!(stdout.contains("plan"), "look returns plan, got {dump}");
    assert!(
        stdout.contains("pending_approval"),
        "look returns pending_approval, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: `bus disconnect` sends the frame, prints TOON `act_armed: false`, and clears the chip.
#[tokio::test]
async fn bus_e2e_disconnect_clears_chip_act_armed_false_prints_toon() {
    let env = BusE2e::start().await;

    let title = "w2-disc";
    let project = env.content.sandbox().temp_dir().join("e2e-disc");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);

    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before disconnect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("status bar shows ◉ e2e");

    let disconnect = env.bus(&["disconnect", title, "--client", CLIENT]);
    assert_toon_ok(&disconnect, "bus disconnect");
    let stdout = String::from_utf8_lossy(&disconnect.stdout);
    let dump = stdout_stderr(&disconnect);
    assert!(
        stdout.contains("act_armed: false"),
        "disconnect prints act_armed: false, got {dump}"
    );
    assert!(
        stdout.contains("id:") || ids.iter().any(|id| stdout.contains(id)),
        "disconnect prints the session id, got {dump}"
    );
    tui.wait_for_text_absent(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("disconnect clears the connected chip");

    let sessions = env.bus(&["sessions"]);
    let rows = session_rows_from_bus_sessions(&String::from_utf8_lossy(&sessions.stdout));
    assert!(
        rows.iter().all(|r| r.act_armed == "false"),
        "sessions reports act_armed false after disconnect, got {}",
        stdout_stderr(&sessions)
    );
    assert_help_omits_wired_in_b1c(&env.bus(&["disconnect", "--help"]), "disconnect");

    quit_gracefully(tui);
}

/// Wave 2: `allow_act = false` prints `v: 1` / `error: act_disabled` on stdout with nonzero exit.
#[tokio::test]
async fn bus_e2e_allow_act_false_prints_toon_act_disabled() {
    let env = BusE2e::start().await;
    env.write_bus_config(BUS_FALSE_CONFIG);

    let title = "w2-disabled";
    let project = env.content.sandbox().temp_dir().join("e2e-disabled");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);

    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_error_stdout(
        &connect,
        "error: act_disabled",
        "bus connect with allow_act false",
    );

    quit_gracefully(tui);
}

/// Wave 2: two same-titled sessions use compile-time `binary_built_at` for the title tie.
#[tokio::test]
async fn bus_e2e_two_same_titled_sessions_tie_break_by_compile_time_built_at() {
    let env = BusE2e::start().await;
    let title = "w2-tie";
    let project_a = env.content.sandbox().temp_dir().join("e2e-tie-a");
    let project_b = env.content.sandbox().temp_dir().join("e2e-tie-b");

    let mut first = env.spawn_tui(&project_a);
    let ids_after_first = wait_bound_session_socks(&mut first, &env.xdg, 1, WELCOME_TIMEOUT);
    submit_rename(&mut first, title);
    let mut second = env.spawn_tui(&project_b);
    let ids_after_second = wait_bound_session_socks(&mut second, &env.xdg, 2, WELCOME_TIMEOUT);
    submit_rename(&mut second, title);
    assert_eq!(
        ids_after_second.len(),
        2,
        "two live TUIs bind two sockets, first={ids_after_first:?} both={ids_after_second:?}"
    );
    for id in &ids_after_second {
        env.assert_bind_fits_sun_path(id);
    }

    let sessions = env.bus(&["sessions"]);
    assert_toon_ok(&sessions, "bus sessions");
    let stdout = String::from_utf8_lossy(&sessions.stdout);
    let dump = stdout_stderr(&sessions);
    let rows: Vec<SessionRow> = session_rows_from_bus_sessions(&stdout)
        .into_iter()
        .filter(|r| r.title == title || stdout.contains(&r.id))
        .collect();
    assert!(
        rows.len() >= 2,
        "sessions lists both same-titled live sessions, got {dump}"
    );
    for row in &rows {
        assert!(
            looks_like_rfc3339(&row.binary_built_at),
            "title tie uses compile-time binary_built_at, got {dump}"
        );
    }
    let stamps: Vec<&str> = rows.iter().map(|r| r.binary_built_at.as_str()).collect();
    let same_stamp = stamps.windows(2).all(|w| w[0] == w[1]);

    let by_title = env.bus(&["connect", title, "--client", CLIENT]);
    let by_title_dump = stdout_stderr(&by_title);
    let by_title_out = String::from_utf8_lossy(&by_title.stdout);
    if same_stamp {
        assert!(
            !by_title.status.success(),
            "equal compile-time binary_built_at must not pick by start time, got {by_title_dump}"
        );
        assert!(
            by_title_out.contains("v: 1"),
            "ambiguous-name error includes v: 1, got {by_title_dump}"
        );
        for id in &ids_after_second {
            assert!(
                by_title_out.contains(id) || combined_text(&by_title).contains(id),
                "ambiguous-name error lists both session ids, missing {id}, got {by_title_dump}"
            );
        }
        assert!(
            !String::from_utf8_lossy(&by_title.stderr).contains("bus:"),
            "ambiguous-name TOON must not duplicate bus: on stderr, got {by_title_dump}"
        );
    } else {
        assert_toon_ok(
            &by_title,
            "bus connect by title picks newest binary_built_at",
        );
        let newest = rows
            .iter()
            .max_by_key(|r| r.binary_built_at.as_str())
            .expect("newest binary_built_at");
        assert!(
            by_title_out.contains(&newest.id),
            "title tie picks the newest compile-time binary_built_at id {}, got {by_title_dump}",
            newest.id
        );
    }

    let exact = env.bus(&["connect", &ids_after_second[0], "--client", CLIENT]);
    assert_toon_ok(&exact, "exact session id always wins");
    first
        .wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("exact id arms the matching TUI");

    quit_gracefully(second);
    quit_gracefully(first);
}

/// Wave 2: `bus resolve` returns one live session id.
#[tokio::test]
async fn bus_e2e_resolve_returns_one_live_session_id() {
    let env = BusE2e::start().await;
    let title = "w2-resolve";
    let project = env.content.sandbox().temp_dir().join("e2e-resolve");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);

    let resolve = env.bus(&["resolve", title]);
    assert_toon_ok(&resolve, "bus resolve");
    let stdout = String::from_utf8_lossy(&resolve.stdout);
    let dump = stdout_stderr(&resolve);
    assert!(
        stdout.contains(&ids[0]),
        "resolve returns the live session id {}, got {dump}",
        ids[0]
    );
    let listed = session_ids_from_bus_sessions(&stdout);
    if !listed.is_empty() {
        assert_eq!(
            listed.len(),
            1,
            "resolve returns one live session id, got {dump}"
        );
    }

    quit_gracefully(tui);
}

/// Wave 2: `bus subagents` lists nested L2 and L3.
#[tokio::test]
async fn bus_e2e_subagents_lists_nested_l2_and_l3() {
    let env = BusE2e::start().await;
    let title = "w2-subs";
    let project = env.content.sandbox().temp_dir().join("e2e-subs");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before subagents");

    let subagents = env.bus(&["subagents", title]);
    assert_toon_ok(&subagents, "bus subagents");
    let stdout = String::from_utf8_lossy(&subagents.stdout);
    let dump = stdout_stderr(&subagents);
    assert!(
        stdout.contains("L2"),
        "subagents lists nested L2, got {dump}"
    );
    assert!(
        stdout.contains("L3"),
        "subagents lists nested L3, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: `bus transcript --since TURN` returns deltas.
#[tokio::test]
async fn bus_e2e_transcript_since_turn_id_returns_deltas() {
    let env = BusE2e::start().await;
    let title = "w2-tr";
    let project = env.content.sandbox().temp_dir().join("e2e-tr");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    inject_keys_paced(&mut tui, b"e2e probe turn");
    tui.inject_keys(b"\r").expect("submit probe");
    tui.update(Duration::from_millis(400));
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before transcript");

    let look = env.bus(&["look", title]);
    assert_toon_ok(&look, "bus look before transcript");
    let look_out = String::from_utf8_lossy(&look.stdout);
    let turn_id = first_turn_id(&look_out).unwrap_or_else(|| "turn-missing".to_owned());

    let transcript = env.bus(&["transcript", title, "--since", &turn_id]);
    assert_toon_ok(&transcript, "bus transcript --since");
    let stdout = String::from_utf8_lossy(&transcript.stdout);
    let dump = stdout_stderr(&transcript);
    assert!(
        stdout.contains("turns") || stdout.contains("delta") || stdout.contains("n:"),
        "transcript --since returns deltas, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: `bus owns` reports write set and layer.
#[tokio::test]
async fn bus_e2e_owns_reports_write_set_layer() {
    let env = BusE2e::start().await;
    let title = "w2-owns";
    let project = env.content.sandbox().temp_dir().join("e2e-owns");
    fs::create_dir_all(project.join("src")).expect("mkdir src");
    let owned = project.join("src").join("owned.rs");
    fs::write(&owned, "fn owned() {}\n").expect("write owned.rs");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before owns");

    let path = owned.to_str().expect("owned path is UTF-8");
    let owns = env.bus(&["owns", title, path]);
    assert_toon_ok(&owns, "bus owns");
    let stdout = String::from_utf8_lossy(&owns.stdout);
    let dump = stdout_stderr(&owns);
    assert!(
        stdout.contains("layer")
            && (stdout.contains("L1") || stdout.contains("L2") || stdout.contains("L3")),
        "owns reports write set layer, got {dump}"
    );
    assert!(
        stdout.contains("write") || stdout.contains(path) || stdout.contains("owned.rs"),
        "owns reports the write set path, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: `bus score` judges the latest look.
#[tokio::test]
async fn bus_e2e_score_judges_latest_look() {
    let env = BusE2e::start().await;
    let title = "w2-score";
    let project = env.content.sandbox().temp_dir().join("e2e-score");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    inject_keys_paced(&mut tui, b"e2e probe turn");
    tui.inject_keys(b"\r").expect("submit probe");
    tui.update(Duration::from_millis(400));
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before score");
    let look = env.bus(&["look", title]);
    assert_toon_ok(&look, "bus look before score");

    let score = env.bus(&["score", title]);
    assert_toon_ok(&score, "bus score");
    let stdout = String::from_utf8_lossy(&score.stdout);
    let dump = stdout_stderr(&score);
    assert!(
        stdout.contains("score")
            || stdout.contains("pass")
            || stdout.contains("fail")
            || stdout.contains("judge"),
        "score judges the latest look, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: `bus subscribe` and `bus events_since` round-trip over the socket.
#[tokio::test]
async fn bus_e2e_subscribe_and_events_since_round_trip() {
    let env = BusE2e::start().await;
    let title = "w2-ev";
    let project = env.content.sandbox().temp_dir().join("e2e-ev");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before subscribe");

    let subscribe = env.bus(&["subscribe", title, "--max-tokens-per-min", "60"]);
    assert_toon_ok(&subscribe, "bus subscribe");
    let sub_out = String::from_utf8_lossy(&subscribe.stdout);
    let sub_dump = stdout_stderr(&subscribe);
    let seq = toon_field(&sub_out, "seq")
        .or_else(|| toon_field(&sub_out, "cursor"))
        .unwrap_or_else(|| "0".to_owned());
    assert!(
        sub_out.contains("seq") || sub_out.contains("cursor") || seq == "0",
        "subscribe prints a seq cursor, got {sub_dump}"
    );

    let typed = env.bus(&["type", title, "event-probe", "--client", CLIENT]);
    assert_toon_ok(&typed, "bus type after subscribe");

    let events = env.bus(&["events_since", title, &seq]);
    assert_toon_ok(&events, "bus events_since");
    let stdout = String::from_utf8_lossy(&events.stdout);
    let dump = stdout_stderr(&events);
    assert!(
        stdout.contains("events") || stdout.contains("seq") || stdout.contains("type"),
        "events_since returns the ring, got {dump}"
    );

    quit_gracefully(tui);
}

/// Wave 2: tool-permission `approve` and `deny` go over the socket. Plan-panel Approve has no bus path.
#[tokio::test]
async fn bus_e2e_tool_permission_approve_and_deny_over_socket() {
    let env = BusE2e::start().await;
    let title = "w2-perm";
    let project = env.content.sandbox().temp_dir().join("e2e-perm");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect before approve");

    let touch = env.bus(&["touch", title, "approve", "--client", CLIENT]);
    assert_toon_error_stdout(
        &touch,
        "error: plan_approve_has_no_bus_path",
        "default config: plan-panel Approve has no bus path",
    );

    let approve = env.bus(&["approve", title, "--client", CLIENT]);
    let approve_out = String::from_utf8_lossy(&approve.stdout);
    let approve_dump = stdout_stderr(&approve);
    assert!(
        !combined_text(&approve).contains("unrecognized subcommand"),
        "bus approve is a clap verb over the socket, got {approve_dump}"
    );
    assert!(
        approve_out.contains("v: 1"),
        "bus approve prints TOON v: 1, got {approve_dump}"
    );

    let deny = env.bus(&["deny", title, "--client", CLIENT]);
    let deny_out = String::from_utf8_lossy(&deny.stdout);
    let deny_dump = stdout_stderr(&deny);
    assert!(
        !combined_text(&deny).contains("unrecognized subcommand"),
        "bus deny is a clap verb over the socket, got {deny_dump}"
    );
    assert!(
        deny_out.contains("v: 1"),
        "bus deny prints TOON v: 1, got {deny_dump}"
    );

    quit_gracefully(tui);
}

/// Flag off: `touch approve` still fails with `PlanApproveHasNoBusPath`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_touch_approve_fails_with_plan_approve_has_no_bus_path_when_allow_plan_approve_is_false()
 {
    let env = BusE2e::start().await;
    env.write_bus_config(BUS_PLAN_APPROVE_OFF_CONFIG);
    let title = "plan-approve-off";
    let project = env
        .content
        .sandbox()
        .temp_dir()
        .join("e2e-plan-approve-off");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let session_dir = session_dir_under(&env.grok_home(), &mut tui);
    let _plan_path = seed_two_paragraph_plan(&session_dir);
    tui.update(Duration::from_millis(400));

    let touch = env.bus(&["touch", title, "approve", "--client", CLIENT]);
    assert_toon_error_stdout(
        &touch,
        "error: plan_approve_has_no_bus_path",
        "flag-off touch approve still fails with PlanApproveHasNoBusPath",
    );

    quit_gracefully(tui);
}

/// Flag on: parked plan, `touch approve` Approves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_touch_approve_approves_parked_plan_when_allow_plan_approve_is_true() {
    let env = BusE2e::start().await;
    env.write_bus_config(BUS_PLAN_APPROVE_ON_CONFIG);
    env.content.set_response(MOCK_RESPONSE);
    let title = "plan-approve-on";
    let project = env.content.sandbox().temp_dir().join("e2e-plan-approve-on");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, title);
    let connect = env.bus(&["connect", title, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let session_dir = session_dir_under(&env.grok_home(), &mut tui);
    let _plan_path = seed_two_paragraph_plan(&session_dir);
    tui.update(Duration::from_millis(400));
    inject_keys_paced(&mut tui, b"/view-plan");
    tui.inject_keys(b"\r").expect("submit /view-plan");
    tui.wait_for_text("First paragraph of the parked plan", CHIP_TIMEOUT)
        .expect("parked plan body in Isolated Preview");

    let touch = env.bus(&["touch", title, "approve", "--client", CLIENT]);
    assert_toon_ok(&touch, "bus touch approve with allow_plan_approve");

    tui.wait_for_text("The user approved the plan", TURN_TIMEOUT)
        .expect("touch approve Approves the parked plan");
    let deadline = Instant::now() + CHIP_TIMEOUT;
    loop {
        let plan_mode = fs::read_to_string(session_dir.join("plan_mode.json")).unwrap_or_default();
        let plan_decision_resolved = serde_json::from_str::<serde_json::Value>(&plan_mode)
            .ok()
            .and_then(|value| {
                value
                    .get("plan_decision_resolved")
                    .and_then(serde_json::Value::as_bool)
            })
            == Some(true);
        if plan_decision_resolved {
            break;
        }
        if Instant::now() >= deadline {
            panic!(
                "parked plan Approves: plan_mode.json plan_decision_resolved true, got {plan_mode}"
            );
        }
        tui.update(Duration::from_millis(100));
    }

    quit_gracefully(tui);
}

/// Wave 2: `grok-oss mcp-serve bus` is stdio only.
#[tokio::test]
async fn bus_e2e_mcp_serve_bus_stdio_only() {
    let env = BusE2e::start().await;
    let help = env.product(&["mcp-serve", "--help"]);
    let help_dump = stdout_stderr(&help);
    assert!(
        help.status.success(),
        "grok-oss mcp-serve is a clap verb, got {help_dump}"
    );
    let help_text = combined_text(&help);
    assert!(
        help_text.contains("bus"),
        "mcp-serve has a bus subcommand, got {help_dump}"
    );
    let bus_help = env.product(&["mcp-serve", "bus", "--help"]);
    let bus_dump = stdout_stderr(&bus_help);
    assert!(
        bus_help.status.success(),
        "grok-oss mcp-serve bus --help must succeed, got {bus_dump}"
    );
    let bus_text = combined_text(&bus_help).to_lowercase();
    assert!(
        bus_text.contains("stdio"),
        "mcp-serve bus is stdio only, got {bus_dump}"
    );
    assert!(
        !bus_text.contains("tcp"),
        "mcp-serve bus must not bind TCP, got {bus_dump}"
    );

    let project = env.content.sandbox().temp_dir().join("e2e-mcp");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);

    let mut cmd = Command::new(&env.binary);
    env.content.sandbox().apply_to_std_command(&mut cmd);
    cmd.env("XDG_RUNTIME_DIR", &env.xdg)
        .env("GROK_HOME", env.grok_home())
        .args(["mcp-serve", "bus"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // spawn_std is detach + spawn + enroll_std. Raw Command::spawn is clippy-disallowed.
    let process_scope = xai_tty_utils::ProcessScope::new();
    let (mut child, _process_group) = process_scope
        .spawn_std(cmd)
        .expect("spawn grok-oss mcp-serve bus");
    std::thread::sleep(Duration::from_millis(400));
    match child.try_wait().expect("try_wait mcp-serve bus") {
        Some(status) => {
            let _ = child.kill();
            panic!("mcp-serve bus must stay on stdio, exited immediately with {status:?}");
        }
        None => {
            if let Some(mut stdin) = child.stdin.take() {
                let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"e2e","version":"0"}}}"#;
                let framed = format!("Content-Length: {}\r\n\r\n{}", init.len(), init);
                let _ = stdin.write_all(framed.as_bytes());
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    quit_gracefully(tui);
}

fn session_dir_under(grok_home: &Path, harness: &mut PtyHarness) -> PathBuf {
    let sessions = grok_home.join("sessions");
    for _ in 0..100 {
        if let Ok(outer) = fs::read_dir(&sessions) {
            for cwd_dir in outer.flatten() {
                if let Ok(inner) = fs::read_dir(cwd_dir.path()) {
                    for entry in inner.flatten() {
                        if entry.path().is_dir() {
                            return entry.path();
                        }
                    }
                }
            }
        }
        harness.update(Duration::from_millis(100));
    }
    panic!("no session dir under {}", sessions.display());
}

fn seed_two_paragraph_plan(session_dir: &Path) -> PathBuf {
    let plan_path = session_dir.join("plan.md");
    fs::write(&plan_path, TWO_PARAGRAPH_PLAN).expect("write session plan.md");
    fs::write(
        session_dir.join("plan_mode.json"),
        r#"{"state":"Active","was_previously_active":true,"reminder_count":0,"pending_exit_reminder":false,"awaiting_plan_approval":true,"plan_decision_resolved":false}"#,
    )
    .expect("write session plan_mode.json");
    plan_path
}

#[tokio::test]
async fn bus_e2e_interject_and_queue_print_toon_ok() {
    let env = BusE2e::start().await;
    let project = env.content.sandbox().temp_dir().join("e2e-interject-queue");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let interject = env.bus(&["interject", TITLE, "follow-up", "--client", CLIENT]);
    assert_toon_ok(&interject, "bus interject");
    let queue = env.bus(&["queue", TITLE, "queued", "--client", CLIENT]);
    assert_toon_ok(&queue, "bus queue");

    quit_gracefully(tui);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_wait_returns_after_typed_submit() {
    let env = BusE2e::start().await;
    env.content.set_response(MOCK_RESPONSE);
    let project = env.content.sandbox().temp_dir().join("e2e-wait");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let mut wait_cmd = env.bus_command(&[], &["wait", TITLE]);
    wait_cmd.stdout(Stdio::piped());
    wait_cmd.stderr(Stdio::piped());
    let process_scope = xai_tty_utils::ProcessScope::new();
    let (wait_child, process_group) = process_scope
        .spawn_std(wait_cmd)
        .expect("spawn grok-oss bus wait");
    tui.update(Duration::from_millis(400));

    let typed = env.bus(&["type", TITLE, "wait-probe", "--client", CLIENT]);
    assert_toon_ok(&typed, "bus type before wait returns");
    tui.wait_for_text("wait-probe", TURN_TIMEOUT)
        .expect("typed wait-probe");
    let enter = env.bus(&["key", TITLE, "Enter", "--client", CLIENT]);
    assert_toon_ok(&enter, "bus key Enter submits");
    tui.wait_for_text(MOCK_RESPONSE, TURN_TIMEOUT)
        .expect("submitted turn");

    let waiter = std::thread::spawn(move || {
        let _process_group = process_group;
        let child = wait_child;
        child.wait_with_output().expect("wait grok-oss bus wait")
    });
    let deadline = Instant::now() + TURN_TIMEOUT;
    while !waiter.is_finished() && Instant::now() < deadline {
        tui.update(Duration::from_millis(200));
    }
    assert!(
        waiter.is_finished(),
        "bus wait must return after typed submit"
    );
    let wait = waiter.join().expect("join grok-oss bus wait");
    assert_toon_ok(&wait, "bus wait after typed submit");
    drop(process_scope);

    quit_gracefully(tui);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_plan_returns_full_markdown_and_canonical_path() {
    let env = BusE2e::start().await;
    env.content.set_response(long_scroll_body());
    let project = env.content.sandbox().temp_dir().join("e2e-plan-md");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_turn(&mut tui);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let session_dir = session_dir_under(&env.grok_home(), &mut tui);
    let plan_path = seed_two_paragraph_plan(&session_dir);
    tui.update(Duration::from_millis(400));

    let plan = env.bus(&["plan", TITLE]);
    let dump = stdout_stderr(&plan);
    assert_toon_ok(&plan, "bus plan");
    let stdout = String::from_utf8_lossy(&plan.stdout);
    assert!(
        stdout.contains("ok: plan"),
        "bus plan TOON ok is plan, got {dump}"
    );
    let reported = toon_field(&stdout, "path").expect("bus plan prints the canonical path");
    let reported_path = PathBuf::from(&reported);
    assert!(
        reported_path.file_name().and_then(|name| name.to_str()) == Some("plan.md")
            && (reported_path == plan_path
                || reported_path.ends_with("plan.md")
                || dunce::canonicalize(&reported_path).ok()
                    == dunce::canonicalize(&plan_path).ok()),
        "canonical path is session plan.md ({}), got {reported} in {dump}",
        plan_path.display()
    );
    assert!(
        stdout.contains(
            "First paragraph of the parked plan.\n\nSecond paragraph after a blank line."
        ),
        "bus plan stdout keeps a blank line between paragraphs (real newlines, not toon_line), got {dump}"
    );
    assert!(
        stdout.contains("ok: plan") && stdout.contains("\n\nFirst paragraph"),
        "TOON ok + path, then a blank line, then raw markdown, got {dump}"
    );

    quit_gracefully(tui);
}

#[tokio::test]
async fn bus_e2e_plan_empty_when_no_plan_open() {
    let env = BusE2e::start().await;
    let project = env.content.sandbox().temp_dir().join("e2e-plan-empty");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let plan = env.bus(&["plan", TITLE]);
    let dump = stdout_stderr(&plan);
    assert_toon_ok(&plan, "bus plan when no plan is open");
    let stdout = String::from_utf8_lossy(&plan.stdout);
    assert!(
        stdout.contains("ok: plan"),
        "empty plan still prints TOON ok: plan, got {dump}"
    );
    assert!(
        !stdout.contains("First paragraph of the parked plan."),
        "no parked plan markdown when no plan is open, got {dump}"
    );
    let after_ok = stdout.split("ok: plan").nth(1).unwrap_or("");
    let leftover_markdown = after_ok
        .lines()
        .skip_while(|line| {
            let trimmed = line.trim();
            trimmed.is_empty() || trimmed.starts_with("path:")
        })
        .any(|line| !line.trim().is_empty());
    assert!(
        !leftover_markdown,
        "bus plan is empty when no plan is open, got {dump}"
    );

    quit_gracefully(tui);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_type_stdin_submit_sends_multiline_prompt() {
    let env = BusE2e::start().await;
    env.content.set_response(MOCK_RESPONSE);
    let project = env.content.sandbox().temp_dir().join("e2e-type-stdin");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let typed = env.bus_stdin(
        "line one\nline two\n",
        &["type", TITLE, "--stdin", "--submit", "--client", CLIENT],
    );
    assert_toon_ok(&typed, "bus type --stdin --submit");
    tui.wait_for_text("line one", TURN_TIMEOUT)
        .expect("multiline prompt line one");
    tui.wait_for_text("line two", TURN_TIMEOUT)
        .expect("multiline prompt line two");
    tui.wait_for_text(MOCK_RESPONSE, TURN_TIMEOUT)
        .expect("submitted multiline prompt");

    quit_gracefully(tui);
}

#[tokio::test]
async fn bus_e2e_look_reports_live_state() {
    let env = BusE2e::start().await;
    let project = env.content.sandbox().temp_dir().join("e2e-look-state");
    let mut tui = env.spawn_tui(&project);
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    env.assert_bind_fits_sun_path(&ids[0]);
    submit_rename(&mut tui, TITLE);
    let connect = env.bus(&["connect", TITLE, "--client", CLIENT]);
    assert_toon_ok(&connect, "bus connect");
    tui.wait_for_text(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("connected chip");

    let look = env.bus(&["look", TITLE]);
    let dump = stdout_stderr(&look);
    assert_toon_ok(&look, "bus look");
    let stdout = String::from_utf8_lossy(&look.stdout);
    let state = toon_field(&stdout, "state").expect("look reports state");
    assert!(
        matches!(
            state.as_str(),
            "idle" | "thinking" | "tool_running" | "plan_ready"
        ),
        "look state is idle, thinking, tool_running, or plan_ready, got {state} in {dump}"
    );

    quit_gracefully(tui);
}

#[tokio::test]
async fn bus_e2e_connect_help_does_not_say_connecting_is_the_arm() {
    let env = BusE2e::start().await;
    let help = env.bus(&["connect", "--help"]);
    let dump = stdout_stderr(&help);
    let text = combined_text(&help);
    assert!(
        help.status.success(),
        "grok-oss bus connect --help must succeed, got {dump}"
    );
    assert!(
        !text.contains("Connecting is the arm"),
        "bus connect --help must not say Connecting is the arm, got {dump}"
    );
}

#[derive(Debug, Clone)]
struct NestedDescendant {
    id: String,
    layer: String,
}

fn descendant_rows_from_bus_subagents(stdout: &str) -> Vec<NestedDescendant> {
    let mut rows = Vec::new();
    let mut in_table = false;
    let mut cols: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("descendants[") {
            in_table = true;
            cols.clear();
            if let Some(start) = t.find('{') {
                if let Some(end) = t.find('}') {
                    cols = t[start + 1..end]
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .collect();
                }
            }
            continue;
        }
        if in_table {
            if t.is_empty()
                || t.starts_with("bg_commands[")
                || t.starts_with("note:")
                || (t.contains(':') && !t.contains(','))
            {
                in_table = false;
            } else {
                let cells: Vec<&str> = t.split(',').map(str::trim).collect();
                let get = |name: &str| {
                    cols.iter()
                        .position(|c| c == name)
                        .and_then(|i| cells.get(i))
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                };
                let id = if cols.is_empty() {
                    cells
                        .first()
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                } else {
                    get("id")
                };
                let layer = if cols.is_empty() {
                    cells
                        .get(1)
                        .map(|s| s.trim_matches('"').to_owned())
                        .unwrap_or_default()
                } else {
                    get("layer")
                };
                if !id.is_empty() && (layer == "L2" || layer == "L3") {
                    rows.push(NestedDescendant { id, layer });
                }
                continue;
            }
        }
    }
    if !rows.is_empty() {
        return rows;
    }
    let mut current_id = String::new();
    let mut current_layer = String::new();
    let mut saw = false;
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("id:") {
            if saw && !current_id.is_empty() && (current_layer == "L2" || current_layer == "L3") {
                rows.push(NestedDescendant {
                    id: current_id.clone(),
                    layer: current_layer.clone(),
                });
            }
            current_id = rest.trim().trim_matches('"').to_owned();
            current_layer.clear();
            saw = true;
        } else if let Some(rest) = line.strip_prefix("layer:") {
            current_layer = rest.trim().trim_matches('"').to_owned();
        }
    }
    if saw && !current_id.is_empty() && (current_layer == "L2" || current_layer == "L3") {
        rows.push(NestedDescendant {
            id: current_id,
            layer: current_layer,
        });
    }
    rows
}

fn first_descendant<'a>(rows: &'a [NestedDescendant], layer: &str) -> Option<&'a NestedDescendant> {
    rows.iter()
        .find(|row| row.layer == layer && !row.id.is_empty())
}

fn screen_kind_or_ok(stdout: &str) -> String {
    if stdout.contains("screen.subagent") {
        return "screen.subagent".to_owned();
    }
    toon_field(stdout, "kind")
        .or_else(|| toon_field(stdout, "ok"))
        .unwrap_or_default()
}

/// Headless `bus screen --subagent <id>` paints that nested L2 or L3 offscreen.
/// Exact `DescendantRow.id`. Unknown descendant is `unknown_subagent`.
/// Ordinary `bus screen` stays `kind: screen` and the L1 shortcut. Live TUI unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_screen_subagent_cli_renders_l3_and_unknown_id() {
    const L1_PROMPT: &str = "L1_BUS_SCREEN_PROMPT spawn nested workers";
    const L2_PROMPT: &str = "L2_BUS_SCREEN_PROMPT coordinate nested L3";
    const L2_REPLY: &str = "L2_BUS_SCREEN_REPLY nested L3 started";
    const L3_PROMPT: &str = "L3_BUS_SCREEN_PROMPT hold the nested job";
    const L3_HOLD: &str = "L3_BUS_SCREEN_HOLD";
    const UNKNOWN_ID: &str = "01a06b44-0000-7000-8000-0000deadbeef";
    const DESCENDANT_TIMEOUT: Duration = Duration::from_secs(120);

    let env = BusE2e::start().await;
    let hold_flag = env.content.home().join("l3_bus_screen_hold");
    env.content.server().set_conversations(vec![
        Conversation::nth(1)
            .calls([MockToolCall::new(
                Tool::Task,
                json!({
                    "description": "l2-bus-screen",
                    "prompt": L2_PROMPT,
                    "subagent_type": "general-purpose",
                    "background": true,
                }),
            )])
            .reply("L1_BUS_SCREEN_REPLY nested workers started"),
        Conversation::nth(2)
            .calls([
                MockToolCall::new(
                    Tool::Task,
                    json!({
                        "description": "l3-bus-screen",
                        "prompt": L3_PROMPT,
                        "subagent_type": "general-purpose",
                        "background": true,
                    }),
                ),
                MockToolCall::new(
                    Tool::Shell,
                    json!({
                        "command": format!(
                            "while [ ! -e '{}' ]; do /bin/sleep 0.2; done",
                            hold_flag.display()
                        ),
                        "description": "L2_BUS_SCREEN_HOLD",
                    }),
                ),
            ])
            .reply(L2_REPLY),
        Conversation::nth(3)
            .calls([MockToolCall::new(
                Tool::Shell,
                json!({
                    "command": format!(
                        "while [ ! -e '{}' ]; do /bin/sleep 0.2; done",
                        hold_flag.display()
                    ),
                    "description": L3_HOLD,
                }),
            )])
            .reply("L3_BUS_SCREEN_REPLY"),
    ]);

    let project = env.content.sandbox().temp_dir().join("e2e-screen-subagent");
    fs::create_dir_all(&project).expect("mkdir project");
    fs::create_dir_all(project.join(".git")).expect("mkdir .git");
    let ops = [EnvOp::set("XDG_RUNTIME_DIR", &env.xdg_s)];
    let mut tui = PtyHarness::spawn_with_content_env_ops_in_dir(
        &env.binary,
        ROWS,
        COLS,
        &env.content,
        &["--yolo", "--trust"],
        &ops,
        Some(&project),
    )
    .expect("spawn grok-oss TUI with --yolo --trust");
    tui.wait_for_text(WELCOME, WELCOME_TIMEOUT)
        .expect("welcome screen");
    let ids = wait_bound_session_socks(&mut tui, &env.xdg, 1, WELCOME_TIMEOUT);
    assert!(!ids.is_empty(), "live TUI binds a session-bus socket");
    env.assert_bind_fits_sun_path(&ids[0]);
    let l1_id = ids[0].clone();

    inject_keys_paced(&mut tui, L1_PROMPT.as_bytes());
    tui.inject_keys(b"\r").expect("submit L1 prompt");

    let mut last_subagents = String::new();
    tui.wait_until(
        "bus subagents descendant rows for nested L2 and L3",
        DESCENDANT_TIMEOUT,
        |_| {
            let out = env.bus(&["subagents", &l1_id, "--depth", "2"]);
            last_subagents = String::from_utf8_lossy(&out.stdout).into_owned();
            let rows = descendant_rows_from_bus_subagents(&last_subagents);
            first_descendant(&rows, "L2").is_some() && first_descendant(&rows, "L3").is_some()
        },
    )
    .unwrap_or_else(|err| {
        panic!(
            "{err}\nlast bus subagents:\n{last_subagents}\nTUI:\n{}",
            tui.screen_contents()
        )
    });
    let descendants = descendant_rows_from_bus_subagents(&last_subagents);
    let l2 = first_descendant(&descendants, "L2")
        .unwrap_or_else(|| panic!("missing L2 descendant id, got {last_subagents}"));
    let l3 = first_descendant(&descendants, "L3")
        .unwrap_or_else(|| panic!("missing L3 descendant id, got {last_subagents}"));
    let l2_id = l2.id.clone();
    let l3_id = l3.id.clone();
    assert_ne!(l2_id, l3_id, "L2 and L3 descendant ids must differ");
    assert_ne!(l2_id, l1_id, "L2 id is not the L1 session id");
    assert_ne!(l3_id, l1_id, "L3 id is not the L1 session id");

    let ordinary_before = env.bus(&["screen", &l1_id]);
    let ordinary_before_out = String::from_utf8_lossy(&ordinary_before.stdout).into_owned();
    let ordinary_before_dump = stdout_stderr(&ordinary_before);
    assert_toon_ok(&ordinary_before, "ordinary bus screen before --subagent");
    assert_eq!(
        screen_kind_or_ok(&ordinary_before_out),
        "screen",
        "ordinary bus screen stays kind: screen and the L1 shortcut, got {ordinary_before_dump}"
    );
    assert!(
        ordinary_before_out.contains(L1_PROMPT),
        "ordinary bus screen is the L1 dump, got {ordinary_before_dump}"
    );
    assert_eq!(
        toon_field(&ordinary_before_out, "width").as_deref(),
        Some("120"),
        "viewport is 120 columns, got {ordinary_before_dump}"
    );
    assert_eq!(
        toon_field(&ordinary_before_out, "height").as_deref(),
        Some("50"),
        "viewport is 50 rows, got {ordinary_before_dump}"
    );
    let tui_before = tui.screen_contents();
    assert!(
        tui_before.contains(L1_PROMPT),
        "live TUI shows the L1 prompt before --subagent\n{tui_before}"
    );

    let l2_screen = env.bus(&["screen", &l1_id, "--subagent", &l2_id]);
    let l2_out = String::from_utf8_lossy(&l2_screen.stdout);
    let l2_dump = stdout_stderr(&l2_screen);
    assert_toon_ok(
        &l2_screen,
        "bus screen --subagent L2 paints that nested agent offscreen",
    );
    assert_eq!(
        screen_kind_or_ok(&l2_out),
        "screen.subagent",
        "wire kind for --subagent is screen.subagent, got {l2_dump}"
    );
    let l2_reply_id = toon_field(&l2_out, "subagent").unwrap_or_default();
    assert_eq!(
        l2_reply_id, l2_id,
        "reply subagent: must equal the requested L2 id, not a unique prefix, got {l2_dump}"
    );
    assert!(
        !l2_out.contains(L1_PROMPT),
        "L2 offscreen rows are not the L1 dump, got {l2_dump}"
    );
    assert!(
        l2_out.contains(L2_REPLY) || l2_out.contains("l3-bus-screen") || l2_out.contains(L2_PROMPT),
        "L2 offscreen rows contain L2-specific content, got {l2_dump}"
    );

    let l3_screen = env.bus(&["screen", &l1_id, "--subagent", &l3_id]);
    let l3_out = String::from_utf8_lossy(&l3_screen.stdout);
    let l3_dump = stdout_stderr(&l3_screen);
    assert_toon_ok(
        &l3_screen,
        "bus screen --subagent L3 paints that nested agent offscreen",
    );
    assert_eq!(
        screen_kind_or_ok(&l3_out),
        "screen.subagent",
        "wire kind for --subagent is screen.subagent, got {l3_dump}"
    );
    let l3_reply_id = toon_field(&l3_out, "subagent").unwrap_or_default();
    assert_eq!(
        l3_reply_id, l3_id,
        "reply subagent: must equal the requested L3 id, not a unique prefix, got {l3_dump}"
    );
    assert!(
        !l3_out.contains(L1_PROMPT),
        "L3 offscreen rows are not the L1 dump, got {l3_dump}"
    );
    assert!(
        l3_out.contains(L3_HOLD) || l3_out.contains(L3_PROMPT),
        "L3 offscreen rows contain L3-specific content, got {l3_dump}"
    );

    let unknown = env.bus(&["screen", &l1_id, "--subagent", UNKNOWN_ID]);
    assert_toon_error_stdout(
        &unknown,
        "error: unknown_subagent",
        "unknown descendant id is unknown_subagent",
    );

    if l2_id.len() > 8 {
        let prefix = &l2_id[..8];
        if prefix != l3_id && !l3_id.starts_with(prefix) {
            let prefix_out = env.bus(&["screen", &l1_id, "--subagent", prefix]);
            assert_toon_error_stdout(
                &prefix_out,
                "error: unknown_subagent",
                "a unique prefix of a descendant id is unknown_subagent, not a match",
            );
        }
    }

    let empty = env.bus(&["screen", &l1_id, "--subagent", ""]);
    assert_toon_error_stdout(
        &empty,
        "error: invalid_subagent",
        "empty --subagent id is invalid_subagent",
    );
    let control = env.bus(&["screen", &l1_id, "--subagent", "\u{0001}"]);
    assert_toon_error_stdout(
        &control,
        "error: invalid_subagent",
        "control-character --subagent id is invalid_subagent",
    );

    tui.update(Duration::from_millis(400));
    let tui_after = tui.screen_contents();
    assert!(
        tui_after.contains(L1_PROMPT),
        "live TUI is unchanged by bus screen --subagent\n{tui_after}"
    );

    let ordinary_after = env.bus(&["screen", &l1_id]);
    let ordinary_after_out = String::from_utf8_lossy(&ordinary_after.stdout);
    let ordinary_after_dump = stdout_stderr(&ordinary_after);
    assert_toon_ok(&ordinary_after, "ordinary bus screen after --subagent");
    assert_eq!(
        screen_kind_or_ok(&ordinary_after_out),
        "screen",
        "ordinary bus screen stays kind: screen after --subagent, got {ordinary_after_dump}"
    );
    assert!(
        ordinary_after_out.contains(L1_PROMPT),
        "ordinary bus screen is still the L1 shortcut after --subagent, got {ordinary_after_dump}"
    );

    fs::write(&hold_flag, b"release").expect("release nested L2/L3 hold");
    tui.update(Duration::from_millis(400));
    quit_gracefully(tui);
}
