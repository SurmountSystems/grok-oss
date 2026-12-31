//! SuperGrok included billing poll history (S1 credits), process + durable.
//!
//! Each successful `GET .../billing?format=credits` appends a sample per
//! SuperGrok `identity_id`. A pure detector marks included debit unproven
//! when included %, SuperGrok dollar extras, and optional Grok Build product %
//! stay flat across enough polls over a minimum wall-clock window.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use fs2::FileExt;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::pins::grok_home_path;

/// One successful S1 sample for one SuperGrok principal.
#[derive(Debug, Clone, PartialEq)]
pub struct IncludedPollSample {
    /// Wall time when the poll completed (UTC).
    pub ts: Timestamp,
    /// Top-level `creditUsagePercent` from credits config.
    pub credit_usage_percent: f64,
    /// `productUsage` entry for `PRODUCT_GROK_BUILD` when present.
    pub build_usage_percent: Option<f64>,
    /// SuperGrok Extra Usage Credits (`prepaidBalance.val`) when present.
    pub prepaid_balance_cents: Option<i64>,
}

/// Default minimum successful polls before flat-poll evidence can fire.
pub const DEFAULT_MIN_POLLS: usize = 2;

/// Default minimum span between first and last sample in the detector window.
pub const DEFAULT_MIN_WINDOW: Duration = Duration::from_secs(30);

/// Cap ring length per identity (oldest dropped).
pub const RING_CAP: usize = 32;

/// Subdir under `$GROK_HOME` (mirrors `rate_limits/` / `exhausted_credits/`).
pub const DURABLE_SUBDIR: &str = "included_poll_history";

static POLL_HISTORY_BY_IDENTITY: Mutex<BTreeMap<String, VecDeque<IncludedPollSample>>> =
    Mutex::new(BTreeMap::new());

/// Select the most recent poll suffix that spans at least `min_window` and has
/// at least `min_polls` samples. Returns `None` when evidence is too thin.
pub fn recent_flat_candidate_window(
    samples: &[IncludedPollSample],
    min_polls: usize,
    min_window: Duration,
) -> Option<&[IncludedPollSample]> {
    if min_polls < 2 || samples.len() < min_polls {
        return None;
    }
    let last_idx = samples.len() - 1;
    let last = samples.get(last_idx)?;
    let mut start_idx = None;
    for i in (0..last_idx).rev() {
        let sample = samples.get(i)?;
        let span = Duration::from_secs((last.ts - sample.ts).unsigned_abs().as_secs());
        if span >= min_window {
            start_idx = Some(i);
            break;
        }
    }
    let start_idx = start_idx?;
    let window = samples.get(start_idx..=last_idx)?;
    if window.len() < min_polls {
        return None;
    }
    Some(window)
}

/// True when SuperGrok included % (and any observed Build / extras) stayed flat
/// across a recent multi-poll window of at least `min_window`.
pub fn included_debit_unproven(
    samples: &[IncludedPollSample],
    min_polls: usize,
    min_window: Duration,
) -> bool {
    let Some(window) = recent_flat_candidate_window(samples, min_polls, min_window) else {
        return false;
    };
    let Some(first) = window.first() else {
        return false;
    };
    let Some(rest) = window.get(1..) else {
        return false;
    };
    for s in rest {
        if !float_same(s.credit_usage_percent, first.credit_usage_percent) {
            return false;
        }
        if optional_f64_stepped(first.build_usage_percent, s.build_usage_percent) {
            return false;
        }
        if optional_i64_stepped(first.prepaid_balance_cents, s.prepaid_balance_cents) {
            return false;
        }
    }
    true
}

fn float_same(a: f64, b: f64) -> bool {
    a == b
}

fn optional_f64_stepped(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => !float_same(x, y),
        _ => false,
    }
}

fn optional_i64_stepped(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x != y,
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DurableSample {
    ts_unix_ms: i64,
    credit_usage_percent: f64,
    #[serde(default)]
    build_usage_percent: Option<f64>,
    #[serde(default)]
    prepaid_balance_cents: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DurableFile {
    identity_id: String,
    samples: Vec<DurableSample>,
}

fn sample_to_durable(s: &IncludedPollSample) -> DurableSample {
    DurableSample {
        ts_unix_ms: s.ts.as_millisecond(),
        credit_usage_percent: s.credit_usage_percent,
        build_usage_percent: s.build_usage_percent,
        prepaid_balance_cents: s.prepaid_balance_cents,
    }
}

fn sample_from_durable(d: &DurableSample) -> IncludedPollSample {
    let ts = Timestamp::from_millisecond(d.ts_unix_ms).unwrap_or(Timestamp::UNIX_EPOCH);
    IncludedPollSample {
        ts,
        credit_usage_percent: d.credit_usage_percent,
        build_usage_percent: d.build_usage_percent,
        prepaid_balance_cents: d.prepaid_balance_cents,
    }
}

fn durable_dir() -> PathBuf {
    grok_home_path().join(DURABLE_SUBDIR)
}

fn safe_identity_filename(identity_id: &str) -> String {
    let safe: String = identity_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        "unknown".into()
    } else if safe.len() > 120 {
        safe.chars().take(120).collect()
    } else {
        safe
    }
}

/// Path of the durable history file for `identity_id` under current `$GROK_HOME`.
pub fn durable_path_for(identity_id: &str) -> PathBuf {
    durable_dir().join(format!("{}.json", safe_identity_filename(identity_id)))
}

/// Openable store root for multi-process poll history (file lock backed).
#[derive(Debug, Clone)]
pub struct IncludedPollHistoryStore {
    root: PathBuf,
}

impl IncludedPollHistoryStore {
    /// Store under `grok_home/included_poll_history`.
    pub fn open(grok_home: impl AsRef<Path>) -> std::io::Result<Self> {
        let root = grok_home.as_ref().join(DURABLE_SUBDIR);
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path_for(&self, identity_id: &str) -> PathBuf {
        self.root
            .join(format!("{}.json", safe_identity_filename(identity_id)))
    }

    /// Append a sample for one identity (file lock merge + cap). No process map.
    pub fn record(&self, identity_id: &str, sample: IncludedPollSample) -> std::io::Result<()> {
        let id = identity_id.trim();
        if id.is_empty() {
            return Ok(());
        }
        let path = self.path_for(id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        file.lock_exclusive()?;
        let mut ring = read_ring_from_file(&mut file, id);
        if let Some(prev) = ring.back() {
            log_poll_delta_if_stepped(id, prev, &sample);
        }
        ring.push_back(sample);
        while ring.len() > RING_CAP {
            ring.pop_front();
        }
        write_ring_to_file(&mut file, id, &ring)?;
        let _ = file.unlock();
        Ok(())
    }

    /// Load ring for one identity (oldest to newest). Empty if never polled.
    pub fn history_for(&self, identity_id: &str) -> Vec<IncludedPollSample> {
        let id = identity_id.trim();
        if id.is_empty() {
            return Vec::new();
        }
        let path = self.path_for(id);
        load_ring_at_path(&path, id)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    /// Flat-poll evidence across all identity files under this store.
    pub fn flat_evidence(&self, min_polls: usize, min_window: Duration) -> FlatPollEvidence {
        for id in list_identity_ids_in_dir(&self.root) {
            let samples = self.history_for(&id);
            let ev = flat_poll_evidence_for_samples(&samples, min_polls, min_window);
            if ev.unproven {
                return ev;
            }
        }
        FlatPollEvidence::default()
    }
}

fn process_default_root() -> PathBuf {
    durable_dir()
}

fn read_ring_from_file(file: &mut File, identity_id: &str) -> VecDeque<IncludedPollSample> {
    file.seek(SeekFrom::Start(0)).ok();
    let mut buf = String::new();
    if file.read_to_string(&mut buf).is_err() || buf.trim().is_empty() {
        return VecDeque::new();
    }
    match serde_json::from_str::<DurableFile>(buf.trim()) {
        Ok(df) => {
            let _ = df.identity_id;
            let _ = identity_id;
            df.samples.iter().map(sample_from_durable).collect()
        }
        Err(_) => VecDeque::new(),
    }
}

fn write_ring_to_file(
    file: &mut File,
    identity_id: &str,
    ring: &VecDeque<IncludedPollSample>,
) -> std::io::Result<()> {
    let df = DurableFile {
        identity_id: identity_id.to_owned(),
        samples: ring.iter().map(sample_to_durable).collect(),
    };
    let data = serde_json::to_vec_pretty(&df)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(&data)?;
    file.sync_all()?;
    Ok(())
}

fn load_ring_at_path(path: &Path, identity_id: &str) -> Option<VecDeque<IncludedPollSample>> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(false)
        .open(path)
        .ok()?;
    file.lock_shared().ok()?;
    let ring = read_ring_from_file(&mut file, identity_id);
    let _ = file.unlock();
    Some(ring)
}

fn list_identity_ids_in_dir(dir: &Path) -> Vec<String> {
    let mut out = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    for ent in entries.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(mut file) = File::open(&path) {
            let mut buf = String::new();
            if file.read_to_string(&mut buf).is_ok()
                && let Ok(df) = serde_json::from_str::<DurableFile>(buf.trim())
            {
                let id = df.identity_id.trim();
                if !id.is_empty() {
                    out.insert(id.to_owned());
                    continue;
                }
            }
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && !stem.is_empty()
        {
            out.insert(stem.to_owned());
        }
    }
    out.into_iter().collect()
}

fn clear_durable_dir_at(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for ent in entries.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let _ = fs::remove_file(path);
        }
    }
}

fn durable_record_and_mirror(identity_id: &str, sample: IncludedPollSample) {
    let store = match IncludedPollHistoryStore::open(grok_home_path()) {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!(
                error = %e,
                "included_poll_history: could not open durable dir; process ring only"
            );
            let mut map = POLL_HISTORY_BY_IDENTITY
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let ring = map.entry(identity_id.to_owned()).or_default();
            if let Some(prev) = ring.back() {
                log_poll_delta_if_stepped(identity_id, prev, &sample);
            }
            ring.push_back(sample);
            while ring.len() > RING_CAP {
                ring.pop_front();
            }
            return;
        }
    };
    if let Err(e) = store.record(identity_id, sample.clone()) {
        tracing::debug!(
            error = %e,
            identity_id,
            "included_poll_history: durable record failed; process ring only"
        );
        let mut map = POLL_HISTORY_BY_IDENTITY
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let ring = map.entry(identity_id.to_owned()).or_default();
        if let Some(prev) = ring.back() {
            log_poll_delta_if_stepped(identity_id, prev, &sample);
        }
        ring.push_back(sample);
        while ring.len() > RING_CAP {
            ring.pop_front();
        }
        return;
    }
    let samples = store.history_for(identity_id);
    let mut map = POLL_HISTORY_BY_IDENTITY
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    map.insert(identity_id.to_owned(), samples.into_iter().collect());
}

fn load_durable_into_process(identity_id: &str) -> Vec<IncludedPollSample> {
    let path = durable_path_for(identity_id);
    let disk = load_ring_at_path(&path, identity_id).unwrap_or_default();
    let mut map = POLL_HISTORY_BY_IDENTITY
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if disk.is_empty() {
        return map
            .get(identity_id)
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default();
    }
    map.insert(identity_id.to_owned(), disk.clone());
    disk.into_iter().collect()
}

/// Append a poll sample for one SuperGrok principal (process + durable).
pub fn record_included_poll_sample(identity_id: &str, sample: IncludedPollSample) {
    let id = identity_id.trim();
    if id.is_empty() {
        return;
    }
    durable_record_and_mirror(id, sample);
}

/// Record a sample stamped with `Timestamp::now()`.
pub fn record_included_poll_now(
    identity_id: &str,
    credit_usage_percent: f64,
    build_usage_percent: Option<f64>,
    prepaid_balance_cents: Option<i64>,
) {
    record_included_poll_sample(
        identity_id,
        IncludedPollSample {
            ts: Timestamp::now(),
            credit_usage_percent,
            build_usage_percent,
            prepaid_balance_cents,
        },
    );
}

fn log_poll_delta_if_stepped(
    identity_id: &str,
    prev: &IncludedPollSample,
    next: &IncludedPollSample,
) {
    let included_stepped = !float_same(prev.credit_usage_percent, next.credit_usage_percent);
    let build_stepped = optional_f64_stepped(prev.build_usage_percent, next.build_usage_percent);
    let dollar_credits_stepped =
        optional_i64_stepped(prev.prepaid_balance_cents, next.prepaid_balance_cents);
    if !(included_stepped || build_stepped || dollar_credits_stepped) {
        return;
    }
    tracing::info!(
        target: "xai_grok_shell::auth",
        identity_id,
        prev_credit_usage_percent = prev.credit_usage_percent,
        next_credit_usage_percent = next.credit_usage_percent,
        prev_build_usage_percent = ?prev.build_usage_percent,
        next_build_usage_percent = ?next.build_usage_percent,
        prev_prepaid_balance_cents = ?prev.prepaid_balance_cents,
        next_prepaid_balance_cents = ?next.prepaid_balance_cents,
        "billing: poll_delta"
    );
}

/// Snapshot of one identity's poll ring (oldest to newest). Empty if never polled.
pub fn included_poll_history_for(identity_id: &str) -> Vec<IncludedPollSample> {
    let id = identity_id.trim();
    if id.is_empty() {
        return Vec::new();
    }
    load_durable_into_process(id)
}

/// Which SuperGrok meters were observed flat in a flat-poll window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlatPollEvidence {
    pub unproven: bool,
    pub observed_build: bool,
    pub observed_dollar_credits: bool,
}

/// Pure evidence for one sample series.
pub fn flat_poll_evidence_for_samples(
    samples: &[IncludedPollSample],
    min_polls: usize,
    min_window: Duration,
) -> FlatPollEvidence {
    if !included_debit_unproven(samples, min_polls, min_window) {
        return FlatPollEvidence::default();
    }
    let Some(window) = recent_flat_candidate_window(samples, min_polls, min_window) else {
        return FlatPollEvidence::default();
    };
    let observed_build = window.iter().all(|s| s.build_usage_percent.is_some());
    let observed_dollar_credits = window.iter().all(|s| s.prepaid_balance_cents.is_some());
    FlatPollEvidence {
        unproven: true,
        observed_build,
        observed_dollar_credits,
    }
}

/// Flat-poll evidence from process + durable history (default thresholds).
pub fn flat_poll_evidence_from_history() -> FlatPollEvidence {
    flat_poll_evidence_from_history_with(DEFAULT_MIN_POLLS, DEFAULT_MIN_WINDOW)
}

/// Like [`flat_poll_evidence_from_history`] with explicit thresholds.
pub fn flat_poll_evidence_from_history_with(
    min_polls: usize,
    min_window: Duration,
) -> FlatPollEvidence {
    let mut ids: BTreeSet<String> = {
        let map = POLL_HISTORY_BY_IDENTITY
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.keys().cloned().collect()
    };
    for id in list_identity_ids_in_dir(&process_default_root()) {
        ids.insert(id);
    }
    for id in ids {
        let samples = included_poll_history_for(&id);
        let ev = flat_poll_evidence_for_samples(&samples, min_polls, min_window);
        if ev.unproven {
            return ev;
        }
    }
    FlatPollEvidence::default()
}

/// True when any SuperGrok identity's history meets default flat-poll criteria.
pub fn flat_poll_unproven_debit_from_history() -> bool {
    flat_poll_evidence_from_history().unproven
}

/// Like [`flat_poll_unproven_debit_from_history`] with explicit thresholds.
pub fn flat_poll_unproven_debit_from_history_with(min_polls: usize, min_window: Duration) -> bool {
    flat_poll_evidence_from_history_with(min_polls, min_window).unproven
}

/// Clear process poll history and durable files under current `$GROK_HOME`.
pub fn clear_included_poll_history() {
    POLL_HISTORY_BY_IDENTITY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
    clear_durable_dir_at(&process_default_root());
}

/// Clear process ring only; leave durable files.
pub fn clear_process_included_poll_history_only() {
    POLL_HISTORY_BY_IDENTITY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample(secs: i64, pct: f64) -> IncludedPollSample {
        IncludedPollSample {
            ts: Timestamp::from_second(secs).expect("ts"),
            credit_usage_percent: pct,
            build_usage_percent: None,
            prepaid_balance_cents: None,
        }
    }

    #[test]
    fn flat_poll_fires_when_window_met_and_clears_on_step() {
        let flat = [sample(100, 12.0), sample(140, 12.0)];
        assert!(included_debit_unproven(
            &flat,
            DEFAULT_MIN_POLLS,
            DEFAULT_MIN_WINDOW
        ));
        let stepped = [sample(100, 12.0), sample(140, 13.0)];
        assert!(!included_debit_unproven(
            &stepped,
            DEFAULT_MIN_POLLS,
            DEFAULT_MIN_WINDOW
        ));
    }

    #[test]
    fn durable_store_persists_samples_across_handles() {
        let dir = TempDir::new().expect("tempdir");
        let a = IncludedPollHistoryStore::open(dir.path()).expect("open a");
        let b = IncludedPollHistoryStore::open(dir.path()).expect("open b");
        a.record("id-1", sample(100, 10.0)).expect("record 1");
        b.record("id-1", sample(145, 10.0)).expect("record 2");
        let ev = a.flat_evidence(DEFAULT_MIN_POLLS, DEFAULT_MIN_WINDOW);
        assert!(ev.unproven);
    }
}
