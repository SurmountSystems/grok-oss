//! Drain of ready wake runs while a skipped-metadata continue is parked.

use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{ChildRunOutput, ChildRunner};

/// Skip-only bound on the skip-10 gate: parked continue AND skip metadata
/// already noted AND not stashed. That is when the skip note has already
/// arrived. Do not apply this bound to
/// [`is_parked_continue_awaiting_skip_note`] (note still in flight). Ordinary
/// Start never notes skip metadata, never matches skip-10, and does not
/// sleep. Not the 45s wake bound. Not 1ms sleep.
const SKIP_METADATA_NOTE_WAIT: Duration = Duration::from_millis(250);

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn is_parked_drain_run(&self, id: &str) -> bool {
        self.spawn_ready.has_initial_continue(id)
            || self.draining_wake_id.as_ref().is_some_and(|w| w == id)
    }

    /// First poll of a parked continue starts the worker. The original
    /// `R::RunFuture` stays on `runs`. Harvesting Ready would consume it;
    /// `ready(output)` is not `R::RunFuture`.
    pub(super) fn poll_parked_continue_to_start(&mut self) {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let runs = std::mem::take(&mut self.runs);
        for mut tagged in runs {
            let id = tagged.subagent_id.clone();
            if !self.is_parked_drain_run(&id) {
                self.runs.push(tagged);
                continue;
            }
            match std::pin::Pin::new(&mut tagged).poll(&mut cx) {
                Poll::Pending => self.runs.push(tagged),
                Poll::Ready((_, output)) => self.stashed_drain_runs.push((id, output)),
            }
        }
    }

    /// Poll new runs once so a skipped-metadata note can land before this
    /// live oneshot is parked. Ready runs are returned to the caller.
    /// Do not drop `live_run_ids` here. The post-select stash loop drops
    /// after settle so abort restore still sees the id.
    /// Parked continues stay on `runs` with their original `R::RunFuture`.
    fn poll_ready_runs(
        &mut self,
    ) -> Vec<(
        String,
        std::thread::Result<ChildRunOutput<R::CompletionData>>,
    )> {
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut ready = Vec::new();
        let runs = std::mem::take(&mut self.runs);
        for mut tagged in runs {
            let id = tagged.subagent_id.clone();
            if self.is_parked_drain_run(&id) {
                self.runs.push(tagged);
                continue;
            }
            match std::pin::Pin::new(&mut tagged).poll(&mut cx) {
                Poll::Pending => self.runs.push(tagged),
                Poll::Ready((_, output)) => ready.push((id, output)),
            }
        }
        ready
    }

    /// Bind Ready rows then extend (E0499 split). The worker may send a skip
    /// note while that poll starts it. Admit Accepted before a Ready settle
    /// can reject_terminal the parked continue.
    fn poll_ready_extend_then_admit_skip_notes(&mut self) {
        let ready = self.poll_ready_runs();
        self.stashed_drain_runs.extend(ready);
        while let Ok(event) = self.internal_rx.try_recv() {
            self.handle_internal(event);
            self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
        }
    }

    /// True only for a skipped-metadata parked continue. Ordinary Start never
    /// notes skip metadata and never matches, so drain does not sleep.
    fn is_skipped_metadata_parked_continue(&self, subagent_id: &str) -> bool {
        self.spawn_ready.has_initial_continue(subagent_id)
            && self.child_noted_skipped_metadata(subagent_id)
            && !self
                .stashed_drain_runs
                .iter()
                .any(|(id, _)| id == subagent_id)
    }

    /// Parked continue after first poll, skip note not yet in `internal_rx`.
    /// In-flight only. Do not wait [`SKIP_METADATA_NOTE_WAIT`] here. A
    /// harvested Ready fail is not still awaiting a skip note: setup-fail /
    /// unpublished stay parked for restore `NotActiveOrFinalizing`. Not
    /// `drain_waiting_for_skip_note`.
    fn is_parked_continue_awaiting_skip_note(&self, subagent_id: &str) -> bool {
        self.spawn_ready.has_initial_continue(subagent_id)
            && !self.child_noted_skipped_metadata(subagent_id)
            && !self
                .stashed_drain_runs
                .iter()
                .any(|(id, _)| id == subagent_id)
    }

    /// Setup-fail / unpublished / teardown Start-admission continues must
    /// stay `NotActiveOrFinalizing`. Named skip is the parked continue
    /// still awaiting a skip note after first poll (not stashed Ready fail).
    /// Do not require skip-10: the skip note is in flight.
    fn start_admission_continue_must_stay_not_active(&mut self, subagent_id: &str) -> bool {
        self.failed_wake_teardown_blocks_spawn_ready_admit(subagent_id)
            || self.failed_wake_runner_still_tearing_down(subagent_id)
            || self.completed.get(subagent_id).is_some_and(|completed| {
                !completed
                    .terminal_published
                    .load(std::sync::atomic::Ordering::Acquire)
            })
    }

    /// Harvested Ready fail is setup-fail restore. That oneshot stays
    /// `NotActiveOrFinalizing`. A Pending worker (named skip, ordinary
    /// Start) is not this: first poll of `run_shell_child` is `rx.await`.
    fn stashed_failed_pre_start_blocks_admit(&self, subagent_id: &str) -> bool {
        self.stashed_drain_runs.iter().any(|(id, output)| {
            id == subagent_id && matches!(output, Ok(run) if !run.result.success)
        })
    }

    /// Named skip continue on the live oneshot after first drain poll,
    /// before any skip wait, without skip-10. `acknowledge_initial`
    /// Accepted on the ChannelBackend oneshot, not a helper-only gate.
    /// Not every Start-admission continue: setup-fail Ready stash,
    /// unpublished completion, teardown, and concurrent-limit queue stay
    /// parked for restore / settle / `reject_terminal` / dequeue.
    /// Any stash used to block this helper, so a Pending worker that had
    /// already been first-polled never `acknowledge_initial`.
    pub(super) fn admit_start_admission_continue_on_live_oneshot(&mut self, subagent_id: &str) {
        if !self.spawn_ready.has_initial_continue(subagent_id) {
            return;
        }
        if self.queued.contains_id(subagent_id) {
            return;
        }
        if self.start_admission_continue_must_stay_not_active(subagent_id) {
            return;
        }
        if self.stashed_failed_pre_start_blocks_admit(subagent_id) {
            return;
        }
        self.admit_spawn_ready_messages(subagent_id);
    }

    /// Skip metadata is already noted. Arm `admit_continue_on_finish` first
    /// so a later ChannelBackend continue matches
    /// `fresh_continue_targets_skipped_metadata_wake` before that send.
    /// [`answer_channel_backend_continue_after_send`] Accepted on the
    /// ChannelBackend `spawn_ready` oneshot `handle_send` parked, not only
    /// skip-19 `pending_wakes`. skip-11 still requires skip-10. Named skip
    /// without a note yet is
    /// [`admit_start_admission_continue_on_live_oneshot`].
    pub(super) fn admit_skipped_metadata_continue_on_live_oneshot(&mut self, subagent_id: &str) {
        if !self.child_noted_skipped_metadata(subagent_id) {
            return;
        }
        self.arm_admit_continue_on_finish(subagent_id);
        self.answer_channel_backend_continue_after_send(subagent_id);
        self.acknowledge_skipped_metadata_continue(subagent_id);
        self.admit_spawn_ready_messages(subagent_id);
    }

    /// Admit notes already in `internal_rx`. Returns whether the channel closed.
    /// After each skip-10 note, arm `admit_continue_on_finish` so a later
    /// ChannelBackend continue matches immediately.
    pub(super) fn handle_internal_already_queued(&mut self) -> bool {
        loop {
            match self.internal_rx.try_recv() {
                Ok(event) => {
                    self.handle_internal(event);
                    self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => return false,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return true,
            }
        }
    }

    /// First poll of `run_shell_child` only starts the OS thread, so
    /// `NoteSkippedMetadataWake` is still in flight and skip-10 stays
    /// closed. `try_recv` first so the skip note admits Accepted before a
    /// Ready harvest can exit this loop. Setup-fail / unpublished harvest
    /// Ready and return without admitting. Teardown Started / settle
    /// reject_terminal without skip-15 admit-all. Do not apply
    /// [`SKIP_METADATA_NOTE_WAIT`]. Yield, do not 1ms-sleep. Do not skip-8
    /// unbounded 1ms. Do not skip-9 `has_initial_continue` 250ms. Do not
    /// skip-13 250ms on awaiting_skip_note.
    fn yield_for_worker_thread_skip_note(&mut self, subagent_id: &str) {
        loop {
            let disconnected = self.handle_internal_already_queued();
            self.admit_start_admission_continue_on_live_oneshot(subagent_id);
            self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
            if self.is_skipped_metadata_parked_continue(subagent_id) {
                return;
            }
            if !self.is_parked_continue_awaiting_skip_note(subagent_id) || disconnected {
                return;
            }
            std::thread::yield_now();
            self.poll_parked_continue_to_start();
        }
    }

    /// Skip metadata is already noted and the parked continue still holds
    /// the live oneshot. `acknowledge_initial` Accepted now. Ordinary Start
    /// never enters this function: it never notes skip metadata, so
    /// [`is_skipped_metadata_parked_continue`] is false and drain never
    /// calls here. Bound is [`SKIP_METADATA_NOTE_WAIT`]. Yield, do not
    /// 1ms-sleep. Do not skip-8 unbounded wait. Do not skip-9
    /// `has_initial_continue` wait. Not the 45s wake bound.
    fn wait_bounded_for_skip_metadata_note(&mut self, subagent_id: &str) {
        let deadline = Instant::now() + SKIP_METADATA_NOTE_WAIT;
        loop {
            self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
            if !self.is_skipped_metadata_parked_continue(subagent_id) {
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::yield_now();
            if self.handle_internal_already_queued() {
                self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
                return;
            }
        }
    }

    /// After a wake parks its continue, take skip notes already in
    /// `internal_rx` and answer the ChannelBackend oneshot before a Ready
    /// harvest can NotActive it. Then first-poll the worker. skip-15
    /// admitted every Start-admission continue; setup-fail / unpublished
    /// / teardown became Accepted. Those stay parked. 250ms stays skip-10
    /// only. Do not skip-13 250ms on awaiting_skip_note. Do not restore here.
    pub(super) fn drain_internal_until_skipped_metadata_note(&mut self, subagent_id: &str) {
        self.draining_wake_id = Some(subagent_id.to_owned());
        let disconnected = self.handle_internal_already_queued();
        self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
        self.admit_start_admission_continue_on_live_oneshot(subagent_id);
        self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        self.poll_parked_continue_to_start();
        if !disconnected && self.is_parked_continue_awaiting_skip_note(subagent_id) {
            self.yield_for_worker_thread_skip_note(subagent_id);
            self.admit_start_admission_continue_on_live_oneshot(subagent_id);
            self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        }
        if !disconnected && self.is_skipped_metadata_parked_continue(subagent_id) {
            self.wait_bounded_for_skip_metadata_note(subagent_id);
        }
        self.poll_ready_extend_then_admit_skip_notes();
        self.admit_start_admission_continue_on_live_oneshot(subagent_id);
        self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        self.admit_skip_notes_before_stashed_drain_settle();
    }

    /// Parked continue oneshots that still hold the live ChannelBackend
    /// reply. Named skip send does not set `draining_wake_id`: the
    /// unpublished helper skips drain until skip-10, and harvest can note
    /// skip-10 first. skip-18 listed only `has_initial_continue`; the
    /// named continue can sit in `pending_wakes` instead. Drain those ids
    /// then [`acknowledge_skipped_metadata_continue`] Accepted. Do not take
    /// every `spawn_ready` / `wake_of` row here.
    fn parked_live_oneshot_continue_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if let Some(id) = self.draining_wake_id.clone() {
            ids.push(id);
        }
        ids.extend(self.skipped_metadata_continue_oneshot_ids());
        for id in self.pending.keys() {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        for id in self.active.keys() {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        for id in &self.live_run_ids {
            if self.spawn_ready.has_initial_continue(id) {
                ids.push(id.clone());
            }
        }
        ids.sort();
        ids.dedup();
        ids
    }

    /// skip-16 peeked these ids and never drained, so the live
    /// ChannelBackend oneshot stayed unanswered. Drain so the skip note
    /// can land, then `acknowledge_initial` Accepted on that oneshot.
    /// Already-draining ids only admit: their drain already ran. Queued /
    /// unpublished / teardown / failed stash still return in those
    /// helpers. Do not skip-8/9/13 wait here.
    fn admit_parked_live_oneshot_continues(&mut self) {
        for id in self.parked_live_oneshot_continue_ids() {
            if !self.draining_wake_id.as_ref().is_some_and(|w| w == &id) {
                self.drain_parked_live_oneshot_for_skip_note(&id);
            }
            self.admit_start_admission_continue_on_live_oneshot(&id);
            self.admit_skipped_metadata_continue_on_live_oneshot(&id);
        }
    }

    /// First-poll the parked continue and wait for an in-flight skip note
    /// the same way [`drain_internal_until_skipped_metadata_note`] does,
    /// without re-entering settle. Named skip send does not set
    /// `draining_wake_id`; without this drain skip-10 never lands and
    /// skip-11 never answers the oneshot. Yield, do not 1ms-sleep. 250ms
    /// stays skip-10 only. Do not skip-13 250ms on awaiting_skip_note.
    /// Do not 100ms drain-and-restore. Do not idle-return.
    fn drain_parked_live_oneshot_for_skip_note(&mut self, subagent_id: &str) {
        let previous_draining = self.draining_wake_id.replace(subagent_id.to_owned());
        let disconnected = self.handle_internal_already_queued();
        self.arm_admit_continue_on_finish_for_skipped_metadata_wakes();
        self.admit_start_admission_continue_on_live_oneshot(subagent_id);
        self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        self.poll_parked_continue_to_start();
        if !disconnected && self.is_parked_continue_awaiting_skip_note(subagent_id) {
            self.yield_for_worker_thread_skip_note(subagent_id);
            self.admit_start_admission_continue_on_live_oneshot(subagent_id);
            self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        }
        if !disconnected && self.is_skipped_metadata_parked_continue(subagent_id) {
            self.wait_bounded_for_skip_metadata_note(subagent_id);
        }
        self.poll_ready_extend_then_admit_skip_notes();
        self.admit_start_admission_continue_on_live_oneshot(subagent_id);
        self.admit_skipped_metadata_continue_on_live_oneshot(subagent_id);
        if previous_draining
            .as_ref()
            .is_some_and(|id| self.spawn_ready.has_initial_continue(id))
        {
            self.draining_wake_id = previous_draining;
        }
    }

    /// After `handle_send_active_message` returns, skip / abort / reject
    /// notes admit the parked continue. Harvest may already have noted
    /// skip-10 without `draining_wake_id`. Drain every parked live oneshot
    /// then `acknowledge_initial` Accepted. Peek-only skip-16 left that
    /// oneshot unanswered. Do not settle a drain-stashed Ready wake first:
    /// `finish_child` would reject that oneshot. Do not take every
    /// `spawn_ready` row.
    pub(super) fn admit_skip_notes_before_stashed_drain_settle(&mut self) {
        while let Ok(event) = self.internal_rx.try_recv() {
            self.handle_internal(event);
        }
        self.admit_parked_live_oneshot_continues();
        // Ready rows that complete after drain would otherwise settle on
        // `runs.next()` and `finish_child` would reject the parked continue.
        self.poll_ready_extend_then_admit_skip_notes();
        // Skip-note admit unblocks the worker. Poll once more so that Ready
        // cannot land on `runs.next()` before this oneshot is Accepted.
        self.poll_ready_extend_then_admit_skip_notes();
        self.admit_parked_live_oneshot_continues();
        let ready = std::mem::take(&mut self.stashed_drain_runs);
        let mut held = Vec::new();
        for (id, output) in ready {
            // Parked-continue rows (initial spawn or this drain's wake) stay
            // on `runs` as the original `R::RunFuture`. A harvested row is
            // pushed back through `push_ready_run_back`. Leaving it settled
            // lets restore_stashed_setup_failure reject_terminal before the
            // skip note admits Accepted.
            if self.spawn_ready.has_initial_continue(&id)
                || self.draining_wake_id.as_ref().is_some_and(|w| w == &id)
            {
                self.push_ready_run_back(id, output, &mut held);
                continue;
            }
            self.settle_completed_run(id.clone(), output);
            self.drop_live_run_id(&id);
        }
        self.stashed_drain_runs.extend(held);
        if !self
            .draining_wake_id
            .as_ref()
            .is_some_and(|id| self.spawn_ready.has_initial_continue(id))
        {
            self.draining_wake_id = None;
        }
    }

    /// Push a harvested parked-continue row back so this take does not settle
    /// it. The original `R::RunFuture` is already on `runs` when the row was
    /// not harvested. A harvested Ok is not `R::RunFuture` and cannot be
    /// `ready(output)`. Panic payloads cannot be rebuilt as a future. Both
    /// stay in `held`.
    fn push_ready_run_back(
        &mut self,
        id: String,
        output: std::thread::Result<ChildRunOutput<R::CompletionData>>,
        held: &mut Vec<(
            String,
            std::thread::Result<ChildRunOutput<R::CompletionData>>,
        )>,
    ) {
        held.push((id, output));
    }
}
