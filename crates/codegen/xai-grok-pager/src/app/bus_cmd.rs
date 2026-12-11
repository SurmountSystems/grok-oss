//! `grok-oss bus` client: sessions, look, connect, disconnect, type, key, touch, scroll, and expect.

use crate::app::bus_arm::BusArmError;
use crate::app::cli::BusCommand;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{send_connect, send_expect, send_look, send_type};
use xai_grok_shell::session_bus::methods::{
    BusListContext, BusSessionRow, LookRequest, bus_sessions, look,
};
use xai_grok_shell::session_bus::resolve::{
    ResolveError, ResolveMatch, ResolveSession, resolve_name,
};

fn connected_client_map() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_connected_clients() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    connected_client_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn record_connected_client(session_id: &str, client: &str) {
    lock_connected_clients().insert(session_id.to_owned(), client.to_owned());
}

fn clear_connected_client(session_id: &str) {
    lock_connected_clients().remove(session_id);
}

fn recorded_client(session_id: &str) -> Option<String> {
    lock_connected_clients().get(session_id).cloned()
}

/// Dispatch `grok-oss bus <verb>`.
pub fn run(command: &BusCommand) -> Result<()> {
    match command {
        BusCommand::Sessions => run_sessions(),
        BusCommand::Look { session } => run_look(session.as_deref()),
        BusCommand::Connect { name, client } => run_connect(name, client),
        BusCommand::Disconnect { name } => run_disconnect(name),
        BusCommand::Type {
            session,
            text,
            client,
        } => run_typed_act(session, client, "type", &text.join(" ")),
        BusCommand::Key {
            session,
            key,
            client,
        } => run_typed_act(session, client, "key", key),
        BusCommand::Touch {
            session,
            label,
            client,
        } => run_typed_act(session, client, "touch", label),
        BusCommand::Scroll {
            session,
            lines,
            client,
        } => run_typed_act(session, client, "scroll", &lines.to_string()),
        BusCommand::Expect {
            session,
            text,
            client,
        } => run_expect(session, text, client.as_deref()),
    }
}

fn print_toon_ok(method: &str) {
    println!("v: 1");
    println!("ok: {method}");
}

fn print_toon_error(code: &str) {
    println!("v: 1");
    println!("error: {code}");
}

/// Success reply for `grok-oss bus connect`. Connecting is the arm.
fn print_connect_ok(session_id: &str, client: &str) {
    println!("v: 1");
    println!("id: {session_id}");
    println!("act_armed: true");
    println!("connected_client: {client}");
}

/// Success reply for `grok-oss bus sessions`. Connecting is the arm; this list
/// does not record the client. Field order matches the user-guide table.
fn print_sessions_ok(rows: &[BusSessionRow]) {
    println!("v: 1");
    println!(
        "sessions[{}]{{id,title,act_armed,binary_version,binary_built_at}}:",
        rows.len()
    );
    for row in rows {
        let title = row.title.as_deref().unwrap_or("");
        println!(
            "  {},{},{},{},{}",
            toon_tabular_cell(&row.id),
            toon_tabular_cell(title),
            row.act_armed,
            toon_tabular_cell(&row.binary_version),
            toon_tabular_cell(&row.binary_built_at),
        );
    }
}

fn toon_tabular_cell(value: &str) -> String {
    match xai_grok_tools::toon_encode(&serde_json::Value::String(value.to_owned())) {
        Ok(encoded) => encoded,
        Err(_) => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

fn unique_origin(method: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("bus-{method}-{}-{nanos}", std::process::id())
}

fn run_typed_act(name: &str, client: &str, method: &str, text: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    let origin_id = unique_origin(method);
    // Connecting is the arm. Type goes over the live session socket, same
    // length-prefixed TOON as connect and look. Do not check a process-local map.
    match send_type(&xdg, &session_id, method, client, &origin_id, text) {
        Ok(()) => {
            print_toon_ok(method);
            Ok(())
        }
        Err(err) => {
            print_toon_error(err.code());
            Err(err.into())
        }
    }
}

/// Fail unless the latest look contains every string. Connecting is the arm
/// for acts. Expect is a read: `--client` is optional when `GROK_BUS_CLIENT`
/// is set, and the e2e call names the session plus needles only.
fn run_expect(name: &str, needles: &[String], _client: Option<&str>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    match send_expect(&xdg, &session_id, needles) {
        Ok(()) => {
            print_toon_ok("expect");
            Ok(())
        }
        Err(err) => {
            print_toon_error(err.code());
            Err(err.into())
        }
    }
}

/// Act verbs send `--client` / `GROK_BUS_CLIENT`. A client that does not match
/// the connected client is `not_armed`. Compile surface for the CLI tests.
#[cfg(all(test, unix))]
fn run_act(session_id: &str, client: &str) -> Result<()> {
    match recorded_client(session_id) {
        Some(connected) if connected == client => Ok(()),
        _ => Err(BusArmError::NotArmed.into()),
    }
}

fn runtime_paths() -> Result<(PathBuf, PathBuf)> {
    let grok_home = xai_grok_config::grok_home();
    let xdg = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR is not set")?;
    Ok((xdg, grok_home))
}

fn run_sessions() -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let mut rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
    })
    .context("bus sessions")?;
    fill_empty_binary_identity(&mut rows);
    fill_empty_titles(&mut rows, &grok_home);
    print_sessions_ok(&rows);
    Ok(())
}

fn run_connect(name: &str, client: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    if !load_bus_config(&grok_home).allow_act {
        bail!("connect is refused when allow_act is false");
    }
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    set_session_act_armed(&session_id, true)?;
    record_connected_client(&session_id, client);
    send_connect(&xdg, &session_id, client)
        .with_context(|| format!("notify live TUI session {session_id} of connect"))?;
    print_connect_ok(&session_id, client);
    Ok(())
}

fn run_disconnect(name: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    set_session_act_armed(&session_id, false)?;
    clear_connected_client(&session_id);
    Ok(())
}

fn resolve_unique_session(xdg: &Path, grok_home: &Path, name: &str) -> Result<String> {
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: xdg,
        grok_home,
    })
    .context("bus sessions")?;
    let sessions: Vec<ResolveSession> = rows
        .iter()
        .map(|row| row_to_resolve(row, grok_home))
        .collect();
    match resolve_name(name, &sessions) {
        Ok(matched) => Ok(matched.session_id),
        Err(ResolveError::Ambiguous { query, matches }) => {
            bail!("{}", ambiguous_connect_message(&query, &matches, &rows))
        }
        Err(err) => Err(err.into()),
    }
}

fn row_to_resolve(row: &BusSessionRow, grok_home: &Path) -> ResolveSession {
    let disk = disk_titles(grok_home, &row.id);
    ResolveSession {
        session_id: row.id.clone(),
        registry_title: nonempty(row.title.clone()).or(disk.registry_title),
        generated_title: disk.generated_title,
        session_summary: disk.session_summary,
        cwd: disk.cwd,
    }
}

struct DiskTitles {
    registry_title: Option<String>,
    generated_title: Option<String>,
    session_summary: Option<String>,
    cwd: String,
}

fn disk_titles(grok_home: &Path, session_id: &str) -> DiskTitles {
    let registry = xai_grok_active_sessions::list_in(grok_home)
        .ok()
        .into_iter()
        .flatten()
        .find(|row| row.session_id.to_string() == session_id);
    let cwd = registry
        .as_ref()
        .map(|row| row.cwd.clone())
        .unwrap_or_default();
    let registry_title = nonempty(registry.and_then(|row| row.title.clone()));
    let path = summary_json_path(grok_home, &cwd, session_id);
    let (generated_title, session_summary) = path
        .as_ref()
        .map(|p| summary_titles(p))
        .unwrap_or((None, None));
    DiskTitles {
        registry_title,
        generated_title,
        session_summary,
        cwd,
    }
}

fn fill_empty_titles(rows: &mut [BusSessionRow], grok_home: &Path) {
    for row in rows {
        if nonempty(row.title.clone()).is_some() {
            continue;
        }
        let disk = disk_titles(grok_home, &row.id);
        row.title = disk
            .generated_title
            .or(disk.registry_title)
            .or(disk.session_summary);
    }
}

fn nonempty(title: Option<String>) -> Option<String> {
    title.filter(|t| !t.trim().is_empty())
}

fn summary_json_path(grok_home: &Path, cwd: &str, session_id: &str) -> Option<PathBuf> {
    if !cwd.is_empty() {
        return Some(
            xai_grok_config::sessions_cwd_dir_in(grok_home, cwd)
                .join(session_id)
                .join("summary.json"),
        );
    }
    let sessions = grok_home.join("sessions");
    let dir = std::fs::read_dir(&sessions).ok()?;
    for entry in dir.flatten() {
        let candidate = entry.path().join(session_id).join("summary.json");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn summary_titles(path: &Path) -> (Option<String>, Option<String>) {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return (None, None),
    };
    let value: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return (None, None),
    };
    let generated_title = nonempty(
        value
            .get("generated_title")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    );
    let session_summary = nonempty(
        value
            .get("session_summary")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    );
    (generated_title, session_summary)
}

fn ambiguous_connect_message(
    query: &str,
    matches: &[ResolveMatch],
    rows: &[BusSessionRow],
) -> String {
    let mut text = format!("error: ambiguous\nseveral live sessions matched {query:?}:");
    for matched in matches {
        let row = rows.iter().find(|row| row.id == matched.session_id);
        let version = row.map(|row| row.binary_version.as_str()).unwrap_or("");
        let built_at = row.map(|row| row.binary_built_at.as_str()).unwrap_or("");
        text.push_str(&format!(
            "\n  {}  {version}  {built_at}",
            matched.session_id
        ));
    }
    text
}

fn set_session_act_armed(session_id: &str, armed: bool) -> Result<()> {
    xai_grok_shell::session_bus::listen::set_session_act_armed(session_id, armed)
}

fn fill_empty_binary_identity(rows: &mut [BusSessionRow]) {
    let (version, built_at) = process_binary_identity();
    for row in rows {
        if row.binary_version.is_empty() {
            row.binary_version = version.clone();
        }
        if row.binary_built_at.is_empty() {
            row.binary_built_at = built_at.clone();
        }
    }
}

fn process_binary_identity() -> (String, String) {
    let full = xai_grok_version::full_version();
    let version = if full.contains(" (") && full.contains(')') {
        full.to_owned()
    } else {
        format!("{full} (dev)")
    };
    let built_at = option_env!("BINARY_BUILT_AT")
        .filter(|stamp| !stamp.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(rfc3339_utc_now);
    (version, built_at)
}

fn rfc3339_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_735_689_600);
    rfc3339_utc_from_unix_secs(secs)
}

fn rfc3339_utc_from_unix_secs(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400) as u32;
    let hour = tod / 3_600;
    let min = (tod % 3_600) / 60;
    let sec = tod % 60;
    let (year, month, day) = civil_from_unix_epoch_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn civil_from_unix_epoch_days(days_since_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

fn run_look(session: Option<&str>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = match session {
        Some(id) => id.to_owned(),
        None => {
            let rows = bus_sessions(&BusListContext {
                xdg_runtime_dir: &xdg,
                grok_home: &grok_home,
            })
            .context("bus sessions")?;
            match rows.as_slice() {
                [only] => only.id.clone(),
                [] => bail!("no live L1 session bus"),
                _ => bail!("pass a session id: grok-oss bus look <session>"),
            }
        }
    };
    let snap = match look(LookRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
    }) {
        Ok(snap) => snap,
        Err(_) => send_look(&xdg, &session_id).context("bus look")?,
    };
    print_toon_ok("look");
    if let Some(goal) = snap.goal.as_deref() {
        println!("goal: {goal}");
    }
    if let Some(plan) = snap.plan.as_deref() {
        println!("plan: {plan}");
    }
    if let Some(pending) = snap.pending_approval.as_deref() {
        println!("pending_approval: {pending}");
    }
    for turn in snap.turns {
        println!("turn {} {}", turn.id, turn.summary);
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::{run, run_act};
    use crate::app::cli::{BusArgs, BusCommand, Command, PagerArgs};
    use crate::test_util::EnvVarGuard;
    use clap::Parser;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use tempfile::TempDir;
    use xai_grok_shell::session_bus::listen::{
        AcceptedBus, BindRequest, SessionLayer, bind_session_socket, grok_oss_dir,
    };
    use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};

    const CLIENT: &str = "e2e";
    const OTHER_CLIENT: &str = "other-client";
    const ENV_CLIENT: &str = "env-bus-client";
    const DUP_TITLE: &str = "Operator session";
    const RUNNING_VERSION: &str = "1.0.44 (c37ac0b8dead)";
    const RUNNING_BUILT_AT: &str = "2026-12-09T12:00:00Z";
    const INSTALLED_VERSION: &str = "1.0.45 (5e2ca35cbeef)";
    const OTHER_VERSION: &str = "1.0.45 (5e2ca35cbeef)";
    const OTHER_BUILT_AT: &str = "2026-12-10T18:00:00Z";

    fn chmod_0700(path: &Path) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
    }

    fn unique_session_id(tag: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("sess-b1c-{tag}-{}-{nanos}", std::process::id())
    }

    fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
        BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        }
    }

    fn prepare_runtime(xdg: &Path, grok_home: &Path) {
        let dir = grok_oss_dir(xdg);
        fs::create_dir_all(&dir).expect("mkdir grok-oss");
        chmod_0700(&dir);
        fs::write(grok_home.join("config.toml"), "[bus]\nallow_act = true\n")
            .expect("write config.toml");
    }

    fn list_sessions<'a>(xdg: &'a Path, grok_home: &'a Path) -> BusListContext<'a> {
        BusListContext {
            xdg_runtime_dir: xdg,
            grok_home,
        }
    }

    fn looks_like_version_with_commit(stamp: &str) -> bool {
        let Some((version, rest)) = stamp.split_once(" (") else {
            return false;
        };
        !version.is_empty() && rest.contains(')')
    }

    fn looks_like_rfc3339(stamp: &str) -> bool {
        let bytes = stamp.as_bytes();
        bytes.len() >= 20
            && bytes.first() == Some(&b'2')
            && bytes.get(4) == Some(&b'-')
            && bytes.get(7) == Some(&b'-')
            && bytes.get(10) == Some(&b'T')
            && (stamp.contains('Z') || stamp.contains('+') || stamp.rfind('-').unwrap_or(0) > 10)
    }

    fn row_armed(xdg: &Path, grok_home: &Path, session_id: &str) -> bool {
        bus_sessions(&list_sessions(xdg, grok_home))
            .expect("bus sessions")
            .iter()
            .find(|row| row.id == session_id)
            .expect("session row")
            .act_armed
    }

    fn write_bus_config(grok_home: &Path, body: &str) {
        fs::write(grok_home.join("config.toml"), body).expect("write config.toml");
    }

    fn output_records_client(output: &str, client: &str) -> bool {
        let colon_space = format!("connected_client: {client}");
        let colon = format!("connected_client:{client}");
        let equals = format!("connected_client={client}");
        output.contains(&colon_space) || output.contains(&colon) || output.contains(&equals)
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
    fn bus_sessions_reports_id_binary_version_and_built_at() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("stamp");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let rows =
            bus_sessions(&list_sessions(xdg.path(), grok_home.path())).expect("bus sessions");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("bound session row");
        assert_eq!(row.id, session_id, "each bus sessions entry adds id");
        assert!(
            looks_like_version_with_commit(&row.binary_version),
            "binary_version is crate version plus git short hash, baked at build (VERSION_WITH_COMMIT), got {:?}",
            row.binary_version
        );
        assert!(
            looks_like_rfc3339(&row.binary_built_at),
            "binary_built_at is RFC 3339, baked at build, got {:?}",
            row.binary_built_at
        );
    }

    #[test]
    fn bus_sessions_reports_running_binary_not_installed_binary() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("running");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        let rows =
            bus_sessions(&list_sessions(xdg.path(), grok_home.path())).expect("bus sessions");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("bound session row");
        assert_eq!(
            row.binary_version, RUNNING_VERSION,
            "sessions reports the binary this process is running"
        );
        assert_eq!(
            row.binary_built_at, RUNNING_BUILT_AT,
            "sessions reports the running process binary_built_at"
        );
        assert_ne!(
            row.binary_version, INSTALLED_VERSION,
            "sessions must not report a newer installed binary"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_sessions_stdout_is_toon_v1() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("sessions-toon");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        listener.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let (result, stdout) = capture_stdout(|| run(&BusCommand::Sessions));
        result.expect("bus sessions");
        assert!(
            stdout.contains("v: 1"),
            "bus sessions stdout is TOON v: 1, got {stdout:?}"
        );
        assert!(
            stdout.contains("sessions[1]{id,title,act_armed,binary_version,binary_built_at}:"),
            "bus sessions stdout is the sessions table, got {stdout:?}"
        );
        assert!(
            stdout.contains(&session_id),
            "bus sessions stdout includes the live session id, got {stdout:?}"
        );
        assert!(
            stdout.contains(RUNNING_VERSION) && stdout.contains(RUNNING_BUILT_AT),
            "bus sessions stdout includes the running binary identity, got {stdout:?}"
        );
        assert!(
            !stdout.contains("title="),
            "bus sessions stdout is not the leftover key=value lines, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_session_id_arms_that_session() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("connect-id");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("bus connect by session id");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "an exact id match arms that session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_id_ignores_duplicate_titles() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("dup-a");
        let id_b = unique_session_id("dup-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: id_a.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("exact id match always wins and is never ambiguous");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &id_a),
            "connect by id arms the named session"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "the same-titled other session stays unarmed"
        );
        drop(first);
        drop(second);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_generated_title_from_summary_json() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("generated-title");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let cwd = "/tmp/e2e-probe-cwd";
        let summary_dir =
            xai_grok_config::sessions_cwd_dir_in(grok_home.path(), cwd).join(&session_id);
        fs::create_dir_all(&summary_dir).expect("mkdir session dir");
        fs::write(
            summary_dir.join("summary.json"),
            r#"{"generated_title":"E2E Probe","title_is_manual":true,"session_summary":""}"#,
        )
        .expect("write summary.json");
        let registry = serde_json::json!([{
            "session_id": session_id,
            "pid": std::process::id(),
            "cwd": cwd,
            "opened_at": "2026-01-01T00:00:00Z"
        }]);
        fs::write(
            grok_home.path().join("active_sessions.json"),
            serde_json::to_vec(&registry).expect("registry json"),
        )
        .expect("write registry");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: "E2E Probe".to_owned(),
            client: CLIENT.to_owned(),
        })
        .expect("connect by generated_title from summary.json without live_meta title");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect by generated_title arms the live socket session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_disconnect_by_session_id() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("disconnect-id");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("bus connect by session id");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect arms before disconnect"
        );
        run(&BusCommand::Disconnect {
            name: session_id.clone(),
        })
        .expect("bus disconnect by session id");
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "disconnect by session id disarms that session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_ambiguous_name_error_lists_binary_per_match() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("amb-a");
        let id_b = unique_session_id("amb-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        first.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        second.set_binary_identity(OTHER_VERSION, OTHER_BUILT_AT);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run(&BusCommand::Connect {
            name: DUP_TITLE.to_owned(),
            client: CLIENT.to_owned(),
        })
        .expect_err("an ambiguous title errors and arms nothing");
        let text = err.to_string();
        assert!(
            text.contains(&id_a),
            "ambiguous error lists first match id, got {text}"
        );
        assert!(
            text.contains(&id_b),
            "ambiguous error lists second match id, got {text}"
        );
        assert!(
            text.contains(RUNNING_VERSION),
            "ambiguous error lists first match binary_version, got {text}"
        );
        assert!(
            text.contains(OTHER_VERSION),
            "ambiguous error lists second match binary_version, got {text}"
        );
        assert!(
            text.contains(RUNNING_BUILT_AT),
            "ambiguous error lists first match binary_built_at, got {text}"
        );
        assert!(
            text.contains(OTHER_BUILT_AT),
            "ambiguous error lists second match binary_built_at, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_a),
            "ambiguous title arms nothing on the first match"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "ambiguous title arms nothing on the second match"
        );
        drop(first);
        drop(second);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_requires_allow_act() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        write_bus_config(grok_home.path(), "[bus]\nallow_act = false\n");
        let session_id = unique_session_id("allow-act");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect_err("bus connect is refused when allow_act is false");
        let text = err.to_string();
        assert!(
            text.contains("allow_act") || text.contains("act_disabled"),
            "connect is refused when allow_act is false, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "refused connect arms nothing when allow_act is false"
        );
        write_bus_config(grok_home.path(), "");
        let err = run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect_err("bus connect is refused when allow_act is missing");
        let text = err.to_string();
        assert!(
            text.contains("allow_act") || text.contains("act_disabled"),
            "connect is refused when allow_act is missing, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "refused connect arms nothing when allow_act is missing"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_arms_and_records_client() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("record-client");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let (result, connect_out) = capture_stdout(|| {
            run(&BusCommand::Connect {
                name: session_id.clone(),
                client: CLIENT.to_owned(),
            })
        });
        result.expect("bus connect with --client");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "allow_act true connect arms that session"
        );
        let (sessions_result, sessions_out) = capture_stdout(|| run(&BusCommand::Sessions));
        sessions_result.expect("bus sessions");
        assert!(
            output_records_client(&connect_out, CLIENT)
                || output_records_client(&sessions_out, CLIENT),
            "connect records the client, connect stdout {connect_out:?}, sessions stdout {sessions_out:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_disconnect_always_allowed() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("disc-allow");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("bus connect before disconnect");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect arms before allow_act is turned off"
        );
        write_bus_config(grok_home.path(), "[bus]\nallow_act = false\n");
        run(&BusCommand::Disconnect {
            name: session_id.clone(),
        })
        .expect("disconnect is always allowed");
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "disconnect disarms even when allow_act is false"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_connect_without_client_flag_uses_GROK_BUS_CLIENT() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("env-client");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "connect", session_id.as_str()])
            .expect("missing --client falls back to GROK_BUS_CLIENT");
        let command = match parsed.command {
            Some(Command::Bus(BusArgs { command })) => command,
            other => panic!("expected bus connect, got {other:?}"),
        };
        let (name, client) = match command {
            BusCommand::Connect { name, client } => (name, client),
            other => panic!("expected Connect after parse without --client, got {other:?}"),
        };
        assert_eq!(
            client, ENV_CLIENT,
            "clap connect without --client reads GROK_BUS_CLIENT"
        );
        let (result, connect_out) = capture_stdout(|| {
            run(&BusCommand::Connect {
                name,
                client: client.clone(),
            })
        });
        result.expect("bus connect from GROK_BUS_CLIENT");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "env-client connect arms that session"
        );
        let (sessions_result, sessions_out) = capture_stdout(|| run(&BusCommand::Sessions));
        sessions_result.expect("bus sessions");
        assert!(
            output_records_client(&connect_out, ENV_CLIENT)
                || output_records_client(&sessions_out, ENV_CLIENT),
            "GROK_BUS_CLIENT is the recorded client, connect stdout {connect_out:?}, sessions stdout {sessions_out:?}"
        );
    }

    fn bus_command(parsed: PagerArgs) -> BusCommand {
        match parsed.command {
            Some(Command::Bus(BusArgs { command })) => command,
            other => panic!("expected bus command, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_type_without_client_flag_uses_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "type", "sess", "E2EBUSMARKER"])
            .expect("missing --client falls back to GROK_BUS_CLIENT");
        match bus_command(parsed) {
            BusCommand::Type {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["E2EBUSMARKER"]);
                assert_eq!(
                    client, ENV_CLIENT,
                    "clap type without --client reads GROK_BUS_CLIENT"
                );
            }
            other => panic!("expected Type after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_type_accepts_client_flag_after_text() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "type",
            "sess",
            "E2EBUSMARKER",
            "--client",
            "e2e",
        ])
        .expect("type with --client after text parses");
        match bus_command(parsed) {
            BusCommand::Type {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["E2EBUSMARKER"]);
                assert_eq!(
                    client, "e2e",
                    "--client after text is the flag, not typed text"
                );
            }
            other => panic!("expected Type with --client after text, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_matches_e2e_argv_without_client() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed =
            PagerArgs::try_parse_from(["grok-oss", "bus", "expect", "E2E Probe", "MOCKRESPONSE"])
                .expect("e2e bus expect argv parses without --client");
        match bus_command(parsed) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "E2E Probe");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(client, None, "e2e expect does not pass --client");
            }
            other => panic!("expected Expect matching e2e argv, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_expect_without_client_flag_uses_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "expect", "sess", "MOCKRESPONSE"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(
                    client.as_deref(),
                    Some(ENV_CLIENT),
                    "--client is optional when GROK_BUS_CLIENT is set"
                );
            }
            other => panic!("expected Expect after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_accepts_client_flag_after_text() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "expect",
            "sess",
            "MOCKRESPONSE",
            "--client",
            "e2e",
        ])
        .expect("expect with --client after text parses");
        match bus_command(parsed) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(
                    client.as_deref(),
                    Some("e2e"),
                    "--client after text is the flag, not a needle"
                );
            }
            other => panic!("expected Expect with --client after text, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_sends_length_prefixed_toon_on_the_live_session_socket() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("expect-socket");
        let listener = bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut got_expect = false;
            while start.elapsed() < Duration::from_secs(5) {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Connect { .. }) => {}
                    Some(AcceptedBus::Act(pending)) => {
                        let _ = pending.reply_error("not_armed");
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        let match_ok = pending.needles() == ["MOCKRESPONSE".to_owned()].as_slice();
                        if match_ok {
                            pending.reply_ok().expect("expect.ok");
                        } else {
                            pending.reply_error("expect_miss").expect("expect_miss");
                        }
                        got_expect = true;
                        break;
                    }
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got_expect
        });
        run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("connect before expect");
        let (result, out) = capture_stdout(|| {
            run(&BusCommand::Expect {
                session: session_id.clone(),
                text: vec!["MOCKRESPONSE".to_owned()],
                client: None,
            })
        });
        result.expect("bus expect after connect");
        assert!(
            out.contains("v: 1"),
            "expect success prints TOON, got {out:?}"
        );
        assert!(
            handle.join().expect("acceptor"),
            "live listener accepted length-prefixed expect after connect"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_key_scroll_touch_without_client_flag_use_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "key", "sess", "Tab"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Key {
                session,
                key,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(key, "Tab");
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Key after parse without --client, got {other:?}"),
        }
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "scroll", "sess", "-200"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Scroll {
                session,
                lines,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(lines, -200);
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Scroll after parse without --client, got {other:?}"),
        }
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "touch", "sess", "comment"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Touch {
                session,
                label,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(label, "comment");
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Touch after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_act_from_other_client_is_refused_with_not_armed() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("other-act");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run(&BusCommand::Connect {
            name: session_id.clone(),
            client: CLIENT.to_owned(),
        })
        .expect("bus connect arms client e2e");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "session A is armed for client X before the other client acts"
        );
        let err = run_act(&session_id, OTHER_CLIENT)
            .expect_err("an act whose client does not match the connected client is not_armed");
        let text = err.to_string();
        assert!(
            text.contains("not_armed"),
            "other-client act is not_armed, got {text}"
        );
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "a refused other-client act does not disarm the connected client"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_ambiguous_name_errors_and_arms_nothing() {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("amb-orig-a");
        let id_b = unique_session_id("amb-orig-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run(&BusCommand::Connect {
            name: DUP_TITLE.to_owned(),
            client: CLIENT.to_owned(),
        })
        .expect_err("a title that matches more than one session errors");
        let text = err.to_string();
        assert!(
            text.contains("ambiguous"),
            "ambiguous title is error: ambiguous, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_a),
            "ambiguous title arms nothing on the first match"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "ambiguous title arms nothing on the second match"
        );
        drop(first);
        drop(second);
    }
}
