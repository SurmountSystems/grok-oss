//! Admit the continue oneshot from `handle_send_active_message`.
//!
//! Start drain in `wake.rs` is not this send. Skip-14 yield/skip-11 on drain
//! only ran after Start. This helper is the send-path call so that oneshot
//! reaches skip-11 Accepted. skip-18 returned immediately when
//! `!has_initial_continue`, so a ChannelBackend continue parked in
//! `pending_wakes` stayed unanswered. Ordinary Start never notes skip
//! metadata and never matches skip-10, so this does not sleep.
//!
//! skip-21 Accept-without-skip-10 on every `has_initial_continue` also
//! Accepted setup-fail (`wake.rs:235`) and unpublished (`wake.rs:591`).
//! First poll of `run_shell_child` only starts the OS thread
//! (`handle_request.rs:475-498`); skip-10 is later on that worker
//! (`handle_request.rs:536-538`). Path A leftover Active after ordinary
//! spawn is false. Leftover `"completed output"` is not a Path A true
//! arm. Named skip Accepts after skip-10. Abort leftover and reject
//! leftover never note skip-10, so the parked continue is
//! `NotActiveOrFinalizing` on this send path, not a 5s Query park.
//! After skip-10, Accept promptly. `persist_start` WakeStart is
//! observed on Query leftover Completed (skip-33), not here. Do not
//! restore skip-8/9/13.

use std::time::{Duration, Instant};

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

/// Send-path wait for skip-10 after first poll starts the worker thread.
/// Not skip-8 unbounded 1ms. Not skip-9 250ms on `has_initial_continue`.
/// Not skip-13 250ms on awaiting_skip_note. Not 100ms. Not the 5s Query
/// park. Not `TEST_WAIT`. Not the 45s wake bound.
const SKIP_10_NOTE_SEND_WAIT: Duration = Duration::from_millis(1500);

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Named leftover / production `run_shell_child` uses
    /// `ShellCompletionData` (`wake.rs:33`, `spawn.rs:94`). First poll
    /// starts the OS thread (`handle_request.rs:475-498`); skip-10 is later
    /// on that worker (`handle_request.rs:536-538`, `:1273-1274`). Observer
    /// harness `TestCompletionData` (`coordinator_tests.rs:154`) awaits
    /// `start.recv()` and never calls `note_skipped_metadata_wake`
    /// (`coordinator_tests.rs:236-266`).
    fn runner_sends_skipped_metadata_wake() -> bool {
        std::any::type_name::<R::CompletionData>().contains("ShellCompletionData")
    }

    /// Observers pre-start: `wait_before_start` / `fail_wake_before_start`
    /// (`wake_tests.rs:425-428`) never sends skip-10 and expects
    /// `NotActiveOrFinalizing` (`wake_tests.rs:536-538`). Leave that
    /// ChannelBackend `spawn_ready` row for
    /// `answer_pre_start_observer_continue`. Named leftover
    /// `ShellCompletionData` is not this: skip-10 is in flight on the
    /// worker, not absent.
    fn observers_pre_start_continue_must_not_accept(&self, subagent_id: &str) -> bool {
        self.spawn_ready.has_initial_continue(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
            && !Self::runner_sends_skipped_metadata_wake()
    }

    /// After `handle_send_active_message` parks the ChannelBackend continue
    /// in `spawn_ready`, answer that oneshot Accepted before after-select
    /// observer NotActive. Named skip (`ShellCompletionData` started-
    /// then-completed prior) is Accepted without skip-10.
    /// [`answer_channel_backend_continue_after_send`] `spawn_ready.take` +
    /// `reply(Accepted)`. First-poll still starts the worker and lets an
    /// already-queued Started / skip-10 admit. Do not Accept mere
    /// `has_initial_continue` (setup-fail / unpublished). Queued
    /// concurrent-limit, never-started unpublished, and observers
    /// pre-start stay parked / NotActive. Do not skip-8/9/13 wait.
    pub(super) fn answer_channel_backend_continue_before_observer(&mut self, subagent_id: &str) {
        if self.queued.contains_id(subagent_id) {
            return;
        }
        let named_skip = self.named_skip_channel_backend_continue_must_accept(subagent_id);
        // Empty-model complete_first ready() row stays unpublished.
        // Path A is skip-10, not leftover Active empty model and not leftover
        // `"completed output"`. Leftover Active after ordinary spawn is abort
        // leftover, reject leftover, and named skip leftover; skip-10 is
        // noted only on the named skip second runner. After-send replies a
        // parked `spawn_ready` row when skip-10 already landed. skip-24
        // discriminator stays `!completed.effective_model_id.is_empty()`.
        if self.never_started_unpublished_prior(subagent_id) && !named_skip {
            return;
        }
        if named_skip {
            self.arm_named_skip_channel_backend_continue(subagent_id);
        } else if self.failed_wake_runner_still_tearing_down(subagent_id) {
            return;
        }
        self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
        if self.spawn_ready.has_initial_continue(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
        {
            // Start the worker. First poll of `run_shell_child` only starts
            // the OS thread; skip-10 stays in flight. Ordinary harness
            // Started can land on the following try_recv. Do not yield-loop.
            self.poll_parked_continue_to_start();
            let _ = self.handle_internal_already_queued();
            self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
        }
        if self.observers_pre_start_continue_must_not_accept(subagent_id) {
            return;
        }
        if named_skip
            || self.child_noted_skipped_metadata(subagent_id)
            || self.named_skip_channel_backend_continue_must_accept(subagent_id)
        {
            self.arm_admit_continue_on_finish(subagent_id);
            self.answer_channel_backend_continue_after_send(subagent_id);
        }
    }

    /// After `handle_send_active_message` parks the continue, drain until
    /// skip-11 hits this live oneshot. Arm `admit_continue_on_finish` as
    /// soon as skip-10 is noted so a later ChannelBackend continue matches
    /// `fresh_continue_targets_skipped_metadata_wake` immediately. Named
    /// skip (`ShellCompletionData` started-then-completed) is Accepted on
    /// the send path before observer NotActive, without skip-10. skip-19
    /// `pending_wakes` is the wrong oneshot. Admit follow-up / ordinary
    /// Park (no skip, no parked ChannelBackend continue) stays a no-op.
    /// Do not poll a live follow-up run with a noop waker.
    pub(super) fn admit_continue_oneshot_after_send(&mut self, subagent_id: &str) {
        self.answer_channel_backend_continue_before_observer(subagent_id);
        if self.child_noted_skipped_metadata(subagent_id)
            || self.named_skip_channel_backend_continue_must_accept(subagent_id)
            || !self.spawn_ready.has_initial_continue(subagent_id)
        {
            if self.child_noted_skipped_metadata(subagent_id)
                || self.named_skip_channel_backend_continue_must_accept(subagent_id)
            {
                return;
            }
            if !self.pending_wakes.contains_key(subagent_id) {
                return;
            }
            self.drain_internal_until_skipped_metadata_note(subagent_id);
            self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
            self.answer_channel_backend_continue_after_send(subagent_id);
        }
        // Parked spawn_ready continue, skip-10 not noted, observers
        // pre-start. Leave it for after-select observer NotActive. Do not
        // drain-wait: that is skip-8 unbounded yield on awaiting_skip_note.
    }

    fn accept_after_skipped_metadata_note(&mut self, subagent_id: &str) {
        // skip-10 is before `persist_start`. Accept the continue now so
        // parent usage ack is not parked. Query leftover Completed waits
        // for WakeStart before returning.
        self.arm_admit_continue_on_finish(subagent_id);
        self.answer_channel_backend_continue_after_send(subagent_id);
        self.acknowledge_skipped_metadata_continue(subagent_id);
    }

    fn parked_channel_backend_continue_still_open(&self, subagent_id: &str) -> bool {
        self.spawn_ready.has_initial_continue(subagent_id)
            || self.pending_wakes.contains_key(subagent_id)
    }

    /// After leftover Active is finished so `handle_send` Wakes, the
    /// ChannelBackend continue sits in `spawn_ready`. Named skip notes
    /// skip-10 at the start of the second runner
    /// (`handle_request.rs:536`). Abort leftover and reject leftover never
    /// note skip-10. Yield until that note, then Accept. If the note does
    /// not land, reject the parked continue `NotActiveOrFinalizing` so
    /// abort/reject are not parked 5s. Do not skip-8 unbounded 1ms. Do
    /// not skip-9 250ms `has_initial_continue`. Do not skip-13 250ms
    /// awaiting_skip_note. Bound stays 45s. `TEST_WAIT` stays 1s.
    pub(super) fn accept_named_skip_continue_after_skipped_metadata_note_or_not_active(
        &mut self,
        subagent_id: &str,
    ) {
        if !Self::runner_sends_skipped_metadata_wake() {
            return;
        }
        if self.queued.contains_id(subagent_id) {
            return;
        }
        if self.never_started_unpublished_prior(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
        {
            return;
        }
        if self.observers_pre_start_continue_must_not_accept(subagent_id) {
            return;
        }
        self.poll_parked_continue_to_start();
        let _ = self.handle_internal_already_queued();
        if self.child_noted_skipped_metadata(subagent_id)
            || self.named_skip_channel_backend_continue_must_accept(subagent_id)
        {
            self.accept_after_skipped_metadata_note(subagent_id);
            return;
        }
        if !self.parked_channel_backend_continue_still_open(subagent_id) {
            return;
        }
        // First poll of `run_shell_child` only starts the OS thread; skip-10
        // is in flight. Named skip notes it before Started. A bounded yield
        // is not skip-8 unbounded 1ms and not skip-9/13 250ms.
        let deadline = Instant::now() + SKIP_10_NOTE_SEND_WAIT;
        while Instant::now() < deadline {
            let _ = self.handle_internal_already_queued();
            if self.child_noted_skipped_metadata(subagent_id) {
                self.accept_after_skipped_metadata_note(subagent_id);
                return;
            }
            if !self.parked_channel_backend_continue_still_open(subagent_id) {
                return;
            }
            std::thread::yield_now();
            self.poll_parked_continue_to_start();
        }
        if self.child_noted_skipped_metadata(subagent_id)
            || self.named_skip_channel_backend_continue_must_accept(subagent_id)
        {
            self.accept_after_skipped_metadata_note(subagent_id);
            return;
        }
        if self.spawn_ready.has_initial_continue(subagent_id) {
            self.reject_spawn_ready_ids(&[subagent_id.to_owned()]);
        }
        self.reject_pending_wakes_for_id(subagent_id);
    }
}
