//! Session-bus events: `subscribe`, `events_since`, `bus_wait`, `consider_long_thinking`.
//!
//! The ring holds the last 1024 events. `seq` increases within a session.
//! A missing seq is a `gap` event. `subscribe` requires `max_tokens_per_min`.
//! Fan-out uses a bounded per-connection queue and `try_send` so a slow
//! subscriber does not stall `raise_event`.

use super::listen::{live_event_ring, socket_path};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

fn session_event_rings() -> &'static Mutex<HashMap<String, Arc<Mutex<EventRing>>>> {
    static RINGS: OnceLock<Mutex<HashMap<String, Arc<Mutex<EventRing>>>>> = OnceLock::new();
    RINGS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Ring for a live session. Survives `unregister_live` when this process still
/// holds the bound socket: cache the live ring, then fall back to a bound `.sock`.
fn ring_for_session(xdg_runtime_dir: &Path, session_id: &str) -> Option<Arc<Mutex<EventRing>>> {
    {
        let map = session_event_rings()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(ring) = map.get(session_id) {
            return Some(ring.clone());
        }
    }
    if let Some(ring) = live_event_ring(session_id) {
        session_event_rings()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), ring.clone());
        return Some(ring);
    }
    if socket_path(xdg_runtime_dir, session_id).exists() {
        let ring = Arc::new(Mutex::new(EventRing::default()));
        session_event_rings()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), ring.clone());
        return Some(ring);
    }
    None
}

/// Last N events retained per session (0015 4.10).
pub const EVENT_RING_SIZE: usize = 1024;

/// Default `[bus] long_thinking_secs` when the caller does not pass another value.
pub const DEFAULT_LONG_THINKING_SECS: u64 = 600;

/// One bus event. `seq` increases within `session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusEvent {
    pub seq: u64,
    pub kind: String,
    pub session: String,
    pub turn_id: Option<String>,
    pub summary: String,
    pub monotonic_ns: u64,
    pub wall_clock: String,
}

/// Inputs for `subscribe`. `max_tokens_per_min` is required (0015 4.5).
#[derive(Debug, Clone, Copy)]
pub struct SubscribeRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub since_seq: Option<u64>,
    pub max_tokens_per_min: Option<u32>,
}

/// Inputs for `events_since`. Replay is events with `seq` greater than `since_seq`.
#[derive(Debug, Clone, Copy)]
pub struct EventsSinceRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub since_seq: u64,
}

/// Inputs for `bus_wait`. Blocks until a matching event or the time limit (0015 4.11).
#[derive(Debug, Clone, Copy)]
pub struct BusWaitRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub filter_kind: Option<&'a str>,
    pub timeout: Duration,
}

/// Session-side raise used by tests and by the L1 that owns the socket.
#[derive(Debug, Clone, Copy)]
pub struct RaiseEventRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub kind: &'a str,
    pub turn_id: Option<&'a str>,
    pub summary: &'a str,
}

/// Per-session ring plus fan-out senders. Stored on the live L1 map in `listen`.
#[derive(Debug)]
pub(crate) struct EventRing {
    next_seq: u64,
    events: VecDeque<BusEvent>,
    subscribers: Vec<SyncSender<BusEvent>>,
}

impl Default for EventRing {
    fn default() -> Self {
        Self {
            next_seq: 1,
            events: VecDeque::new(),
            subscribers: Vec::new(),
        }
    }
}

/// Bounded per-connection queue. `try_send` never blocks `raise_event`.
const SUBSCRIBER_QUEUE_LEN: usize = EVENT_RING_SIZE;

/// Attached event subscriber. Does not stall the session when it drains slowly.
#[derive(Debug)]
pub struct EventSubscription {
    pending: Mutex<VecDeque<BusEvent>>,
    rx: Receiver<BusEvent>,
}

/// Subscribe failures named by the B4 tests.
#[derive(Debug, thiserror::Error)]
pub enum EventSubscribeError {
    #[error("subscribe requires max_tokens_per_min")]
    MissingMaxTokensPerMin,
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
}

/// `events_since` failures.
#[derive(Debug, thiserror::Error)]
pub enum EventsSinceError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
}

/// `bus_wait` failures.
#[derive(Debug, thiserror::Error)]
pub enum BusWaitError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
    #[error("timed out waiting for a session bus event")]
    Timeout,
}

/// Subscriber receive failures.
#[derive(Debug, thiserror::Error)]
pub enum EventRecvError {
    #[error("timed out waiting for a session bus event")]
    Timeout,
}

/// Session raise failures.
#[derive(Debug, thiserror::Error)]
pub enum RaiseEventError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
}

fn lock_ring(ring: &Mutex<EventRing>) -> std::sync::MutexGuard<'_, EventRing> {
    ring.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn wall_clock_now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn monotonic_ns_now() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    Instant::now().duration_since(*origin).as_nanos() as u64
}

fn gap_event(session_id: &str, seq: u64) -> BusEvent {
    BusEvent {
        seq,
        kind: "gap".to_owned(),
        session: session_id.to_owned(),
        turn_id: None,
        summary: "missing seq".to_owned(),
        monotonic_ns: monotonic_ns_now(),
        wall_clock: wall_clock_now(),
    }
}

/// Events with `seq` greater than `since_seq`. A hole after wrap is one `gap`.
fn replay_after(bus: &EventRing, session_id: &str, since_seq: u64) -> Vec<BusEvent> {
    let mut out: Vec<BusEvent> = bus
        .events
        .iter()
        .filter(|event| event.seq > since_seq)
        .cloned()
        .collect();
    if let Some(first) = out.first() {
        if first.seq > since_seq.saturating_add(1) {
            out.insert(0, gap_event(session_id, since_seq.saturating_add(1)));
        }
    }
    out
}

fn attach_subscriber(
    xdg_runtime_dir: &Path,
    session_id: &str,
    since_seq: Option<u64>,
) -> Result<EventSubscription, EventSubscribeError> {
    let ring = ring_for_session(xdg_runtime_dir, session_id).ok_or_else(|| {
        EventSubscribeError::NoSession {
            session_id: session_id.to_owned(),
        }
    })?;
    let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE_LEN);
    let pending = {
        let mut bus = lock_ring(&ring);
        let replay = match since_seq {
            Some(seq) => replay_after(&bus, session_id, seq),
            None => Vec::new(),
        };
        bus.subscribers.push(tx);
        replay
    };
    Ok(EventSubscription {
        pending: Mutex::new(VecDeque::from(pending)),
        rx,
    })
}

/// Stream events. `since_seq` replays missed events. Omitting `max_tokens_per_min` is rejected.
pub fn subscribe(request: SubscribeRequest<'_>) -> Result<EventSubscription, EventSubscribeError> {
    let _ = request.grok_home;
    if request.max_tokens_per_min.is_none() {
        return Err(EventSubscribeError::MissingMaxTokensPerMin);
    }
    attach_subscriber(
        request.xdg_runtime_dir,
        request.session_id,
        request.since_seq,
    )
}

/// Events with `seq` greater than `since_seq`, including a `gap` when a seq is missing.
pub fn events_since(request: EventsSinceRequest<'_>) -> Result<Vec<BusEvent>, EventsSinceError> {
    let _ = request.grok_home;
    let ring = ring_for_session(request.xdg_runtime_dir, request.session_id).ok_or_else(|| {
        EventsSinceError::NoSession {
            session_id: request.session_id.to_owned(),
        }
    })?;
    let bus = lock_ring(&ring);
    Ok(replay_after(&bus, request.session_id, request.since_seq))
}

/// Block until a matching event or `timeout`.
pub fn bus_wait(request: BusWaitRequest<'_>) -> Result<BusEvent, BusWaitError> {
    let _ = request.grok_home;
    let sub =
        attach_subscriber(request.xdg_runtime_dir, request.session_id, None).map_err(|_| {
            BusWaitError::NoSession {
                session_id: request.session_id.to_owned(),
            }
        })?;
    let start = Instant::now();
    loop {
        let wait = request.timeout.saturating_sub(start.elapsed());
        if wait.is_zero() {
            return Err(BusWaitError::Timeout);
        }
        match sub.recv_timeout(wait) {
            Ok(event) => match request.filter_kind {
                Some(kind) if event.kind != kind => continue,
                _ => return Ok(event),
            },
            Err(_) => return Err(BusWaitError::Timeout),
        }
    }
}

/// Raise one event from the live session onto the ring and every subscriber queue.
pub fn raise_event(request: RaiseEventRequest<'_>) -> Result<(), RaiseEventError> {
    let _ = request.grok_home;
    let ring = ring_for_session(request.xdg_runtime_dir, request.session_id).ok_or_else(|| {
        RaiseEventError::NoSession {
            session_id: request.session_id.to_owned(),
        }
    })?;
    let mut bus = lock_ring(&ring);
    let seq = bus.next_seq;
    bus.next_seq = bus.next_seq.saturating_add(1);
    let event = BusEvent {
        seq,
        kind: request.kind.to_owned(),
        session: request.session_id.to_owned(),
        turn_id: request.turn_id.map(str::to_owned),
        summary: request.summary.to_owned(),
        monotonic_ns: monotonic_ns_now(),
        wall_clock: wall_clock_now(),
    };
    if bus.events.len() >= EVENT_RING_SIZE {
        bus.events.pop_front();
    }
    bus.events.push_back(event.clone());
    bus.subscribers
        .retain(|tx| match tx.try_send(event.clone()) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => true,
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
    Ok(())
}

fn thinking_past_threshold_without_tool(
    state: &str,
    state_secs: u64,
    secs_since_tool_call: Option<u64>,
    threshold: u64,
) -> bool {
    super::look_contract::normalize_look_state(state) == "thinking"
        && secs_since_tool_call.is_none()
        && state_secs > threshold
}

fn long_thinking_should_raise(state: &super::listen::SessionLookState, threshold: u64) -> bool {
    thinking_past_threshold_without_tool(
        &state.state,
        state.state_secs,
        state.secs_since_tool_call,
        threshold,
    ) || state.descendants.iter().any(|row| {
        thinking_past_threshold_without_tool(
            &row.state,
            row.state_secs,
            row.secs_since_tool_call,
            threshold,
        )
    })
}

/// Raise `long_thinking` when this session or a nested agent has been thinking
/// with no tool call longer than `long_thinking_secs`. Never cancels. Never
/// sends a cancel act. `bus cancel` is the cancel path.
pub fn consider_long_thinking(request: EventsSinceRequest<'_>, long_thinking_secs: u64) -> bool {
    let Some(state) = super::listen::live_meta(request.session_id).and_then(|meta| meta.look_state)
    else {
        return false;
    };
    if !long_thinking_should_raise(&state, long_thinking_secs) {
        return false;
    }
    raise_event(RaiseEventRequest {
        xdg_runtime_dir: request.xdg_runtime_dir,
        grok_home: request.grok_home,
        session_id: request.session_id,
        kind: "long_thinking",
        turn_id: state.turns.last().map(|turn| turn.id.as_str()),
        summary: "thinking with no tool call past long_thinking_secs",
    })
    .is_ok()
}

impl EventSubscription {
    /// Wait up to `timeout` for the next event, including replay after `since_seq`.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<BusEvent, EventRecvError> {
        if let Some(event) = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
        {
            return Ok(event);
        }
        self.rx
            .recv_timeout(timeout)
            .map_err(|_| EventRecvError::Timeout)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        EVENT_RING_SIZE, EventSubscribeError, EventsSinceRequest, RaiseEventRequest,
        SubscribeRequest, events_since, raise_event, subscribe,
    };
    use crate::session_bus::listen::{
        BindRequest, SessionLayer, bind_session_socket, grok_oss_dir,
    };
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    fn chmod_0700(path: &Path) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
    }

    fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
        BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        }
    }

    fn live_l1(
        session_id: &str,
    ) -> (
        TempDir,
        TempDir,
        crate::session_bus::listen::SessionListener,
    ) {
        let xdg = TempDir::new().expect("xdg runtime dir");
        let grok_home = TempDir::new().expect("grok home");
        let dir = grok_oss_dir(xdg.path());
        fs::create_dir_all(&dir).expect("mkdir grok-oss");
        chmod_0700(&dir);
        let listener = bind_session_socket(l1_bind(xdg.path(), session_id)).expect("bind L1");
        (xdg, grok_home, listener)
    }

    fn raise(
        xdg: &Path,
        grok_home: &Path,
        session_id: &str,
        kind: &str,
        turn_id: Option<&str>,
        summary: &str,
    ) {
        raise_event(RaiseEventRequest {
            xdg_runtime_dir: xdg,
            grok_home,
            session_id,
            kind,
            turn_id,
            summary,
        })
        .unwrap_or_else(|err| panic!("raise {kind}: {err}"));
    }

    fn subscribe_ok(
        xdg: &Path,
        grok_home: &Path,
        session_id: &str,
        since_seq: Option<u64>,
        max_tokens_per_min: Option<u32>,
    ) -> super::EventSubscription {
        subscribe(SubscribeRequest {
            xdg_runtime_dir: xdg,
            grok_home,
            session_id,
            since_seq,
            max_tokens_per_min,
        })
        .expect("subscribe")
    }

    #[test]
    fn event_seq_increases_within_a_session() {
        assert_eq!(EVENT_RING_SIZE, 1024);
        let session_id = "sess-event-seq";
        let (xdg, grok_home, listener) = live_l1(session_id);
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "session.start",
            None,
            "session started",
        );
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "turn.start",
            Some("turn-1"),
            "turn started",
        );
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "turn.end",
            Some("turn-1"),
            "turn ended",
        );
        let events = events_since(EventsSinceRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id,
            since_seq: 0,
        })
        .expect("events_since after three raises");
        assert!(
            events.len() >= 3,
            "session must emit events with increasing seq, got {events:?}"
        );
        for window in events.windows(2) {
            let (Some(prev), Some(next)) = (window.first(), window.get(1)) else {
                panic!("windows(2) must yield two events");
            };
            assert!(
                next.seq > prev.seq,
                "seq must increase within a session, got {} then {}",
                prev.seq,
                next.seq
            );
            assert_eq!(
                next.seq,
                prev.seq + 1,
                "seq must increase consecutively within a session; a hole is a gap"
            );
            assert_eq!(prev.session, session_id);
            assert_eq!(next.session, session_id);
        }
        drop(listener);
    }

    #[test]
    fn missing_seq_emits_gap() {
        assert_eq!(EVENT_RING_SIZE, 1024);
        let session_id = "sess-event-gap";
        let (xdg, grok_home, listener) = live_l1(session_id);
        for i in 0..EVENT_RING_SIZE.saturating_add(2) {
            raise(
                xdg.path(),
                grok_home.path(),
                session_id,
                "idle",
                None,
                &format!("idle-{i}"),
            );
        }
        let replayed = events_since(EventsSinceRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id,
            since_seq: 1,
        })
        .expect("events_since after the ring wraps");
        assert!(
            replayed.iter().any(|event| event.kind == "gap"),
            "a missing seq must emit a gap event, got {replayed:?}"
        );
        drop(listener);
    }

    #[test]
    fn subscribe_since_seq_replays_missed_events() {
        let session_id = "sess-event-replay";
        let (xdg, grok_home, listener) = live_l1(session_id);
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "session.start",
            None,
            "session started",
        );
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "turn.start",
            Some("turn-1"),
            "turn started",
        );
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "turn.end",
            Some("turn-1"),
            "turn ended",
        );
        let sub = subscribe_ok(
            xdg.path(),
            grok_home.path(),
            session_id,
            Some(1),
            Some(10_000),
        );
        let mut got = Vec::new();
        while let Ok(event) = sub.recv_timeout(Duration::from_millis(100)) {
            got.push(event);
        }
        assert!(
            !got.is_empty(),
            "subscribe since_seq must replay missed events"
        );
        assert!(
            got.iter().any(|event| event.seq == 2),
            "replay must include seq 2, got {got:?}"
        );
        assert!(
            got.iter().any(|event| event.seq == 3),
            "replay must include seq 3, got {got:?}"
        );
        assert!(
            got.iter().all(|event| event.seq > 1),
            "replay is events after since_seq, got {got:?}"
        );
        drop(listener);
    }

    #[test]
    fn approval_needed_reaches_subscriber_in_less_than_one_second() {
        let session_id = "sess-event-approval";
        let (xdg, grok_home, listener) = live_l1(session_id);
        let sub = subscribe_ok(xdg.path(), grok_home.path(), session_id, None, Some(10_000));
        let start = Instant::now();
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "approval.needed",
            Some("turn-1"),
            "tool permission",
        );
        let event = sub
            .recv_timeout(Duration::from_millis(1500))
            .expect("approval.needed must reach the subscriber");
        assert_eq!(event.kind, "approval.needed");
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "approval.needed must reach a subscriber in less than one second, elapsed {:?}",
            start.elapsed()
        );
        drop(listener);
    }

    #[test]
    fn slow_subscriber_does_not_stall_the_session() {
        let session_id = "sess-event-stall";
        let (xdg, grok_home, listener) = live_l1(session_id);
        let _slow = subscribe_ok(xdg.path(), grok_home.path(), session_id, None, Some(10_000));
        let fast = subscribe_ok(xdg.path(), grok_home.path(), session_id, None, Some(10_000));
        let start = Instant::now();
        for i in 0..64 {
            raise(
                xdg.path(),
                grok_home.path(),
                session_id,
                "idle",
                None,
                &format!("idle-{i}"),
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "a slow subscriber must not stall the session, emit elapsed {:?}",
            start.elapsed()
        );
        let fast_event = fast
            .recv_timeout(Duration::from_secs(1))
            .expect("a live subscriber still receives events while another subscriber is slow");
        assert_eq!(
            fast_event.session, session_id,
            "the unstalled session must still deliver events to a live subscriber"
        );
        drop(listener);
    }

    #[test]
    fn subscribe_without_max_tokens_per_min_is_rejected() {
        let session_id = "sess-event-rate";
        let (xdg, grok_home, listener) = live_l1(session_id);
        let err = subscribe(SubscribeRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id,
            since_seq: None,
            max_tokens_per_min: None,
        })
        .expect_err("subscribe without max_tokens_per_min must be rejected");
        match err {
            EventSubscribeError::MissingMaxTokensPerMin => {}
            other => panic!("expected MissingMaxTokensPerMin, got {other:?}"),
        }
        drop(listener);
    }

    /// `events_since` and `subscribe` currently read `live_event_ring` (process-local).
    /// After `unregister_live` they must still answer over the live socket.
    #[test]
    fn events_since_and_subscribe_survive_empty_process_local_map() {
        let session_id = "wave1-events-sock";
        let (xdg, grok_home, listener) = live_l1(session_id);
        raise(
            xdg.path(),
            grok_home.path(),
            session_id,
            "turn.start",
            Some("turn-1"),
            "turn started",
        );
        crate::session_bus::listen::unregister_live(session_id);
        let events = events_since(EventsSinceRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id,
            since_seq: 0,
        })
        .expect("events_since over the live socket");
        assert!(
            !events.is_empty(),
            "events_since must replay from the live session over its .sock"
        );
        let sub = subscribe(SubscribeRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id,
            since_seq: Some(0),
            max_tokens_per_min: Some(60),
        })
        .expect("subscribe over the live socket");
        drop(sub);
        drop(listener);
    }
}
