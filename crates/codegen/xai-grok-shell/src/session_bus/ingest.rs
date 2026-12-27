//! Remote session-bus ingest: look-change events, outbox, ssh drain.
//!
//! Sending is on when resolved ingest host and command are both set (`[bus]`
//! keys, with non-empty env override). Events are `plan_ready`,
//! `pending_approval`, `idle`, and `session_end`. Queued JSONL lives under
//! `$GROK_HOME/bus-ingest/` (0600).
//! `maybe_flush_outbox` only wakes a dedicated drain thread. That thread owns
//! ssh, the file lock, and outbox retry. Unit tests inject a transport and
//! never spawn ssh.

use super::config::{load_bus_config, resolved_ingest_host_and_command};
use super::listen::SessionLookState;
use super::look_contract::normalize_look_state;
use fs2::FileExt;
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::Arc;

/// Directory name under `$GROK_HOME`.
pub const INGEST_DIR: &str = "bus-ingest";

const MAX_ATTEMPTS: u32 = 8;
const BACKOFF_SECS: [u64; 7] = [1, 2, 4, 8, 16, 32, 60];
const EVENT_V: u32 = 1;
const MAX_TOKEN_LEN: usize = 128;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_LINE_BYTES: usize = 64 * 1024;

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

/// `{session_id}:{turn_id}:{event}`. Missing, empty, or invalid turn is `-`.
#[must_use]
pub fn dedupe_key(session_id: &str, turn_id: Option<&str>, event: &str) -> String {
    format!("{session_id}:{}:{event}", turn_token(turn_id))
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
        let owned_turn = (event == "plan_ready").then(|| {
            let prompt = req.turn_id.unwrap_or("");
            plan_ready_turn_id(
                prompt,
                peek_plan_ready_presentation(req.grok_home, req.session_id, prompt),
            )
        });
        let turn_id = owned_turn.as_deref().or(req.turn_id);
        if let Some(line) = event_line(EventFields {
            session_id: req.session_id,
            session_title: req.session_title,
            event,
            state: &req.next.state,
            prev_state: &prev.state,
            turn_id,
            plan_path: req.plan_path,
            pending_approval: req.next.pending_approval.as_deref(),
        }) {
            if event == "plan_ready" {
                record_plan_ready_queued(req.grok_home, req.session_id, req.turn_id.unwrap_or(""));
            }
            lines.push(line);
        }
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
    let Some(line) = event_line(EventFields {
        session_id: req.session_id,
        session_title: req.session_title,
        event: "session_end",
        state: req.state,
        prev_state: req.prev_state,
        turn_id: req.turn_id,
        plan_path: req.plan_path,
        pending_approval: req.pending_approval,
    }) else {
        return;
    };
    if let Err(err) = enqueue_lines(req.grok_home, &[line]) {
        tracing::warn!(error = %err, "session bus ingest outbox write failed");
    }
}

/// Wake the ingest drain thread. Returns immediately; ssh is not on this thread.
pub fn maybe_flush_outbox(grok_home: &Path) {
    kick_ingest_drain(grok_home);
}

/// Drain the outbox on a helper thread. Returns when that helper finishes or after 2 seconds.
pub fn flush_outbox_before_exit(grok_home: &Path) {
    let home = grok_home.to_path_buf();
    let (done_tx, done_rx) = mpsc::channel();
    match thread::Builder::new()
        .name("session-bus-ingest-exit".into())
        .spawn(move || {
            if exit_flush_has_work(&home) {
                run_production_flush(&home);
            }
            let _ = done_tx.send(());
        }) {
        Ok(_) => {
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                "session bus ingest exit flush thread failed to start"
            );
        }
    }
}

fn exit_flush_has_work(grok_home: &Path) -> bool {
    let cfg = load_bus_config(grok_home);
    if resolved_ingest_host_and_command(&cfg, &ingest_env).is_none() {
        return false;
    }
    if !ingest_dir(grok_home).is_dir() {
        return false;
    }
    !read_outbox(&outbox_path(grok_home)).is_empty()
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
    let cfg = load_bus_config(grok_home);
    resolved_ingest_host_and_command(&cfg, &ingest_env).is_some()
}

fn ingest_env(key: &str) -> Option<String> {
    #[cfg(test)]
    {
        let _ = key;
        None
    }
    #[cfg(not(test))]
    {
        std::env::var(key).ok()
    }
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

fn sanitize_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
        .take(MAX_TOKEN_LEN)
        .collect()
}

fn turn_token(turn_id: Option<&str>) -> String {
    match turn_id {
        Some(raw) => {
            let token = sanitize_token(raw);
            if token.is_empty() {
                "-".to_owned()
            } else {
                token
            }
        }
        None => "-".to_owned(),
    }
}

/// First presentation keeps `prompt_id`. Later presentations append `-r{n}` for n >= 2.
#[must_use]
pub fn plan_ready_turn_id(prompt_id: &str, presentation: u32) -> String {
    if presentation < 2 {
        return prompt_id.to_owned();
    }
    let suffix = format!("-r{presentation}");
    let max_base = MAX_TOKEN_LEN.saturating_sub(suffix.len());
    let mut out: String = prompt_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
        .take(max_base)
        .collect();
    out.push_str(&suffix);
    out
}

fn strip_control_truncate(raw: &str, max_bytes: usize) -> String {
    let stripped: String = raw.chars().filter(|c| !c.is_control()).collect();
    truncate_utf8_bytes(&stripped, max_bytes)
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn json_opt_str(value: Option<&str>) -> Option<String> {
    let stripped: String = value
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped)
    }
}

fn json_turn_id(turn_id: Option<&str>) -> Value {
    Value::String(turn_token(turn_id))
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

fn event_line(fields: EventFields<'_>) -> Option<String> {
    let session_id = sanitize_token(fields.session_id);
    if session_id.is_empty() {
        return None;
    }
    if !matches!(
        fields.event,
        "plan_ready" | "idle" | "pending_approval" | "session_end"
    ) {
        return None;
    }

    let stripped_title = strip_control_truncate(fields.session_title.unwrap_or(""), MAX_TEXT_BYTES);
    let session_title = if stripped_title.is_empty() {
        session_id.clone()
    } else {
        stripped_title
    };

    let stripped_state = strip_control_truncate(fields.state, MAX_TEXT_BYTES);
    let state = if stripped_state.is_empty() {
        if fields.event == "session_end" {
            "ended".to_owned()
        } else {
            normalize_look_state(fields.state).to_owned()
        }
    } else {
        stripped_state
    };
    let prev_state = strip_control_truncate(fields.prev_state, MAX_TEXT_BYTES);

    let mut obj = Map::new();
    obj.insert("v".into(), Value::from(EVENT_V));
    obj.insert("session_id".into(), Value::String(session_id.clone()));
    obj.insert("session_title".into(), Value::String(session_title));
    obj.insert("event".into(), Value::String(fields.event.to_owned()));
    obj.insert("state".into(), Value::String(state));
    obj.insert("prev_state".into(), Value::String(prev_state));
    obj.insert("turn_id".into(), json_turn_id(fields.turn_id));
    if let Some(plan_path) = json_opt_str(fields.plan_path) {
        obj.insert("plan_path".into(), Value::String(plan_path));
    }
    if let Some(pending) = json_opt_str(fields.pending_approval) {
        obj.insert("pending_approval".into(), Value::String(pending));
    }
    obj.insert("ts".into(), Value::String(rfc3339_now()));
    obj.insert(
        "dedupe_key".into(),
        Value::String(dedupe_key(&session_id, fields.turn_id, fields.event)),
    );
    let line = Value::Object(obj).to_string();
    if line.len() > MAX_LINE_BYTES {
        None
    } else {
        Some(line)
    }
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

/// Process-wide flush lock. Not recursive. Held for all of `flush_with`.
/// `rewrite_outbox_after_send` must not acquire it.
fn flush_mutex() -> &'static Mutex<()> {
    static MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
    MUTEX.get_or_init(|| Mutex::new(()))
}

/// Process-memory counts keyed by grok home plus `(session_id, prompt_id)`.
#[derive(Eq, Hash, PartialEq)]
struct PlanReadyPresentationKey {
    grok_home: PathBuf,
    session_id: String,
    prompt_id: String,
}

impl PlanReadyPresentationKey {
    fn new(grok_home: &Path, session_id: &str, prompt_id: &str) -> Self {
        Self {
            grok_home: grok_home.to_path_buf(),
            session_id: session_id.to_owned(),
            prompt_id: prompt_id.to_owned(),
        }
    }
}

type PlanReadyPresentationCounts = HashMap<PlanReadyPresentationKey, u32>;

fn plan_ready_presentation_counts() -> &'static Mutex<PlanReadyPresentationCounts> {
    static STORE: OnceLock<Mutex<PlanReadyPresentationCounts>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn peek_plan_ready_presentation(grok_home: &Path, session_id: &str, prompt_id: &str) -> u32 {
    let store = plan_ready_presentation_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    store
        .get(&PlanReadyPresentationKey::new(
            grok_home, session_id, prompt_id,
        ))
        .copied()
        .unwrap_or(0)
        .saturating_add(1)
}

fn record_plan_ready_queued(grok_home: &Path, session_id: &str, prompt_id: &str) {
    let mut store = plan_ready_presentation_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = store
        .entry(PlanReadyPresentationKey::new(
            grok_home, session_id, prompt_id,
        ))
        .or_insert(0);
    *count = count.saturating_add(1);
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

fn restamp_ts_for_send(line: &str) -> String {
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(line) else {
        return line.to_owned();
    };
    obj.insert("ts".into(), Value::String(rfc3339_now()));
    Value::Object(obj).to_string()
}

fn flush_with(grok_home: &Path, transport: &dyn IngestTransport) {
    #[cfg(test)]
    FLUSH_ON_THIS_THREAD.with(|c| c.set(true));
    let _flush = flush_mutex()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cfg = load_bus_config(grok_home);
    let Some((host, command)) = resolved_ingest_host_and_command(&cfg, &ingest_env) else {
        return;
    };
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
    let restamped: Vec<String> = due.iter().map(|line| restamp_ts_for_send(line)).collect();
    let outcome = transport.send_batch(&host, &command, &restamped);
    rewrite_outbox_after_send(grok_home, &due, now, outcome);
}

fn rewrite_outbox_after_send(grok_home: &Path, due: &[String], now: u64, outcome: SendOutcome) {
    let Ok(Some(_guard)) = try_lock_outbox(grok_home) else {
        return;
    };
    let path = outbox_path(grok_home);
    let current = read_outbox(&path);
    // stdout is 1-to-1 with due by index, including when exit_code != 0.
    let dropped_flags = classify_dropped(&outcome.stdout, due);
    let mut dropped_due: Vec<String> = due
        .iter()
        .enumerate()
        .filter(|(idx, _)| dropped_flags.get(*idx).copied().unwrap_or(false))
        .map(|(_, line)| line.clone())
        .collect();
    let mut retry_due: Vec<String> = due
        .iter()
        .enumerate()
        .filter(|(idx, _)| !dropped_flags.get(*idx).copied().unwrap_or(false))
        .map(|(_, line)| line.clone())
        .collect();
    let mut keep = Vec::new();
    for line in current {
        if let Some(idx) = index_of_due_match(&dropped_due, &line) {
            dropped_due.remove(idx);
            if let Some(key) = dedupe_key_from_line(&line) {
                clear_retry(grok_home, &key);
            }
            continue;
        }
        if let Some(idx) = index_of_due_match(&retry_due, &line) {
            retry_due.remove(idx);
            if let Some(key) = dedupe_key_from_line(&line) {
                mark_failure(grok_home, &key, now);
            }
            keep.push(line);
            continue;
        }
        keep.push(line);
    }
    for line in dropped_due {
        if let Some(key) = dedupe_key_from_line(&line) {
            clear_retry(grok_home, &key);
        }
    }
    for line in retry_due {
        if let Some(key) = dedupe_key_from_line(&line) {
            mark_failure(grok_home, &key, now);
        }
    }
    if let Err(err) = write_outbox(&path, &keep) {
        tracing::warn!(error = %err, "session bus ingest outbox rewrite failed");
    }
}

fn index_of_due_match(candidates: &[String], line: &str) -> Option<usize> {
    if let Some(idx) = candidates.iter().position(|candidate| candidate == line) {
        return Some(idx);
    }
    let line_key = dedupe_key_from_line(line)?;
    candidates
        .iter()
        .position(|candidate| dedupe_key_from_line(candidate).as_deref() == Some(line_key.as_str()))
}

enum AckAction {
    Drop,
    Retry,
    Unanswered,
}

fn classify_dropped(stdout: &str, due: &[String]) -> Vec<bool> {
    let replies: Vec<&str> = stdout.lines().collect();
    due.iter()
        .enumerate()
        .map(|(idx, _)| matches!(ack_action(replies.get(idx).copied()), AckAction::Drop))
        .collect()
}

fn ack_action(raw: Option<&str>) -> AckAction {
    let Some(raw) = raw else {
        return AckAction::Unanswered;
    };
    let line = raw.trim();
    if line.is_empty() {
        return AckAction::Unanswered;
    }
    let (tag, rest) = match split_first(line) {
        Some(pair) => pair,
        None => (line, ""),
    };
    match tag {
        "ok" | "dup" => AckAction::Drop,
        "err" => {
            tracing::warn!(reason = %rest, "session bus ingest err");
            let reason = rest.split_whitespace().next().unwrap_or(rest);
            if matches!(reason, "relay-unavailable" | "queue-io") {
                AckAction::Retry
            } else {
                AckAction::Drop
            }
        }
        _ => AckAction::Unanswered,
    }
}

fn split_first(line: &str) -> Option<(&str, &str)> {
    let (tag, rest) = line.split_once(char::is_whitespace)?;
    Some((tag, rest.trim()))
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
    use std::sync::{Condvar, Mutex, mpsc};
    use std::thread;
    use std::time::Duration;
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

    struct SlowTransport {
        started: Mutex<bool>,
        started_cv: Condvar,
        finished: Mutex<bool>,
        finished_cv: Condvar,
        ran_on: Mutex<Option<thread::ThreadId>>,
    }

    impl SlowTransport {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                started_cv: Condvar::new(),
                finished: Mutex::new(false),
                finished_cv: Condvar::new(),
                ran_on: Mutex::new(None),
            }
        }
    }

    impl IngestTransport for SlowTransport {
        fn send_batch(&self, _host: &str, _command: &str, lines: &[String]) -> SendOutcome {
            *self
                .ran_on
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(thread::current().id());
            {
                let mut started = self
                    .started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *started = true;
                self.started_cv.notify_one();
            }
            thread::sleep(Duration::from_millis(400));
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

    struct BlockedUntilReleaseTransport {
        release_rx: Mutex<Option<mpsc::Receiver<()>>>,
        started: Mutex<bool>,
        started_cv: Condvar,
        finished: Mutex<bool>,
        finished_cv: Condvar,
        ran_on: Mutex<Option<thread::ThreadId>>,
        calls: Mutex<Vec<RecordedCall>>,
    }

    impl BlockedUntilReleaseTransport {
        fn pair() -> (Self, mpsc::Sender<()>) {
            let (tx, rx) = mpsc::channel();
            (
                Self {
                    release_rx: Mutex::new(Some(rx)),
                    started: Mutex::new(false),
                    started_cv: Condvar::new(),
                    finished: Mutex::new(false),
                    finished_cv: Condvar::new(),
                    ran_on: Mutex::new(None),
                    calls: Mutex::new(Vec::new()),
                },
                tx,
            )
        }

        fn lines(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .flat_map(|c| c.lines.clone())
                .collect()
        }
    }

    impl IngestTransport for BlockedUntilReleaseTransport {
        fn send_batch(&self, host: &str, command: &str, lines: &[String]) -> SendOutcome {
            *self
                .ran_on
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(thread::current().id());
            {
                let mut started = self
                    .started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *started = true;
                self.started_cv.notify_one();
            }
            self.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(RecordedCall {
                    host: host.to_owned(),
                    command: command.to_owned(),
                    lines: lines.to_vec(),
                });
            let rx = self
                .release_rx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(rx) = rx {
                let _ = rx.recv();
            }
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
        assert!(
            h.outbox_lines().is_empty(),
            "ok must drop the event even when exit_code is nonzero"
        );
    }

    fn set_fixed_reply(h: &Harness, exit: i32, stdout: impl Into<String>) {
        *h.transport.inner.lock().expect("transport") = ScriptInner {
            mode: ReplyMode::Fixed {
                exit,
                stdout: stdout.into(),
            },
            calls: Vec::new(),
        };
    }

    fn queue_plan_and_idle(h: &Harness) -> (String, String) {
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        h.consider(Some(&next), &look("idle"), false, None);
        let lines = h.outbox_lines();
        assert_eq!(
            lines.len(),
            2,
            "plan_ready then idle must queue two outbox lines"
        );
        (lines[0].clone(), lines[1].clone())
    }

    #[test]
    fn ingest_positional_ok_and_dup_drop_even_when_exit_nonzero() {
        let h = Harness::sending_on();
        let (plan_line, idle_line) = queue_plan_and_idle(&h);
        let k0 = dedupe_key_from_line(&plan_line).expect("plan key");
        let k1 = dedupe_key_from_line(&idle_line).expect("idle key");
        set_fixed_reply(&h, 1, format!("ok {k0}\ndup {k1}"));
        h.flush();
        assert!(
            h.outbox_lines().is_empty(),
            "ok and dup must drop those due lines even when exit_code is nonzero"
        );
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "dropped ok/dup lines must not retry"
        );
    }

    #[test]
    fn ingest_positional_permanent_err_drops_even_when_exit_nonzero_in_multiline_batch() {
        let h = Harness::sending_on();
        let (_plan_line, _idle_line) = queue_plan_and_idle(&h);
        h.emit_end(false, None);
        let lines = h.outbox_lines();
        assert_eq!(lines.len(), 3, "plan_ready, idle, and session_end");
        let k0 = dedupe_key_from_line(&lines[0]).expect("first key");
        set_fixed_reply(
            &h,
            1,
            format!("ok {k0}\nerr bad-schema\nerr bad-field:session_id"),
        );
        h.flush();
        assert!(
            h.outbox_lines().is_empty(),
            "positional permanent err must drop each due line even when exit_code is nonzero"
        );
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "permanent err must not retry");
    }

    #[test]
    fn ingest_transient_err_relay_unavailable_retries() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        let key = dedupe_key("sess-a", Some("turn-1"), "plan_ready");
        let _now = set_now_ms(1);
        set_fixed_reply(&h, 0, "err relay-unavailable");
        h.flush();
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "err relay-unavailable must keep the due line"
        );
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "backoff must hold a retry of err relay-unavailable"
        );
        TEST_NOW_MS.with(|c| c.set(1 + 1_000));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            2,
            "err relay-unavailable must retry after backoff"
        );
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "err relay-unavailable must still be in the outbox after retry"
        );
        let sent = h.transport.lines();
        assert!(
            sent.iter()
                .any(|line| dedupe_key_from_line(line).as_deref() == Some(key.as_str())),
            "retry must resend the same event"
        );
    }

    #[test]
    fn ingest_transient_err_queue_io_retries() {
        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        let key = dedupe_key("sess-a", Some("turn-1"), "plan_ready");
        let _now = set_now_ms(1);
        set_fixed_reply(&h, 0, "err queue-io");
        h.flush();
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "err queue-io must keep the due line"
        );
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "backoff must hold a retry of err queue-io"
        );
        TEST_NOW_MS.with(|c| c.set(1 + 1_000));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            2,
            "err queue-io must retry after backoff"
        );
        assert_eq!(
            h.outbox_lines().len(),
            1,
            "err queue-io must still be in the outbox after retry"
        );
        let sent = h.transport.lines();
        assert!(
            sent.iter()
                .any(|line| dedupe_key_from_line(line).as_deref() == Some(key.as_str())),
            "retry must resend the same event"
        );
    }

    #[test]
    fn ingest_poisoned_null_field_line_dropped_on_err_bad_schema() {
        let h = Harness::sending_on();
        let poisoned = concat!(
            r#"{"v":1,"session_id":null,"session_title":"t","event":"idle","#,
            r#""state":"idle","prev_state":"thinking","turn_id":"turn-1","#,
            r#""ts":"2026-01-01T00:00:00Z","dedupe_key":null}"#
        );
        enqueue_lines(h.home.path(), &[poisoned.to_owned()]).expect("queue poisoned line");
        assert_eq!(h.outbox_lines(), vec![poisoned]);
        set_fixed_reply(&h, 0, "err bad-schema");
        h.flush();
        assert!(
            h.outbox_lines().is_empty(),
            "poisoned null-field line must drop on err bad-schema even without a dedupe_key"
        );
        h.flush();
        assert_eq!(h.transport.call_count(), 1, "err bad-schema must not retry");
    }

    #[test]
    fn ingest_truncated_stdout_retries_unanswered_lines() {
        let h = Harness::sending_on();
        let (plan_line, idle_line) = queue_plan_and_idle(&h);
        let k0 = dedupe_key_from_line(&plan_line).expect("plan key");
        let _now = set_now_ms(1);
        set_fixed_reply(&h, 1, format!("ok {k0}"));
        h.flush();
        assert_eq!(
            h.outbox_lines(),
            vec![idle_line.clone()],
            "unanswered due lines must stay when stdout is shorter than due"
        );
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "unanswered line waits for backoff before retry"
        );
        TEST_NOW_MS.with(|c| c.set(1 + 1_000));
        {
            let mut inner = h.transport.inner.lock().expect("transport");
            inner.mode = ReplyMode::OkEach;
        }
        h.flush();
        assert_eq!(h.transport.call_count(), 2);
        assert!(
            h.outbox_lines().is_empty(),
            "retry of the unanswered line must drop on ok"
        );
        let sent = h.transport.lines();
        assert_eq!(
            sent.last(),
            Some(&idle_line),
            "second send must be the unanswered idle line"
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
        let obj = value.as_object().expect("ingest object");
        const REQUIRED: &[&str] = &[
            "dedupe_key",
            "event",
            "prev_state",
            "session_id",
            "session_title",
            "state",
            "ts",
            "turn_id",
            "v",
        ];
        const OPTIONAL: &[&str] = &["pending_approval", "plan_path"];
        for key in obj.keys() {
            assert!(
                REQUIRED.contains(&key.as_str()) || OPTIONAL.contains(&key.as_str()),
                "unknown ingest field {key}"
            );
        }
        for key in REQUIRED {
            assert!(
                obj.contains_key(*key),
                "missing required ingest field {key}"
            );
        }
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
        assert!(
            value.get("pending_approval").is_none(),
            "omit pending_approval when None"
        );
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
            "sess-a:-:idle",
            "missing turn is session_id:-:event"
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
    fn ingest_second_plan_ready_after_revise_uses_suffixed_turn_id() {
        let h = Harness::sending_on();
        let prompt_id = "prompt-revise";
        let thinking = look("thinking");
        let ready = look("plan_ready");

        h.consider_with_turn(Some(&thinking), &ready, Some(prompt_id), false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 1);
        let first = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(
            first.get("event").and_then(Value::as_str),
            Some("plan_ready")
        );
        assert_eq!(
            first.get("turn_id").and_then(Value::as_str),
            Some(prompt_id),
            "first Isolated Preview keeps the unsuffixed prompt id"
        );
        assert_eq!(
            first.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:prompt-revise:plan_ready")
        );

        h.consider_with_turn(Some(&ready), &ready, Some(prompt_id), false, None);
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            1,
            "a look that is already plan_ready must not queue again"
        );

        h.consider_with_turn(Some(&ready), &thinking, Some(prompt_id), false, None);
        h.consider_with_turn(Some(&thinking), &ready, Some(prompt_id), false, None);
        h.flush();
        assert_eq!(h.transport.call_count(), 2);
        let second = ingest_json_line(&h.transport.lines(), 1);
        assert_eq!(
            second.get("event").and_then(Value::as_str),
            Some("plan_ready")
        );
        assert_eq!(
            second.get("turn_id").and_then(Value::as_str),
            Some("prompt-revise-r2"),
            "second Isolated Preview in the same prompt turn suffixes -r2"
        );
        assert_eq!(
            second.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:prompt-revise-r2:plan_ready")
        );
    }

    #[test]
    fn ingest_plan_ready_retry_keeps_the_same_turn_id() {
        let h = Harness::sending_on();
        let prompt_id = "prompt-retry";
        let (prev, next) = thinking_to_plan();
        h.consider_with_turn(Some(&prev), &next, Some(prompt_id), false, None);
        let key = dedupe_key("sess-a", Some(prompt_id), "plan_ready");
        let _now = set_now_ms(1);
        set_fixed_reply(&h, 0, "err relay-unavailable");
        h.flush();
        assert_eq!(h.outbox_lines().len(), 1, "retry must keep the queued line");
        let first = ingest_json_line(&h.transport.lines(), 0);
        assert_eq!(
            first.get("turn_id").and_then(Value::as_str),
            Some(prompt_id)
        );
        assert_eq!(
            first.get("dedupe_key").and_then(Value::as_str),
            Some(key.as_str())
        );

        TEST_NOW_MS.with(|c| c.set(1 + 1_000));
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            2,
            "second flush resends the same queued line"
        );
        let sent = h.transport.lines();
        let second = ingest_json_line(&sent, 1);
        assert_eq!(
            second.get("turn_id").and_then(Value::as_str),
            Some(prompt_id),
            "outbox retry must resend the same turn_id, not invent -r3"
        );
        assert_eq!(
            second.get("dedupe_key").and_then(Value::as_str),
            Some(key.as_str())
        );
        assert_eq!(sent[0], sent[1], "retry must resend the same JSON line");
    }

    #[test]
    fn plan_ready_turn_id_keeps_first_presentation_and_reserves_suffix() {
        assert_eq!(plan_ready_turn_id("prompt-a", 0), "prompt-a");
        assert_eq!(plan_ready_turn_id("prompt-a", 1), "prompt-a");
        assert_eq!(plan_ready_turn_id("prompt-a", 2), "prompt-a-r2");
        let long = "a".repeat(128);
        let suffixed = plan_ready_turn_id(&long, 2);
        assert!(suffixed.len() <= MAX_TOKEN_LEN);
        assert!(suffixed.ends_with("-r2"));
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
        use std::sync::Arc;
        use std::time::Instant;

        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        h.consider(Some(&prev), &next, false, None);
        let transport = Arc::new(SlowTransport::new());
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

    fn encoder_fields<'a>(
        session_id: &'a str,
        session_title: Option<&'a str>,
        event: &'a str,
        state: &'a str,
        prev_state: &'a str,
        turn_id: Option<&'a str>,
        plan_path: Option<&'a str>,
        pending_approval: Option<&'a str>,
    ) -> EventFields<'a> {
        EventFields {
            session_id,
            session_title,
            event,
            state,
            prev_state,
            turn_id,
            plan_path,
            pending_approval,
        }
    }

    fn parse_event_line(fields: EventFields<'_>) -> Value {
        let line = event_line(fields).expect("event_line should emit");
        serde_json::from_str(&line).expect("event_line JSON")
    }

    #[test]
    fn ingest_event_line_untitled_falls_back_to_session_id() {
        let none_title = parse_event_line(encoder_fields(
            "sess-a",
            None,
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            none_title.get("session_title").and_then(Value::as_str),
            Some("sess-a"),
            "missing title falls back to session_id"
        );

        let empty_title = parse_event_line(encoder_fields(
            "sess-a",
            Some(""),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            empty_title.get("session_title").and_then(Value::as_str),
            Some("sess-a"),
            "empty title falls back to session_id"
        );

        let control_title = parse_event_line(encoder_fields(
            "sess-a",
            Some("\u{0001}\u{0007}"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            control_title.get("session_title").and_then(Value::as_str),
            Some("sess-a"),
            "control-only title falls back to session_id"
        );
    }

    #[test]
    fn ingest_event_line_prev_state_empty_is_empty_string_not_null() {
        let value = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            value.get("prev_state"),
            Some(&Value::String(String::new())),
            "empty prev_state must be JSON string \"\", not null"
        );
        assert!(
            !value.get("prev_state").expect("prev_state").is_null(),
            "prev_state must not be JSON null"
        );
    }

    #[test]
    fn ingest_event_line_empty_state_falls_back() {
        let idle = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            idle.get("state").and_then(Value::as_str),
            Some("idle"),
            "empty state falls back to normalize_look_state"
        );

        let control_only = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "plan_ready",
            "\n\t",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            control_only.get("state").and_then(Value::as_str),
            Some("idle"),
            "control-only state is empty after strip and falls back"
        );

        let ended = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "session_end",
            "",
            "idle",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            ended.get("state").and_then(Value::as_str),
            Some("ended"),
            "empty state on session_end is ended"
        );
    }

    #[test]
    fn ingest_event_line_missing_turn_id_is_dash_and_matches_dedupe_key() {
        let missing = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            None,
            None,
            None,
        ));
        assert_eq!(missing.get("turn_id").and_then(Value::as_str), Some("-"));
        assert_eq!(
            missing.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:-:idle")
        );
        assert_eq!(dedupe_key("sess-a", None, "idle"), "sess-a:-:idle");

        let empty = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some(""),
            None,
            None,
        ));
        assert_eq!(empty.get("turn_id").and_then(Value::as_str), Some("-"));
        assert_eq!(
            empty.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:-:idle")
        );
        assert_eq!(dedupe_key("sess-a", Some(""), "idle"), "sess-a:-:idle");

        let invalid = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("!!!"),
            None,
            None,
        ));
        assert_eq!(invalid.get("turn_id").and_then(Value::as_str), Some("-"));
        assert_eq!(
            invalid.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:-:idle")
        );

        let present = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert_eq!(
            present.get("turn_id").and_then(Value::as_str),
            Some("turn-1")
        );
        assert_eq!(
            present.get("dedupe_key").and_then(Value::as_str),
            Some("sess-a:turn-1:idle")
        );
    }

    #[test]
    fn ingest_event_line_omits_empty_plan_path_and_none_pending_approval() {
        let omitted = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        assert!(
            omitted.get("plan_path").is_none(),
            "omit plan_path when None"
        );
        assert!(
            omitted.get("pending_approval").is_none(),
            "omit pending_approval when None"
        );

        let empty = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            Some(""),
            Some(""),
        ));
        assert!(
            empty.get("plan_path").is_none(),
            "omit plan_path when empty after strip"
        );
        assert!(
            empty.get("pending_approval").is_none(),
            "omit pending_approval when empty after strip"
        );

        let present = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "pending_approval",
            "idle",
            "thinking",
            Some("turn-1"),
            Some("/tmp/example-plan.md"),
            Some("tool-a"),
        ));
        assert_eq!(
            present.get("plan_path").and_then(Value::as_str),
            Some("/tmp/example-plan.md")
        );
        assert_eq!(
            present.get("pending_approval").and_then(Value::as_str),
            Some("tool-a")
        );
    }

    #[test]
    fn ingest_event_line_strips_control_chars() {
        let value = parse_event_line(encoder_fields(
            "sess-a",
            Some("ab\u{0001}c"),
            "idle",
            "id\u{0007}le",
            "th\nink",
            Some("turn-1"),
            Some("/tmp/\u{0009}p.md"),
            Some("tool-\u{0008}a"),
        ));
        assert_eq!(
            value.get("session_title").and_then(Value::as_str),
            Some("abc")
        );
        assert_eq!(value.get("state").and_then(Value::as_str), Some("idle"));
        assert_eq!(
            value.get("prev_state").and_then(Value::as_str),
            Some("think")
        );
        assert_eq!(
            value.get("plan_path").and_then(Value::as_str),
            Some("/tmp/p.md")
        );
        assert_eq!(
            value.get("pending_approval").and_then(Value::as_str),
            Some("tool-a")
        );
    }

    #[test]
    fn ingest_event_line_skips_invalid_session_id() {
        assert!(
            event_line(encoder_fields(
                "",
                Some("example"),
                "idle",
                "idle",
                "thinking",
                Some("turn-1"),
                None,
                None,
            ))
            .is_none(),
            "empty session_id must skip"
        );
        assert!(
            event_line(encoder_fields(
                "!!!",
                Some("example"),
                "idle",
                "idle",
                "thinking",
                Some("turn-1"),
                None,
                None,
            ))
            .is_none(),
            "session_id empty after sanitize must skip"
        );
        assert!(
            event_line(encoder_fields(
                " ",
                Some("example"),
                "idle",
                "idle",
                "thinking",
                Some("turn-1"),
                None,
                None,
            ))
            .is_none(),
            "whitespace-only session_id must skip"
        );

        let h = Harness::sending_on();
        let (prev, next) = thinking_to_plan();
        consider_look_change(ConsiderLookChange {
            grok_home: h.home.path(),
            session_id: "!!!",
            session_title: Some("example"),
            turn_id: Some("turn-1"),
            is_child: false,
            occupancy_path: None,
            previous: Some(&prev),
            next: &next,
            plan_path: None,
        });
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "invalid session_id must not ingest"
        );
        assert!(
            h.outbox_lines().is_empty(),
            "invalid session_id must not queue"
        );

        emit_session_end(EmitSessionEnd {
            grok_home: h.home.path(),
            session_id: "!!!",
            session_title: Some("example"),
            turn_id: Some("turn-1"),
            is_child: false,
            occupancy_path: None,
            state: "idle",
            prev_state: "plan_ready",
            plan_path: None,
            pending_approval: None,
        });
        h.flush();
        assert_eq!(
            h.transport.call_count(),
            0,
            "invalid session_id session_end must not ingest"
        );
        assert!(
            h.outbox_lines().is_empty(),
            "invalid session_id session_end must not queue"
        );
    }

    #[test]
    fn ingest_event_line_skips_oversize_line() {
        let huge = "a".repeat(64 * 1024 + 1);
        assert!(
            event_line(encoder_fields(
                "sess-a",
                Some("example"),
                "idle",
                "idle",
                "thinking",
                Some("turn-1"),
                Some(&huge),
                None,
            ))
            .is_none(),
            "JSON line over 64 KiB must skip"
        );
    }

    #[test]
    fn ingest_event_line_has_no_unknown_fields() {
        let value = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        let obj = value.as_object().expect("ingest object");
        const ALLOWED: &[&str] = &[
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
        ];
        for key in obj.keys() {
            assert!(
                ALLOWED.contains(&key.as_str()),
                "unknown ingest field {key}"
            );
        }
        assert!(value.get("type").is_none());
        assert!(value.get("summary").is_none());
        assert_eq!(value.get("v").and_then(Value::as_u64), Some(1));
        assert!(
            value.get("session_title").and_then(Value::as_str).is_some(),
            "session_title must be a string, not null"
        );
        assert!(
            value.get("state").and_then(Value::as_str).is_some(),
            "state must be a string, not null"
        );
        assert!(
            value.get("prev_state").and_then(Value::as_str).is_some(),
            "prev_state must be a string, not null"
        );
        assert!(
            value.get("turn_id").and_then(Value::as_str).is_some(),
            "turn_id must be a string, not null"
        );
    }

    #[test]
    fn ingest_event_line_ts_is_utc_z() {
        let value = parse_event_line(encoder_fields(
            "sess-a",
            Some("example"),
            "idle",
            "idle",
            "thinking",
            Some("turn-1"),
            None,
            None,
        ));
        let ts = value.get("ts").and_then(Value::as_str).expect("ts string");
        assert!(ts.ends_with('Z'), "ts must be UTC Z, got {ts}");
        assert!(
            !ts.contains('+'),
            "ts must not use a numeric offset, got {ts}"
        );
        ts.parse::<jiff::Timestamp>()
            .unwrap_or_else(|err| panic!("ts must parse as RFC3339 UTC: {ts}: {err}"));
    }

    #[path = "ingest_exit_flush_tests.rs"]
    mod ingest_exit_flush_tests;
    #[path = "ingest_restamp_tests.rs"]
    mod ingest_restamp_tests;
}
