//! Named Step 9 live-TUI bus e2e. Spawn grok-oss in a PTY, then a second
//! `grok-oss bus` process against the same temp `GROK_HOME`.
//!
//! Never reads or writes `~/.grok/config.toml`. These two names are not
//! `#[ignore]`: `just test-remote -p xai-grok-pager-pty-harness -- <name>`
//! must select them. Nextest skips ignored tests, so an ignore here yields
//! `0 tests run` / `error: no tests to run` for that grant.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use xai_grok_pager_pty_harness::{ContentController, EnvOp, PtyExitPoll, PtyHarness, pager_binary};

const TITLE: &str = "E2E Probe";
const CLIENT: &str = "e2e";
const CONNECTED_CHIP: &str = "bus: connected e2e";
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

struct BusE2e {
    content: ContentController,
    binary: PathBuf,
    xdg: PathBuf,
    xdg_s: String,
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

        let xdg = content.sandbox().temp_dir().join("xdg-runtime");
        fs::create_dir_all(&xdg).expect("mkdir XDG_RUNTIME_DIR");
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
        let mut cmd = Command::new(&self.binary);
        self.content.sandbox().apply_to_std_command(&mut cmd);
        cmd.env("XDG_RUNTIME_DIR", &self.xdg);
        cmd.env("GROK_HOME", self.grok_home());
        cmd.arg("bus");
        cmd.args(args);
        cmd.output().expect("spawn grok-oss bus process")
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
                "only that session's status bar shows bus: connected e2e; both sessions showed the chip\nfirst:\n{}\nsecond:\n{}",
                first.screen_contents(),
                second.screen_contents()
            );
        }
        if Instant::now() >= deadline {
            panic!(
                "only that session's status bar shows bus: connected e2e\nfirst:\n{}\nsecond:\n{}",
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
    let exit = harness
        .wait_exit_code(Duration::from_secs(10))
        .expect("wait exit");
    assert_eq!(
        exit,
        PtyExitPoll::Exited(0),
        "graceful quit should exit 0, got {exit:?}"
    );
}

/// Step 9 e2e: temp GROK_HOME with `[bus] allow_act` and `allow_approve`, connect
/// by title `--client e2e`, look / type / key Tab / scroll / expect, then an
/// operator keystroke disarms and the next act is `preempted`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_operator_key_disarms()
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
        .expect("status bar shows bus: connected e2e");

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

    tui.inject_keys(b"j").expect("simulated operator keystroke");
    tui.wait_for_text_absent(CONNECTED_CHIP, CHIP_TIMEOUT)
        .expect("operator keystroke disarms; status bar no longer shows bus: connected e2e");

    let next_act = env.bus(&["type", TITLE, "AFTERPREEMPT", "--client", CLIENT]);
    assert_preempted(&next_act);

    quit_gracefully(tui);
}

/// B1c addendum item 5: two same-titled sessions under that temp GROK_HOME.
/// Connect by id with `--client e2e`. Only that session's status bar shows
/// `bus: connected e2e`.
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
