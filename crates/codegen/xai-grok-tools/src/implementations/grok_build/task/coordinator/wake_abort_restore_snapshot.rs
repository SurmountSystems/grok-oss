//! Push already-produced completed output onto the Query restore snapshot.
//!
//! Ordinary finish clears `result.output` when `persisted_output_ref` is
//! set (`coordinator.rs`). Abort-14 take-and-insert of live `wake_of` /
//! `deferred_wake` into `completed` therefore left Query reading an empty
//! `result.output` plus a persist ref. After unacked start, that load is
//! not `"completed output"`, and `handle_query` / `process_deadlines` can
//! still rebuild Running / Failed / empty.
//!
//! This path copies the produced output onto `result.output` and drops the
//! persist ref so `completed_snapshot_for_query` / `ready_snapshot` return
//! `Completed { output: "completed output", .. }`. It is not abort-14
//! take-and-insert as the only path. abort-18 take-and-insert still left
//! the Query event's oneshot unsent (parked waiter / Query progress).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{ChildRunner, CompletedChild};

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Abort restore overlay: `completed[id]` already holds nonempty
    /// `"completed output"` with the persist ref cleared, and an abort-specific
    /// prior still exists (`is_aborted_wake` or abort-unacked leftover).
    /// Pre-Started abort leftover also overlays when retain already wrote
    /// that string onto `pending.wake_of`, including leftover
    /// Active/Finalizing in `active` after ordinary spawn returned
    /// (`start_child` does not remove `active`). Generic empty
    /// `pending.wake_of` is not this. Leftover Running in `active` after
    /// `drop_live_run_id` with only `deferred_wake` / `stash_has_prior` is
    /// the reject leftover; overlay stays false there (abort-unacked
    /// already cleared at Started, no `pending.wake_of`). Abort leftover
    /// leftover Running in `active` after `drop_live_run_id` is still
    /// abort-unacked (`pending.wake_of` never taken).
    pub(super) fn abort_restore_overlay_ready(&self, id: &str) -> bool {
        let overlaid = self.completed.get(id).is_some_and(|child| {
            child.result.success
                && !child.result.output.is_empty()
                && child.persisted_output_ref.is_none()
        });
        if overlaid
            && (super::wake_abort::is_aborted_wake(id)
                || super::wake_abort::is_abort_unacked_leftover(id))
        {
            return true;
        }
        if self.abort_pending_before_started_has_displaced_completed(id)
            && self.pending.get(id).is_some_and(|child| {
                child.wake_of.as_ref().is_some_and(|displaced| {
                    displaced.completed.result.success
                        && !displaced.completed.result.output.is_empty()
                })
            })
        {
            return true;
        }
        false
    }

    /// Copy produced completed output onto the child Query restore reads.
    /// Empty `result.output` is the ordinary persist-ref clear. Load that
    /// persist now (stash time is before unacked start overwrites it) and
    /// keep the string on `result.output`. Clear the ref so Query does not
    /// rebuild from a later failed load.
    pub(super) fn hydrate_completed_output_for_query(&self, child: &mut CompletedChild) {
        if !child.result.success {
            return;
        }
        if child.result.output.is_empty() {
            if let Some(reference) = child.persisted_output_ref.as_deref() {
                if let Some(loaded) = self.runner.load_persisted_output(reference) {
                    // Unacked WakeStart can already have emptied persist.
                    // Do not copy that empty string over the produced output
                    // Query must return (`"completed output"`).
                    if !loaded.is_empty() {
                        child.result.output = loaded;
                    }
                }
            }
        }
        if !child.result.output.is_empty() {
            child.persisted_output_ref = None;
        }
    }

    /// Overlay stash `"completed output"`, then send parked `self.waiters`
    /// and in-flight `ProgressTarget::Query`. That is not the named Query
    /// event: `ChannelBackend::query` owns `query.respond_to`, a different
    /// oneshot. abort-19 sent only these waiters; compile-11 still FAIL
    /// because `query.respond_to` never got Completed `"completed output"`.
    /// `coordinator.rs` Query arm / deadline send that oneshot from
    /// `aborted_query_event_respond_snapshot`. Calls
    /// `answer_query_waiters_with_restored_completed`; does not redefine it.
    /// abort-16 `.or_else(|| self.ready_snapshot(id))` stays on the
    /// Query-progress send in `divert_aborted_running_progress`.
    /// Does not re-enter `push_cloned_abort_prior` (insert already did).
    pub(super) fn wire_query_event_to_restored_completed(&mut self, id: &str) {
        self.copy_completed_output_onto_query_snapshot(id);
        self.push_produced_output_onto_completed_query_row(id);
        self.divert_aborted_running_progress(id);
        self.answer_query_waiters_with_restored_completed(id);
        // Divert sent Query progress. Remaining waiters get the restored
        // snapshot. abort-16 both-sides Option. `answer_query_waiters`
        // already removed the map; this is the persist-cleared send if a
        // waiter arrived after that helper read `ready_snapshot`.
        let snapshot = self
            .completed
            .get(id)
            .map(|child| self.completed_snapshot_for_query(child))
            .or_else(|| self.ready_snapshot(id));
        for waiter in self.waiters.remove(id).unwrap_or_default() {
            let _ = waiter.respond_to.send(snapshot.clone());
        }
    }

    /// Take/insert the prior, drop the live aborted child, copy produced
    /// output onto the restore snapshot `handle_query` returns.
    pub(super) fn push_completed_output_onto_query_restore(&mut self, id: &str) -> bool {
        let restored = self.push_cloned_abort_prior(id);
        self.copy_completed_output_onto_query_snapshot(id);
        restored
            || self
                .completed
                .get(id)
                .is_some_and(|child| child.result.success && !child.result.output.is_empty())
    }

    fn copy_completed_output_onto_query_snapshot(&mut self, id: &str) {
        let loaded = self.completed.get(id).and_then(|child| {
            if child.result.success && child.result.output.is_empty() {
                child
                    .persisted_output_ref
                    .as_deref()
                    .and_then(|reference| self.runner.load_persisted_output(reference))
                    .filter(|text| !text.is_empty())
            } else {
                None
            }
        });
        let stashed = super::wake_abort::clone_stashed_prior(id)
            .map(|displaced| displaced.completed.result.output)
            .filter(|text| !text.is_empty());
        let Some(child) = self.completed.get_mut(id) else {
            return;
        };
        if !child.result.success {
            return;
        }
        // Stash was hydrated at `start_child` before unacked persist_start
        // overwrote `output.json`. Persist-cleared empty must not win.
        if let Some(stashed) = stashed {
            child.result.output = stashed;
        } else if child.result.output.is_empty() {
            if let Some(loaded) = loaded {
                child.result.output = loaded;
            }
        }
        if !child.result.output.is_empty() {
            child.persisted_output_ref = None;
        }
    }
}
