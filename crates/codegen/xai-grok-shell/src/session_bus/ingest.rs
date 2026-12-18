//! Remote session-bus ingest: look-change events, outbox, ssh drain.
//!
//! Sending is on only when `[bus] ingest_host` and `ingest_command` are both
//! set after trim. Events are `plan_ready`, `pending_approval`, `idle`, and
//! `session_end`. Queued JSONL lives under `$GROK_HOME/bus-ingest/` (0600).
//! `maybe_flush_outbox` only wakes a dedicated drain thread. That thread owns
//! ssh, the file lock, and outbox retry. Unit tests inject a transport and
//! never spawn ssh.

use super::config::load_bus_config;
use super::listen::SessionLookState;
use super::look_contract::normalize_look_state;
use fs2::FileExt;
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::Arc;

/// Directory name under `$GROK_HOME`.
pub const INGEST_DIR: &str = "bus-ingest";

const MAX_ATTEMPTS: u32 = 8;
const BACKOFF_SECS: [u64; 7] = [1, 2, 4, 8, 16, 32, 60];
const EVENT_V: u32 = 1;

/// Inputs for a look-driven ingest decision.
#[derive(Debug, Clone, Copy)]
pub struct ConsiderLookChange<'a> {
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub session_title: Option<&'a str>,
    pub turn_id: Option<&'a str>,
    /// `AgentRole::Child` in the pager.
    pub is_child: bool,
    pub occupancy_path: Option<&'a Path>,
    pub previous: Option<&'a SessionLookState>,
    pub next: &'a SessionLookState,
    pub plan_path: Option<&'a str>,
}

/// Inputs for a `session_end` ingest event.
#[derive(Debug, Clone, Copy)]
pub struct EmitSessionEnd<'a> {
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub session_title: Option<&'a str>,
    pub turn_id: Option<&'a str>,
    pub is_child: bool,
    pub occupancy_path: Option<&'a Path>,
    pub state: &'a str,
    pub prev_state: &'a str,
    pub plan_path: Option<&'a str>,
    pub pending_approval: Option<&'a str>,
}

/// `$GROK_HOME/bus-ingest`.
#[must_use]
pub fn ingest_dir(grok_home: &Path) -> PathBuf {
    grok_home.join(INGEST_DIR)
}

/// ssh argv: `-o BatchMode=yes -o ConnectTimeout=5 HOST COMMAND`. No shell.
#[must_use]
pub fn ssh_argv(host: &str, command: &str) -> Vec<String> {
    vec![
        "ssh".to_owned(),
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "ConnectTimeout=5".to_owned(),
        host.to_owned(),
        command.to_owned(),
    ]
}

/// `{session_id}:{turn_id}:{event}` with an empty turn slot when never had a turn.
#[must_use]
pub fn dedupe_key(session_id: &str, turn_id: Option<&str>, event: &str) -> String {
    format!("{}:{}:{event}", session_id, turn_slot(turn_id))
}

/// True when any path component is `subagents` (`/subagents/` occupancy).
#[must_use]
pub fn occupancy_path_is_nested(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "subagents")
}

/// Skip `AgentRole::Child` and occupancy under `/subagents/`.
#[must_use]
pub fn should_skip_ingest(is_child: bool, occupancy_path: Option<&Path>) -> bool {
    is_child || occupancy_path.is_some_and(occupancy_path_is_nested)
}

/// Queue ingest events for a look change. Does not spawn ssh.
pub fn consider_look_change(req: ConsiderLookChange<'_>) {
    if !ingest_may_queue(
        req.grok_home,
        req.session_id,
        req.is_child,
        req.occupancy_path,
    ) {
        return;
    }
    let events = look_events(req.previous, req.next);
    if events.is_empty() {
        return;
    }
    let mut lines = Vec::with_capacity(events.len());
    let default = SessionLookState::default();
    let prev = req.previous.unwrap_or(&default);
    for event in events {
        lines.push(event_line(EventFields {
            session_id: req.session_id,
            session_title: req.session_title,
            event,
            state: &req.next.state,
            prev_state: &prev.state,
            turn_id: req.turn_id,
            plan_path: req.plan_path,
            pending_approval: req.next.pending_approval.as_deref(),
        }));
    }
    if let Err(err) = enqueue_lines(req.grok_home, &lines) {
        tracing::warn!(error = %err, "session bus ingest outbox write failed");
    }
}

/// Queue a `session_end` event. Does not spawn ssh.
pub fn emit_session_end(req: EmitSessionEnd<'_>) {
    if !ingest_may_queue(
        req.grok_home,
        req.session_id,
        req.is_child,
        req.occupancy_path,
    ) {
        return;
    }
    let line = event_line(EventFields {
        session_id: req.session_id,
        session_title: req.session_title,
        event: "session_end",
        state: req.state,
        prev_state: req.prev_state,
        turn_id: req.turn_id,
        plan_path: req.plan_path,
        pending_approval: req.pending_approval,
    });
    if let Err(err) = enqueue_lines(req.grok_home, &[line]) {
        tracing::warn!(error = %err, "session bus ingest outbox write failed");
    }
}

/// Wake the ingest drain thread. Returns immediately; ssh is not on this thread.
pub fn maybe_flush_outbox(grok_home: &Path) {
    kick_ingest_drain(grok_home);
}

fn kick_ingest_drain(grok_home: &Path) {
    if drain_sender().send(grok_home.to_path_buf()).is_err() {
        tracing::warn!("session bus ingest drain thread is gone");
    }
}

fn drain_sender() -> mpsc::Sender<PathBuf> {
    static TX: OnceLock<mpsc::Sender<PathBuf>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        if let Err(err) = thread::Builder::new()
            .name("session-bus-ingest".into())
            .spawn(move || drain_thread_main(rx))
        {
            tracing::warn!(error = %err, "session bus ingest drain thread failed to start");
        }
        tx
    })
    .clone()
}

fn drain_thread_main(rx: mpsc::Receiver<PathBuf>) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while let Ok(more) = rx.try_recv() {
            if !batch.contains(&more) {
                batch.push(more);
            }
        }
        for home in batch {
            run_production_flush(&home);
        }
    }
}

fn run_production_flush(grok_home: &Path) {
    #[cfg(test)]
    {
        let installed = test_drain_transport()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(t) = installed {
            flush_with(grok_home, t.as_ref());
            return;
        }
        panic!("session bus ingest unit tests must not spawn ssh");
    }
    #[cfg(not(test))]
    {
        flush_with(grok_home, &SshTransport);
    }
}

#[cfg(test)]
fn test_drain_transport() -> &'static Mutex<Option<Arc<dyn IngestTransport>>> {
    static CELL: OnceLock<Mutex<Option<Arc<dyn IngestTransport>>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

#[cfg(test)]
fn install_test_drain_transport(t: Arc<dyn IngestTransport>) -> TestDrainTransportGuard {
    *test_drain_transport()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(t);
    TestDrainTransportGuard
}

#[cfg(test)]
struct TestDrainTransportGuard;

#[cfg(test)]
impl Drop for TestDrainTransportGuard {
    fn drop(&mut self) {
        *test_drain_transport()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

trait IngestTransport: Send + Sync {
    fn send_batch(&self, host: &str, command: &str, lines: &[String]) -> SendOutcome;
}

struct SendOutcome {
    exit_code: i32,
    stdout: String,
}

#[cfg_attr(test, allow(dead_code))]
struct SshTransport;

impl IngestTransport for SshTransport {
    #[cfg(test)]
    fn send_batch(&self, host: &str, command: &str, lines: &[String]) -> SendOutcome {
        let _ = (self, host, command, lines);
        panic!("session bus ingest unit tests must not spawn ssh");
    }

    #[cfg(not(test))]
    fn send_batch(&self, host: &str, command: &str, lines: &[String]) -> SendOutcome {
        ssh_send_batch(host, command, lines)
    }
}

#[cfg(not(test))]
fn ssh_send_batch(host: &str, command: &str, lines: &[String]) -> SendOutcome {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let argv = ssh_argv(host, command);
    let Some((program, args)) = argv.split_first() else {
        return SendOutcome {
            exit_code: 1,
            stdout: String::new(),
        };
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // spawn_std is detach + spawn + enroll_std. Raw Command::spawn is clippy-disallowed.
    let (mut child, _process_group) = match xai_tty_utils::global_process_scope().spawn_std(cmd) {
        Ok(pair) => pair,
        Err(_) => {
            return SendOutcome {
                exit_code: 1,
                stdout: String::new(),
            };
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        for line in lines {
            let _ = stdin.write_all(line.as_bytes());
            if !line.ends_with('\n') {
                let _ = stdin.write_all(b"\n");
            }
        }
    }
    match child.wait_with_output() {
        Ok(out) => SendOutcome {
            exit_code: out.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        },
        Err(_) => SendOutcome {
            exit_code: 1,
            stdout: String::new(),
        },
    }
}

fn ingest_may_queue(
    grok_home: &Path,
    session_id: &str,
    is_child: bool,
    occupancy_path: Option<&Path>,
) -> bool {
    if should_skip_ingest(is_child, occupancy_path) {
        return false;
    }
    if session_id.trim().is_empty() {
        return false;
    }
    load_bus_config(grok_home).ingest_sending_is_on()
}

fn look_events(previous: Option<&SessionLookState>, next: &SessionLookState) -> Vec<&'static str> {
    let default = SessionLookState::default();
    let prev = previous.unwrap_or(&default);
    let mut events = Vec::new();
    let prev_state = normalize_look_state(&prev.state);
    let next_state = normalize_look_state(&next.state);
    if next_state == "plan_ready" && prev_state != "plan_ready" {
        events.push("plan_ready");
    }
    if pending_item(next).is_some() && pending_item(next) != pending_item(prev) {
        events.push("pending_approval");
    }
    if is_quiet_idle(next) && !is_quiet_idle(prev) {
        events.push("idle");
    }
    events
}

fn is_quiet_idle(look: &SessionLookState) -> bool {
    normalize_look_state(&look.state) == "idle"
        && look.descendants.is_empty()
        && look.bg_commands.is_empty()
}

fn pending_item(look: &SessionLookState) -> Option<&str> {
    look.pending_approval
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn turn_slot(turn_id: Option<&str>) -> &str {
    turn_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
}

fn json_opt_str(value: Option<&str>) -> Value {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Value::String(s.to_owned()),
        None => Value::Null,
    }
}

fn json_turn_id(turn_id: Option<&str>) -> Value {
    json_opt_str(turn_id)
}

fn rfc3339_now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

struct EventFields<'a> {
    session_id: &'a str,
    session_title: Option<&'a str>,
    event: &'a str,
    state: &'a str,
    prev_state: &'a str,
    turn_id: Option<&'a str>,
    plan_path: Option<&'a str>,
    pending_approval: Option<&'a str>,
}

fn event_line(fields: EventFields<'_>) -> String {
    let mut obj = Map::new();
    obj.insert("v".into(), Value::from(EVENT_V));
    obj.insert(
        "session_id".into(),
        Value::String(fields.session_id.to_owned()),
    );
    obj.insert("session_title".into(), json_opt_str(fields.session_title));
    obj.insert("event".into(), Value::String(fields.event.to_owned()));
    obj.insert("state".into(), json_opt_str(Some(fields.state)));
    obj.insert("prev_state".into(), json_opt_str(Some(fields.prev_state)));
    obj.insert("turn_id".into(), json_turn_id(fields.turn_id));
    obj.insert("plan_path".into(), json_opt_str(fields.plan_path));
    obj.insert(
        "pending_approval".into(),
        json_opt_str(fields.pending_approval),
    );
    obj.insert("ts".into(), Value::String(rfc3339_now()));
    obj.insert(
        "dedupe_key".into(),
        Value::String(dedupe_key(fields.session_id, fields.turn_id, fields.event)),
    );
    Value::Object(obj).to_string()
}

fn dedupe_key_from_line(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    if let Some(key) = value.get("dedupe_key").and_then(Value::as_str) {
        if !key.is_empty() {
            return Some(key.to_owned());
        }
    }
    let session_id = value.get("session_id")?.as_str()?;
    let event = value.get("event")?.as_str()?;
    let turn = value.get("turn_id").and_then(Value::as_str);
    Some(dedupe_key(session_id, turn, event))
}

fn outbox_path(grok_home: &Path) -> PathBuf {
    ingest_dir(grok_home).join("outbox.jsonl")
}

fn lock_file_path(grok_home: &Path) -> PathBuf {
    ingest_dir(grok_home).join("lock")
}

fn chmod_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

struct OutboxLock {
    file: File,
}

impl Drop for OutboxLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn open_lock(grok_home: &Path) -> io::Result<File> {
    let dir = ingest_dir(grok_home);
    fs::create_dir_all(&dir)?;
    chmod_mode(&dir, 0o700);
    let path = lock_file_path(grok_home);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    chmod_mode(&path, 0o600);
    Ok(file)
}

fn lock_exclusive(grok_home: &Path) -> io::Result<OutboxLock> {
    let file = open_lock(grok_home)?;
    file.lock_exclusive()?;
    Ok(OutboxLock { file })
}

fn try_lock_outbox(grok_home: &Path) -> io::Result<Option<OutboxLock>> {
    let file = open_lock(grok_home)?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(Some(OutboxLock { file })),
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_outbox(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn write_outbox(path: &Path, lines: &[String]) -> io::Result<()> {
    let mut data = String::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        data.push_str(line);
        if !line.ends_with('\n') {
            data.push('\n');
        }
    }
    fs::write(path, data)?;
    chmod_mode(path, 0o600);
    Ok(())
}

fn enqueue_lines(grok_home: &Path, lines: &[String]) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let _guard = lock_exclusive(grok_home)?;
    let path = outbox_path(grok_home);
    let mut existing = read_outbox(&path);
    existing.extend(lines.iter().cloned());
    write_outbox(&path, &existing)
}

struct RetryState {
    attempts: u32,
    next_ms: u64,
}

fn retry_store() -> &'static Mutex<HashMap<PathBuf, HashMap<String, RetryState>>> {
    static STORE: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, RetryState>>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> u64 {
    let forced = TEST_NOW_MS.with(Cell::get);
    if forced != 0 {
        return forced;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

thread_local! {
    /// Nonzero overrides the clock for backoff tests. Zero means wall clock.
    static TEST_NOW_MS: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static FLUSH_ON_THIS_THREAD: Cell<bool> = const { Cell::new(false) };
}

fn flush_with(grok_home: &Path, transport: &dyn IngestTransport) {
    #[cfg(test)]
    FLUSH_ON_THIS_THREAD.with(|c| c.set(true));
    let cfg = load_bus_config(grok_home);
    let Some((host, command)) = cfg.ingest_host_and_command() else {
        return;
    };
    let host = host.to_owned();
    let command = command.to_owned();
    if !ingest_dir(grok_home).is_dir() {
        return;
    }
    let now = now_ms();
    let due = {
        let Ok(Some(_guard)) = try_lock_outbox(grok_home) else {
            return;
        };
        let path = outbox_path(grok_home);
        let lines = read_outbox(&path);
        if lines.is_empty() {
            return;
        }
        let mut due = Vec::new();
        {
            let mut store = retry_store()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let retries = store.entry(grok_home.to_path_buf()).or_default();
            for line in lines {
                let key = dedupe_key_from_line(&line).unwrap_or_default();
                match retries.get(&key) {
                    Some(retry) if retry.attempts >= MAX_ATTEMPTS || now < retry.next_ms => {}
                    _ => due.push(line),
                }
            }
        }
        due
    };
    if due.is_empty() {
        return;
    }
    let outcome = transport.send_batch(&host, &command, &due);
    rewrite_outbox_after_send(grok_home, &due, now, outcome);
}

fn rewrite_outbox_after_send(grok_home: &Path, due: &[String], now: u64, outcome: SendOutcome) {
    let Ok(Some(_guard)) = try_lock_outbox(grok_home) else {
        return;
    };
    let path = outbox_path(grok_home);
    let current = read_outbox(&path);
    let due_keys: HashSet<String> = due
        .iter()
        .filter_map(|line| dedupe_key_from_line(line))
        .collect();
    let mut keep = Vec::new();
    if outcome.exit_code != 0 {
        keep = current;
        for line in due {
            if let Some(key) = dedupe_key_from_line(line) {
                mark_failure(grok_home, &key, now);
            }
        }
    } else {
        let dropped = classify_dropped(&outcome.stdout, due);
        for line in current {
            match dedupe_key_from_line(&line) {
                Some(key) if due_keys.contains(&key) && dropped.contains(&key) => {
                    clear_retry(grok_home, &key);
                }
                Some(key) if due_keys.contains(&key) => {
                    keep.push(line);
                    mark_failure(grok_home, &key, now);
                }
                _ => keep.push(line),
            }
        }
    }
    if let Err(err) = write_outbox(&path, &keep) {
        tracing::warn!(error = %err, "session bus ingest outbox rewrite failed");
    }
}

fn classify_dropped(stdout: &str, due: &[String]) -> HashSet<String> {
    let keys: Vec<String> = due
        .iter()
        .filter_map(|line| dedupe_key_from_line(line))
        .collect();
    let mut dropped = HashSet::new();
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((tag, rest)) = split_first(line) else {
            continue;
        };
        match tag {
            "ok" | "dup" => {
                if keys.iter().any(|k| k == rest) {
                    dropped.insert(rest.to_owned());
                }
            }
            "err" => {
                tracing::warn!(reason = %rest, "session bus ingest err");
                if let Some(key) = match_err_key(rest, &keys) {
                    dropped.insert(key);
                }
            }
            _ => {}
        }
    }
    dropped
}

fn split_first(line: &str) -> Option<(&str, &str)> {
    let (tag, rest) = line.split_once(char::is_whitespace)?;
    Some((tag, rest.trim()))
}

fn match_err_key(rest: &str, keys: &[String]) -> Option<String> {
    for key in keys {
        if rest == key || rest.starts_with(&format!("{key} ")) {
            return Some(key.clone());
        }
    }
    if keys.len() == 1 {
        keys.first().cloned()
    } else {
        None
    }
}

fn mark_failure(grok_home: &Path, key: &str, now: u64) {
    if key.is_empty() {
        return;
    }
    let mut store = retry_store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let retries = store.entry(grok_home.to_path_buf()).or_default();
    let retry = retries.entry(key.to_owned()).or_insert(RetryState {
        attempts: 0,
        next_ms: 0,
    });
    retry.attempts = retry.attempts.saturating_add(1);
    if retry.attempts >= MAX_ATTEMPTS {
        retry.next_ms = u64::MAX;
        return;
    }
    let idx = (retry.attempts - 1) as usize;
    let secs = BACKOFF_SECS.get(idx).copied().unwrap_or(60);
    retry.next_ms = now.saturating_add(secs.saturating_mul(1000));
}

fn clear_retry(grok_home: &Path, key: &str) {
    let mut store = retry_store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(retries) = store.get_mut(grok_home) {
        retries.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::super::look_contract::{BgCommandRow, DescendantRow};
    use super::*;
    use std::sync::Mutex;
    use tempfile::TempDir;

    struct RecordedCall {
        host: String,
        command: String,
        lines: Vec<String>,
    }

    enum ReplyMode {
        OkEach,
        Fixed { exit: i32, stdout: String },
    }

    struct ScriptedTransport {
        inner: Mutex<ScriptInner>,
    }

    struct ScriptInner {
        mode: ReplyMode,
        calls: Vec<RecordedCall>,
    }

    impl ScriptedTransport {
        fn ok() -> Self {
            Self {
                inner: Mutex::new(ScriptInner {
                    mode: ReplyMode::OkEach,
                    calls: Vec::new(),
                }),
            }
        }

        fn fail() -> Self {
            Self::fixed(1, "")
        }

        fn fixed(exit: i32, stdout: impl Into<String>) -> Self {
            Self {
                inner: Mutex::new(ScriptInner {
                    mode: ReplyMode::Fixed {
                        exit,
                        stdout: stdout.into(),
                    },
                    calls: Vec::new(),
                }),
            }
        }

        fn call_count(&self) -> usize {
            self.inner.lock().expect("transport").calls.len()
        }

        fn lines(&self) -> Vec<String> {
            self.inner
                .lock()
                .expect("transport")
                .calls
                .iter()
                .flat_map(|c| c.lines.clone())
                .collect()
        }

        fn hosts_and_commands(&self) -> Vec<(String, String)> {
            self.inner
                .lock()
                .expect("transport")
                .calls
                .iter()
                .map(|c| (c.host.clone(), c.command.clone()))
                .collect()
        }
    }

    impl IngestTransport for ScriptedTransport {
        fn send_batch(&self, host: &str, command: &str, lines: &[String]) -> SendOutcome {
            let mut inner = self.inner.lock().expect("transport");
            inner.calls.push(RecordedCall {
                host: host.to_owned(),
                command: command.to_owned(),
                lines: lines.to_vec(),
            });
            match &inner.mode {
                ReplyMode::OkEach => {
                    let stdout = ok_stdout(lines);
                    SendOutcome {
                        exit_code: 0,
                        stdout,
                    }
                }
                ReplyMode::Fixed { exit, stdout } => SendOutcome {
                    exit_code: *exit,
                    stdout: stdout.clone(),
                },
            }
        }
    }

    fn ok_stdout(lines: &[String]) -> String {
        let mut out = String::new();
        for line in lines {
            if let Some(key) = dedupe_key_from_line(line) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str("ok ");
                out.push_str(&key);
            }
        }
        out
    }

    struct Harness {
        home: TempDir,
        transport: ScriptedTransport,
    }

    impl Harness {
        fn sending_on() -> Self {
            Self::with_bus(
                "[bus]\ningest_host = \"example-host\"\ningest_command = \"example-ingest-command\"\n",
            )
        }

        fn with_bus(body: &str) -> Self {
            let home = TempDir::new().expect("temp GROK_HOME");
            fs::write(home.path().join("config.toml"), body).expect("write config.toml");
            Self {
                home,
                transport: ScriptedTransport::ok(),
            }
        }

        fn consider(
            &self,
            previous: Option<&SessionLookState>,
            next: &SessionLookState,
            is_child: bool,
            occupancy_path: Option<&Path>,
        ) {
            self.consider_with_turn(previous, next, Some("turn-1"), is_child, occupancy_path);
        }

        fn consider_with_turn(
            &self,
            previous: Option<&SessionLookState>,
            next: &SessionLookState,
            turn_id: Option<&str>,
            is_child: bool,
            occupancy_path: Option<&Path>,
        ) {
            self.consider_fields(
                previous,
                next,
                turn_id,
                is_child,
                occupancy_path,
                None,
                None,
            );
        }

        fn consider_fields(
            &self,
            previous: Option<&SessionLookState>,
            next: &SessionLookState,
            turn_id: Option<&str>,
            is_child: bool,
            occupancy_path: Option<&Path>,
            session_title: Option<&str>,
            plan_path: Option<&str>,
        ) {
            consider_look_change(ConsiderLookChange {
                grok_home: self.home.path(),
                session_id: "sess-a",
                session_title,
                turn_id,
                is_child,
                occupancy_path,
                previous,
                next,
                plan_path,
            });
        }

        fn emit_end(&self, is_child: bool, occupancy_path: Option<&Path>) {
            emit_session_end(EmitSessionEnd {
                grok_home: self.home.path(),
                session_id: "sess-a",
                session_title: None,
                turn_id: Some("turn-1"),
                is_child,
                occupancy_path,
                state: "",
                prev_state: "",
                plan_path: None,
                pending_approval: None,
            });
        }

        fn flush(&self) {
            flush_with(self.home.path(), &self.transport);
        }

        fn outbox_exists(&self) -> bool {
            outbox_path(self.home.path()).exists()
        }

        fn outbox_lines(&self) -> Vec<String> {
            read_outbox(&outbox_path(self.home.path()))
        }
    }

    fn look(state: &str) -> SessionLookState {
        SessionLookState {
            state: state.into(),
            ..SessionLookState::default()
        }
    }

    fn thinking_to_plan() -> (SessionLookState, SessionLookState) {
        let mut ready = look("plan_ready");
        ready.plan = Some("ship ingest".into());
        (look("thinking"), ready)
    }

    struct NowGuard;

    impl Drop for NowGuard {
        fn drop(&mut self) {
            TEST_NOW_MS.with(|c| c.set(0));
        }
    }

    fn set_now_ms(ms: u64) -> NowGuard {
        TEST_NOW_MS.with(|c| c.set(ms));
        NowGuard
    }

    #[test]
    fn ingest_child_view_and_nested_occupancy_do_not_send() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, true, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "AgentRole::Child must not ingest"
        );
        assert!(!h.outbox_exists(), "child skip must not queue an outbox");

        let nested = PathBuf::from("/tmp/sessions/parent/subagents/child/nested_occupancy.json");
        h.consider(Some(&prev), &next, false, Some(&nested));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "occupancy path containing /subagents/ must not ingest"
        );
        assert!(
            h.outbox_lines().is_empty(),
            "nested occupancy skip must not queue"
        );

        let root = PathBuf::from("/tmp/sessions/parent/nested_occupancy.json");
        h.consider(Some(&prev), &next, false, Some(&root));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "root occupancy path must still ingest"
        );
    }

    #[test]
    fn ingest_idle_does_not_fire_while_children_run() {
        let h = Harness::sending_on();
        let prev = look("thinking");
        let mut next = look("idle");
        next.descendants.push(DescendantRow {
            id: "child-1".into(),
            layer: "L2".into(),
            parent: "sess-a".into(),
            state: "thinking".into(),
            ..DescendantRow::default()
        });
        h.consider(Some(&prev), &next, false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "idle must not fire while descendants run"
        );

        let mut bg = look("idle");
        bg.bg_commands.push(BgCommandRow {
            owner: "sess-a".into(),
            command: "sleep 9".into(),
            elapsed_secs: 1,
        });
        h.consider(Some(&prev), &bg, false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "idle must not fire while background commands run"
        );
    }

    #[test]
    fn ingest_repeated_equal_look_sends_nothing() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "first plan_ready must send");
        h.consider(Some(&next), &next, false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "repeated equal looks must send nothing"
        );
    }

    #[test]
    fn ingest_outbox_retry_backoff_and_file_lock() {
        let mut h = Harness::sending_on();
        h.transport = ScriptedTransport::fail();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(outbox_path(h.home.path()))
                .expect("outbox metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "outbox file must be 0600");
        }

        // Lock file, not a journal rewrite. Same as open_lock: keep existing bytes.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_file_path(h.home.path()))
            .expect("open ingest lock");
        lock.lock_exclusive().expect("hold ingest lock");
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "flush must not send while the file lock is held"
        );
        drop(lock);

        let _now = set_now_ms(1);
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "first failed send");
        for i in 1..8 {
            TEST_NOW_MS.with(|c| c.set(1 + i * 60_000));
            h.flush();
        }
        assert_eq!(h.transport.call_count(), 8, "eight attempts then stop");
        TEST_NOW_MS.with(|c| c.set(1 + 8 * 60_000));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            8,
            "after eight attempts leave the event on disk"
        );
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "failed event stays in the outbox"
        );

        h.flush();
        {
            let store = retry_store()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = dedupe_key("sess-a", Some("turn-1"), "plan_ready");
            let retry = store
                .get(h.home.path())
                .and_then(|m| m.get(&key))
                .expect("retry state");
            assert_eq!(retry.attempts, 8);
        }
        assert_eq!(BACKOFF_SECS, [1, 2, 4, 8, 16, 32, 60]);
    }

    #[test]
    fn ingest_reply_ok_dup_err_missing_and_nonzero_exit() {
        let (prev, next) = thinking_to_plan();
        let key = dedupe_key("sess-a", Some("turn-1"), "plan_ready");

        let h = Harness::sending_on();
        h.consider(Some(&prev), &next, false, None);
        {
            *h.transport.inner.lock().expect("transport") = ScriptInner {
                mode: ReplyMode::Fixed {
                    exit: 0,
                    stdout: format!("ok {key}"),
                },
                calls: Vec::new(),
            };
        }
        h.flush();
        assert!(h.outbox_lines().is_empty(), "ok must drop the event");

        let h = Harness::sending_on();
        h.consider(Some(&prev), &next, false, None);
        {
            *h.transport.inner.lock().expect("transport") = ScriptInner {
                mode: ReplyMode::Fixed {
                    exit: 0,
                    stdout: format!("dup {key}"),
                },
                calls: Vec::new(),
            };
        }
        h.flush();
        assert!(h.outbox_lines().is_empty(), "dup must drop the event");

        let h = Harness::sending_on();
        h.consider(Some(&prev), &next, false, None);
        {
            *h.transport.inner.lock().expect("transport") = ScriptInner {
                mode: ReplyMode::Fixed {
                    exit: 0,
                    stdout: "err bad_payload".into(),
                },
                calls: Vec::new(),
            };
        }
        h.flush();
        assert!(h.outbox_lines().is_empty(), "err must drop and never retry");
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "err must not retry");

        let h = Harness::sending_on();
        h.consider(Some(&prev), &next, false, None);
        {
            *h.transport.inner.lock().expect("transport") = ScriptInner {
                mode: ReplyMode::Fixed {
                    exit: 0,
                    stdout: String::new(),
                },
                calls: Vec::new(),
            };
        }
        h.flush();
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "missing reply on ssh 0 must keep the event"
        );

        let h = Harness::sending_on();
        h.consider(Some(&prev), &next, false, None);
        {
            *h.transport.inner.lock().expect("transport") = ScriptInner {
                mode: ReplyMode::Fixed {
                    exit: 1,
                    stdout: format!("ok {key}"),
                },
                calls: Vec::new(),
            };
        }
        h.flush();
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "nonzero exit must keep the event even if stdout says ok"
        );
    }

    #[test]
    fn ingest_missing_host_or_command_does_not_send() {
        let (prev, next) = thinking_to_plan();
        for body in [
            "",
            "[bus]\nallow_act = true\n",
            "[bus]\ningest_host = \"example-host\"\n",
            "[bus]\ningest_command = \"example-ingest-command\"\n",
            "[bus]\ningest_host = \"  \"\ningest_command = \"example-ingest-command\"\n",
            "[bus]\ningest_host = \"example-host\"\ningest_command = \"  \"\n",
        ] {
            let h = Harness::with_bus(body);
            h.consider(Some(&prev), &next, false, None);
            h.flush();
            assert_eq!(
                h.transport.call_count(),
                0,
                "missing host or command must not send; config {body:?}"
            );
            assert!(
                h.outbox_lines().is_empty(),
                "sending off must not queue; config {body:?}"
            );
        }
    }

    #[test]
    fn ingest_ssh_argv_is_batchmode_connecttimeout_host_command() {
        assert_eq!(
            ssh_argv("example-host", "example-ingest-command"),
            vec![
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                "example-host",
                "example-ingest-command",
            ]
        );
    }

    fn assert_plan_json_keys(value: &Value) {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("ingest object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "dedupe_key",
                "event",
                "pending_approval",
                "plan_path",
                "prev_state",
                "session_id",
                "session_title",
                "state",
                "ts",
                "turn_id",
                "v",
            ],
            "plan JSON must be v/session_id/session_title/event/state/prev_state/turn_id/plan_path/pending_approval/ts/dedupe_key, not type/summary"
        );
        assert!(value.get("type").is_none());
        assert!(value.get("summary").is_none());
    }

    fn assert_utc_iso8601(ts: &str) {
        let b = ts.as_bytes();
        assert_eq!(b.len(), 20, "ts must be UTC ISO 8601, got {ts}");
        let digits = |range: std::ops::Range<usize>| {
            b.get(range)
                .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
        };
        assert!(
            b.get(4) == Some(&b'-')
                && b.get(7) == Some(&b'-')
                && b.get(10) == Some(&b'T')
                && b.get(13) == Some(&b':')
                && b.get(16) == Some(&b':')
                && b.get(19) == Some(&b'Z')
                && digits(0..4)
                && digits(5..7)
                && digits(8..10)
                && digits(11..13)
                && digits(14..16)
                && digits(17..19),
            "ts must be UTC ISO 8601, got {ts}"
        );
    }

    fn ingest_json_line(lines: &[String], index: usize) -> Value {
        let line = lines
            .get(index)
            .unwrap_or_else(|| panic!("expected ingest line at {index}"));
        serde_json::from_str(line).expect("ingest json")
    }

    fn ingest_value_for_event(lines: &[String], event: &str) -> Value {
        lines
            .iter()
            .rev()
            .find_map(|line| {
                let value: Value = serde_json::from_str(line).ok()?;
                (value.get("event").and_then(Value::as_str) == Some(event)).then_some(value)
            })
            .unwrap_or_else(|| panic!("missing {event} json"))
    }

    #[test]
    fn ingest_json_fields_and_dedupe_key() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider_fields(
            Some(&prev),
            &next,
            Some("turn-1"),
            false,
            None,
            Some("example-title"),
            Some("/tmp/example-plan.md"),
        );
        h.flush();
        let value = ingest_value_for_event(&h.transport.lines(), "plan_ready");
        assert_plan_json_keys(&value);
        assert_eq!(value.get("v").and_then(Value::as_u64), Some(1));
        assert_eq!(
            value.get("event").and_then(Value::as_str),
            Some("plan_ready")
        );
        assert_utc_iso8601(value.get("ts").and_then(Value::as_str).expect("ts"));
        assert_eq!(
            value.get("session_id").and_then(Value::as_str),
            Some("sess-a")
        );
        assert_eq!(
            value.get("session_title").and_then(Value::as_str),
            Some("example-title")
        );
        assert_eq!(
            value.get("state").and_then(Value::as_str),
            Some("plan_ready")
        );
        assert_eq!(
            value.get("prev_state").and_then(Value::as_str),
            Some("thinking")
        );
        assert_eq!(value.get("turn_id").and_then(Value::as_str), Some("turn-1"));
        assert_eq!(
            value.get("plan_path").and_then(Value::as_str),
            Some("/tmp/example-plan.md")
        );
        assert_eq!(value.get("pending_approval"), Some(&Value::Null));
        assert_eq!(
            value.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:turn-1:plan_ready")
        );
        assert_eq!(
            dedupe_key("sess-a", Some("turn-1"), "plan_ready"),
            "sess-a:turn-1:plan_ready"
        );
        assert_eq!(
            dedupe_key("sess-a", None, "idle"),
            "sess-a::idle",
            "empty turn slot when never had a turn"
        );
        let pair = h.transport.hosts_and_commands();
        assert_eq!(
            pair.first()
                .cloned()
                .expect("expected one host/command pair"),
            ("example-host".into(), "example-ingest-command".into())
        );

        h.consider_fields(
            Some(&look("thinking")),
            &look("idle"),
            Some("turn-1"),
            false,
            None,
            Some("example-title"),
            Some("/tmp/example-plan.md"),
        );
        h.flush();
        let idle = ingest_value_for_event(&h.transport.lines(), "idle");
        assert_plan_json_keys(&idle);
        assert_eq!(idle.get("event").and_then(Value::as_str), Some("idle"));
        assert_eq!(idle.get("state").and_then(Value::as_str), Some("idle"));
        assert_eq!(
            idle.get("prev_state").and_then(Value::as_str),
            Some("thinking")
        );
        assert_eq!(
            idle.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:turn-1:idle")
        );

        let mut pending = look("idle");
        pending.pending_approval = Some("tool-a".into());
        h.consider_fields(
            Some(&look("idle")),
            &pending,
            Some("turn-1"),
            false,
            None,
            Some("example-title"),
            Some("/tmp/example-plan.md"),
        );
        h.flush();
        let pending_value = ingest_value_for_event(&h.transport.lines(), "pending_approval");
        assert_plan_json_keys(&pending_value);
        assert_eq!(
            pending_value.get("event").and_then(Value::as_str),
            Some("pending_approval")
        );
        assert_eq!(
            pending_value
                .get("pending_approval")
                .and_then(Value::as_str),
            Some("tool-a")
        );
        assert_eq!(
            pending_value.get("state").and_then(Value::as_str),
            Some("idle")
        );
        assert_eq!(
            pending_value.get("prev_state").and_then(Value::as_str),
            Some("idle")
        );
        assert_eq!(
            pending_value.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:turn-1:pending_approval")
        );

        emit_session_end(EmitSessionEnd {
            grok_home: h.home.path(),
            session_id: "sess-a",
            session_title: Some("example-title"),
            turn_id: Some("turn-1"),
            is_child: false,
            occupancy_path: None,
            state: "idle",
            prev_state: "plan_ready",
            plan_path: Some("/tmp/example-plan.md"),
            pending_approval: Some("tool-a"),
        });
        h.flush();
        let end = ingest_value_for_event(&h.transport.lines(), "session_end");
        assert_plan_json_keys(&end);
        assert_eq!(
            end.get("event").and_then(Value::as_str),
            Some("session_end")
        );
        assert_eq!(
            end.get("session_title").and_then(Value::as_str),
            Some("example-title")
        );
        assert_eq!(end.get("state").and_then(Value::as_str), Some("idle"));
        assert_eq!(
            end.get("prev_state").and_then(Value::as_str),
            Some("plan_ready")
        );
        assert_eq!(
            end.get("plan_path").and_then(Value::as_str),
            Some("/tmp/example-plan.md")
        );
        assert_eq!(
            end.get("pending_approval").and_then(Value::as_str),
            Some("tool-a")
        );
        assert_eq!(
            end.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:turn-1:session_end")
        );
        assert_utc_iso8601(end.get("ts").and_then(Value::as_str).expect("end ts"));
    }

    #[test]
    fn ingest_plan_ready_when_state_becomes_plan_ready() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1);
        let value = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(value["event"], "plan_ready");
    }

    #[test]
    fn ingest_pending_approval_when_empty_becomes_set_or_item_changes() {
        let h = Harness::sending_on();
        let prev = look("idle");
        let mut next = look("idle");
        next.pending_approval = Some("tool-a".into());
        h.consider(Some(&prev), &next, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "empty to set must send");
        let value = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(value["event"], "pending_approval");
        assert_eq!(value["pending_approval"], "tool-a");

        let mut changed = look("idle");
        changed.pending_approval = Some("tool-b".into());
        h.consider(Some(&next), &changed, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 2, "item change must send");
        let changed_value = ingest_json_line(&h.transport.lines(), 1);
        assert_eq!(changed_value["event"], "pending_approval");
        assert_eq!(changed_value["pending_approval"], "tool-b");

        h.consider(Some(&changed), &changed, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 2, "same item must not send");

        let cleared = look("idle");
        h.consider(Some(&changed), &cleared, false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            2,
            "pending clearing must not send"
        );
    }

    #[test]
    fn ingest_idle_when_state_becomes_idle() {
        let h = Harness::sending_on();
        let prev = look("thinking");
        let next = look("idle");
        h.consider(Some(&prev), &next, false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1);
        let value = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(value["event"], "idle");
    }

    #[test]
    fn ingest_session_end_on_unregister_and_normal_exit() {
        let h = Harness::sending_on();
        h.emit_end(false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "UnregisterActiveSession must emit session_end"
        );
        let unregister = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(unregister["event"], "session_end");

        h.emit_end(false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            2,
            "normal grok-oss exit must emit session_end"
        );
        let lines = h.transport.lines();
        let normal = ingest_json_line(&lines, 1);
        assert_eq!(normal["event"], "session_end");

        h.emit_end(true, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 2, "child session_end must skip");
    }

    #[test]
    fn ingest_turn_id_is_current_prompt_id() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        let current_prompt_id = "prompt-current";
        h.consider_with_turn(Some(&prev), &next, Some(current_prompt_id), false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1);
        let value = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(
            value.get("turn_id").and_then(Value::as_str),
            Some(current_prompt_id),
            "in-flight ingest turn_id is current_prompt_id"
        );
        assert_eq!(
            dedupe_key("sess-a", Some(current_prompt_id), "plan_ready"),
            "sess-a:prompt-current:plan_ready"
        );
    }

    #[test]
    fn ingest_idle_after_turn_end_uses_last_prompt_id() {
        let h = Harness::sending_on();
        let prev = look("thinking");
        let next = look("idle");
        let last_prompt_id = "prompt-last";
        h.consider_with_turn(Some(&prev), &next, Some(last_prompt_id), false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1);
        let value = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(value.get("event").and_then(Value::as_str), Some("idle"));
        assert_eq!(
            value.get("turn_id").and_then(Value::as_str),
            Some(last_prompt_id),
            "idle after turn end uses last_prompt_id, not an empty current_prompt_id"
        );
        assert_eq!(
            dedupe_key("sess-a", Some(last_prompt_id), "idle"),
            "sess-a:prompt-last:idle"
        );
    }

    #[test]
    fn ingest_flush_does_not_block_caller_thread() {
        use std::cell::Cell;
        use std::sync::{Arc, Condvar, Mutex};
        use std::thread;
        use std::time::{Duration, Instant};

        struct SlowTransport {
            delay: Duration,
            started: Mutex<bool>,
            started_cv: Condvar,
            finished: Mutex<bool>,
            finished_cv: Condvar,
            ran_on: Mutex<Option<thread::ThreadId>>,
        }

        impl IngestTransport for SlowTransport {
            fn send_batch(&self, _host: &str, _command: &str, lines: &[String]) -> SendOutcome {
                *self
                    .ran_on
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(thread::current().id());
                {
                    let mut started = self
                        .started
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *started = true;
                    self.started_cv.notify_one();
                }
                thread::sleep(self.delay);
                {
                    let mut finished = self
                        .finished
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *finished = true;
                    self.finished_cv.notify_one();
                }
                SendOutcome {
                    exit_code: 0,
                    stdout: ok_stdout(lines),
                }
            }
        }

        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        let delay = Duration::from_millis(400);
        let transport = Arc::new(SlowTransport {
            delay,
            started: Mutex::new(false),
            started_cv: Condvar::new(),
            finished: Mutex::new(false),
            finished_cv: Condvar::new(),
            ran_on: Mutex::new(None),
        });
        let _guard = install_test_drain_transport(transport.clone());
        let caller = thread::current().id();
        FLUSH_ON_THIS_THREAD.with(|c| c.set(false));
        let start = Instant::now();
        maybe_flush_outbox(h.home.path());
        let kick_elapsed = start.elapsed();
        assert!(
            kick_elapsed < Duration::from_millis(200),
            "maybe_flush_outbox must return without waiting for ssh; took {kick_elapsed:?}"
        );
        assert!(
            !FLUSH_ON_THIS_THREAD.with(Cell::get),
            "flush_with must not run on the caller thread"
        );

        {
            let mut started = transport
                .started
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !*started {
                let now = Instant::now();
                if now >= deadline {
                    panic!("drain thread did not call send_batch");
                }
                let (g, timed_out) = transport
                    .started_cv
                    .wait_timeout(started, deadline.saturating_duration_since(now))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                started = g;
                if timed_out.timed_out() && !*started {
                    panic!("drain thread did not call send_batch");
                }
            }
        }
        let ran_on = *transport
            .ran_on
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_ne!(
            ran_on,
            Some(caller),
            "ingest transport must not run on the TUI/caller thread"
        );
        assert!(ran_on.is_some(), "drain thread must call send_batch");

        {
            let mut finished = transport
                .finished
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !*finished {
                let now = Instant::now();
                if now >= deadline {
                    panic!("drain thread did not finish send_batch");
                }
                let (g, timed_out) = transport
                    .finished_cv
                    .wait_timeout(finished, deadline.saturating_duration_since(now))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                finished = g;
                if timed_out.timed_out() && !*finished {
                    panic!("drain thread did not finish send_batch");
                }
            }
        }
        let rewrite_deadline = Instant::now() + Duration::from_secs(2);
        while !h.outbox_lines().is_empty() {
            if Instant::now() >= rewrite_deadline {
                panic!("background drain did not drop an ok event");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
