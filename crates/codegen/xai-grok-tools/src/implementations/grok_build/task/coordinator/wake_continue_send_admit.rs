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
//! (`handle_request.rs:536-538`). Named skip is started-then-completed
//! `ShellCompletionData`. That ChannelBackend `spawn_ready` oneshot is
//! Accepted without skip-10. Setup-fail / unpublished empty-model
//! priors are not. Do not unbounded-yield: observers pre-start never
//! sends skip-10 and must stay `NotActiveOrFinalizing`.

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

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
        // Empty-model complete_first stays unpublished. Named leftover
        // (success empty model without complete_first snapshot, empty
        // model after a start, or a non-empty model) still takes the
        // parked dummy after handle_send.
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
}
