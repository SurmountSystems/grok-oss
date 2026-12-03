//! Setup-failure restore: prior Completed back when the new wake never starts.
//!
//! Drain may stash a Ready failed run while the initial continue is still
//! parked. Skip-metadata holds that oneshot for a skip note. Setup failure
//! never sends that note. First poll of `run_shell_child` is Pending
//! (`rx.await`), so `stashed_drain_runs` can be empty on the send path.
//! Skip-16 `admit_start_admission_continue_on_live_oneshot`
//! (`wake_drain.rs`) still `admit_spawn_ready_messages` →
//! `SpawnReadyMessages::admit` → `acknowledge_initial` Accepted on that
//! parked oneshot when stash is empty. This path harvests the parked
//! setup-fail Ready (or refuses the continue if that run is already gone),
//! rejects `NotActiveOrFinalizing` before that admit can fire, restores
//! the prior, and drops this id's stash row. Other ids stay in
//! `stashed_drain_runs`. Skip-10 / Started leave the oneshot for admit.
//! After a live `wake_of` take, abort stash still has a clone
//! (`clone_stashed_prior` / `is_aborted_wake`); restore that clone so this
//! Ready cannot publish Failed over the prior Completed. Ordinary Ok still
//! `begin_terminalization` (20:35). This module does not send every
//! completed run through restore (19:54 hang). Abort / reject keep their
//! own files.

use std::task::{Context, Poll};

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{ChildRunOutput, ChildRunner};

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Drain-stashed Ready rows whose wake failed before start. Restore the
    /// prior Completed snapshot, reject the parked continue, drop this id's
    /// stash row. Other ids stay in `stashed_drain_runs`.
    ///
    /// Harvest first: named send never first-polled this run into stash, and
    /// skip-16 admit Accepts while `is_parked_continue_awaiting_skip_note`.
    /// Reject does not wait on restore success.
    pub(super) fn restore_stashed_setup_failure_runs(&mut self) {
        self.harvest_parked_setup_failure_ready();
        let ready = std::mem::take(&mut self.stashed_drain_runs);
        let mut kept = Vec::new();
        for (id, output) in ready {
            if self.setup_failure_must_restore(&id, &output) {
                // Reject first so skip-16 `admit_start_admission_continue_on_live_oneshot`
                // cannot `acknowledge_initial` Accepted after this returns.
                self.answer_failed_pre_start_wake_continue(&id);
                let _ = self.restore_displaced_wake_run(&id);
                self.drop_live_run_id(&id);
                continue;
            }
            kept.push((id, output));
        }
        self.stashed_drain_runs.extend(kept);
    }

    /// Named send-path drain is skipped (`pending.wake_of`). First poll is
    /// Pending, so stash is empty and skip-16 would Accept. Poll this
    /// draining id until a setup-fail Ready is stashed, skip-10 lands, or
    /// Started moves the child to `active`. Yield, do not 1ms-sleep. Do not
    /// skip-8 unbounded 1ms. Do not skip-9 / skip-13 250ms. Ordinary Ok
    /// Ready is not restored (20:35).
    fn harvest_parked_setup_failure_ready(&mut self) {
        let Some(id) = self.draining_wake_id.clone() else {
            return;
        };
        if !self.parked_continue_is_setup_fail_candidate(&id) {
            return;
        }
        loop {
            if !self.parked_continue_is_setup_fail_candidate(&id) {
                return;
            }
            if self.active.contains_key(&id) {
                return;
            }
            let pending_in_runs = self.poll_parked_setup_fail_run_into_stash(&id);
            if self
                .stashed_drain_runs
                .iter()
                .any(|(stashed, _)| stashed == &id)
            {
                return;
            }
            while let Ok(event) = self.internal_rx.try_recv() {
                self.handle_internal(event);
            }
            if !self.parked_continue_is_setup_fail_candidate(&id)
                || self.active.contains_key(&id)
                || self
                    .stashed_drain_runs
                    .iter()
                    .any(|(stashed, _)| stashed == &id)
            {
                return;
            }
            if !pending_in_runs {
                // No Ready to match. Refuse now so skip-16 cannot
                // `acknowledge_initial` Accepted on this empty stash.
                self.answer_failed_pre_start_wake_continue(&id);
                let _ = self.restore_displaced_wake_run(&id);
                self.drop_live_run_id(&id);
                return;
            }
            std::thread::yield_now();
        }
    }

    /// Parked initial continue with a restorable prior and no skip-10.
    fn parked_continue_is_setup_fail_candidate(&self, id: &str) -> bool {
        self.spawn_ready.has_initial_continue(id) && self.holds_restorable_setup_fail_prior(id)
    }

    fn poll_parked_setup_fail_run_into_stash(&mut self, id: &str) -> bool {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let runs = std::mem::take(&mut self.runs);
        let mut pending_in_runs = false;
        for mut tagged in runs {
            if tagged.subagent_id != id {
                self.runs.push(tagged);
                continue;
            }
            match std::pin::Pin::new(&mut tagged).poll(&mut cx) {
                Poll::Pending => {
                    pending_in_runs = true;
                    self.runs.push(tagged);
                }
                Poll::Ready((_, output)) => self.stashed_drain_runs.push((id.to_owned(), output)),
            }
        }
        pending_in_runs
    }

    /// Restore when the Ready result is a failed wake and a prior Completed
    /// still exists: live `pending.wake_of` / `active.deferred_wake`, or the
    /// abort stash clone / aborted-wake mark after that live take. Peek only;
    /// `restore_displaced_wake_run` takes.
    fn setup_failure_must_restore(
        &self,
        id: &str,
        output: &std::thread::Result<ChildRunOutput<R::CompletionData>>,
    ) -> bool {
        match output {
            Ok(output) => {
                if output.result.success {
                    return false;
                }
                self.holds_restorable_setup_fail_prior(id)
            }
            Err(_) => false,
        }
    }

    fn holds_restorable_setup_fail_prior(&self, id: &str) -> bool {
        if self.child_noted_skipped_metadata(id) {
            return false;
        }
        let pending_holds_prior = self
            .pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish);
        if pending_holds_prior {
            return true;
        }
        let active_holds_prior = self
            .active
            .get(id)
            .is_some_and(|child| child.deferred_wake.is_some() && !child.admit_continue_on_finish);
        if active_holds_prior {
            return true;
        }
        // Live fields are gone. Peek the abort stash clone; do not
        // take here. Ordinary Ok never reaches this arm.
        self.aborted_wake_has_restorable_prior(id)
    }
}
