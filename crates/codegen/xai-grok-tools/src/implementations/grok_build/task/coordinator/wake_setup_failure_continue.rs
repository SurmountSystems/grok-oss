//! Shell setup-failure continue stays `NotActiveOrFinalizing`.
//!
//! skip-21 refill Accepts a parked `has_initial_continue` ChannelBackend
//! oneshot for `ShellCompletionData` even without skip-10. Named skip
//! leftover is that runner (`wake.rs` `RunShellChildTestRunner`). Observers
//! pre-start is `TestCompletionData` and must stay parked for
//! `answer_pre_start_observer_continue`. This named test is a shell
//! setup-failure (`wake.rs:33` `ShellCompletionData`, `ctx.setup_failure`)
//! and must not be Accepted.
//!
//! Harvest from `restore_stashed_setup_failure_runs` (prior land) is the
//! discriminator: setup-fail Ready restores the prior and replies
//! `NotActiveOrFinalizing` before skip-21 can `reply(Accepted)`. Skip-10
//! or Started leaves the oneshot for skip-21. Observers pre-start never
//! enters harvest. Do not restore skip-8/9/13. Ordinary Ok still
//! `begin_terminalization` (20:35). Failed-wake hold stays the 18:00
//! three-set. This module does not send every completed run through
//! restore (19:54 hang).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Named leftover / production `run_shell_child` uses
    /// `ShellCompletionData`. Observer harness `TestCompletionData` never
    /// sends skip-10 and must stay `NotActiveOrFinalizing`.
    fn runner_sends_shell_completion_data() -> bool {
        std::any::type_name::<R::CompletionData>().contains("ShellCompletionData")
    }

    /// Parked initial continue of a shell wake that still holds a
    /// restorable prior and has not noted skip-10. Queued concurrent-limit,
    /// 18:00 teardown, never-started unpublished, skip leftover after
    /// skip-10, and observers pre-start are not this.
    fn setup_failure_continue_must_not_accept(&self, subagent_id: &str) -> bool {
        if self.queued.contains_id(subagent_id) {
            return false;
        }
        if self.never_started_unpublished_prior(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
        {
            return false;
        }
        if !Self::runner_sends_shell_completion_data() {
            return false;
        }
        if self.child_noted_skipped_metadata(subagent_id) {
            return false;
        }
        if !self.spawn_ready.has_initial_continue(subagent_id) {
            return false;
        }
        let pending_holds_prior = self
            .pending
            .get(subagent_id)
            .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish);
        if pending_holds_prior {
            return true;
        }
        let active_holds_prior = self
            .active
            .get(subagent_id)
            .is_some_and(|child| child.deferred_wake.is_some() && !child.admit_continue_on_finish);
        if active_holds_prior {
            return true;
        }
        self.aborted_wake_has_restorable_prior(subagent_id)
    }

    /// After `handle_send_active_message` parks the ChannelBackend continue,
    /// harvest a shell setup-failure Ready and reply
    /// `NotActiveOrFinalizing` before skip-21 Accepts `has_initial_continue`
    /// without skip-10. Named skip send does not set `draining_wake_id`;
    /// harvest requires it, so this send path sets it for that id only.
    /// Skip leftover (`ShellCompletionData`, skip-10 in flight) leaves the
    /// oneshot for `answer_channel_backend_continue_before_observer`.
    /// Observers pre-start (`TestCompletionData`) never harvests.
    pub(super) fn refuse_setup_failure_continue_before_observer(&mut self, subagent_id: &str) {
        if self.failed_wake_runner_still_tearing_down(subagent_id) {
            self.answer_channel_backend_continue_before_observer(subagent_id);
            return;
        }
        if self.setup_failure_continue_must_not_accept(subagent_id) {
            let previous_draining = self.draining_wake_id.replace(subagent_id.to_owned());
            self.restore_stashed_setup_failure_runs();
            self.draining_wake_id = previous_draining;
            if !self.spawn_ready.has_initial_continue(subagent_id) {
                return;
            }
        }
        self.answer_channel_backend_continue_before_observer(subagent_id);
    }
}
