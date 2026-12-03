//! Runner-return release of leftover failed-wake identity.
//!
//! `drop_live_run_id` already clears live, hold, and uncommitted. Settle
//! `is_committed: false` still leaves `REJECTED_DEFERRED_STARTS` marked.
//! `drop_rejected_stashed_drain_runs` then treats a later same-id wake as
//! the rejected runner still live and drops it before Started admit.
//! Call this only when the 18:00 three-set is false and live is gone, so
//! settle of the failed wake can still see the mark. Do not gate
//! after-teardown admit on `rejected_deferred_must_restore`.
//! Leftover-mark clear lives in this write set: call the existing
//! `pub(crate)` wrapper `clear_rejected_deferred_after_runner_return`
//! (teardown-18). Do not edit `wake_reject.rs`.

use super::super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Runner already returned: leftover reject mark and leftover drain id
    /// are not "teardown still running." A later `"after teardown"` wake of
    /// this id must stay in pending until Started admit. The reject-mark
    /// drop is the existing `pub(crate)` wrapper, not a same-wave edit of
    /// `wake_reject.rs`.
    pub(super) fn release_failed_wake_leftover_after_runner_return(&mut self, id: &str) {
        if self.live_run_ids.contains(id) {
            return;
        }
        if self.draining_wake_id.as_deref() == Some(id) {
            self.draining_wake_id = None;
        }
        self.clear_rejected_deferred_after_runner_return(id);
    }
}
