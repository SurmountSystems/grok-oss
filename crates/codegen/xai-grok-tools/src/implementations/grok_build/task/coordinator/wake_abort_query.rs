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
//! sends Completed `"completed output"` on `query.respond_to`. That send is
//! the named abort continue+Query path once continue is
//! `NotActiveOrFinalizing`. Leftover Active/Finalizing in `active` after
//! ordinary spawn returned does not hide `pending.wake_of`; abort skip stays
//! true there. Abort skip requires an abort-specific prior (`ABORT_PRIORS`
//! stash / abort fail-closed / abort restore overlay / pre-Started
//! `pending.wake_of`), not leftover Running in `active` after
//! `drop_live_run_id` with only `deferred_wake` / stash. Fail-closed send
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
    /// while `pending.wake_of` still holds the prior. Skip that park so the
    /// Query arm else if sends Completed `"completed output"` on that
    /// oneshot. Skip is TRUE only for abort leftover: abort fail-closed
    /// `is_aborted_wake`, abort-unacked leftover (`pending.wake_of` still
    /// Some, including leftover Running / Active/Finalizing in `active`
    /// after ordinary spawn returned when `start_child` did not remove
    /// `active`), abort restore overlay, `ABORT_PRIORS` while the child is
    /// not in `active`, or the pre-Started displaced Completed still on
    /// `pending` even while that leftover sits in `active`. FALSE for the
    /// reject leftover: Started cleared abort-unacked, leftover Running in
    /// `active` after `drop_live_run_id` with only `deferred_wake` / stash
    /// is not abort skip (abort-26 FAIL 4). `TestCompletionData` still parks
    /// (`wake_tests.rs:514`). Fail-closed send already answered the continue;
    /// ordinary in-flight after Started still has `live_run_ids` (20:35).
    pub(super) fn unacked_abort_query_must_send_event_oneshot(&self, id: &str) -> bool {
        if !Self::abort_runner_is_shell_completion() {
            return false;
        }
        self.abort_query_has_abort_specific_prior(id)
    }

    /// Send restored Completed `"completed output"` on the named Query
    /// oneshot (`ChannelBackend::query` → `query.respond_to`). This is the
    /// named abort continue+Query path: coordinator Query abort else if
    /// calls this with `query.respond_to` once continue is
    /// `NotActiveOrFinalizing`. Leftover Active/Finalizing in `active`
    /// after ordinary spawn returned must not steal that send (leftover
    /// Running park / 5s deadline). Snapshot the hydrated pre-Started
    /// `pending.wake_of` / Started `active.deferred_wake` / stash first:
    /// restore take drops that live field, and abort-24 stash can already
    /// be missing, so overlay-after-take left `query.respond_to` unsent.
    /// Do not return Err while that string still sits on pending,
    /// `deferred_wake`, stash, or `completed[id]`: `handle_query` would park
    /// and the 5s deadline would snapshot Running.
    pub(super) fn respond_aborted_query_oneshot_with_restored_completed(
        &mut self,
        id: &str,
        respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
    ) -> Result<(), oneshot::Sender<Option<SubagentSnapshot>>> {
        self.retain_displaced_prior_for_abort(id);
        self.overlay_stashed_output_onto_live_abort_prior(id);
        if let Some(snapshot) = self.aborted_query_event_respond_snapshot(id) {
            let _ = respond_to.send(Some(snapshot.clone()));
            for waiter in self.waiters.remove(id).unwrap_or_default() {
                let _ = waiter.respond_to.send(Some(snapshot.clone()));
            }
            self.restore_aborted_prior_before_query(id);
            self.force_drop_leftover_running_when_aborted_prior_exists(id);
            return Ok(());
        }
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
    /// start. Leftover Active/Finalizing in `active` after ordinary spawn
    /// returned cannot win over `completed[id]`, stash, live
    /// `pending.wake_of`, or live `active.deferred_wake`. abort-19 sent
    /// `self.waiters` only; abort-20 sent `query.respond_to` only when
    /// observer park was already false. `coordinator.rs` Query abort else
    /// if sends `query.respond_to` with this snapshot on the named abort
    /// continue+Query path.
    pub(super) fn aborted_query_event_respond_snapshot(
        &mut self,
        id: &str,
    ) -> Option<SubagentSnapshot> {
        self.retain_displaced_prior_for_abort(id);
        self.overlay_stashed_output_onto_live_abort_prior(id);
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
        // at start_child / Started still holds `"completed output"`. Hydrate
        // that clone (persist ref may still load) so leftover Running in
        // `active` after `drop_live_run_id` still sends on `query.respond_to`.
        if let Some(mut stashed) = super::wake_abort::clone_stashed_prior(id) {
            self.hydrate_completed_output_for_query(&mut stashed.completed);
            if stashed.completed.result.success
                && !stashed.completed.request.owner.is_workflow()
                && !stashed.completed.result.output.is_empty()
            {
                return Some(completed_snapshot(&stashed.completed, None));
            }
        }
        // Abort leftover Query before Started: retain wrote
        // `"completed output"` onto live `pending.wake_of`. Send that
        // snapshot on `query.respond_to` even when stash is empty.
        let pending = self
            .pending
            .get(id)
            .and_then(|child| child.wake_of.as_ref());
        if let Some(displaced) = pending {
            if displaced.completed.result.success
                && !displaced.completed.request.owner.is_workflow()
                && !displaced.completed.result.output.is_empty()
            {
                return Some(completed_snapshot(&displaced.completed, None));
            }
        }
        // Abort leftover Query after Started: `take_pending_wake_of` moved
        // that hydrated prior onto `active.deferred_wake`. Send it on
        // `query.respond_to` even when stash and `pending.wake_of` are empty.
        let deferred = self
            .active
            .get(id)
            .and_then(|child| child.deferred_wake.as_ref());
        if let Some(displaced) = deferred {
            if displaced.completed.result.success
                && !displaced.completed.request.owner.is_workflow()
                && !displaced.completed.result.output.is_empty()
            {
                return Some(completed_snapshot(&displaced.completed, None));
            }
        }
        None
    }

    /// Copy stash `"completed output"` onto live `pending.wake_of` /
    /// `active.deferred_wake` when persist-start fail left those fields
    /// empty. Leftover Active/Finalizing in `active` after ordinary spawn
    /// returned does not own that string; Query abort else if still sends
    /// it on `query.respond_to` from the live prior. Reject leftover after
    /// Started has no `pending.wake_of`.
    fn overlay_stashed_output_onto_live_abort_prior(&mut self, id: &str) {
        let Some(stashed) = super::wake_abort::clone_stashed_prior(id) else {
            return;
        };
        if stashed.completed.result.output.is_empty() {
            return;
        }
        let output = stashed.completed.result.output;
        if let Some(displaced) = self
            .pending
            .get_mut(id)
            .and_then(|child| child.wake_of.as_mut())
        {
            if displaced.completed.result.success && displaced.completed.result.output.is_empty() {
                displaced.completed.result.output = output.clone();
                displaced.completed.persisted_output_ref = None;
            }
        }
        if let Some(displaced) = self
            .active
            .get_mut(id)
            .and_then(|child| child.deferred_wake.as_mut())
        {
            if displaced.completed.result.success && displaced.completed.result.output.is_empty() {
                displaced.completed.result.output = output;
                displaced.completed.persisted_output_ref = None;
            }
        }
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
