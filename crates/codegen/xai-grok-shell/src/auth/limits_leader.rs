//! Limits leader: one process per `$GROK_HOME` polls xAI and serves pool usage.
//!
//! Every grok-oss process that reads limits tries a non-blocking exclusive
//! file lock on `$GROK_HOME/limits_leader.lock`. The holder is the limits
//! leader for as long as it runs. There is no config key and this path does
//! not use `[cli] use_leader` or `leader.sock`.
//!
//! SuperGrok is a paid product. grok-oss limits output is a client printout,
//! not xAI billing truth. A 100% reading does not mark SuperGrok used up or
//! hop to console.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fs2::FileExt;
use jiff::Timestamp;

use crate::auth::limits_snapshot_hub::{
    LOCK_FILE_NAME, LimitsSnapshotDocument, LimitsSnapshotIdentity, LimitsSnapshotMode,
    LimitsSnapshotRole, POLL_OUTCOME_OK, POLL_OUTCOME_OTHER, SNAPSHOT_TTL, SNAPSHOT_TTL_SECS,
    coordinate_limits_snapshot, coordinate_limits_snapshot_immediate,
    ensure_limits_billing_ask_socket, install_limits_pool_ask_handler, now_unix_ms,
    read_limits_snapshot_file, snapshot_is_stale,
};
use crate::auth::{PoolAccountUsage, PoolUsageLeader, PoolUsageReport, build_pool_usage_report};

/// Exclusive file lock under `$GROK_HOME`. Operator-facing name: file lock.
pub const LEADER_LOCK_FILE_NAME: &str = "limits_leader.lock";

const ASK_SOCKET_NAME: &str = "limits_billing_ask.sock";
const GET_TIMEOUT: Duration = Duration::from_secs(2);
const REFRESH_TIMEOUT: Duration = Duration::from_secs(32);
const MOCK_MARKER: &str = ".limits_leader_mock";
const HITS_LOG: &str = "xai_hits.log";
const BACKOFF_FILE: &str = ".limits_leader_backoff";
const DENY_429_FILE: &str = ".limits_leader_429";
const LAST_POLL_ATTEMPT_FILE: &str = ".limits_leader_last_poll_attempt";

/// Outcome of telling the running limits leader that a SuperGrok pool account
/// was added. Login still succeeds when this is not [`Self::LeaderAccepted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyNewPoolAccount {
    LeaderAccepted,
    NoLeaderRunning,
    TimedOut,
    UnreadableReply,
}

struct LeaderHold {
    _file: File,
    since: Timestamp,
}

struct PollReq {
    home: PathBuf,
    refresh: bool,
    reply: tokio::sync::oneshot::Sender<PoolUsageReport>,
}

fn holds() -> &'static Mutex<HashMap<PathBuf, LeaderHold>> {
    static HOLDS: OnceLock<Mutex<HashMap<PathBuf, LeaderHold>>> = OnceLock::new();
    HOLDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn poll_tx() -> &'static Mutex<Option<tokio::sync::mpsc::UnboundedSender<PollReq>>> {
    static TX: OnceLock<Mutex<Option<tokio::sync::mpsc::UnboundedSender<PollReq>>>> =
        OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

fn poll_gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn leader_lock_path(grok_home: &Path) -> PathBuf {
    grok_home.join(LEADER_LOCK_FILE_NAME)
}

fn snapshot_lock_path(grok_home: &Path) -> PathBuf {
    grok_home.join(LOCK_FILE_NAME)
}

/// Non-blocking probe of `$GROK_HOME/limits_snapshot.lock`. True when that
/// file lock is already held elsewhere. Does not wait. Waiting here would
/// hang this process on `limits_leader.lock` (#302).
fn snapshot_file_lock_held_elsewhere(grok_home: &Path) -> bool {
    let path = snapshot_lock_path(grok_home);
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    {
        Ok(file) => file,
        Err(_) => return false,
    };
    match file.try_lock_exclusive() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => true,
        Err(_) => false,
    }
}

fn ask_socket_path(grok_home: &Path) -> PathBuf {
    grok_home.join(ASK_SOCKET_NAME)
}

fn we_hold_leader_for(grok_home: &Path) -> bool {
    holds()
        .lock()
        .map(|g| g.contains_key(grok_home))
        .unwrap_or(false)
}

fn hold_since(grok_home: &Path) -> Option<Timestamp> {
    holds().lock().ok()?.get(grok_home).map(|h| h.since)
}

fn try_become_leader(grok_home: &Path) -> bool {
    if we_hold_leader_for(grok_home) {
        return true;
    }
    let _ = fs::create_dir_all(grok_home);
    let path = leader_lock_path(grok_home);
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    {
        Ok(file) => file,
        Err(_) => return false,
    };
    match file.try_lock_exclusive() {
        Ok(()) => {
            // Name this process in the lock file so other processes can say
            // who the leader is (#303). Best effort.
            let _ = file.set_len(0);
            let _ = (&file).write_all(format!("{}\n", std::process::id()).as_bytes());
            if let Ok(mut map) = holds().lock() {
                map.insert(
                    grok_home.to_path_buf(),
                    LeaderHold {
                        _file: file,
                        since: Timestamp::now(),
                    },
                );
            }
            true
        }
        Err(_) => false,
    }
}

/// Elect one limits leader for `$GROK_HOME` via the exclusive file lock on
/// `limits_leader.lock`. A successful election installs the pool ask handler,
/// starts the hourly pool refresh worker, and binds `limits_billing_ask.sock`.
/// A second call on the same home follows the same holder.
pub fn ensure_limits_leader(home: &Path) {
    if try_become_leader(home) {
        install_handler_for(home.to_path_buf());
        ensure_pool_refresh_worker(home);
        let _ = ensure_limits_billing_ask_socket(home);
    }
}

fn proxy_base() -> String {
    std::env::var("GROK_LIMITS_PROXY_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| xai_grok_config::CLI_CHAT_PROXY_BASE_URL_DEFAULT.to_string())
}

fn mock_enabled(grok_home: &Path) -> bool {
    grok_home.join(MOCK_MARKER).is_file()
}

fn record_hit(grok_home: &Path, user_id: &str) {
    let path = grok_home.join(HITS_LOG);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{user_id}");
    }
}

fn backoff_contains(grok_home: &Path, user_id: &str) -> bool {
    fs::read_to_string(grok_home.join(BACKOFF_FILE))
        .unwrap_or_default()
        .lines()
        .any(|line| line.trim() == user_id)
}

fn mark_backoff(grok_home: &Path, user_id: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(grok_home.join(BACKOFF_FILE))
    {
        let _ = writeln!(file, "{user_id}");
    }
}

fn deny_429_id(grok_home: &Path) -> String {
    fs::read_to_string(grok_home.join(DENY_429_FILE))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn mock_fetch_document(grok_home: &Path) -> LimitsSnapshotDocument {
    let now = now_unix_ms();
    let mut doc = LimitsSnapshotDocument::empty(now);
    let previous = read_limits_snapshot_file(grok_home);
    let pool = xai_grok_login::SuperGrokPool::open(grok_home);
    let slots = pool.load_slots().unwrap_or_default();
    let deny = deny_429_id(grok_home);
    for slot in slots {
        if backoff_contains(grok_home, &slot.user_id) {
            if let Some(prev) = previous.as_ref().and_then(|d| {
                d.identities
                    .iter()
                    .find(|row| row.identity_id == slot.user_id)
                    .cloned()
            }) {
                doc.identities.push(prev);
            } else {
                doc.identities.push(LimitsSnapshotIdentity {
                    identity_id: slot.user_id,
                    usage_pct: None,
                    period_end: None,
                    period_type: None,
                    dollar_credits_cents: None,
                    grok_build_usage_pct: None,
                    is_unified_billing_user: None,
                    poll_outcome: POLL_OUTCOME_OTHER.into(),
                });
            }
            continue;
        }
        record_hit(grok_home, &slot.user_id);
        if !deny.is_empty() && slot.user_id == deny {
            mark_backoff(grok_home, &slot.user_id);
            doc.identities.push(LimitsSnapshotIdentity {
                identity_id: slot.user_id,
                usage_pct: None,
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: POLL_OUTCOME_OTHER.into(),
            });
            continue;
        }
        let used_pct = match slot.order {
            1 => 10.0,
            2 => 20.0,
            3 => 30.0,
            _ => 40.0,
        };
        doc.identities.push(LimitsSnapshotIdentity {
            identity_id: slot.user_id,
            usage_pct: Some(used_pct),
            period_end: Some("2026-12-18T19:25:00Z".into()),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            dollar_credits_cents: None,
            grok_build_usage_pct: None,
            is_unified_billing_user: Some(false),
            poll_outcome: POLL_OUTCOME_OK.into(),
        });
    }
    doc
}

fn snapshot_report(grok_home: &Path) -> PoolUsageReport {
    let now = Timestamp::now();
    stamp_leader(build_pool_usage_report(grok_home, now), grok_home)
}

/// Pool usage from the snapshot on disk, with the leader named honestly
/// (#303). Takes no lock and makes no network call.
pub fn pool_usage_snapshot_report(grok_home: &Path) -> PoolUsageReport {
    snapshot_report(grok_home)
}

pub(crate) fn stamp_leader(mut report: PoolUsageReport, grok_home: &Path) -> PoolUsageReport {
    let this_process = we_hold_leader_for(grok_home);
    report.leader.this_process = this_process;
    if this_process {
        report.leader.pid = std::process::id();
        report.leader.running = true;
        if let Some(since) = hold_since(grok_home) {
            report.leader.since = since;
        }
    } else {
        // Followers always name the live lock-file pid, or none when free (#303).
        match leader_from_lock_file(grok_home) {
            Some((pid, since)) => {
                report.leader.pid = pid;
                report.leader.running = true;
                if let Some(since) = since {
                    report.leader.since = since;
                }
            }
            None => {
                report.leader.pid = 0;
                report.leader.running = false;
            }
        }
    }
    report
}

/// The leader writes its pid into limits_leader.lock when it takes the file
/// lock. Returns that pid (and when it took the lock) when the process is
/// still alive and is not this process.
fn leader_from_lock_file(grok_home: &Path) -> Option<(u32, Option<Timestamp>)> {
    let path = leader_lock_path(grok_home);
    let pid: u32 = fs::read_to_string(&path).ok()?.trim().parse().ok()?;
    if pid == 0 || pid == std::process::id() || !pid_is_alive(pid) {
        return None;
    }
    let since = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| Timestamp::try_from(t).ok());
    Some((pid, since))
}

#[cfg(target_os = "linux")]
fn pid_is_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(not(target_os = "linux"))]
fn pid_is_alive(_pid: u32) -> bool {
    true
}

fn mark_live_poll(mut report: PoolUsageReport) -> PoolUsageReport {
    for account in &mut report.accounts {
        if account.reading == "shared_snapshot" {
            account.reading = "live_poll";
        }
    }
    report
}

async fn poll_fetch(grok_home: &Path) -> LimitsSnapshotDocument {
    if mock_enabled(grok_home) {
        mock_fetch_document(grok_home)
    } else {
        crate::extensions::billing::fetch_supergrok_credits_snapshot_document(
            grok_home,
            &proxy_base(),
            None,
            None,
            None,
        )
        .await
    }
}

fn report_from_coordinated(
    grok_home: &Path,
    now: Timestamp,
    coordinated: io::Result<(LimitsSnapshotRole, LimitsSnapshotDocument)>,
) -> PoolUsageReport {
    let live = matches!(
        coordinated,
        Ok((LimitsSnapshotRole::LeaderFetched, _))
            | Ok((LimitsSnapshotRole::UncoordinatedFetch, _))
    );
    if live {
        record_last_attempts_for_absent(grok_home);
    }
    let mut report = build_pool_usage_report(grok_home, now);
    if live {
        report = mark_live_poll(report);
    }
    stamp_leader(report, grok_home)
}

async fn leader_poll(grok_home: &Path, refresh: bool) -> PoolUsageReport {
    if snapshot_file_lock_held_elsewhere(grok_home) {
        return snapshot_report(grok_home);
    }
    let mode = if refresh {
        LimitsSnapshotMode::ForceRefresh
    } else {
        LimitsSnapshotMode::HonorTtl
    };
    let now_ms = now_unix_ms();
    let now = Timestamp::from_millisecond(now_ms as i64).unwrap_or_else(|_| Timestamp::now());
    let home = grok_home.to_path_buf();
    let coordinated = coordinate_limits_snapshot(grok_home, mode, now_ms, move || {
        let home = home.clone();
        async move { poll_fetch(&home).await }
    })
    .await;
    report_from_coordinated(grok_home, now, coordinated)
}

async fn leader_poll_immediate(grok_home: &Path) -> PoolUsageReport {
    if snapshot_file_lock_held_elsewhere(grok_home) {
        return snapshot_report(grok_home);
    }
    let now_ms = now_unix_ms();
    let now = Timestamp::from_millisecond(now_ms as i64).unwrap_or_else(|_| Timestamp::now());
    let home = grok_home.to_path_buf();
    let coordinated = coordinate_limits_snapshot_immediate(grok_home, now_ms, move || {
        let home = home.clone();
        async move { poll_fetch(&home).await }
    })
    .await;
    if let Err(err) = &coordinated {
        log_unpolled_account_poll_failure(grok_home, err);
    }
    // Record even when the snapshot save failed so the next HonorTtl,
    // hourly, or ForceRefresh request does not immediately poll again.
    record_last_attempts_for_absent(grok_home);
    report_from_coordinated(grok_home, now, coordinated)
}

fn log_unpolled_account_poll_failure(grok_home: &Path, err: &io::Error) {
    let absent = absent_pool_user_ids(grok_home);
    if absent.is_empty() {
        tracing::warn!(%err, "limits leader: unpolled-account poll failed");
        xai_grok_telemetry::unified_log::warn(
            "limits leader: unpolled-account poll failed",
            None,
            Some(serde_json::json!({ "error": err.to_string() })),
        );
        return;
    }
    for user_id in &absent {
        tracing::warn!(
            %err,
            user_id = %user_id,
            "limits leader: unpolled-account poll failed"
        );
        xai_grok_telemetry::unified_log::warn(
            "limits leader: unpolled-account poll failed",
            None,
            Some(serde_json::json!({ "error": err.to_string(), "user_id": user_id })),
        );
    }
}

fn log_last_poll_attempt_write_failure(err: &io::Error, user_ids: &[String]) {
    if user_ids.is_empty() {
        tracing::warn!(%err, "limits leader: last poll attempt write failed");
        xai_grok_telemetry::unified_log::warn(
            "limits leader: last poll attempt write failed",
            None,
            Some(serde_json::json!({ "error": err.to_string() })),
        );
        return;
    }
    for user_id in user_ids {
        tracing::warn!(
            %err,
            user_id = %user_id,
            "limits leader: last poll attempt write failed"
        );
        xai_grok_telemetry::unified_log::warn(
            "limits leader: last poll attempt write failed",
            None,
            Some(serde_json::json!({ "error": err.to_string(), "user_id": user_id })),
        );
    }
}

fn last_poll_attempt_path(grok_home: &Path) -> PathBuf {
    grok_home.join(LAST_POLL_ATTEMPT_FILE)
}

fn load_last_attempts(grok_home: &Path) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let Ok(text) = fs::read_to_string(last_poll_attempt_path(grok_home)) else {
        return map;
    };
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(user_id) = parts.next().filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(ms) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        map.insert(user_id.to_owned(), ms);
    }
    map
}

fn write_last_attempts(grok_home: &Path, map: &HashMap<String, u64>) {
    let path = last_poll_attempt_path(grok_home);
    let result = if map.is_empty() {
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    } else {
        let mut lines: Vec<(&str, u64)> = map.iter().map(|(id, ms)| (id.as_str(), *ms)).collect();
        lines.sort_by(|a, b| a.0.cmp(b.0));
        let body = lines
            .into_iter()
            .map(|(id, ms)| format!("{id} {ms}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, format!("{body}\n"))
    };
    if let Err(err) = result {
        let user_ids: Vec<String> = map.keys().cloned().collect();
        log_last_poll_attempt_write_failure(&err, &user_ids);
    }
}

fn snapshot_identity_ids(grok_home: &Path) -> HashSet<String> {
    read_limits_snapshot_file(grok_home)
        .map(|doc| {
            doc.identities
                .into_iter()
                .map(|row| row.identity_id)
                .collect()
        })
        .unwrap_or_default()
}

fn absent_pool_user_ids(grok_home: &Path) -> Vec<String> {
    let ids = snapshot_identity_ids(grok_home);
    xai_grok_login::SuperGrokPool::open(grok_home)
        .load_slots()
        .unwrap_or_default()
        .into_iter()
        .map(|slot| slot.user_id)
        .filter(|id| !id.is_empty() && !ids.contains(id))
        .collect()
}

fn last_attempt_is_fresh(attempt_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(attempt_ms) < SNAPSHOT_TTL.as_millis() as u64
}

fn absent_pool_accounts_need_immediate_poll(grok_home: &Path) -> bool {
    let absent = absent_pool_user_ids(grok_home);
    if absent.is_empty() {
        return false;
    }
    let attempts = load_last_attempts(grok_home);
    let now = now_unix_ms();
    absent.iter().any(|id| match attempts.get(id) {
        Some(ms) => !last_attempt_is_fresh(*ms, now),
        None => true,
    })
}

fn record_last_attempts_for_absent(grok_home: &Path) {
    let absent: HashSet<String> = absent_pool_user_ids(grok_home).into_iter().collect();
    let now = now_unix_ms();
    let mut attempts = load_last_attempts(grok_home);
    attempts.retain(|id, _| absent.contains(id));
    for id in &absent {
        attempts.insert(id.clone(), now);
    }
    write_last_attempts(grok_home, &attempts);
}

fn clear_last_attempt_for_absent_pool_slots(grok_home: &Path) {
    let absent: HashSet<String> = absent_pool_user_ids(grok_home).into_iter().collect();
    if absent.is_empty() {
        return;
    }
    let mut attempts = load_last_attempts(grok_home);
    let before = attempts.len();
    attempts.retain(|id, _| !absent.contains(id));
    if attempts.len() != before {
        write_last_attempts(grok_home, &attempts);
    }
}

fn is_io_timeout(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

fn notify_read_timeout() -> Duration {
    if cfg!(test) {
        GET_TIMEOUT
    } else {
        REFRESH_TIMEOUT
    }
}

/// Clear last-attempt lines for pool slots absent from the snapshot, then send
/// `{"refresh":true}` to the running limits leader. Login does not become the
/// leader. Write timeout is 2s; production read timeout is 32s.
pub fn notify_limits_leader_of_new_pool_account(grok_home: &Path) -> NotifyNewPoolAccount {
    clear_last_attempt_for_absent_pool_slots(grok_home);
    use std::os::unix::net::UnixStream;
    let mut stream = match UnixStream::connect(ask_socket_path(grok_home)) {
        Ok(stream) => stream,
        Err(_) => return NotifyNewPoolAccount::NoLeaderRunning,
    };
    if stream.set_write_timeout(Some(GET_TIMEOUT)).is_err()
        || stream
            .set_read_timeout(Some(notify_read_timeout()))
            .is_err()
    {
        return NotifyNewPoolAccount::UnreadableReply;
    }
    if let Err(err) = stream.write_all(b"{\"refresh\":true}\n") {
        return if is_io_timeout(&err) {
            NotifyNewPoolAccount::TimedOut
        } else {
            NotifyNewPoolAccount::UnreadableReply
        };
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    match stream.read_to_end(&mut buf) {
        Ok(_) => {}
        Err(err) if is_io_timeout(&err) => return NotifyNewPoolAccount::TimedOut,
        Err(_) => return NotifyNewPoolAccount::UnreadableReply,
    }
    if report_from_bytes(&buf).is_some() {
        NotifyNewPoolAccount::LeaderAccepted
    } else {
        NotifyNewPoolAccount::UnreadableReply
    }
}

async fn single_flight_poll(grok_home: &Path, refresh: bool) -> PoolUsageReport {
    let _gate = poll_gate().lock().await;
    if snapshot_file_lock_held_elsewhere(grok_home) {
        return snapshot_report(grok_home);
    }
    if absent_pool_accounts_need_immediate_poll(grok_home) {
        return leader_poll_immediate(grok_home).await;
    }
    if !refresh {
        if let Some(doc) = read_limits_snapshot_file(grok_home) {
            if !snapshot_is_stale(&doc, now_unix_ms()) {
                return snapshot_report(grok_home);
            }
        }
    }
    leader_poll(grok_home, refresh).await
}

fn ensure_poll_worker() {
    let mut slot = match poll_tx().lock() {
        Ok(slot) => slot,
        Err(poisoned) => poisoned.into_inner(),
    };
    if slot.is_some() {
        return;
    }
    // The ask-socket accept loop is a std thread. A worker spawned on the
    // caller's runtime would stall when that runtime is not polling.
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PollReq>();
    *slot = Some(tx);
    drop(slot);
    let _ = std::thread::Builder::new()
        .name("limits-pool-poll".into())
        .spawn(move || {
            rt.block_on(async move {
                while let Some(first) = rx.recv().await {
                    let mut refresh = first.refresh;
                    let home = first.home.clone();
                    let mut batch = vec![first];
                    while let Ok(more) = rx.try_recv() {
                        refresh |= more.refresh;
                        batch.push(more);
                    }
                    let report = single_flight_poll(&home, refresh).await;
                    for req in batch {
                        let _ = req.reply.send(report.clone());
                    }
                }
            });
        });
}

fn ask_poll_worker(grok_home: &Path, refresh: bool) -> Option<PoolUsageReport> {
    ensure_poll_worker();
    let tx = poll_tx().lock().ok().and_then(|g| g.clone())?;
    let (reply, rx) = tokio::sync::oneshot::channel();
    tx.send(PollReq {
        home: grok_home.to_path_buf(),
        refresh,
        reply,
    })
    .ok()?;
    rx.blocking_recv().ok()
}

fn install_handler_for(grok_home: PathBuf) {
    ensure_poll_worker();
    let home_for_handler = grok_home.clone();
    install_limits_pool_ask_handler(Arc::new(move |refresh| {
        let report = ask_poll_worker(&home_for_handler, refresh)
            .unwrap_or_else(|| snapshot_report(&home_for_handler));
        serde_json::to_vec(&report).unwrap_or_else(|_| b"{}".to_vec())
    }));
}

fn intern_period(raw: &str) -> &'static str {
    match raw {
        "weekly" => "weekly",
        "monthly" => "monthly",
        _ => "unknown",
    }
}

fn intern_pace(raw: &str) -> &'static str {
    match raw {
        "ahead" => "ahead",
        "behind" => "behind",
        "on_pace" => "on_pace",
        _ => "unknown",
    }
}

fn intern_reading(raw: &str) -> &'static str {
    match raw {
        "live_poll" => "live_poll",
        "shared_snapshot" => "shared_snapshot",
        "poll_failed" => "poll_failed",
        _ => "not_polled",
    }
}

fn intern_refresh_health(raw: &str) -> &'static str {
    match raw {
        "refresh_rejected" => "refresh_rejected",
        "refresh_backed_off" => "refresh_backed_off",
        _ => "ok",
    }
}

fn intern_mode(raw: &str) -> &'static str {
    if raw == "pooled" {
        "pooled"
    } else {
        "single_login"
    }
}

fn parse_ts(value: &serde_json::Value) -> Option<Timestamp> {
    match value {
        serde_json::Value::String(s) => s.parse().ok(),
        serde_json::Value::Number(n) => n
            .as_i64()
            .and_then(|ms| Timestamp::from_millisecond(ms).ok()),
        _ => None,
    }
}

fn account_from_json(value: &serde_json::Value) -> Option<PoolAccountUsage> {
    let obj = value.as_object()?;
    Some(PoolAccountUsage {
        order: obj.get("order").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        account: obj
            .get("account")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned(),
        plan: obj
            .get("plan")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        period: intern_period(obj.get("period").and_then(|v| v.as_str()).unwrap_or("")),
        used_pct: obj.get("used_pct").and_then(|v| v.as_f64()),
        remaining_pct: obj.get("remaining_pct").and_then(|v| v.as_i64()),
        expected_pct: obj.get("expected_pct").and_then(|v| v.as_f64()),
        pace: intern_pace(obj.get("pace").and_then(|v| v.as_str()).unwrap_or("")),
        pace_points: obj.get("pace_points").and_then(|v| v.as_i64()),
        next_reset: obj.get("next_reset").and_then(parse_ts),
        reading: intern_reading(obj.get("reading").and_then(|v| v.as_str()).unwrap_or("")),
        read_at: obj.get("read_at").and_then(parse_ts),
        rate_limited_until: obj.get("rate_limited_until").and_then(parse_ts),
        live: obj.get("live").and_then(|v| v.as_bool()).unwrap_or(false),
        refresh_health: intern_refresh_health(
            obj.get("refresh_health")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ),
        refresh_blocked_until: obj.get("refresh_blocked_until").and_then(parse_ts),
        refresh_blocked_reason: obj
            .get("refresh_blocked_reason")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        user_id: obj
            .get("user_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        principal_type: obj
            .get("principal_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        team_id: obj
            .get("team_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    })
}

fn report_from_bytes(buf: &[u8]) -> Option<PoolUsageReport> {
    let value: serde_json::Value = serde_json::from_slice(buf).ok()?;
    if value.get("kind").and_then(|v| v.as_str()) != Some("supergrok_pool_usage") {
        return None;
    }
    let accounts = value
        .get("accounts")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(account_from_json)
        .collect();
    let total_value = value
        .get("total")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let leader_value = value
        .get("leader")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let now = Timestamp::now();
    let generated_at = value.get("generated_at").and_then(parse_ts).unwrap_or(now);
    let snapshot = crate::auth::PoolTotalUsage {
        known_accounts: total_value
            .get("known_accounts")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        unknown_accounts: total_value
            .get("unknown_accounts")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        distinct_pools: total_value
            .get("distinct_pools")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        shared_unified_pool: total_value
            .get("shared_unified_pool")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        shared_team_id: total_value
            .get("shared_team_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        used_pct: total_value.get("used_pct").and_then(|v| v.as_f64()),
        expected_pct: total_value.get("expected_pct").and_then(|v| v.as_f64()),
        pace: intern_pace(
            total_value
                .get("pace")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ),
        pace_points: total_value.get("pace_points").and_then(|v| v.as_i64()),
        earliest_reset: total_value.get("earliest_reset").and_then(parse_ts),
        latest_reset: total_value.get("latest_reset").and_then(parse_ts),
        healthy_slots: total_value
            .get("healthy_slots")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        need_sign_in: total_value
            .get("need_sign_in")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
    };
    let leader_pid = leader_value
        .get("pid")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let leader = PoolUsageLeader {
        pid: leader_pid,
        running: leader_value
            .get("running")
            .and_then(|v| v.as_bool())
            .unwrap_or(leader_pid != 0),
        since: leader_value
            .get("since")
            .and_then(parse_ts)
            .unwrap_or(generated_at),
        this_process: leader_value
            .get("this_process")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    Some(PoolUsageReport {
        schema_version: "1",
        kind: "supergrok_pool_usage",
        mode: intern_mode(value.get("mode").and_then(|v| v.as_str()).unwrap_or("")),
        printout_not_billing_truth: value
            .get("printout_not_billing_truth")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        generated_at,
        accounts,
        total: snapshot,
        leader,
    })
}

fn ask_limits_socket(grok_home: &Path, refresh: bool) -> Option<PoolUsageReport> {
    use std::os::unix::net::UnixStream;
    let path = ask_socket_path(grok_home);
    let mut stream = UnixStream::connect(&path).ok()?;
    let timeout = if refresh {
        REFRESH_TIMEOUT
    } else {
        GET_TIMEOUT
    };
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(GET_TIMEOUT)).ok()?;
    let req = if refresh {
        "{\"refresh\":true}\n"
    } else {
        "{\"get\":\"pool_usage\"}\n"
    };
    stream.write_all(req.as_bytes()).ok()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).ok()?;
    report_from_bytes(&buf)
}

/// Poll every pool account (or serve from the leader) and return today's
/// [`PoolUsageReport`]. `refresh` true polls now; false uses a reading
/// younger than [`crate::auth::limits_snapshot_hub::SNAPSHOT_TTL_SECS`].
pub async fn limits_leader_report(grok_home: &std::path::Path, refresh: bool) -> PoolUsageReport {
    if let Some(report) = ask_limits_socket(grok_home, refresh) {
        return stamp_leader(report, grok_home);
    }
    if try_become_leader(grok_home) {
        install_handler_for(grok_home.to_path_buf());
        ensure_pool_refresh_worker(grok_home);
        let _ = ensure_limits_billing_ask_socket(grok_home);
        return single_flight_poll(grok_home, refresh).await;
    }
    if let Some(report) = ask_limits_socket(grok_home, refresh) {
        return stamp_leader(report, grok_home);
    }
    snapshot_report(grok_home)
}

/// How often the limits leader runs one live-slot token refresh plus one
/// HonorTtl full pool meter check. Explicit operator ForceRefresh (`/limits`,
/// `grok-oss limits refresh`) is not this tick.
pub(crate) const POOL_REFRESH_TICK: Duration = Duration::from_secs(SNAPSHOT_TTL_SECS);

fn pool_refresh_workers() -> &'static Mutex<std::collections::HashSet<PathBuf>> {
    static WORKERS: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Start the leader's proactive pool refresh (#328) once per grok home. The
/// worker runs only while this process holds the limits leader file lock, so
/// followers never call the identity provider from this path. Mock homes
/// (tests) and processes without a tokio runtime do not start it.
fn ensure_pool_refresh_worker(grok_home: &Path) {
    if mock_enabled(grok_home) || cfg!(test) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Ok(mut workers) = pool_refresh_workers().lock() else {
        return;
    };
    if !workers.insert(grok_home.to_path_buf()) {
        return;
    }
    drop(workers);
    let home = grok_home.to_path_buf();
    runtime.spawn(async move {
        while we_hold_leader_for(&home) {
            run_leader_pool_refresh_pass(&home).await;
            tokio::time::sleep(POOL_REFRESH_TICK).await;
        }
        if let Ok(mut workers) = pool_refresh_workers().lock() {
            workers.remove(&home);
        }
    });
}

struct MockHourlySlotRefresher;

#[async_trait::async_trait]
impl xai_grok_login::PoolSlotRefresher for MockHourlySlotRefresher {
    async fn refresh(
        &self,
        slot: &xai_grok_login::PoolSlot,
        refresh_token: Option<&str>,
    ) -> xai_grok_login::PoolRefreshResult {
        xai_grok_login::PoolRefreshResult::Refreshed {
            key: format!("hourly-refreshed-{}", slot.user_id),
            refresh_token: Some(format!(
                "hourly-rt-{}",
                refresh_token.unwrap_or(&slot.user_id)
            )),
        }
    }
}

fn log_pool_refresh_outcomes(
    pool: &xai_grok_login::SuperGrokPool,
    result: Result<Vec<(String, xai_grok_login::SlotRefreshOutcome)>, xai_grok_login::PoolError>,
) {
    match result {
        Ok(outcomes) => {
            let slots = pool.load_slots().unwrap_or_default();
            let slot_outcomes: Vec<serde_json::Value> = outcomes
                .iter()
                .filter_map(|(user_id, outcome)| {
                    let order = slots.iter().find(|row| row.user_id == *user_id)?.order;
                    Some(serde_json::json!({
                        "order": order,
                        "outcome": format!("{outcome:?}"),
                    }))
                })
                .collect();
            xai_grok_telemetry::unified_log::info(
                "limits leader: pool refresh pass",
                None,
                Some(serde_json::json!({ "slots": slot_outcomes })),
            );
            let refreshed = outcomes
                .iter()
                .filter(|(_, o)| *o == xai_grok_login::SlotRefreshOutcome::Refreshed)
                .count();
            if refreshed > 0 {
                tracing::info!(
                    refreshed,
                    "limits leader: refreshed pool slots before expiry"
                );
            }
        }
        Err(err) => tracing::warn!(%err, "limits leader: pool refresh pass failed"),
    }
}

/// One hourly pass: refresh each live slot token, then one HonorTtl full pool
/// meter check. Explicit operator ForceRefresh (`refresh == true`, `/limits`,
/// `grok-oss limits refresh`) is not this pass.
pub(crate) async fn run_leader_pool_refresh_pass(home: &Path) {
    let pool = xai_grok_login::SuperGrokPool::open(home);
    let now = Timestamp::now();
    let outcomes = if mock_enabled(home) {
        let refresher = MockHourlySlotRefresher;
        pool.refresh_live_slots(now, &refresher).await
    } else {
        // #330: the proactive pass sends each exchange through the pool leader too.
        let refresher = xai_grok_login::RoutedPoolSlotRefresher(
            crate::extensions::billing::pool_refresh_router(home),
        );
        pool.refresh_live_slots(now, &refresher).await
    };
    log_pool_refresh_outcomes(&pool, outcomes);
    let _ = single_flight_poll(home, false).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::limits_snapshot_hub::SharedSnapshotEnvGuard;
    use crate::auth::{
        LimitsSnapshotDocument, read_limits_snapshot_file, write_limits_snapshot_file,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn write_four_pool_accounts(home: &Path) {
        let rows: Vec<serde_json::Value> = (1u8..=4)
            .map(|order| {
                serde_json::json!({
                    "email": format!("user{order}@example.com"),
                    "user_id": format!("user-{order}"),
                    "order": order,
                })
            })
            .collect();
        fs::write(
            home.join("supergrok_pool.json"),
            serde_json::json!({ "slots": rows }).to_string(),
        )
        .expect("pool file");
        fs::write(home.join(MOCK_MARKER), b"1").expect("mock marker");
    }

    fn add_fifth_pool_account(home: &Path) {
        let path = home.join("supergrok_pool.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("pool file"))
                .expect("pool json");
        doc["slots"]
            .as_array_mut()
            .expect("slots")
            .push(serde_json::json!({
                "email": "user5@example.com",
                "user_id": "user-5",
                "order": 5,
            }));
        fs::write(&path, doc.to_string()).expect("write fifth slot");
    }

    fn seed_four_identity_fresh_snapshot(home: &Path) {
        let now = now_unix_ms();
        let mut doc = LimitsSnapshotDocument::empty(now);
        for order in 1u8..=4 {
            doc.identities.push(LimitsSnapshotIdentity {
                identity_id: format!("user-{order}"),
                usage_pct: Some(f64::from(order) * 10.0),
                period_end: Some("2026-12-18T19:25:00Z".into()),
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: Some(false),
                poll_outcome: POLL_OUTCOME_OK.into(),
            });
        }
        write_limits_snapshot_file(home, &doc).expect("seed four-identity snapshot");
    }

    fn block_snapshot_save(home: &Path) {
        let tmp = home.join("limits_snapshot.json").with_extension("json.tmp");
        fs::create_dir_all(&tmp).expect("block snapshot tmp");
    }

    #[derive(Clone, Default)]
    struct CapturedLogs(std::sync::Arc<Mutex<Vec<u8>>>);

    impl CapturedLogs {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|p| p.into_inner())).into_owned()
        }
    }

    impl Write for CapturedLogs {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
        type Writer = CapturedLogs;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn pool_row<'a>(report: &'a PoolUsageReport, user_id: &str) -> &'a PoolAccountUsage {
        report
            .accounts
            .iter()
            .find(|row| row.user_id.as_deref() == Some(user_id))
            .unwrap_or_else(|| panic!("expected pool row {user_id}"))
    }

    fn hit_count(home: &Path) -> usize {
        fs::read_to_string(home.join(HITS_LOG))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
    }

    fn hits_for(home: &Path, user_id: &str) -> usize {
        fs::read_to_string(home.join(HITS_LOG))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.trim() == user_id)
            .count()
    }

    fn spawn_child(home: &Path, test_name: &str, kind: &str) -> std::process::Output {
        Command::new(std::env::current_exe().expect("test bin"))
            .env("GROK_HOME", home)
            .env("GROK_LIMITS_LEADER_CHILD", kind)
            .env("GROK_SKIP_EDIT_VERIFY", "1")
            .args(["--exact", test_name, "--test-threads", "1"])
            .output()
            .expect("child process")
    }

    async fn run_child_body(kind: &str) {
        let home = PathBuf::from(std::env::var("GROK_HOME").expect("GROK_HOME"));
        let refresh = kind == "refresh" || kind == "force";
        let report = limits_leader_report(&home, refresh).await;
        let _ = fs::write(
            home.join("child_report.json"),
            serde_json::to_vec(&report).expect("child report"),
        );
        let _ = fs::write(home.join("child_pid"), std::process::id().to_string());
        if kind == "hold" {
            fs::write(home.join("child_ready"), b"1").expect("ready");
            for _ in 0..200 {
                if home.join("child_stop").is_file() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    fn child_kind() -> Option<String> {
        std::env::var("GROK_LIMITS_LEADER_CHILD").ok()
    }

    fn assert_child_ok(out: &std::process::Output, label: &str) {
        assert!(
            out.status.success(),
            "{label} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn only_the_limits_leader_calls_xai_with_many_sessions_open() {
        if let Some(kind) = child_kind() {
            run_child_body(&kind).await;
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let first = limits_leader_report(home, false).await;
        assert!(first.printout_not_billing_truth);
        assert_eq!(first.accounts.len(), 4);
        assert_eq!(hit_count(home), 4, "leader polls each pool account once");
        let mut children = Vec::new();
        for _ in 0..4 {
            children.push(spawn_child(
                home,
                "auth::limits_leader::tests::only_the_limits_leader_calls_xai_with_many_sessions_open",
                "get",
            ));
        }
        for child in &children {
            assert_child_ok(child, "session");
        }
        assert_eq!(
            hit_count(home),
            4,
            "other sessions must not call xAI; hits stay at one poll per account"
        );
        assert!(
            !home.join("leader.sock").exists(),
            "pool usage does not require leader.sock"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn limits_leader_polls_every_pool_account_once_per_hour() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, false).await;
        assert_eq!(hit_count(home), 4);
        let _ = limits_leader_report(home, false).await;
        assert_eq!(
            hit_count(home),
            4,
            "HonorTtl inside one hour must not poll again"
        );
        let mut doc = read_limits_snapshot_file(home).expect("snapshot");
        doc.fetched_at_unix_ms = now_unix_ms().saturating_sub((SNAPSHOT_TTL_SECS + 5) * 1000);
        write_limits_snapshot_file(home, &doc).expect("stale snapshot");
        let _ = limits_leader_report(home, false).await;
        assert_eq!(
            hit_count(home),
            8,
            "after the hour the leader polls every pool account once more"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn next_process_becomes_limits_leader_when_leader_exits() {
        if let Some(kind) = child_kind() {
            run_child_body(&kind).await;
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let child = spawn_child(
            home,
            "auth::limits_leader::tests::next_process_becomes_limits_leader_when_leader_exits",
            "force",
        );
        assert_child_ok(&child, "first leader");
        let first_pid: u32 = fs::read_to_string(home.join("child_pid"))
            .expect("child pid")
            .trim()
            .parse()
            .expect("pid");
        let report = limits_leader_report(home, false).await;
        assert!(
            report.leader.this_process,
            "this process must become the limits leader after the previous holder exits"
        );
        assert_ne!(report.leader.pid, first_pid);
        assert_eq!(
            hit_count(home),
            4,
            "successor must not poll while the snapshot is fresh"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dead_limits_socket_file_is_replaced_by_new_leader() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        fs::write(home.join(ASK_SOCKET_NAME), b"stale").expect("dead socket file");
        let report = limits_leader_report(home, false).await;
        assert_eq!(report.accounts.len(), 4);
        let mut stream = UnixStream::connect(ask_socket_path(home))
            .expect("new leader replaced the dead limits socket file");
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let mut buf = String::new();
        Read::read_to_string(&mut stream, &mut buf).expect("ask reply");
        assert!(
            buf.contains("supergrok_pool_usage")
                || buf.contains("user-1")
                || buf.contains("identities"),
            "successor socket must answer: {buf}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn limits_socket_is_mode_0600() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, false).await;
        let meta = fs::metadata(ask_socket_path(home)).expect("limits socket");
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "limits_billing_ask.sock must be mode 0600"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn old_binary_document_read_still_works_on_limits_socket() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, false).await;
        let mut stream = UnixStream::connect(ask_socket_path(home)).expect("ask socket");
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let mut buf = String::new();
        Read::read_to_string(&mut stream, &mut buf).expect("old document read");
        let doc: LimitsSnapshotDocument =
            serde_json::from_str(buf.trim()).expect("old binaries parse the snapshot document");
        assert!(
            !doc.identities.is_empty(),
            "old document-read must still return identities: {buf}"
        );
        assert!(
            buf.contains("user-1") || doc.identities.iter().any(|row| row.identity_id == "user-1"),
            "old document-read payload: {buf}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    // Grok OSS: a follower ForceRefresh while the live leader holds
    // limits_leader.lock must poll (snapshot older than 60 seconds), persist a
    // newer fetchedAtUnixMs, and return kind supergrok_pool_usage. The asking
    // process must not take the file lock. Empty-body connect still returns a
    // LimitsSnapshotDocument so old binaries still parse identities.
    async fn follower_force_refresh_while_leader_holds_the_file_lock_polls_and_persists_snapshot() {
        if let Some(kind) = child_kind() {
            run_child_body(&kind).await;
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);

        let first = limits_leader_report(home, false).await;
        assert!(
            first.printout_not_billing_truth,
            "grok-oss limits output is a client printout, not xAI billing truth"
        );
        assert_eq!(first.accounts.len(), 4);
        assert_eq!(hit_count(home), 4, "leader polls each pool account once");
        assert!(
            we_hold_leader_for(home),
            "this process is the limits leader holding the file lock"
        );

        let mut doc = read_limits_snapshot_file(home).expect("snapshot after first poll");
        let aged_at = now_unix_ms().saturating_sub(70_000);
        doc.fetched_at_unix_ms = aged_at;
        write_limits_snapshot_file(home, &doc)
            .expect("age snapshot past the 60-second ForceRefresh skip");

        let child = spawn_child(
            home,
            "auth::limits_leader::tests::follower_force_refresh_while_leader_holds_the_file_lock_polls_and_persists_snapshot",
            "refresh",
        );
        assert_child_ok(&child, "follower ForceRefresh");

        let child_pid: u32 = fs::read_to_string(home.join("child_pid"))
            .expect("child pid")
            .trim()
            .parse()
            .expect("pid");
        let lock_pid: u32 = fs::read_to_string(home.join(LEADER_LOCK_FILE_NAME))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert_ne!(
            lock_pid, child_pid,
            "the asking process must not take the limits leader file lock"
        );
        assert_eq!(
            lock_pid,
            std::process::id(),
            "the live leader still holds the file lock"
        );

        let child_raw = fs::read_to_string(home.join("child_report.json")).expect("child report");
        let child_json: serde_json::Value =
            serde_json::from_str(&child_raw).expect("child report json");
        assert_eq!(
            child_json.get("kind").and_then(|v| v.as_str()),
            Some("supergrok_pool_usage"),
            "follower ForceRefresh must return kind supergrok_pool_usage: {child_raw}"
        );
        assert_eq!(
            child_json
                .get("printout_not_billing_truth")
                .and_then(|v| v.as_bool()),
            Some(true),
            "grok-oss limits output is a client printout, not xAI billing truth"
        );
        assert_eq!(
            child_json
                .pointer("/leader/this_process")
                .and_then(|v| v.as_bool()),
            Some(false),
            "follower report must not name the asking process as the limits leader: {child_raw}"
        );

        assert_eq!(
            hit_count(home),
            8,
            "follower ForceRefresh while the leader holds the file lock must poll every pool account again"
        );
        let after = read_limits_snapshot_file(home).expect("snapshot after follower refresh");
        assert!(
            after.fetched_at_unix_ms > aged_at,
            "follower ForceRefresh must persist a newer fetchedAtUnixMs; aged {aged_at}, now {}",
            after.fetched_at_unix_ms
        );

        let mut stream = UnixStream::connect(ask_socket_path(home)).expect("empty-body ask socket");
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let mut buf = String::new();
        Read::read_to_string(&mut stream, &mut buf).expect("empty-body document read");
        let empty_doc: LimitsSnapshotDocument = serde_json::from_str(buf.trim())
            .expect("empty-body connect still returns a LimitsSnapshotDocument");
        assert!(
            !empty_doc.identities.is_empty(),
            "empty-body connect must still return identities: {buf}"
        );
        assert!(
            buf.contains("user-1")
                || empty_doc
                    .identities
                    .iter()
                    .any(|row| row.identity_id == "user-1"),
            "empty-body payload: {buf}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn leader_keeps_limits_snapshot_json_fresh_for_old_binaries() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, true).await;
        let doc = read_limits_snapshot_file(home).expect("limits_snapshot.json");
        assert!(!snapshot_is_stale(&doc, now_unix_ms()));
        assert_eq!(doc.identities.len(), 4);
        assert!(
            !doc.pool_accounts.is_empty(),
            "snapshot must carry pool_accounts for old binaries"
        );
        let raw = fs::read_to_string(home.join("limits_snapshot.json")).expect("snapshot json");
        assert!(
            !raw.to_ascii_lowercase().contains("access_token"),
            "snapshot must never store tokens"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn concurrent_refresh_requests_share_one_poll() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let home_a = home.to_path_buf();
        let home_b = home.to_path_buf();
        let left = tokio::spawn(async move { limits_leader_report(&home_a, true).await });
        let right = tokio::spawn(async move { limits_leader_report(&home_b, true).await });
        let left = left.await.expect("left join");
        let right = right.await.expect("right join");
        assert_eq!(left.accounts.len(), 4);
        assert_eq!(right.accounts.len(), 4);
        assert_eq!(
            hit_count(home),
            4,
            "concurrent refresh requests must share one poll"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn other_sessions_read_pool_usage_without_calling_xai() {
        if let Some(kind) = child_kind() {
            run_child_body(&kind).await;
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let leader = limits_leader_report(home, false).await;
        assert_eq!(hit_count(home), 4);
        let child = spawn_child(
            home,
            "auth::limits_leader::tests::other_sessions_read_pool_usage_without_calling_xai",
            "get",
        );
        assert_child_ok(&child, "other session");
        assert_eq!(hit_count(home), 4, "followers must not call xAI");
        let raw = fs::read_to_string(home.join("child_report.json")).expect("child report");
        assert!(
            raw.contains("supergrok_pool_usage"),
            "other session must receive pool usage JSON: {raw}"
        );
        assert!(leader.printout_not_billing_truth);
        let follower = limits_leader_report(home, false).await;
        assert!(
            follower
                .accounts
                .iter()
                .all(|a| a.reading != "live_poll" || we_hold_leader_for(home)),
            "follower readings stay on the shared snapshot when this process is not polling"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn force_refresh_polls_every_pool_account_once_even_with_many_sessions() {
        if let Some(kind) = child_kind() {
            run_child_body(&kind).await;
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, true).await;
        assert_eq!(hit_count(home), 4);
        let mut children = Vec::new();
        for _ in 0..3 {
            children.push(spawn_child(
                home,
                "auth::limits_leader::tests::force_refresh_polls_every_pool_account_once_even_with_many_sessions",
                "refresh",
            ));
        }
        for child in &children {
            assert_child_ok(child, "refresh session");
        }
        assert_eq!(
            hit_count(home),
            4,
            "force refresh with many sessions still polls each account once"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn pool_429_backs_off_only_that_account() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        fs::write(home.join(DENY_429_FILE), b"user-2").expect("429 account");
        let first = limits_leader_report(home, true).await;
        assert_eq!(
            hit_count(home),
            4,
            "first poll still hits every account once"
        );
        assert_eq!(hits_for(home, "user-2"), 1);
        let failed = first
            .accounts
            .iter()
            .find(|a| a.order == 2)
            .expect("user2 row");
        assert_eq!(failed.reading, "poll_failed");
        let second = limits_leader_report(home, true).await;
        assert_eq!(hits_for(home, "user-2"), 1, "429 must back off only user-2");
        assert!(
            hits_for(home, "user-1") >= 2,
            "other accounts still poll after a sibling 429"
        );
        assert!(
            hits_for(home, "user-3") >= 2 && hits_for(home, "user-4") >= 2,
            "user-3 and user-4 must not inherit user-2 backoff"
        );
        assert_eq!(second.accounts.len(), 4);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn pool_usage_works_without_the_agent_leader() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        assert!(!home.join("leader.sock").exists());
        let report = limits_leader_report(home, false).await;
        assert_eq!(report.kind, "supergrok_pool_usage");
        assert!(report.printout_not_billing_truth);
        assert_eq!(report.accounts.len(), 4);
        assert!(
            !home.join("leader.sock").exists(),
            "pool usage must work without the agent leader.sock"
        );
        assert!(
            home.join(LEADER_LOCK_FILE_NAME).exists(),
            "limits leader uses limits_leader.lock, not leader.sock"
        );
        let _ = AtomicU32::new(0).load(Ordering::SeqCst);
    }

    #[test]
    // Grok OSS: #302. A limits leader must not hang forever, holding limits_leader.lock, while another process holds the snapshot file lock. This diverges from upstream xAI because Grok OSS elects one limits leader per GROK_HOME.
    #[serial_test::serial]
    fn limits_leader_never_hangs_holding_the_leader_lock() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path().to_path_buf();
        let _env = SharedSnapshotEnvGuard::acquire(&home);
        let _wait = crate::auth::limits_snapshot_hub::SnapshotLockWaitEnvGuard::set(300);
        write_four_pool_accounts(&home);
        let stale_at = now_unix_ms().saturating_sub((SNAPSHOT_TTL_SECS + 5) * 1000);
        write_limits_snapshot_file(&home, &LimitsSnapshotDocument::empty(stale_at))
            .expect("stale snapshot");
        let lock_path = home.join(crate::auth::limits_snapshot_hub::LOCK_FILE_NAME);
        let holder = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .expect("snapshot lock file");
        holder
            .try_lock_exclusive()
            .expect("hold the snapshot file lock like another process");
        let (tx, rx) = std::sync::mpsc::channel();
        let body_home = home.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("runtime");
            let reports = rt.block_on(async move {
                let first = limits_leader_report(&body_home, false).await;
                let second = limits_leader_report(&body_home, false).await;
                (first, second)
            });
            let _ = tx.send(reports);
        });
        let (first, second) = rx.recv_timeout(Duration::from_secs(15)).expect(
            "limits_leader_report must return within its bound while another process holds the snapshot file lock",
        );
        assert!(first.printout_not_billing_truth);
        assert!(second.printout_not_billing_truth);
        assert_eq!(
            hit_count(&home),
            0,
            "no xAI poll while the snapshot file lock is held elsewhere"
        );
        let _ = holder.unlock();
    }

    #[test]
    // Grok OSS: #303. With no limits leader running, the pool printout must not name the calling process as the leader. This diverges from upstream xAI because Grok OSS elects one limits leader per GROK_HOME.
    #[serial_test::serial]
    fn limits_pool_without_a_leader_does_not_name_the_caller_as_leader() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);

        let report = stamp_leader(build_pool_usage_report(home, Timestamp::now()), home);
        assert!(!report.leader.this_process);
        assert_ne!(
            report.leader.pid,
            std::process::id(),
            "the caller is not the leader and must not be named as one"
        );
        assert_eq!(report.leader.pid, 0, "no leader is running");
        assert!(!report.leader.running, "no leader is running");

        // Another live process holds limits_leader.lock and named itself in it.
        // Test-only stand-in leader; killed and reaped at the end of this test.
        #[allow(clippy::disallowed_methods)]
        let mut other = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("stand-in leader process");
        let lock_path = home.join(LEADER_LOCK_FILE_NAME);
        fs::write(&lock_path, format!("{}\n", other.id())).expect("leader pid in lock file");
        let holder = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .expect("leader lock file");
        holder
            .try_lock_exclusive()
            .expect("hold limits_leader.lock like another process");
        let named = stamp_leader(build_pool_usage_report(home, Timestamp::now()), home);
        assert!(!named.leader.this_process);
        assert_eq!(named.leader.pid, other.id(), "names the real leader");
        assert!(named.leader.running);
        let _ = holder.unlock();
        let _ = other.kill();
        let _ = other.wait();
    }

    #[test]
    // Grok OSS: #303. stamp_leader must name the lock-file pid when this process
    // does not hold the file lock, even if the report did not assemble this pid.
    #[serial_test::serial]
    fn stamp_leader_names_lock_file_pid_when_this_process_does_not_hold() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);

        // Test-only stand-in leader; killed and reaped at the end of this test.
        #[allow(clippy::disallowed_methods)]
        let mut other = Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("stand-in leader process");
        let lock_path = home.join(LEADER_LOCK_FILE_NAME);
        fs::write(&lock_path, format!("{}\n", other.id())).expect("leader pid in lock file");
        let holder = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .expect("leader lock file");
        holder
            .try_lock_exclusive()
            .expect("hold limits_leader.lock like another process");

        let mut report = build_pool_usage_report(home, Timestamp::now());
        report.leader.pid = 0;
        report.leader.this_process = false;
        report.leader.running = false;
        assert_ne!(
            report.leader.pid,
            std::process::id(),
            "this test does not use the assemble-this-pid path"
        );

        let named = stamp_leader(report, home);
        assert!(!named.leader.this_process);
        assert_eq!(
            named.leader.pid,
            other.id(),
            "names the pid written in the lock file"
        );
        assert!(named.leader.running);

        let _ = holder.unlock();
        let _ = other.kill();
        let _ = other.wait();
    }

    #[test]
    // Grok OSS: one exclusive file lock holder per GROK_HOME. Two sequential
    // elections on the same home keep that one holder.
    #[serial_test::serial]
    fn ensure_limits_leader_elects_one_holder_among_two_homes_processes() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();

        ensure_limits_leader(home);
        assert!(
            we_hold_leader_for(home),
            "first call holds the limits leader file lock"
        );
        let first_pid: u32 = fs::read_to_string(home.join(LEADER_LOCK_FILE_NAME))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert_eq!(
            first_pid,
            std::process::id(),
            "first call names this process"
        );

        ensure_limits_leader(home);
        assert!(
            we_hold_leader_for(home),
            "second call still sees the same holder"
        );
        let second_pid: u32 = fs::read_to_string(home.join(LEADER_LOCK_FILE_NAME))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert_eq!(second_pid, first_pid, "exactly one holder of the file lock");

        let probe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(home.join(LEADER_LOCK_FILE_NAME))
            .expect("open the limits leader lock file");
        assert!(
            probe.try_lock_exclusive().is_err(),
            "a second handle cannot take the exclusive file lock"
        );
    }

    #[test]
    #[serial_test::serial]
    // Grok OSS: ensure_limits_leader must bind limits_billing_ask.sock and
    // serve pool usage without limits_leader_report. grok-oss limits output
    // is a client printout, not xAI billing truth. Age fetchedAtUnixMs past
    // 60 seconds between get and ForceRefresh so the 60-second skip stays.
    fn ensure_limits_leader_binds_ask_socket_and_serves_pool_usage_without_limits_leader_report() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);

        ensure_limits_leader(home);
        assert!(
            we_hold_leader_for(home),
            "ensure_limits_leader holds the limits leader file lock"
        );
        let lock_pid: u32 = fs::read_to_string(home.join(LEADER_LOCK_FILE_NAME))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert_eq!(
            lock_pid,
            std::process::id(),
            "lock file names this process as the limits leader"
        );

        let sock = ask_socket_path(home);
        let mut get_stream = UnixStream::connect(&sock).expect(
            "ensure_limits_leader must bind limits_billing_ask.sock without limits_leader_report",
        );
        get_stream.set_read_timeout(Some(GET_TIMEOUT)).ok();
        get_stream.set_write_timeout(Some(GET_TIMEOUT)).ok();
        get_stream
            .write_all(b"{\"get\":\"pool_usage\"}\n")
            .expect("write get pool_usage");
        let _ = get_stream.shutdown(std::net::Shutdown::Write);
        let mut get_buf = Vec::new();
        get_stream.read_to_end(&mut get_buf).expect("read get");
        let get_report = report_from_bytes(&get_buf).unwrap_or_else(|| {
            panic!(
                "get pool_usage must parse PoolUsageReport: {}",
                String::from_utf8_lossy(&get_buf)
            )
        });
        assert_eq!(get_report.kind, "supergrok_pool_usage");
        assert!(
            get_report.printout_not_billing_truth,
            "grok-oss limits output is a client printout, not xAI billing truth"
        );
        assert_eq!(get_report.accounts.len(), 4);
        assert!(
            !get_report.total.shared_unified_pool,
            "four mock accounts do not share one SuperGrok pool"
        );
        assert_eq!(
            hit_count(home),
            4,
            "get with an empty snapshot polls four accounts"
        );
        assert_eq!(
            lock_pid,
            std::process::id(),
            "the UnixStream get path must not take the limits leader file lock"
        );

        let mut aged = read_limits_snapshot_file(home).expect("snapshot after get");
        let aged_at = now_unix_ms().saturating_sub(70_000);
        aged.fetched_at_unix_ms = aged_at;
        write_limits_snapshot_file(home, &aged)
            .expect("age snapshot past the 60-second ForceRefresh skip");

        let mut refresh_stream = UnixStream::connect(&sock).expect("ask socket refresh");
        refresh_stream.set_read_timeout(Some(REFRESH_TIMEOUT)).ok();
        refresh_stream.set_write_timeout(Some(GET_TIMEOUT)).ok();
        refresh_stream
            .write_all(b"{\"refresh\":true}\n")
            .expect("write refresh");
        let _ = refresh_stream.shutdown(std::net::Shutdown::Write);
        let mut refresh_buf = Vec::new();
        refresh_stream
            .read_to_end(&mut refresh_buf)
            .expect("read refresh");
        let refresh_report = report_from_bytes(&refresh_buf).unwrap_or_else(|| {
            panic!(
                "refresh must parse PoolUsageReport: {}",
                String::from_utf8_lossy(&refresh_buf)
            )
        });
        assert_eq!(refresh_report.kind, "supergrok_pool_usage");
        assert!(
            refresh_report.printout_not_billing_truth,
            "grok-oss limits output is a client printout, not xAI billing truth"
        );
        assert_eq!(refresh_report.accounts.len(), 4);
        assert!(
            !refresh_report.total.shared_unified_pool,
            "four mock accounts do not share one SuperGrok pool"
        );
        let after = read_limits_snapshot_file(home).expect("snapshot after refresh");
        assert!(
            after.fetched_at_unix_ms > aged_at,
            "ForceRefresh must persist a newer fetchedAtUnixMs; aged {aged_at}, now {}",
            after.fetched_at_unix_ms
        );
        assert_eq!(
            hit_count(home),
            8,
            "get with empty snapshot polls four accounts, ForceRefresh polls four more"
        );
        assert!(
            we_hold_leader_for(home),
            "this process still holds the limits leader file lock after ask connects"
        );

        let mut empty_stream = UnixStream::connect(&sock).expect("empty-body ask socket");
        empty_stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .ok();
        let mut empty_buf = String::new();
        Read::read_to_string(&mut empty_stream, &mut empty_buf).expect("empty-body document read");
        let empty_doc: LimitsSnapshotDocument = serde_json::from_str(empty_buf.trim())
            .expect("empty-body connect still returns a LimitsSnapshotDocument");
        assert!(
            !empty_doc.identities.is_empty(),
            "empty-body connect must still return identities: {empty_buf}"
        );
        assert!(
            empty_buf.contains("user-1")
                || empty_doc
                    .identities
                    .iter()
                    .any(|row| row.identity_id == "user-1"),
            "empty-body payload: {empty_buf}"
        );
    }

    fn pool_jwt(issued: Timestamp, expires: Timestamp, nonce: &str) -> String {
        use base64::Engine;
        let b64 = |v: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        format!(
            "{}.{}.sig-{nonce}",
            b64(serde_json::json!({"alg": "none"})),
            b64(serde_json::json!({
                "iat": issued.as_second(),
                "exp": expires.as_second(),
                "n": nonce
            }))
        )
    }

    struct CountingSlotRefresher {
        calls: AtomicU32,
    }

    #[async_trait::async_trait]
    impl xai_grok_login::PoolSlotRefresher for CountingSlotRefresher {
        async fn refresh(
            &self,
            _slot: &xai_grok_login::PoolSlot,
            _refresh_token: Option<&str>,
        ) -> xai_grok_login::PoolRefreshResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            xai_grok_login::PoolRefreshResult::Failed {
                retry_after: None,
                reason: Some("count-only"),
            }
        }
    }

    fn seed_live_and_blocked_pool_slots(home: &Path) {
        let _force = xai_grok_test_support::EnvGuard::set(
            crate::auth::credentials_store::FORCE_FILE_ENV,
            "1",
        );
        let pool = xai_grok_login::SuperGrokPool::open(home);
        let now = Timestamp::now();
        let lifetime = jiff::SignedDuration::from_secs(6 * 3600);
        for order in 1u8..=4 {
            let user_id = format!("user-{order}");
            pool.add_account(
                &crate::auth::GrokAuth {
                    key: pool_jwt(now, now + lifetime, &format!("s{order}-0")),
                    user_id: user_id.clone(),
                    email: Some(format!("user{order}@example.com")),
                    refresh_token: Some(format!("rt-{order}-0")),
                    principal_type: Some("User".into()),
                    principal_id: Some(format!("principal-{order}")),
                    team_id: Some("team-hourly".into()),
                    ..crate::auth::GrokAuth::default()
                },
                &[],
            )
            .expect("seed pool slot");
        }
        pool.set_refresh_block("user-3", now + lifetime, "rejected")
            .expect("dead slot");
        pool.set_refresh_block(
            "user-4",
            now + jiff::SignedDuration::from_mins(20),
            "failed",
        )
        .expect("backed-off slot");
        fs::write(home.join(MOCK_MARKER), b"1").expect("mock marker");
    }

    fn stored_key(home: &Path, user_id: &str) -> String {
        xai_grok_login::SuperGrokPool::open(home)
            .load_for_use(&[])
            .expect("load pool")
            .into_iter()
            .find(|row| row.slot.user_id == user_id)
            .map(|row| row.key)
            .expect("slot key")
    }

    #[test]
    #[serial_test::serial]
    fn pool_refresh_tick_is_one_hour() {
        if child_kind().is_some() {
            return;
        }
        assert_eq!(
            POOL_REFRESH_TICK,
            Duration::from_secs(3600),
            "the limits leader hourly pool pass runs once an hour"
        );
        assert_eq!(
            SNAPSHOT_TTL_SECS, 3600,
            "HonorTtl snapshot window stays one hour"
        );
        assert_eq!(
            POOL_REFRESH_TICK,
            Duration::from_secs(SNAPSHOT_TTL_SECS),
            "the hourly token pass and HonorTtl meter check share one hour"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn hourly_pool_pass_refreshes_each_live_slot_token() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        seed_live_and_blocked_pool_slots(home);
        let pool = xai_grok_login::SuperGrokPool::open(home);
        let now = Timestamp::now();
        let counting = CountingSlotRefresher {
            calls: AtomicU32::new(0),
        };
        let due_outcomes = pool
            .refresh_due_slots(now, &counting)
            .await
            .expect("refresh_due_slots");
        let live_due: Vec<_> = due_outcomes
            .iter()
            .filter(|(id, _)| id == "user-1" || id == "user-2")
            .collect();
        assert!(
            live_due
                .iter()
                .all(|(_, outcome)| *outcome == xai_grok_login::SlotRefreshOutcome::NotDue),
            "refresh_due_slots must return NotDue for live slots that are not yet at 80% of lifetime: {due_outcomes:?}"
        );
        assert_eq!(
            counting.calls.load(Ordering::SeqCst),
            0,
            "refresh_due_slots must not call the identity provider for those live slots"
        );
        let key1_before = stored_key(home, "user-1");
        let key2_before = stored_key(home, "user-2");
        let key3_before = stored_key(home, "user-3");
        let key4_before = stored_key(home, "user-4");
        run_leader_pool_refresh_pass(home).await;
        let key1_after = stored_key(home, "user-1");
        let key2_after = stored_key(home, "user-2");
        assert_ne!(
            key1_after, key1_before,
            "hourly pass must refresh live slot user-1 even when refresh_due_slots returned NotDue"
        );
        assert_ne!(
            key2_after, key2_before,
            "hourly pass must refresh live slot user-2 even when refresh_due_slots returned NotDue"
        );
        assert_eq!(
            stored_key(home, "user-3"),
            key3_before,
            "hourly pass must not refresh a Dead slot"
        );
        assert_eq!(
            stored_key(home, "user-4"),
            key4_before,
            "hourly pass must not refresh a BackedOff slot"
        );
        let slots = pool.load_slots().expect("slots after hourly pass");
        for slot in &slots {
            let sign_in = slot.sign_in.as_ref().expect("principal fields stay");
            let n = slot.user_id.strip_prefix("user-").expect("seeded user id");
            let expected_principal = format!("principal-{n}");
            assert_eq!(sign_in.principal_type.as_deref(), Some("User"));
            assert_eq!(
                sign_in.principal_id.as_deref(),
                Some(expected_principal.as_str())
            );
            assert_eq!(sign_in.team_id.as_deref(), Some("team-hourly"));
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn hourly_pool_pass_honors_snapshot_ttl_for_meter_fetch() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, false).await;
        assert_eq!(
            hit_count(home),
            4,
            "first HonorTtl poll hits each account once"
        );
        run_leader_pool_refresh_pass(home).await;
        assert_eq!(
            hit_count(home),
            4,
            "hourly HonorTtl pass must not poll pool meters again while the snapshot is younger than one hour"
        );
        let mut doc = read_limits_snapshot_file(home).expect("snapshot");
        doc.fetched_at_unix_ms = now_unix_ms().saturating_sub((SNAPSHOT_TTL_SECS + 5) * 1000);
        write_limits_snapshot_file(home, &doc).expect("stale snapshot");
        run_leader_pool_refresh_pass(home).await;
        assert_eq!(
            hit_count(home),
            8,
            "after the hour the hourly HonorTtl pass polls every pool account once more"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn operator_force_refresh_bypasses_hourly_meter_cap() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let _ = limits_leader_report(home, false).await;
        assert_eq!(hit_count(home), 4);
        run_leader_pool_refresh_pass(home).await;
        assert_eq!(
            hit_count(home),
            4,
            "hourly HonorTtl pass must not poll again inside the hour"
        );
        let mut doc = read_limits_snapshot_file(home).expect("snapshot");
        let aged_at = now_unix_ms().saturating_sub(90_000);
        doc.fetched_at_unix_ms = aged_at;
        write_limits_snapshot_file(home, &doc)
            .expect("age snapshot past the 60-second ForceRefresh skip, still within one hour");
        run_leader_pool_refresh_pass(home).await;
        assert_eq!(
            hit_count(home),
            4,
            "HonorTtl still inside the hour must not poll after a 90-second age"
        );
        let _ = limits_leader_report(home, true).await;
        assert_eq!(
            hit_count(home),
            8,
            "explicit operator ForceRefresh (/limits, grok-oss limits refresh) must fetch even when the snapshot is younger than one hour"
        );
        let after = read_limits_snapshot_file(home).expect("snapshot after ForceRefresh");
        assert!(
            after.fetched_at_unix_ms > aged_at,
            "ForceRefresh must persist a newer fetchedAtUnixMs"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn newly_added_pool_account_is_polled_and_shown_while_snapshot_is_fresh() {
        if child_kind().is_some() {
            return;
        }

        // Case 1: ForceRefresh while the snapshot is younger than 60 seconds.
        {
            let tmp = tempfile::TempDir::new().expect("temp home");
            let home = tmp.path();
            let _env = SharedSnapshotEnvGuard::acquire(home);
            write_four_pool_accounts(home);
            let first = limits_leader_report(home, false).await;
            assert_eq!(first.accounts.len(), 4);
            assert_eq!(hits_for(home, "user-5"), 0);
            add_fifth_pool_account(home);
            let snap = read_limits_snapshot_file(home).expect("snapshot");
            assert!(
                now_unix_ms().saturating_sub(snap.fetched_at_unix_ms) < 60_000,
                "case 1 needs the snapshot still inside the ForceRefresh 60-second skip"
            );
            assert!(
                snap.identities
                    .iter()
                    .all(|row| row.identity_id != "user-5"),
                "case 1 snapshot must still lack user-5"
            );
            let report = limits_leader_report(home, true).await;
            let fifth = pool_row(&report, "user-5");
            assert!(
                hits_for(home, "user-5") >= 1,
                "ForceRefresh must poll a pool account added while the snapshot is still fresh: hits={}",
                hits_for(home, "user-5")
            );
            assert_ne!(
                fifth.reading, "not_polled",
                "user-5 must not stay not_polled after ForceRefresh: {fifth:?}"
            );
            assert_eq!(
                fifth.used_pct,
                Some(40.0),
                "mock order 5 used_pct is 40.0: {fifth:?}"
            );
        }

        // Case 2: hourly HonorTtl pass while the snapshot still has only four identities.
        {
            let tmp = tempfile::TempDir::new().expect("temp home");
            let home = tmp.path();
            let _env = SharedSnapshotEnvGuard::acquire(home);
            write_four_pool_accounts(home);
            let first = limits_leader_report(home, false).await;
            assert_eq!(first.accounts.len(), 4);
            add_fifth_pool_account(home);
            let snap = read_limits_snapshot_file(home).expect("snapshot");
            assert!(
                snap.identities
                    .iter()
                    .all(|row| row.identity_id != "user-5"),
                "case 2 snapshot must still lack user-5"
            );
            assert!(
                !snapshot_is_stale(&snap, now_unix_ms()),
                "case 2 snapshot must still be younger than one hour"
            );
            run_leader_pool_refresh_pass(home).await;
            let report = pool_usage_snapshot_report(home);
            let fifth = pool_row(&report, "user-5");
            assert!(
                hits_for(home, "user-5") >= 1,
                "hourly HonorTtl pass must poll a pool account already in the pool file and absent from a still-fresh snapshot: hits={}",
                hits_for(home, "user-5")
            );
            assert_ne!(
                fifth.reading, "not_polled",
                "user-5 must not stay not_polled after the hourly pass: {fifth:?}"
            );
            assert_eq!(
                fifth.used_pct,
                Some(40.0),
                "mock order 5 used_pct is 40.0: {fifth:?}"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn notify_new_pool_account_returns_no_leader_running_when_connect_fails() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        add_fifth_pool_account(home);
        fs::write(home.join(LAST_POLL_ATTEMPT_FILE), "user-5 1\n").expect("last-attempt");
        let result = notify_limits_leader_of_new_pool_account(home);
        assert_eq!(result, NotifyNewPoolAccount::NoLeaderRunning);
        let leftover = fs::read_to_string(home.join(LAST_POLL_ATTEMPT_FILE)).unwrap_or_default();
        assert!(
            !leftover
                .lines()
                .any(|line| line.split_whitespace().next() == Some("user-5")),
            "notify must clear last-attempt for absent pool slots before connect: {leftover}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn notify_new_pool_account_returns_timed_out_when_leader_does_not_reply() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        let listener = UnixListener::bind(ask_socket_path(home)).expect("bind ask socket");
        let _hold = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(30));
                drop(stream);
            }
        });
        let result = notify_limits_leader_of_new_pool_account(home);
        assert_eq!(result, NotifyNewPoolAccount::TimedOut);
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn unpolled_account_poll_path_and_last_attempt_write_log_failures() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        add_fifth_pool_account(home);
        seed_four_identity_fresh_snapshot(home);
        block_snapshot_save(home);
        fs::create_dir_all(home.join(LAST_POLL_ATTEMPT_FILE)).expect("block last-attempt write");

        let logs = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let _ = limits_leader_report(home, false).await;

        let text = logs.text();
        assert!(
            text.contains("unpolled-account poll failed"),
            "must log unpolled-account poll failure, log was:\n{text}"
        );
        assert!(
            text.contains("last poll attempt write failed"),
            "must log last-attempt write failure, log was:\n{text}"
        );
        assert!(
            text.contains("user-5"),
            "must log user_id user-5, log was:\n{text}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn last_poll_attempt_recorded_when_snapshot_save_fails() {
        if child_kind().is_some() {
            return;
        }
        let tmp = tempfile::TempDir::new().expect("temp home");
        let home = tmp.path();
        let _env = SharedSnapshotEnvGuard::acquire(home);
        write_four_pool_accounts(home);
        add_fifth_pool_account(home);
        seed_four_identity_fresh_snapshot(home);
        block_snapshot_save(home);

        let _ = limits_leader_report(home, false).await;

        let text = fs::read_to_string(home.join(LAST_POLL_ATTEMPT_FILE)).unwrap_or_default();
        let recorded = text.lines().any(|line| {
            let mut parts = line.split_whitespace();
            parts.next() == Some("user-5")
                && parts.next().is_some_and(|ms| ms.parse::<u64>().is_ok())
        });
        assert!(
            recorded,
            "failed snapshot save must still record last-attempt for user-5: {text:?}"
        );
    }
}
