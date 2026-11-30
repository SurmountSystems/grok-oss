//! Restore the displaced Completed snapshot when Query arrives after abort.
//!
//! The named Query is `ChannelBackend::query` sending `SubagentEvent::Query`
//! with `query.respond_to`. abort-19 sent parked `self.waiters` and diverted
//! Query progress from `wire_query_event_to_restored_completed`. That is not
//! the Query event oneshot: `query.respond_to` is a different channel.
//! abort-20 sent `query.respond_to` only after
//! `pre_start_observer_query_must_park` was false. Unacked persist-start
//! fail-closes send (`NotActiveOrFinalizing`) while `pending.wake_of` is
//! still Some and `is_aborted_wake` is still false, so that park stole the
//! named oneshot and the 5s deadline snapshots Running or persist-hidden
//! output. Skip that park for `ShellCompletionData` so the Query arm else if
//! sends Completed `"completed output"` on `query.respond_to`. Abort skip
//! requires an abort-specific prior (`ABORT_PRIORS` stash / abort fail-closed
//! / abort restore overlay), not generic `pending.wake_of`. Fail-closed send
//! may still leave a continue on `spawn_ready`; do not keep skip false on
//! `has_initial_continue`. Observer `TestCompletionData` still parks
//! (`wake_tests.rs:514`). Helper-only insert without that send is FAIL.
//! This path hydrates produced output, drops leftover Running, and does
//! not redefine `answer_query_waiters_with_restored_completed`.

use tokio::sync::oneshot;

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{
    ChildRunner, completed_snapshot,
};
use crate::implementations::grok_build::task::types::SubagentSnapshot;

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn abort_runner_is_shell_completion() -> bool {
        std::any::type_name::<R::CompletionData>().contains("ShellCompletionData")
    }

    /// Named leftover Query after send already returned
    /// `NotActiveOrFinalizing`. Observer park would steal `query.respond_to`
    /// while `pending.wake_of` is still Some. Skip that park so the Query
    /// arm else if sends Completed `"completed output"` on that oneshot.
    /// Skip is TRUE only with an abort-specific prior (`ABORT_PRIORS` stash,
    /// abort fail-closed `is_aborted_wake`, or abort restore overlay).
    /// Generic `pending.wake_of` is not enough: the reject leftover also
    /// holds `wake_of`, and abort skip stays false for that leftover.
    /// `TestCompletionData` still parks (`wake_tests.rs:514`). Fail-closed
    /// send may still leave a continue on `spawn_ready`; do not keep this
    /// skip false on `has_initial_continue`. Ordinary in-flight with no
    /// abort-specific prior stays Running (20:35).
    pub(super) fn unacked_abort_query_must_send_event_oneshot(&self, id: &str) -> bool {
        if !Self::abort_runner_is_shell_completion() {
            return false;
        }
        self.abort_query_has_abort_specific_prior(id)
    }

    /// Send restored Completed `"completed output"` on the named Query
    /// oneshot (`ChannelBackend::query` → `query.respond_to`). Restore and
    /// overlay first. Do not return Err while stash or `completed[id]`
    /// holds that string: `handle_query` would park and the 5s deadline
    /// would snapshot Running.
    pub(super) fn respond_aborted_query_oneshot_with_restored_completed(
        &mut self,
        id: &str,
        respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
    ) -> Result<(), oneshot::Sender<Option<SubagentSnapshot>>> {
        self.restore_aborted_prior_before_query(id);
        self.force_drop_leftover_running_when_aborted_prior_exists(id);
        if let Some(snapshot) = self.aborted_query_event_respond_snapshot(id) {
            let _ = respond_to.send(Some(snapshot.clone()));
            for waiter in self.waiters.remove(id).unwrap_or_default() {
                let _ = waiter.respond_to.send(Some(snapshot.clone()));
            }
            Ok(())
        } else {
            Err(respond_to)
        }
    }

    /// Last step before `handle_query` so Query after abort / unacked start
    /// reads Completed `"completed output"` instead of parking on Running.
    /// Unacked persist-start can still hold `active.deferred_wake` while
    /// the continue row remains; restore that prior (reject already does).
    /// Do not skip that restore: a skip parks Query and the 5s deadline
    /// snapshots Running. Ordinary in-flight with no live prior stays
    /// Running (20:35). abort-14 inserted the live row as-is; persist-ref
    /// clear left empty `result.output`. After take-and-insert, copy the
    /// produced string onto `completed[id].result.output` and drop the
    /// persist ref `completed_snapshot_for_query` would load instead.
    pub(super) fn restore_aborted_prior_before_query(&mut self, id: &str) {
        self.retain_displaced_prior_for_abort(id);
        let leftover_running = self.active.contains_key(id) || self.pending.contains_key(id);
        let completed_success = self
            .completed
            .get(id)
            .is_some_and(|child| child.result.success);
        // Take live `wake_of` / `deferred_wake` and insert Completed with
        // `"completed output"` before `handle_query`. Leftover Running over
        // that row is dropped even while a continue remains: otherwise
        // Query parks and the 5s deadline `finish_progress` Running.
        // Ordinary in-flight with no live prior still skips (20:35).
        let admit = self.aborted_query_must_see_restored_prior(id)
            || (completed_success && leftover_running);
        if !admit {
            return;
        }
        let _ = self.push_cloned_abort_prior(id);
        self.push_produced_output_onto_completed_query_row(id);
        self.force_drop_leftover_running_when_aborted_prior_exists(id);
        if self
            .completed
            .get(id)
            .is_some_and(|child| child.result.success)
            && (self.active.contains_key(id) || self.pending.contains_key(id))
        {
            let _ = self.push_cloned_abort_prior(id);
            self.push_produced_output_onto_completed_query_row(id);
            self.force_drop_leftover_running_when_aborted_prior_exists(id);
        }
        if !self.completed.contains_key(id) && super::wake_abort::stash_has_prior(id) {
            let _ = self.push_cloned_abort_prior(id);
            self.force_drop_leftover_running_when_aborted_prior_exists(id);
        }
        self.answer_query_waiters_with_restored_completed(id);
    }

    /// Completed snapshot the Query event oneshot must send. Overlay stash
    /// `"completed output"` and clear persist. Build from `result.output`
    /// with persist `None` so `completed_snapshot_for_query` cannot load
    /// empty or `[subagent output no longer available]` after unacked
    /// start. Only the restored `completed[id]` row. Do not fall back to
    /// pending/queued (`handle_query` owns those). Leftover Running cannot
    /// win. abort-19 sent `self.waiters` only; abort-20 sent
    /// `query.respond_to` only when observer park was already false.
    /// `coordinator.rs` sends `query.respond_to` / `waiter.respond_to`
    /// with this snapshot after skip-park for this named leftover.
    pub(super) fn aborted_query_event_respond_snapshot(
        &mut self,
        id: &str,
    ) -> Option<SubagentSnapshot> {
        self.push_produced_output_onto_completed_query_row(id);
        if let Some(snapshot) = self
            .completed
            .get(id)
            .filter(|child| {
                child.result.success
                    && !child.request.owner.is_workflow()
                    && !child.result.output.is_empty()
            })
            .map(|child| completed_snapshot(child, None))
        {
            return Some(snapshot);
        }
        // Persist-cleared completed row or missing insert: stash hydrated
        // at start_child still holds `"completed output"`. Build the Query
        // snapshot from that string so `query.respond_to` is not left for
        // `handle_query` to park.
        let stashed = super::wake_abort::clone_stashed_prior(id)?;
        if !stashed.completed.result.success
            || stashed.completed.request.owner.is_workflow()
            || stashed.completed.result.output.is_empty()
        {
            return None;
        }
        Some(completed_snapshot(&stashed.completed, None))
    }

    /// Query restore reads `completed[id]` then `completed_snapshot_for_query`.
    /// A persist ref still set wins over `result.output` and can load empty
    /// or `[subagent output no longer available]` after unacked start.
    /// Prefer the stash hydrated at `start_child` (before persist_start
    /// can overwrite `output.json`) and clear the ref.
    pub(super) fn push_produced_output_onto_completed_query_row(&mut self, id: &str) {
        let stashed = super::wake_abort::clone_stashed_prior(id)
            .map(|displaced| displaced.completed.result.output)
            .filter(|text| !text.is_empty());
        let Some(child) = self.completed.get_mut(id) else {
            return;
        };
        if !child.result.success {
            return;
        }
        // Stash first: persist after unacked start is not `"completed output"`.
        if let Some(stashed) = stashed {
            child.result.output = stashed;
        }
        if child.result.output.is_empty() {
            if let Some(reference) = child.persisted_output_ref.as_deref() {
                if let Some(loaded) = self.runner.load_persisted_output(reference) {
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
}
