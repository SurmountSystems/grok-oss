//! Named tests for `flush_outbox_before_exit`.

use super::super::install_test_drain_transport;
use super::super::*;
use super::BlockedUntilReleaseTransport;
use super::Harness;
use super::SlowTransport;
use super::look;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn event_name(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    value.get("event")?.as_str().map(str::to_owned)
}

fn count_event(lines: &[String], event: &str) -> usize {
    lines
        .iter()
        .filter(|line| event_name(line).as_deref() == Some(event))
        .count()
}

fn slow_send_finished(transport: &SlowTransport) -> bool {
    *transport
        .finished
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn wait_until_in_send_batch(transport: &BlockedUntilReleaseTransport) {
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

struct ReleaseOnDrop(mpsc::Sender<()>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[test]
fn session_end_queued_at_exit_is_sent_before_process_exit() {
    let h = Harness::sending_on();
    h.emit_end(false, None);
    let transport = Arc::new(SlowTransport::new());
    let _guard = install_test_drain_transport(transport.clone());
    let start = Instant::now();
    flush_outbox_before_exit(h.home.path());
    let elapsed = start.elapsed();
    assert!(
        slow_send_finished(&transport),
        "transport must finish send_batch before flush_outbox_before_exit returns; elapsed {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "session_end send must finish under 2 seconds; took {elapsed:?}"
    );
    assert!(
        h.outbox_lines().is_empty(),
        "session_end must leave the outbox after send; still queued: {:?}",
        h.outbox_lines()
    );
}

#[test]
fn flush_outbox_before_exit_returns_after_two_seconds_when_transport_never_returns() {
    let h = Harness::sending_on();
    h.emit_end(false, None);
    assert_eq!(
        h.outbox_lines().len(),
        1,
        "queued line must be in the outbox"
    );
    let (blocked, release_tx) = BlockedUntilReleaseTransport::pair();
    let transport = Arc::new(blocked);
    let _guard = install_test_drain_transport(transport.clone());
    let _release = ReleaseOnDrop(release_tx);
    let start = Instant::now();
    flush_outbox_before_exit(h.home.path());
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(1800),
        "flush_outbox_before_exit must return after about 2 seconds when the transport never returns; took {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "flush_outbox_before_exit must not hang well past 2 seconds; took {elapsed:?}"
    );
    assert_eq!(
        h.outbox_lines().len(),
        1,
        "unsent line must stay in the outbox after the 2 second wait"
    );
}

#[test]
fn flush_outbox_before_exit_serializes_with_in_flight_drain_and_keeps_session_end() {
    let h = Harness::sending_on();
    h.consider(Some(&look("thinking")), &look("idle"), false, None);
    assert_eq!(h.outbox_lines().len(), 1, "idle must be queued");
    let (blocked, release_tx) = BlockedUntilReleaseTransport::pair();
    let transport = Arc::new(blocked);
    let _guard = install_test_drain_transport(transport.clone());
    let _release = ReleaseOnDrop(release_tx.clone());
    maybe_flush_outbox(h.home.path());
    wait_until_in_send_batch(&transport);
    h.emit_end(false, None);
    let flush_started = Arc::new(AtomicBool::new(false));
    let releaser_started = flush_started.clone();
    thread::spawn(move || {
        while !releaser_started.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(150));
        let _ = release_tx.send(());
    });
    flush_started.store(true, Ordering::SeqCst);
    flush_outbox_before_exit(h.home.path());
    let sent = transport.lines();
    assert_eq!(
        count_event(&sent, "idle"),
        1,
        "idle must be sent exactly once; sent={sent:?}"
    );
    assert_eq!(
        count_event(&sent, "session_end"),
        1,
        "session_end must be sent exactly once before flush_outbox_before_exit returns; sent={sent:?} outbox={:?}",
        h.outbox_lines()
    );
    assert!(
        h.outbox_lines().is_empty(),
        "outbox must be empty after idle and session_end send; still queued: {:?}",
        h.outbox_lines()
    );
}
