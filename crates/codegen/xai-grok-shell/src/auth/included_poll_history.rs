//! SuperGrok included billing poll history (S1 credits), process + durable.
//!
//! Delegated to [`grok_pool_limits::poll_history`].

#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::Mutex;
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
use grok_pool_limits::poll_history::RING_CAP;
#[cfg(test)]
use jiff::Timestamp;

pub use grok_pool_limits::poll_history::{
    DEFAULT_MIN_POLLS, DEFAULT_MIN_WINDOW, DURABLE_SUBDIR, FlatPollEvidence,
    IncludedPollHistoryStore, IncludedPollSample, clear_included_poll_history,
    clear_process_included_poll_history_only, flat_poll_evidence_for_samples,
    flat_poll_evidence_from_history, flat_poll_evidence_from_history_with,
    flat_poll_unproven_debit_from_history, flat_poll_unproven_debit_from_history_with,
    included_debit_unproven, included_poll_history_for, recent_flat_candidate_window,
    record_included_poll_now, record_included_poll_sample,
};

/// Path of the durable file for `identity_id` under current `$GROK_HOME` (tests).
#[cfg(test)]
fn durable_path_for_test(identity_id: &str) -> PathBuf {
    grok_pool_limits::poll_history::durable_path_for(identity_id)
}

/// Serialize tests that mutate process-global poll history.
///
/// Isolates this thread's grok home to a temp dir so durable writes never touch the
/// operator's real home. Clears process + durable before and after `f`.
#[cfg(test)]
pub fn with_history_lock<R>(f: impl FnOnce() -> R) -> R {
    use tempfile::TempDir;

    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let dir = TempDir::new().expect("temp GROK_HOME for included poll history tests");
    // This thread's home only: a process-wide GROK_HOME would race tests on other threads.
    let _home = xai_dirs::set_thread_grok_home_for_tests(dir.path());
    clear_included_poll_history();
    let out = f();
    clear_included_poll_history();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).expect("valid unix ts")
    }

    fn sample(
        secs: i64,
        pct: f64,
        build: Option<f64>,
        dollar_credits: Option<i64>,
    ) -> IncludedPollSample {
        IncludedPollSample {
            ts: ts(secs),
            credit_usage_percent: pct,
            build_usage_percent: build,
            prepaid_balance_cents: dollar_credits,
        }
    }

    /// Named contract: flat included % + flat SuperGrok $ extras → unproven.
    #[test]
    fn poll_history_marks_flat_when_included_and_dollar_credits_unchanged() {
        let samples = vec![
            sample(1_000, 65.0, Some(54.0), Some(10029)),
            sample(1_060, 65.0, Some(54.0), Some(10029)),
        ];
        assert!(
            included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "two polls 60s apart with same included % and extras must mark flat"
        );
    }

    /// Named contract: included % step clears flat (debit at least observed).
    #[test]
    fn poll_history_clears_flat_when_included_pct_steps() {
        let samples = vec![
            sample(1_000, 65.0, Some(54.0), Some(10029)),
            sample(1_060, 66.5, Some(54.0), Some(10029)),
        ];
        assert!(
            !included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "included % step must clear flat-poll unproven"
        );
    }

    /// Named contract: Grok Build productUsage step clears flat even if top-level % flat.
    #[test]
    fn poll_history_clears_flat_when_build_product_usage_steps() {
        let samples = vec![
            sample(1_000, 65.0, Some(54.0), Some(10029)),
            sample(1_060, 65.0, Some(55.2), Some(10029)),
        ];
        assert!(
            !included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "Build product % step must clear flat even when creditUsagePercent is flat"
        );
    }

    /// Named contract: SuperGrok $ extras drop clears flat.
    #[test]
    fn poll_history_clears_flat_when_dollar_credits_cents_drop() {
        let samples = vec![
            sample(1_000, 100.0, Some(80.0), Some(10029)),
            sample(1_060, 100.0, Some(80.0), Some(9900)),
        ];
        assert!(
            !included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "extras cents drop must clear flat-poll unproven"
        );
    }

    #[test]
    fn not_flat_when_fewer_than_min_polls() {
        let samples = vec![sample(1_000, 65.0, None, Some(100))];
        assert!(!included_debit_unproven(
            &samples,
            2,
            Duration::from_secs(0)
        ));
    }

    #[test]
    fn not_flat_when_window_too_short() {
        let samples = vec![
            sample(1_000, 65.0, None, Some(100)),
            sample(1_010, 65.0, None, Some(100)),
        ];
        assert!(
            !included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "10s span must not satisfy 30s min_window"
        );
    }

    /// Named contract (C4 multipoll under load): many dense samples a few
    /// seconds apart with free SuperGrok period % flat for ≥30s wall must mark
    /// unproven debit. Looking only at the last two points (often ~2s apart)
    /// used to miss this and hide ticket evidence.
    #[test]
    fn dense_high_frequency_flat_series_marks_unproven_when_wall_spans_min_window() {
        // 20 samples, 2s apart → 38s wall, all free period 6.0%.
        let samples: Vec<_> = (0..20)
            .map(|i| sample(1_000 + i * 2, 6.0, None, Some(10029)))
            .collect();
        assert!(
            included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "dense multipoll flat free-period series spanning ≥30s must mark unproven"
        );
        let ev = flat_poll_evidence_for_samples(&samples, 2, Duration::from_secs(30));
        assert!(ev.unproven);
        assert!(!ev.observed_build, "Build never on wire in this series");
        assert!(
            ev.observed_dollar_credits,
            "extras present on every dense sample"
        );
    }

    /// Named contract: dense series that only recently stepped must clear.
    #[test]
    fn dense_flat_then_step_in_recent_window_clears_unproven() {
        let mut samples: Vec<_> = (0..15)
            .map(|i| sample(1_000 + i * 2, 6.0, None, Some(10029)))
            .collect();
        // Last two seconds: free period steps to 7% (still dense).
        samples.push(sample(1_000 + 15 * 2, 7.0, None, Some(10029)));
        samples.push(sample(1_000 + 16 * 2, 7.0, None, Some(10029)));
        // Recent 30s window still includes the 6→7 step.
        assert!(
            !included_debit_unproven(&samples, 2, Duration::from_secs(30)),
            "step inside the recent min_window must clear flat-poll unproven"
        );
    }

    #[test]
    fn process_ring_feeds_flat_from_history() {
        with_history_lock(|| {
            record_included_poll_sample("team-a", sample(1_000, 65.0, None, Some(500)));
            record_included_poll_sample("team-a", sample(1_060, 65.0, None, Some(500)));
            assert!(
                flat_poll_unproven_debit_from_history_with(2, Duration::from_secs(30)),
                "process history with flat meters must surface unproven debit"
            );
            // Step included % → clear.
            record_included_poll_sample("team-a", sample(1_120, 70.0, None, Some(500)));
            assert!(
                !flat_poll_unproven_debit_from_history_with(2, Duration::from_secs(30)),
                "latest window with step must not stay flat"
            );
        });
    }

    #[test]
    fn empty_identity_is_noop() {
        with_history_lock(|| {
            record_included_poll_sample("  ", sample(1_000, 1.0, None, None));
            assert!(included_poll_history_for("  ").is_empty());
        });
    }

    /// Named contract (Issue 1): included-only flat series → unproven but
    /// observed_build / observed_dollar_credits false (honesty must not claim them).
    #[test]
    fn flat_evidence_included_only_does_not_mark_build_or_dollar_credits_observed() {
        let samples = vec![
            sample(1_000, 65.0, None, None),
            sample(1_060, 65.0, None, None),
        ];
        let ev = flat_poll_evidence_for_samples(&samples, 2, Duration::from_secs(30));
        assert!(ev.unproven, "included-only flat must still be unproven");
        assert!(
            !ev.observed_build,
            "Build never on wire → not observed flat"
        );
        assert!(
            !ev.observed_dollar_credits,
            "extras never on wire → not observed flat"
        );
    }

    /// Full dogfood-shaped series: all three meters observed flat.
    #[test]
    fn flat_evidence_all_meters_observed_when_present() {
        let samples = vec![
            sample(1_000, 65.0, Some(54.0), Some(10029)),
            sample(1_060, 65.0, Some(54.0), Some(10029)),
        ];
        let ev = flat_poll_evidence_for_samples(&samples, 2, Duration::from_secs(30));
        assert!(ev.unproven);
        assert!(ev.observed_build);
        assert!(ev.observed_dollar_credits);
    }

    /// Named contract: two store handles (two processes) share samples on disk.
    #[test]
    fn two_store_handles_share_poll_samples() {
        let dir = tempfile::TempDir::new().expect("temp grok home");
        let a = IncludedPollHistoryStore::open(dir.path()).expect("open a");
        let b = IncludedPollHistoryStore::open(dir.path()).expect("open b");
        a.record("team-shared", sample(1_000, 65.0, Some(54.0), Some(10029)))
            .expect("record a");
        let from_b = b.history_for("team-shared");
        assert_eq!(
            from_b.len(),
            1,
            "peer B must load A's sample from durable file"
        );
        assert_eq!(from_b[0].credit_usage_percent, 65.0);
        b.record("team-shared", sample(1_060, 65.0, Some(54.0), Some(10029)))
            .expect("record b");
        let from_a = a.history_for("team-shared");
        assert_eq!(from_a.len(), 2, "A must see B's second sample");
        let ev = a.flat_evidence(2, Duration::from_secs(30));
        assert!(
            ev.unproven && ev.observed_build && ev.observed_dollar_credits,
            "flat evidence must fire across two store handles"
        );
        // No secrets: file is JSON with only meters + identity_id.
        let path = dir.path().join(DURABLE_SUBDIR).join("team-shared.json");
        let body = fs::read_to_string(&path).expect("read durable");
        assert!(body.contains("credit_usage_percent"));
        assert!(body.contains("identity_id"));
        assert!(
            !body.to_ascii_lowercase().contains("token")
                && !body.to_ascii_lowercase().contains("bearer")
                && !body.contains("sk-"),
            "durable poll history must not store secrets: {body}"
        );
    }

    /// Named contract: cold process (empty process map) sees prior process
    /// samples via `$GROK_HOME` and can surface flat after a second spaced poll.
    #[test]
    fn cold_process_surfaces_flat_from_prior_process_disk() {
        with_history_lock(|| {
            // Process 1: one poll only (not enough for flat alone).
            record_included_poll_sample("team-cold", sample(1_000, 65.0, Some(54.0), Some(10029)));
            assert!(
                durable_path_for_test("team-cold").is_file(),
                "record must write under $GROK_HOME/{DURABLE_SUBDIR}"
            );
            assert!(
                !flat_poll_unproven_debit_from_history_with(2, Duration::from_secs(30)),
                "single sample must not invent flat"
            );

            // Simulate process exit / cold CLI: drop process ring only.
            clear_process_included_poll_history_only();
            assert!(
                included_poll_history_for("team-cold").len() == 1,
                "cold process must load the prior sample from disk"
            );

            // Process 2: second spaced poll with same meters.
            record_included_poll_sample("team-cold", sample(1_060, 65.0, Some(54.0), Some(10029)));
            // Cold evidence path also scans disk when process map was empty
            // before the second record; after record process is warm — clear
            // process again and require disk-only evidence.
            clear_process_included_poll_history_only();
            assert!(
                flat_poll_unproven_debit_from_history_with(2, Duration::from_secs(30)),
                "cold process must surface flat when multi-sample series lives only on disk"
            );
        });
    }

    /// Ring cap preserved on durable write.
    #[test]
    fn durable_ring_caps_at_thirty_two() {
        let dir = tempfile::TempDir::new().expect("temp");
        let store = IncludedPollHistoryStore::open(dir.path()).expect("open");
        for i in 0..40 {
            store
                .record("cap-id", sample(1_000 + i, 50.0, None, None))
                .expect("record");
        }
        let hist = store.history_for("cap-id");
        assert_eq!(hist.len(), RING_CAP, "durable ring must cap at {RING_CAP}");
        assert_eq!(hist[0].ts, ts(1_000 + 8), "oldest kept is sample index 8");
    }
}
