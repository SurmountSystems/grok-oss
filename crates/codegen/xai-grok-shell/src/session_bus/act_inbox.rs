//! Same-process mailbox from accepted `act::*` calls to TUI `poll`.
//!
//! `accept` enqueues. The pager drains. Plan-panel Approve is never enqueued.
//! Waiters are keyed by origin id so `accept` can block until the TUI applies.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

/// One accepted bus act waiting for the live TUI to drain.
#[derive(Debug, Clone)]
pub struct PendingAct {
    pub method: String,
    pub text: String,
    pub client: String,
    pub origin_id: String,
}

/// TUI apply result: `applied` plus a named effect label.
pub type ApplyReply = (bool, &'static str);

fn inbox() -> &'static Mutex<HashMap<String, VecDeque<PendingAct>>> {
    static INBOX: OnceLock<Mutex<HashMap<String, VecDeque<PendingAct>>>> = OnceLock::new();
    INBOX.get_or_init(|| Mutex::new(HashMap::new()))
}

fn waiters() -> &'static Mutex<HashMap<String, Sender<ApplyReply>>> {
    static WAITERS: OnceLock<Mutex<HashMap<String, Sender<ApplyReply>>>> = OnceLock::new();
    WAITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, VecDeque<PendingAct>>> {
    inbox()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn waiter_lock() -> std::sync::MutexGuard<'static, HashMap<String, Sender<ApplyReply>>> {
    waiters()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Register a oneshot waiter for this origin before [`enqueue`].
#[must_use]
pub fn register_waiter(origin_id: &str) -> Receiver<ApplyReply> {
    let (tx, rx) = mpsc::channel();
    waiter_lock().insert(origin_id.to_owned(), tx);
    rx
}

/// Drop a waiter that will not be waited on (socket path / skip-wait).
pub fn drop_waiter(origin_id: &str) {
    waiter_lock().remove(origin_id);
}

/// Queue an accepted act for the live session.
pub fn enqueue(session_id: &str, act: PendingAct) {
    lock()
        .entry(session_id.to_owned())
        .or_default()
        .push_back(act);
}

/// Take every pending act for `session_id`, in accept order.
pub fn take(session_id: &str) -> Vec<PendingAct> {
    lock()
        .remove(session_id)
        .map(VecDeque::into_iter)
        .map(Iterator::collect)
        .unwrap_or_default()
}

/// Report the TUI apply result to the matching origin waiter.
pub fn complete(origin_id: &str, applied: bool, effect: &'static str) {
    if let Some(tx) = waiter_lock().remove(origin_id) {
        let _ = tx.send((applied, effect));
    }
}

/// Drop leftover acts when the session socket unbinds.
pub fn clear(session_id: &str) {
    lock().remove(session_id);
}
