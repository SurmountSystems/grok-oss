//! Same-process mailbox from accepted `act::*` calls to TUI `poll`.
//!
//! `accept` enqueues. The pager drains. Plan-panel Approve is never enqueued.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

/// One accepted bus act waiting for the live TUI to drain.
#[derive(Debug, Clone)]
pub struct PendingAct {
    pub method: String,
    pub text: String,
    pub client: String,
    pub origin_id: String,
}

fn inbox() -> &'static Mutex<HashMap<String, VecDeque<PendingAct>>> {
    static INBOX: OnceLock<Mutex<HashMap<String, VecDeque<PendingAct>>>> = OnceLock::new();
    INBOX.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, VecDeque<PendingAct>>> {
    inbox()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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

/// Drop leftover acts when the session socket unbinds.
pub fn clear(session_id: &str) {
    lock().remove(session_id);
}
