use std::time::Duration;

use xai_grok_sampling_types::SentCredential;

use super::{AuthRetryDecision, AuthRetrySchedule};
use crate::util::dual_clock::DualClock;

/// `now` shifted `wall_ahead` on the wall clock only, the pattern a suspend leaves behind (monotonic pauses, wall keeps advancing).
fn after_suspend(base: DualClock, wall_ahead: Duration) -> DualClock {
    DualClock {
        mono: base.mono,
        wall: base.wall + wall_ahead,
    }
}

/// Pins the exact schedule.
/// Guards against the `from_millis(1000)` mistake, where the 1000 became the exponent base and real delays came out as 1s, 16m40s, and 11.57 days.
#[test]
fn schedule_is_one_two_four_seconds_then_exhausted() {
    let mut schedule = AuthRetrySchedule::new();
    let steps: Vec<_> = (0..3)
        .map(|_| schedule.on_recovered_401(SentCredential::Sent))
        .collect();
    assert_eq!(
        steps,
        vec![
            AuthRetryDecision::Backoff {
                attempt: 1,
                delay: Duration::from_secs(1)
            },
            AuthRetryDecision::Backoff {
                attempt: 2,
                delay: Duration::from_secs(2)
            },
            AuthRetryDecision::Backoff {
                attempt: 3,
                delay: Duration::from_secs(4)
            },
        ],
    );
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Sent),
        AuthRetryDecision::Exhausted,
    );
    assert_eq!(schedule.incident_counts(), (4, 4));
}

/// `SentCredential::Unknown` charges the budget like an authenticated 401, failing closed toward terminating.
/// It is not reported as a proven credential rejection.
#[test]
fn unknown_credential_charges_but_is_not_counted_authenticated() {
    let mut schedule = AuthRetrySchedule::new();
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Unknown),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
    );
    assert_eq!(schedule.incident_counts(), (1, 0));
}

/// Expected escalating pace for the `i`-th (1-indexed) uncharged resubmit:
/// 1s, 2s, 4s, … capped at [`AuthRetrySchedule::UNCHARGED_PACE_CAP`].
fn expected_uncharged_delay(i: u32) -> Duration {
    (Duration::from_millis(500) * 2u32.pow(i.min(20))).min(AuthRetrySchedule::UNCHARGED_PACE_CAP)
}

/// Rule: a credential-less 401 never consumes a budget slot; only the runaway guard bounds it.
#[test]
fn missing_credential_never_charges_until_runaway_guard() {
    let mut schedule = AuthRetrySchedule::new();
    for i in 1..=AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS {
        assert_eq!(
            schedule.on_recovered_401(SentCredential::Missing),
            AuthRetryDecision::UnchargedResubmit {
                resubmit: i,
                delay: expected_uncharged_delay(i)
            },
        );
    }
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Missing),
        AuthRetryDecision::RunawayGuard {
            rejections: AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS + 1
        },
    );
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Sent),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
        "the credentialed budget must be untouched throughout"
    );
}

/// A success resets everything: the escalating delays, the attempt numbering, and the runaway counter all restart.
/// A 200 proves the session is not running away, so a productive multi-day turn can never accumulate into the guard.
#[test]
fn success_resets_budget_and_uncharged_counter() {
    let mut schedule = AuthRetrySchedule::new();
    schedule.on_recovered_401(SentCredential::Sent);
    schedule.on_recovered_401(SentCredential::Sent);
    for _ in 0..AuthRetrySchedule::MAX_UNCHARGED_RESUBMITS {
        schedule.on_recovered_401(SentCredential::Missing);
    }
    schedule.reset_on_success();
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Missing),
        AuthRetryDecision::UnchargedResubmit {
            resubmit: 1,
            delay: Duration::from_secs(1)
        },
    );
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Sent),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
    );
}

/// Rule: an Api 5xx closes the charged incident but must not un-park.
#[test]
fn reset_incident_keeping_park_preserves_uncharged_state() {
    let mut schedule = AuthRetrySchedule::new();
    schedule.on_recovered_401(SentCredential::Missing);
    schedule.on_recovered_401(SentCredential::Missing);
    schedule.on_recovered_401(SentCredential::Sent);
    schedule.reset_incident_keeping_park();
    assert!(schedule.is_parked(), "the park must survive");
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Missing),
        AuthRetryDecision::UnchargedResubmit {
            resubmit: 3,
            delay: expected_uncharged_delay(3)
        },
        "uncharged counter and pace must survive"
    );
    assert_eq!(
        schedule.on_recovered_401(SentCredential::Sent),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
        "the charged incident restarts"
    );
}

/// Rule: the uncharged counter survives a suspend reset (the guard exists to span sleep cycles).
#[test]
fn suspend_reset_preserves_uncharged_counter() {
    let mut schedule = AuthRetrySchedule::new();
    let start = DualClock::now();
    schedule.on_recovered_401_at(SentCredential::Missing, start);
    schedule.on_recovered_401_at(SentCredential::Missing, start);
    schedule.on_recovered_401_at(SentCredential::Sent, start);

    let woke = after_suspend(start, Duration::from_secs(16 * 60));
    assert!(schedule.reset_if_incident_spans_suspend_at(woke));
    assert_eq!(
        schedule.on_recovered_401_at(SentCredential::Missing, woke),
        AuthRetryDecision::UnchargedResubmit {
            resubmit: 3,
            delay: expected_uncharged_delay(3)
        },
    );
    assert_eq!(
        schedule.on_recovered_401_at(SentCredential::Sent, woke),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
        "post-suspend 401 starts a fresh incident instead of exhausting"
    );
}

/// Suspend resets are capped until a success: a fault that persists across wakes must eventually exhaust instead of retrying forever.
/// A success restores the cap.
#[test]
fn suspend_resets_cap_without_success_and_rearm_on_success() {
    let mut schedule = AuthRetrySchedule::new();
    let mut now = DualClock::now();
    for _ in 0..AuthRetrySchedule::MAX_SUSPEND_RESETS {
        schedule.on_recovered_401_at(SentCredential::Sent, now);
        now = after_suspend(now, Duration::from_secs(16 * 60));
        assert!(schedule.reset_if_incident_spans_suspend_at(now));
    }
    schedule.on_recovered_401_at(SentCredential::Sent, now);
    now = after_suspend(now, Duration::from_secs(16 * 60));
    assert!(
        !schedule.reset_if_incident_spans_suspend_at(now),
        "reset {} must be refused: the budget is now allowed to exhaust",
        AuthRetrySchedule::MAX_SUSPEND_RESETS + 1
    );

    schedule.reset_on_success();
    schedule.on_recovered_401_at(SentCredential::Sent, now);
    now = after_suspend(now, Duration::from_secs(16 * 60));
    assert!(
        schedule.reset_if_incident_spans_suspend_at(now),
        "a success re-arms the suspend-reset cap"
    );
}

/// No suspend, no reset: wall drift below the suspend threshold (NTP jitter) and a schedule with no open incident are both no-ops.
#[test]
fn suspend_reset_requires_open_incident_and_real_drift() {
    let mut schedule = AuthRetrySchedule::new();
    let start = DualClock::now();
    assert!(
        !schedule
            .reset_if_incident_spans_suspend_at(after_suspend(start, Duration::from_secs(3600))),
        "no open incident: nothing to reset"
    );
    schedule.on_recovered_401_at(SentCredential::Sent, start);
    assert!(
        !schedule.reset_if_incident_spans_suspend_at(after_suspend(start, Duration::from_secs(5))),
        "5s wall drift is NTP-jitter territory, not a suspend"
    );
    assert_eq!(
        schedule.on_recovered_401_at(SentCredential::Sent, start),
        AuthRetryDecision::Backoff {
            attempt: 2,
            delay: Duration::from_secs(2)
        },
        "the failed reset checks must not charge the budget"
    );
}

/// Hard-expired OIDC manager (nothing wire-valid) for pace tests; tempdir must outlive it.
fn expired_manager_for_pace() -> (
    tempfile::TempDir,
    std::sync::Arc<xai_grok_login::AuthManager>,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let am = std::sync::Arc::new(xai_grok_login::AuthManager::new(
        dir.path(),
        xai_grok_login::GrokComConfig::default(),
    ));
    am.hot_swap(xai_grok_login::GrokAuth {
        key: "expired-key".into(),
        auth_mode: xai_grok_login::AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)),
        ..xai_grok_login::GrokAuth::test_default()
    });
    (dir, am)
}

/// Rule: a token landing mid-wait wakes the pace early. Non-xAI-authority
/// builds hold the full delay — the resolver stamps nothing to rescue.
#[tokio::test(start_paused = true)]
async fn pace_early_wake_on_token_landing_returns_promptly() {
    use xai_grok_login::backend::{ActiveAuthBackend, AuthBackend};
    let (_dir, am) = expired_manager_for_pace();
    let started = tokio::time::Instant::now();
    let waker = am.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        waker.hot_swap(xai_grok_login::GrokAuth {
            key: "fresh-key".into(),
            auth_mode: xai_grok_login::AuthMode::Oidc,
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..xai_grok_login::GrokAuth::test_default()
        });
        waker.refresh_notifier().notify_waiters();
    });
    let delay = Duration::from_secs(15);
    super::pace_uncharged_resubmit(super::RecoveredStore::SessionToken, Some(&am), delay).await;
    let elapsed = started.elapsed();
    if ActiveAuthBackend::default().is_xai_authority() {
        assert!(
            elapsed < Duration::from_secs(1),
            "token landed at 100ms; pace must return promptly, took {elapsed:?}"
        );
    } else {
        assert!(
            elapsed >= delay,
            "a token the resolver will not stamp must not release the pace, took {elapsed:?}"
        );
    }
}

/// Rule: early release matches the resolver's stamping predicate — an already-wire-valid
/// token is not slept on, but a non-xAI authority (which stamps nothing) never releases early.
#[tokio::test(start_paused = true)]
async fn pace_release_matches_resolver_authority_predicate() {
    use xai_grok_login::backend::{ActiveAuthBackend, AuthBackend};
    let (_dir, am) = expired_manager_for_pace();
    // A cursor.com issuer keeps `current_wire_valid()` `Some` under both builds,
    // so only the authority predicate separates the branches.
    am.hot_swap(xai_grok_login::GrokAuth {
        key: "fresh-key".into(),
        auth_mode: xai_grok_login::AuthMode::Oidc,
        oidc_issuer: Some("https://cursor.com".into()),
        expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
        ..xai_grok_login::GrokAuth::test_default()
    });
    let started = tokio::time::Instant::now();
    super::pace_uncharged_resubmit(
        super::RecoveredStore::SessionToken,
        Some(&am),
        AuthRetrySchedule::UNCHARGED_PACE_CAP,
    )
    .await;
    let elapsed = started.elapsed();
    if ActiveAuthBackend::default().is_xai_authority() {
        assert!(
            elapsed < Duration::from_secs(1),
            "a wire-valid token must end the pace immediately, took {elapsed:?}"
        );
    } else {
        assert!(
            elapsed >= AuthRetrySchedule::UNCHARGED_PACE_CAP,
            "a token the resolver will not stamp must not release the pace, took {elapsed:?}"
        );
    }
}

/// Rule: a token landed without a notify (adoption paths) is observed within
/// a poll slice. Non-xAI-authority builds hold the full delay.
#[tokio::test(start_paused = true)]
async fn pace_wakes_on_token_adopted_without_notify() {
    use xai_grok_login::backend::{ActiveAuthBackend, AuthBackend};
    let (_dir, am) = expired_manager_for_pace();
    let waker = am.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        // No notify: what the disk-adoption and config-watcher paths do.
        waker.hot_swap(xai_grok_login::GrokAuth {
            key: "adopted-key".into(),
            auth_mode: xai_grok_login::AuthMode::Oidc,
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..xai_grok_login::GrokAuth::test_default()
        });
    });
    let started = tokio::time::Instant::now();
    super::pace_uncharged_resubmit(
        super::RecoveredStore::SessionToken,
        Some(&am),
        AuthRetrySchedule::UNCHARGED_PACE_CAP,
    )
    .await;
    let elapsed = started.elapsed();
    if ActiveAuthBackend::default().is_xai_authority() {
        assert!(
            elapsed < Duration::from_secs(5),
            "an adopted token must end the pace within a poll slice, took {elapsed:?}"
        );
    } else {
        assert!(
            elapsed >= AuthRetrySchedule::UNCHARGED_PACE_CAP,
            "a token the resolver will not stamp must not release the pace, took {elapsed:?}"
        );
    }
}

/// Rule: a token another process writes to auth.json mid-park releases the pace within a
/// slice (parked turns suppress the dispatches that adopt disk); non-xAI authority sleeps full.
#[tokio::test(start_paused = true)]
async fn pace_adopts_token_written_to_auth_json_mid_park() {
    use xai_grok_login::backend::{ActiveAuthBackend, AuthBackend};
    let (_dir, am) = expired_manager_for_pace();
    let path = am.auth_json_path().to_path_buf();
    let scope = ActiveAuthBackend::default().scope_key(&xai_grok_login::GrokComConfig::default());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Disk write only — no hot_swap, no notify — what an external login does.
        let landed = xai_grok_login::GrokAuth {
            key: "disk-landed-key".into(),
            auth_mode: xai_grok_login::AuthMode::Oidc,
            expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
            ..xai_grok_login::GrokAuth::test_default()
        };
        let store = std::collections::BTreeMap::from([(scope, landed)]);
        std::fs::write(&path, serde_json::to_string(&store).expect("serialize"))
            .expect("write auth.json");
    });
    let started = tokio::time::Instant::now();
    super::pace_uncharged_resubmit(
        super::RecoveredStore::SessionToken,
        Some(&am),
        AuthRetrySchedule::UNCHARGED_PACE_CAP,
    )
    .await;
    let elapsed = started.elapsed();
    if ActiveAuthBackend::default().is_xai_authority() {
        assert!(
            elapsed < Duration::from_secs(5),
            "a token landed on disk must end the pace within a poll slice, took {elapsed:?}"
        );
        assert_eq!(
            am.current_wire_valid().map(|a| a.key),
            Some("disk-landed-key".into()),
            "the pace must adopt the disk token so the resubmit carries it"
        );
    } else {
        assert!(
            elapsed >= AuthRetrySchedule::UNCHARGED_PACE_CAP,
            "a token the resolver will not stamp must not release the pace, took {elapsed:?}"
        );
    }
}

/// Rule: a notify without a token change re-arms for the remaining window — notify
/// bursts cannot turn parked resubmits into back-to-back sends.
#[tokio::test(start_paused = true)]
async fn pace_spurious_notify_holds_the_full_delay() {
    let (_dir, am) = expired_manager_for_pace();
    let started = tokio::time::Instant::now();
    let waker = am.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        // No token change: fire the notify alone.
        waker.refresh_notifier().notify_waiters();
    });
    let delay = Duration::from_secs(4);
    super::pace_uncharged_resubmit(super::RecoveredStore::SessionToken, Some(&am), delay).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed >= delay,
        "spurious notify must not shorten the pace, took {elapsed:?}"
    );
}

/// Rule: non-session stores sleep the full delay — nothing in the `AuthManager` to wait on.
#[tokio::test(start_paused = true)]
async fn pace_provider_store_sleeps_the_delay() {
    let (_dir, am) = expired_manager_for_pace();
    let started = tokio::time::Instant::now();
    let delay = Duration::from_secs(2);
    super::pace_uncharged_resubmit(super::RecoveredStore::AuthProvider, Some(&am), delay).await;
    assert_eq!(
        started.elapsed(),
        delay,
        "provider store must sleep the delay exactly"
    );
}

fn exhaust_charged_budget(schedule: &mut AuthRetrySchedule, now: DualClock) {
    for _ in 0..AuthRetrySchedule::MAX_RETRIES {
        assert!(matches!(
            schedule.on_recovered_401_at(SentCredential::Sent, now),
            AuthRetryDecision::Backoff { .. }
        ));
    }
    assert_eq!(
        schedule.on_recovered_401_at(SentCredential::Sent, now),
        AuthRetryDecision::Exhausted
    );
}

fn both_clocks_ahead(base: DualClock, elapsed: Duration) -> DualClock {
    DualClock {
        mono: base.mono + elapsed,
        wall: base.wall + elapsed,
    }
}

/// Nested exhausted live-JWT resumes are bounded. Past the cap the decision stays
/// Exhausted so the turn fails with an auth error. Attempt 1 must not repeat forever.
#[test]
fn nested_exhausted_resumes_are_capped_then_turn_fails_with_auth_error() {
    let now = DualClock::now();
    let mut pass_through = AuthRetrySchedule::new();
    let first = pass_through.on_recovered_401_at(SentCredential::Sent, now);
    assert_eq!(
        pass_through.maybe_nested_exhausted_live_jwt_resume_at(first, true, true, now),
        first,
        "a charged Backoff must pass through; the override is Exhausted-only"
    );

    let mut schedule = AuthRetrySchedule::new();
    for _ in 0..AuthRetrySchedule::MAX_RETRIES {
        assert!(matches!(
            schedule.on_recovered_401_at(SentCredential::Sent, now),
            AuthRetryDecision::Backoff { .. }
        ));
    }

    let mut attempt_one_resumes = 0;
    for i in 0..(AuthRetrySchedule::MAX_NESTED_EXHAUSTED_RESUMES + 2) {
        let decision = schedule.on_recovered_401_at(SentCredential::Sent, now);
        assert_eq!(
            decision,
            AuthRetryDecision::Exhausted,
            "delays stay spent; nested resume must not rebuild the charged iterator"
        );
        let next = schedule.maybe_nested_exhausted_live_jwt_resume_at(decision, true, true, now);
        if i < AuthRetrySchedule::MAX_NESTED_EXHAUSTED_RESUMES {
            assert_eq!(
                next,
                AuthRetryDecision::Backoff {
                    attempt: 1,
                    delay: Duration::from_secs(1)
                },
                "nested resume {} must paint attempt 1, not a rebuilt charged budget",
                i + 1
            );
            attempt_one_resumes += 1;
        } else {
            assert_eq!(
                next,
                AuthRetryDecision::Exhausted,
                "past the cap the turn must fail with Exhausted, not another attempt-1"
            );
        }
    }
    assert_eq!(
        attempt_one_resumes,
        AuthRetrySchedule::MAX_NESTED_EXHAUSTED_RESUMES
    );

    let mut parent = AuthRetrySchedule::new();
    exhaust_charged_budget(&mut parent, now);
    assert_eq!(
        parent.maybe_nested_exhausted_live_jwt_resume_at(
            AuthRetryDecision::Exhausted,
            false,
            true,
            now
        ),
        AuthRetryDecision::Exhausted,
        "L1 must not take the nested exhausted-resume override"
    );

    let mut no_jwt = AuthRetrySchedule::new();
    exhaust_charged_budget(&mut no_jwt, now);
    assert_eq!(
        no_jwt.maybe_nested_exhausted_live_jwt_resume_at(
            AuthRetryDecision::Exhausted,
            true,
            false,
            now
        ),
        AuthRetryDecision::Exhausted,
        "empty live_api_key() / current_api_key() keep give-up after MAX_RETRIES"
    );
}

/// Nested exhausted-resume reauth is deadline-bounded. Acceptance: fail within 5 minutes
/// with Exhausted even when the resume count still has room, including after an incident reset.
#[test]
fn model_retry_reauth_has_bounded_timeout() {
    assert_eq!(
        AuthRetrySchedule::MODEL_RETRY_REAUTH_DEADLINE,
        Duration::from_secs(5 * 60),
        "acceptance: fail within 5 minutes with a clear auth error"
    );

    let mut schedule = AuthRetrySchedule::new();
    let start = DualClock::now();
    exhaust_charged_budget(&mut schedule, start);

    assert_eq!(
        schedule.maybe_nested_exhausted_live_jwt_resume_at(
            AuthRetryDecision::Exhausted,
            true,
            true,
            start
        ),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
        "the first nested resume at t=0 is inside the deadline"
    );

    schedule.reset_incident_keeping_park();
    exhaust_charged_budget(&mut schedule, start);

    let just_under = both_clocks_ahead(
        start,
        AuthRetrySchedule::MODEL_RETRY_REAUTH_DEADLINE - Duration::from_secs(1),
    );
    assert_eq!(
        schedule.maybe_nested_exhausted_live_jwt_resume_at(
            AuthRetryDecision::Exhausted,
            true,
            true,
            just_under
        ),
        AuthRetryDecision::Backoff {
            attempt: 1,
            delay: Duration::from_secs(1)
        },
        "one second under the deadline, with resume count reset, may still resume"
    );

    let at_deadline = both_clocks_ahead(start, AuthRetrySchedule::MODEL_RETRY_REAUTH_DEADLINE);
    assert_eq!(
        schedule.maybe_nested_exhausted_live_jwt_resume_at(
            AuthRetryDecision::Exhausted,
            true,
            true,
            at_deadline
        ),
        AuthRetryDecision::Exhausted,
        "at 5 minutes the nested override must stop; the turn fails with an auth error"
    );
}
