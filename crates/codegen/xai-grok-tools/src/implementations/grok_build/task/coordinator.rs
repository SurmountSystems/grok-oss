//! Single-writer subagent coordinator actor.
//!
//! The actor owns the command receiver, the admission queue, pending/active/
//! completed state, concrete blocking waiters, foreground deadlines,
//! cancellation, and the terminal delivery disposition. All hosts drive it
//! through `ChannelBackend`; only their `ChildRunner` implementations differ.
//!
//! There is intentionally no shared mutable state in this module. A runner's
//! associated futures may be `Send` or non-`Send`; the resulting actor future
//! inherits that property naturally on stable Rust.

pub(crate) mod active_message;
mod agent_quotas;
mod agent_targets;
mod completion;
mod graph;
mod query;
mod queue;
mod root_targets;
mod spawn;
mod wake;
mod wake_abandoned_incarnations;
mod wake_abort;
mod wake_abort_query;
mod wake_abort_restore_snapshot;
mod wake_cancelled_retry_occupancy;
mod wake_concurrent_limit;
mod wake_continue_send_admit;
mod wake_default_root_seam;
mod wake_drain;
mod wake_failed_teardown;
mod wake_granted_legacy;
mod wake_granted_resolution;
mod wake_named_skip_channel_backend_send;
mod wake_named_skip_query;
mod wake_outer_ancestor;
mod wake_peer_root;
mod wake_pre_start_finish_child;
mod wake_pre_start_observers;
mod wake_pre_start_rollback;
mod wake_query_waiters;
mod wake_reject;
mod wake_reject_query;
mod wake_root_replay;
mod wake_setup_fail;
mod wake_setup_failure_continue;
mod wake_skipped_metadata_continue;
mod wake_stale_admission;
mod wake_target_resolution;
mod wake_terminal_publication;
mod wake_unpublished;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use futures::FutureExt;
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::{mpsc, oneshot};
use xai_tool_types::HandedOffSubagentState;

use super::active_message::ActiveMessageIngress;
use super::admission::Admission;
use super::coordinator_state::PendingDisposition;
use super::coordinator_state::{
    ActiveChild, BlockingWaiter, BufferedCompletion, ChildRecord, CompletedChild,
    DisplacedCompletedChild, ForegroundChild, InternalEvent, ListRequest, PendingChild,
    ProgressFuture, ProgressTarget, ReplyFuture, TaggedFuture, active_summary,
    background_at_deadline, background_if_caller_gone, completed_snapshot, completed_summary,
    hand_off_to_background, sleep_until, terminal_snapshot, workflow_outstanding,
};
use super::types::{
    ActiveAgentMessageOutcome, ActiveMessageTarget, AgentAddress, HandedOffForegroundSubagent,
    SpawnedSubagentRef, SubagentCancelOutcome, SubagentCancelTarget, SubagentDescribeOutcome,
    SubagentEvent, SubagentFollowUpOutcome, SubagentFollowUpRequest, SubagentOutstandingReply,
    SubagentRegistryCounts, SubagentRequest, SubagentResult, SubagentResumeLookup,
    SubagentResumeSource, SubagentSnapshot, SubagentValidateTypeOutcome,
    restore_parent_write_set_on_child_finish,
};
pub use active_message::ActiveChildGeneration;
use active_message::{ActiveMessageFuture, ActiveMessageLifecycle, SpawnReadyMessages};
use agent_quotas::AgentMessageQuotas;
use graph::SpawnGraph;
use root_targets::{RootTargetKey, RootTargetLifecycle};

pub use super::coordinator_state::{
    ACTIVE_MESSAGE_ADMISSION_TIMEOUT, ACTIVE_MESSAGE_FINALIZATION_TIMEOUT,
    ACTIVE_MESSAGE_SPAWN_READY_TIMEOUT, ActiveMessageAdmission, ChildCompletion, ChildControl,
    ChildReporter, ChildRunOutput, ChildRunRequest, ChildRunner, CompletionDisposition,
    CoordinatorConfig, LimitedSpawnOrigin, LocalBoxFuture, MAX_ACTIVE_MESSAGE_ADMISSIONS,
    MAX_ACTIVE_MESSAGE_ADMISSIONS_PER_CHILD, MAX_COMPLETED_ENTRIES, SendBoxFuture, StartedChild,
    SubagentLimitDecision, SubagentLimitNotice, SubagentLimitSink, SubagentProgress, WakeOrigin,
};
use queue::{QUEUED_REAP_INTERVAL, QueuedCaller, SpawnQueue, StartOrigin};
use wake::PendingWake;

/// After every external sender is gone, leftover child futures must settle or
/// the actor cancels them and returns. A closed command channel plus a parked
/// run, a held turn, or a terminal output otherwise waits with no unpark, and
/// the caller's `JoinHandle::await` never completes.
const INGRESS_CLOSED_SHUTDOWN: std::time::Duration = std::time::Duration::from_secs(30);

/// Channel-owned subagent lifecycle actor.
pub struct SubagentCoordinator<R: ChildRunner> {
    commands: mpsc::UnboundedReceiver<SubagentEvent>,
    active_message_ingress: Option<mpsc::UnboundedReceiver<ActiveMessageIngress>>,
    agent_message_sender_factory: Option<super::agent_message_sender::AgentMessageSenderFactory>,
    internal_tx: mpsc::UnboundedSender<InternalEvent<R::Control>>,
    internal_rx: mpsc::UnboundedReceiver<InternalEvent<R::Control>>,
    terminal_published_tx: mpsc::UnboundedSender<String>,
    terminal_published_rx: mpsc::UnboundedReceiver<String>,
    runner: R,
    config: CoordinatorConfig,
    admission: Admission,
    queued: SpawnQueue,
    /// When the queued sweep last ran; bounds how stale an out-of-band
    /// token cancel of a queued spawn can get (see [`Self::next_deadline`]).
    last_queued_reap: tokio::time::Instant,
    /// Re-entry latch: `finish_child` runs the queued sweep, and finishing a
    /// cancelled queued entry routes back through `finish_child`. The inner
    /// sweep is a no-op (a cancelled entry frees no running slot).
    draining_queued: bool,
    pending: HashMap<String, PendingChild>,
    active: HashMap<String, ActiveChild<R::Control>>,
    completed: HashMap<String, CompletedChild>,
    completed_order: VecDeque<String>,
    agent_message_quotas: AgentMessageQuotas,
    root_active_messages: HashMap<RootTargetKey, RootTargetLifecycle<R::RootControl>>,
    pending_wakes: HashMap<String, Vec<PendingWake>>,
    next_completion_age: u64,
    graph: SpawnGraph,
    waiters: HashMap<String, Vec<BlockingWaiter>>,
    drain_waiters: HashMap<PromptScope, Vec<oneshot::Sender<SubagentOutstandingReply>>>,
    workflow_cancel_waiters: HashMap<String, Vec<oneshot::Sender<SubagentCancelOutcome>>>,
    /// Per-parent delete-path teardown drain, present only while a responder-bearing `TeardownSession` (`/delete`) waits for the session's children
    /// to finish. While an entry exists, spawn admission stays closed and [`SubagentEvent::OpenSpawnAdmission`] cannot reopen it (a racing
    /// next-turn open would reopen Task spawns mid-delete).
    teardown_drains: HashMap<String, TeardownDrain>,
    /// Parent sessions that received `ParentSession` cancel. Non-workflow spawns are rejected until
    /// [`SubagentEvent::OpenSpawnAdmission`] (next turn) or teardown drain completes, so a detached
    /// late `TaskTool` spawn cannot outrun Stop / delete.
    spawn_blocked_sessions: HashSet<String>,
    usage_not_applied_prompts: HashSet<PromptScope>,
    pending_completions: Vec<BufferedCompletion>,
    runs: FuturesUnordered<
        TaggedFuture<futures::future::CatchUnwind<std::panic::AssertUnwindSafe<R::RunFuture>>>,
    >,
    /// Ids whose runner future is still in `runs`. After a failed wake restores
    /// the prior completion, a send must stay `NotActiveOrFinalizing` until
    /// that id leaves this set.
    live_run_ids: HashSet<String>,
    /// Ids whose failed wake restored the prior completion while the runner is
    /// still tearing down. Ordinary completed-child wakes are not in this set.
    hold_failed_wake_teardown: HashSet<String>,
    /// Cancelled retry occupancy after reject restore dropped pending/active
    /// and `drop_live_run_id` cleared live. `RegistryCounts` adds this.
    cancelled_retry_occupancy: HashSet<String>,
    validations: FuturesUnordered<ReplyFuture<R::ValidateFuture, SubagentValidateTypeOutcome>>,
    descriptions: FuturesUnordered<ReplyFuture<R::DescribeFuture, SubagentDescribeOutcome>>,
    active_messages: FuturesUnordered<ActiveMessageFuture>,
    /// Parked sends and the admission semaphore they re-acquire on start.
    spawn_ready: SpawnReadyMessages,
    /// Completed child ids whose wake skipped the start-metadata write.
    /// A later continue to that completed child is accepted on the live
    /// oneshot. Other continues are not in this set.
    skipped_metadata_wake_ids: HashSet<String>,
    /// Wake ids whose `Started` deferred admission has not committed.
    /// Abort / rejected deferred / uncommitted settle restore from
    /// `deferred_wake`. Ordinary `started()` success is not in this set, so
    /// that run still `begin_terminalization`.
    uncommitted_deferred_wakes: HashSet<String>,
    /// Wake id whose `spawn_ready` continue is parked across a one-pass
    /// drain. Skip / abort / reject notes after that send use the actor
    /// poll path. Drain must not Fail, reject, or Drop that oneshot.
    draining_wake_id: Option<String>,
    /// Ready wake runs taken during drain while the continue is still parked.
    /// Settled after handle returns so skip / abort / reject notes win.
    stashed_drain_runs: Vec<(
        String,
        std::thread::Result<ChildRunOutput<R::CompletionData>>,
    )>,
    terminal_outputs: HashMap<String, ChildRunOutput<R::CompletionData>>,
    /// Turn output parked while a nested agent is still running.
    /// The completion notice is a different function. This record stays in
    /// `active` until the coordinator has written its own report.
    turn_end_held: HashMap<String, ChildRunOutput<R::CompletionData>>,
    /// Run returned and no own report is written yet. Still listed.
    /// Not a live target for the completion buffer.
    turn_returned_without_report: HashSet<String>,
    /// Own report recorded. Finished waits on this and on no live nested agent.
    own_report_written: HashSet<String>,
    /// Completion notice already sent. Not the move into `completed`.
    completion_notice_delivered: HashSet<String>,
    /// `(coordinator id, nested id)` when a nested completion was delivered
    /// to a coordinator that is still listed.
    l2_received_l3_completions: Vec<(String, String)>,
    /// Task text for an admitted L2, keyed by that L2 id.
    l2_task_text: HashMap<String, String>,
    /// Actions for an L2, keyed by that L2 id. Each site appends one action.
    l2_recorded_actions: HashMap<String, Vec<String>>,
    progress: FuturesUnordered<ProgressFuture<<R::Control as ChildControl>::ProgressFuture>>,
    list_requests: HashMap<u64, ListRequest>,
    next_list_request_id: u64,
    /// Blocking queries that arrived before any Spawn for that id. Held
    /// for a short grace so a fire-and-forget spawn's returned id is
    /// waitable immediately; released as not_found if Spawn never follows.
    queries_waiting_for_spawn: HashMap<String, Vec<QueryWaitingForSpawn>>,
    /// `resume_from` joiners of a live reserved-description child. They
    /// receive that child's terminal `SubagentResult` and do not occupy a
    /// second uniqueness slot.
    join_spawn_replies: HashMap<String, Vec<oneshot::Sender<SubagentResult>>>,
}

/// A blocking query that arrived before the coordinator processed Spawn
/// for this id.
pub(super) struct QueryWaitingForSpawn {
    grace_deadline: tokio::time::Instant,
    block_until: tokio::time::Instant,
    parent_session_id: Option<String>,
    respond_to: oneshot::Sender<Option<SubagentSnapshot>>,
}

/// Backstop for a delete-path teardown hold: if a cancelled child never
/// finishes, force-reopen the session's spawn admission after this long (with a
/// warning) rather than blocking spawns for the process lifetime.
const TEARDOWN_DRAIN_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// In-flight delete-path teardown drain: responders to resolve once the last
/// child drains, and the backstop deadline that force-reopens admission.
struct TeardownDrain {
    waiters: Vec<oneshot::Sender<()>>,
    deadline: tokio::time::Instant,
}

/// Receiver paired with one coordinator-capable sender.
pub struct SubagentCoordinatorReceiver {
    commands: mpsc::UnboundedReceiver<SubagentEvent>,
    pub(crate) active_messages: mpsc::UnboundedReceiver<ActiveMessageIngress>,
    active_message_permits: Arc<tokio::sync::Semaphore>,
    active_message_capacity: usize,
    agent_message_sender_factory: super::agent_message_sender::AgentMessageSenderFactory,
}

impl SubagentCoordinatorReceiver {
    /// Discard coordinator-only ingress and retain the ordinary event receiver.
    #[doc(hidden)]
    pub fn into_event_receiver(self) -> mpsc::UnboundedReceiver<SubagentEvent> {
        self.commands
    }

    fn new() -> (
        crate::implementations::grok_build::task::backend::SubagentCoordinatorSender,
        Self,
    ) {
        Self::paired_with_capacity(MAX_ACTIVE_MESSAGE_ADMISSIONS)
    }

    #[cfg(test)]
    pub(crate) fn active_message_available_permits(&self) -> usize {
        self.active_message_permits.available_permits()
    }

    #[cfg(test)]
    pub(crate) fn with_capacity(
        capacity: usize,
    ) -> (
        crate::implementations::grok_build::task::backend::SubagentCoordinatorSender,
        Self,
    ) {
        Self::paired_with_capacity(capacity)
    }

    fn paired_with_capacity(
        capacity: usize,
    ) -> (
        crate::implementations::grok_build::task::backend::SubagentCoordinatorSender,
        Self,
    ) {
        let (tx, commands) = mpsc::unbounded_channel();
        let (active_message_tx, active_messages) = mpsc::unbounded_channel();
        let active_message_capacity = capacity.max(1);
        let active_message_permits = Arc::new(tokio::sync::Semaphore::new(active_message_capacity));
        let agent_message_sender_factory =
            super::agent_message_sender::AgentMessageSenderFactory::new(
                active_message_tx.downgrade(),
                Arc::clone(&active_message_permits),
                active_message_capacity,
            );
        (
            crate::implementations::grok_build::task::backend::SubagentCoordinatorSender::from_paired_channels(
                tx,
                active_message_tx,
                Arc::clone(&active_message_permits),
                active_message_capacity,
            ),
            Self {
                commands,
                active_messages,
                active_message_permits,
                active_message_capacity,
                agent_message_sender_factory,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PromptScope {
    parent_session_id: String,
    prompt_id: String,
}

impl PromptScope {
    fn new(parent_session_id: String, prompt_id: String) -> Self {
        Self {
            parent_session_id,
            prompt_id,
        }
    }
}

/// Whether the child session should shut down when its turn returns.
/// False while a nested agent this coordinator spawned is still running,
/// so the same session can take another model turn. True when no nested
/// agent is live, including a finished L3.
pub fn shutdown_session_on_turn_end(spawned_child_still_running: bool) -> bool {
    !spawned_child_still_running
}

/// The coordinator's own report lives under `~/.agents/reports/`.
/// A run that returns without that path is not finished.
fn output_contains_own_report(output: &str) -> bool {
    output.contains(".agents/reports/")
}

/// A trailing line that is only an own-report path is a finish signal.
/// Callers, snapshots, and the completion buffer keep the task answer.
fn separate_own_report_marker(output: &Arc<str>) -> (Arc<str>, bool) {
    let text = output.as_ref();
    if !output_contains_own_report(text) {
        return (Arc::clone(output), false);
    }
    let trimmed = text.trim_end_matches('\n');
    if let Some((head, line)) = trimmed.rsplit_once('\n') {
        if is_own_report_path_line(line) && !output_contains_own_report(head) {
            return (Arc::from(head), true);
        }
    } else if is_own_report_path_line(trimmed) {
        return (Arc::from(""), true);
    }
    (Arc::clone(output), true)
}

fn is_own_report_path_line(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.contains(".agents/reports/") && !line.chars().any(char::is_whitespace)
}

impl<R: ChildRunner> SubagentCoordinator<R> {
    pub fn channel() -> (
        crate::implementations::grok_build::task::backend::SubagentCoordinatorSender,
        SubagentCoordinatorReceiver,
    ) {
        SubagentCoordinatorReceiver::new()
    }

    /// Build a legacy coordinator that rejects public active-message events.
    pub fn new(
        commands: mpsc::UnboundedReceiver<SubagentEvent>,
        runner: R,
        config: CoordinatorConfig,
    ) -> Self {
        Self::from_receivers(commands, None, None, 0, None, runner, config)
    }

    /// Build a coordinator from the receiver paired by [`Self::channel`].
    pub fn from_channel(
        receiver: SubagentCoordinatorReceiver,
        runner: R,
        config: CoordinatorConfig,
    ) -> Self {
        Self::from_receivers(
            receiver.commands,
            Some(receiver.active_messages),
            Some(receiver.active_message_permits),
            receiver.active_message_capacity,
            Some(receiver.agent_message_sender_factory),
            runner,
            config,
        )
    }

    fn from_receivers(
        commands: mpsc::UnboundedReceiver<SubagentEvent>,
        active_message_ingress: Option<mpsc::UnboundedReceiver<ActiveMessageIngress>>,
        active_message_permits: Option<Arc<tokio::sync::Semaphore>>,
        active_message_capacity: usize,
        agent_message_sender_factory: Option<
            super::agent_message_sender::AgentMessageSenderFactory,
        >,
        runner: R,
        config: CoordinatorConfig,
    ) -> Self {
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (terminal_published_tx, terminal_published_rx) = mpsc::unbounded_channel();
        Self {
            commands,
            active_message_ingress,
            agent_message_sender_factory,
            internal_tx,
            internal_rx,
            terminal_published_tx,
            terminal_published_rx,
            runner,
            admission: Admission::new(config.limits),
            queued: SpawnQueue::default(),
            last_queued_reap: tokio::time::Instant::now(),
            draining_queued: false,
            config,
            pending: HashMap::new(),
            active: HashMap::new(),
            completed: HashMap::new(),
            completed_order: VecDeque::new(),
            agent_message_quotas: AgentMessageQuotas::default(),
            root_active_messages: HashMap::new(),
            pending_wakes: HashMap::new(),
            next_completion_age: 0,
            graph: SpawnGraph::default(),
            waiters: HashMap::new(),
            drain_waiters: HashMap::new(),
            workflow_cancel_waiters: HashMap::new(),
            teardown_drains: HashMap::new(),
            spawn_blocked_sessions: HashSet::new(),
            usage_not_applied_prompts: HashSet::new(),
            pending_completions: Vec::new(),
            runs: FuturesUnordered::new(),
            live_run_ids: HashSet::new(),
            hold_failed_wake_teardown: HashSet::new(),
            cancelled_retry_occupancy: HashSet::new(),
            validations: FuturesUnordered::new(),
            descriptions: FuturesUnordered::new(),
            active_messages: FuturesUnordered::new(),
            spawn_ready: SpawnReadyMessages::new(active_message_permits, active_message_capacity),
            skipped_metadata_wake_ids: HashSet::new(),
            uncommitted_deferred_wakes: HashSet::new(),
            draining_wake_id: None,
            stashed_drain_runs: Vec::new(),
            terminal_outputs: HashMap::new(),
            turn_end_held: HashMap::new(),
            turn_returned_without_report: HashSet::new(),
            own_report_written: HashSet::new(),
            completion_notice_delivered: HashSet::new(),
            l2_received_l3_completions: Vec::new(),
            l2_task_text: HashMap::new(),
            l2_recorded_actions: HashMap::new(),
            progress: FuturesUnordered::new(),
            list_requests: HashMap::new(),
            next_list_request_id: 0,
            queries_waiting_for_spawn: HashMap::new(),
            join_spawn_replies: HashMap::new(),
        }
    }

    pub async fn run(mut self) {
        let mut commands_open = true;
        let mut active_message_ingress_open = self.active_message_ingress.is_some();
        let mut ingress_closed_at: Option<tokio::time::Instant> = None;
        loop {
            let external_closed = !commands_open && !active_message_ingress_open;
            if external_closed {
                if ingress_closed_at.is_none() {
                    ingress_closed_at = Some(tokio::time::Instant::now());
                }
            } else {
                ingress_closed_at = None;
            }
            // Queued spawns need no exit check: queued non-empty means some
            // session is at capacity, so `runs` is non-empty, and the last
            // `finish_child` drains the queue before `runs` empties.
            if external_closed
                && self.runs.is_empty()
                && self.validations.is_empty()
                && self.descriptions.is_empty()
                && self.active_messages.is_empty()
                && self.spawn_ready.is_empty()
                && self.terminal_outputs.is_empty()
                && self.turn_end_held.is_empty()
                && self.progress.is_empty()
            {
                debug_assert!(
                    self.queued.is_empty(),
                    "actor exiting with spawns still queued"
                );
                break;
            }

            let shutdown_at = ingress_closed_at.map(|closed| closed + INGRESS_CLOSED_SHUTDOWN);
            let deadline = self.next_deadline();
            tokio::select! {
                biased;
                Some(event) = self.internal_rx.recv() => self.handle_internal(event),
                Some(subagent_id) = self.terminal_published_rx.recv() => {
                    self.handle_terminal_published(subagent_id);
                },
                Some(completion) = self.active_messages.next(), if !self.active_messages.is_empty() => {
                    self.finish_active_message(completion);
                }
                Some((id, output)) = self.runs.next(), if !self.runs.is_empty() => {
                    self.drop_live_run_id(&id);
                    // Ordinary completed-child wakes terminalize. Restore only
                    // abort / rejected deferred / uncommitted settle.
                    self.settle_completed_run(id, output);
                }
                ingress = async {
                    #[expect(
                        clippy::expect_used,
                        reason = "active_message_ingress_open is initialized from Option::is_some and the receiver is never taken"
                    )]
                    self.active_message_ingress
                        .as_mut()
                        .expect(
                            "active_message_ingress_open is initialized from Option::is_some and the receiver is never taken",
                        )
                        .recv()
                        .await
                }, if active_message_ingress_open => {
                    match ingress {
                        Some(ingress) => {
                            let continue_id = match ingress.request.request.target() {
                                ActiveMessageTarget::ChildId(id) => Some(id.clone()),
                                ActiveMessageTarget::Agent { agent_id } => {
                                    Some(agent_id.as_str().to_owned())
                                }
                                ActiveMessageTarget::Address(_) | ActiveMessageTarget::Parent => {
                                    None
                                }
                            };
                            if let Some(id) = continue_id.as_deref() {
                                // Arm named skip before unpublished refuse so
                                // empty-model Pending-arm ordinary completions
                                // are not NotActive before handle_send parks
                                // the ChannelBackend oneshot in spawn_ready.
                                // skip-22 take after that refuse was empty.
                                self.handle_named_skip_channel_backend_continue_send(
                                    id, ingress,
                                );
                            } else {
                                self.handle_send_active_message(ingress);
                            }
                        }
                        None => active_message_ingress_open = false,
                    }
                }
                Some((respond_to, outcome)) = self.validations.next(), if !self.validations.is_empty() => {
                    let _ = respond_to.send(outcome);
                }
                Some((respond_to, outcome)) = self.descriptions.next(), if !self.descriptions.is_empty() => {
                    let _ = respond_to.send(outcome);
                }
                Some((seed, target, progress)) = self.progress.next(), if !self.progress.is_empty() => {
                    self.finish_progress(seed, target, progress);
                }
                command = self.commands.recv(), if commands_open => {
                    match command {
                        Some(command) => {
                            self.reap_abandoned_callers();
                            self.handle_command(command);
                        }
                        None => commands_open = false,
                    }
                }
                // A foreground caller dropping its spawn-reply receiver must wake the loop here: the reap that clears it from the
                // turn-blocking set, and any parked drain waiting on it, would otherwise stall until the next command or the far-later
                // foreground deadline.
                _ = std::future::poll_fn(|cx| {
                    poll_caller_abandoned(&mut self.pending, &mut self.active, cx)
                }) => self.reap_abandoned_callers(),
                _ = sleep_until(Some(shutdown_at.unwrap_or_else(|| {
                    tokio::time::Instant::now() + INGRESS_CLOSED_SHUTDOWN
                }))), if shutdown_at.is_some() => {
                    tracing::warn!(
                        "coordinator ingress closed with work still parked; cancelling children and exiting"
                    );
                    self.cancel_all_children();
                    break;
                }
                _ = sleep_until(deadline), if deadline.is_some() => self.process_deadlines(),
            }
            // Skip / abort / reject notes queued while handle_send ran. Reject
            // notes first, drop rejected stash rows, restore setup-failure
            // (never sends a skip note), then skip helper holds parked
            // continues and settles the rest. Restore setup-failure again
            // after that hold so a drain-held pre-start fail or cancel
            // restores the prior Completed snapshot before the query timeout.
            while let Ok(event) = self.internal_rx.try_recv() {
                self.handle_internal(event);
            }
            self.drop_rejected_stashed_drain_runs();
            self.note_cancelled_retry_occupancy_after_rejected_drop();
            // Parked begin() continue + pending wake_of makes harvest
            // yield_now-spin, so process_deadlines never sends the Query
            // oneshot at wake_tests.rs:528. Clear draining_wake_id only.
            // Do not reply that continue Accepted: skip-16
            // admit_spawn_ready_messages acknowledge_initial is compile-11
            // at wake_tests.rs:536. Restore answers NotActiveOrFinalizing.
            self.release_pre_start_observer_continue_on_actor_poll();
            self.restore_stashed_setup_failure_runs();
            if !self.pre_start_observer_continue_must_stay_parked() {
                self.admit_skip_notes_before_stashed_drain_settle();
            }
            self.restore_stashed_setup_failure_runs();
            self.resolve_drain_waiters();
            self.evict_completed_overflow();
        }

        self.cancel_all_children();
        self.active_messages.clear();
    }

    fn handle_command(&mut self, command: SubagentEvent) {
        match command {
            SubagentEvent::Spawn(command) => self.handle_spawn(command),
            SubagentEvent::Query(query) => {
                // Reject leftover Query after send already returned
                // NotActiveOrFinalizing: send restored Completed on
                // query.respond_to before abort skip / abort take and
                // before observer park. After that send, abort skip is
                // true (continue answered, displaced prior exists).
                // Abort-first stole this leftover: abort take then
                // handle_query parked Running { turn_count: 1 }. Abort
                // skip stays true for the abort named test (else if).
                // Observer TestCompletionData still parks
                // (wake_tests.rs:514).
                if self.unacked_rejected_query_must_send_event_oneshot(&query.subagent_id) {
                    self.restore_rejected_prior_for_query(&query.subagent_id);
                    match self.respond_rejected_query_oneshot_with_restored_completed(
                        &query.subagent_id,
                        query.respond_to,
                    ) {
                        Ok(()) => {}
                        Err(respond_to) => {
                            self.handle_query(
                                query.subagent_id,
                                query.parent_session_id,
                                query.block,
                                query.timeout_ms,
                                respond_to,
                            );
                        }
                    }
                } else if self.unacked_abort_query_must_send_event_oneshot(&query.subagent_id)
                    && !self.child_noted_skipped_metadata(&query.subagent_id)
                {
                    // skip-10 named skip leftover is `"completed output"` on
                    // pending.wake_of. Abort restore returns Ok(()) on that
                    // and would send leftover Completed without waiting for
                    // persist_start, then force_drop the live wake. Skip-10
                    // falls through to else. Abort leftover never notes
                    // skip-10. Do not rewrite the abort helper.
                    match self.respond_aborted_query_oneshot_with_restored_completed(
                        &query.subagent_id,
                        query.respond_to,
                    ) {
                        Ok(()) => {}
                        Err(respond_to) => {
                            self.handle_query(
                                query.subagent_id,
                                query.parent_session_id,
                                query.block,
                                query.timeout_ms,
                                respond_to,
                            );
                        }
                    }
                } else if self.pre_start_observer_query_must_park(
                    &query.subagent_id,
                    query.parent_session_id.as_deref(),
                    query.block,
                ) {
                    self.park_pre_start_observer_query_waiter(
                        query.subagent_id,
                        query.timeout_ms,
                        query.respond_to,
                    );
                } else {
                    // skip-10 Query leftover Completed: wait for persist_start
                    // WakeStart before answering. Not abort-restore Err only
                    // (Ok on `"completed output"` skipped the wait). Reject-
                    // first stays first. Abort else-if is skip-10 gated so
                    // named skip reaches this wait. Not on the send oneshot.
                    self.answer_named_skip_query_after_wake_start_publication(query);
                }
            }
            SubagentEvent::Cancel(request) => match request.target {
                SubagentCancelTarget::SubagentId(id) => {
                    let outcome = self.cancel_one(&id, request.parent_session_id.as_deref(), true);
                    let _ = request.respond_to.send(outcome);
                }
                SubagentCancelTarget::ParentPromptId(prompt_id) => {
                    self.cancel_parent_prompt(&prompt_id, request.parent_session_id.as_deref());
                    let _ = request.respond_to.send(SubagentCancelOutcome::Cancelled);
                }
                SubagentCancelTarget::ParentSession => {
                    let outcome = self.cancel_parent_session(request.parent_session_id.as_deref());
                    let _ = request.respond_to.send(outcome);
                }
                SubagentCancelTarget::WorkflowRunId(run_id) => {
                    self.cancel_workflow_children(&run_id, request.parent_session_id.as_deref());
                    if workflow_outstanding(&self.pending, &self.active, &run_id) == 0 {
                        let _ = request.respond_to.send(SubagentCancelOutcome::Cancelled);
                    } else {
                        self.workflow_cancel_waiters
                            .entry(run_id)
                            .or_default()
                            .push(request.respond_to);
                    }
                }
            },
            SubagentEvent::ListActive(request) => {
                let summaries = self
                    .active
                    .values()
                    .filter(|child| {
                        self.graph
                            .is_reachable_from(&child.request.id, &request.parent_session_id)
                            && !child.request.owner.is_workflow()
                    })
                    .map(active_summary)
                    .collect();
                let _ = request.respond_to.send(summaries);
            }
            SubagentEvent::ListCompleted(request) => {
                let summaries = self
                    .completed
                    .values()
                    .filter(|child| {
                        self.graph
                            .is_reachable_from(&child.request.id, &request.parent_session_id)
                            && !child.request.owner.is_workflow()
                    })
                    .map(completed_summary)
                    .collect();
                let _ = request.respond_to.send(summaries);
            }
            SubagentEvent::ListRunning(request) => {
                self.handle_list_running(request.parent_session_id, request.respond_to);
            }
            SubagentEvent::Completions(request) => {
                // Suppressed owned completions stay buffered for the requester's next unsuppressed request
                let (drained, kept): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut self.pending_completions)
                        .into_iter()
                        .partition(|completion| {
                            completion.is_owned_by(request.parent_session_id.as_deref())
                                && !request
                                    .suppress_ids
                                    .iter()
                                    .any(|id| id == completion.summary.subagent_id())
                        });
                self.pending_completions = kept;
                let completions = drained
                    .into_iter()
                    .map(|completion| completion.summary)
                    .collect();
                let _ = request.respond_to.send(completions);
            }
            SubagentEvent::PeekCompletions(request) => {
                let completions = self
                    .pending_completions
                    .iter()
                    .filter(|completion| {
                        completion.is_owned_by(request.parent_session_id.as_deref())
                    })
                    .map(|completion| completion.summary.clone())
                    .collect();
                let _ = request.respond_to.send(completions);
            }
            SubagentEvent::TeardownSession {
                parent_session_id,
                respond_to,
            } => {
                self.pending_completions
                    .retain(|completion| completion.parent_session_id != parent_session_id);
                self.teardown_session_children(&parent_session_id);
                // Only the delete path (responder present) holds spawn admission closed until children drain, so a next-turn
                // OpenSpawnAdmission cannot reopen Task spawns mid-delete. Close / idle unload (no responder) keep the pre-existing
                // behavior: cancel children and leave admission untouched.
                if let Some(respond_to) = respond_to {
                    if self.session_has_children(&parent_session_id) {
                        self.begin_teardown_drain(parent_session_id, respond_to);
                    } else {
                        let _ = respond_to.send(());
                    }
                }
            }
            SubagentEvent::OpenSpawnAdmission { parent_session_id } => {
                // Next-turn reopen after Stop is intentional even while cancelled
                // children finish — but not while a delete-path TeardownSession
                // is draining.
                if !self.teardown_drains.contains_key(&parent_session_id) {
                    self.spawn_blocked_sessions.remove(&parent_session_id);
                }
            }
            SubagentEvent::Outstanding(request) => {
                let reply = self.outstanding_reply(&request.parent_session_id, &request.prompt_id);
                let _ = request.respond_to.send(reply);
            }
            SubagentEvent::WaitPromptDrained(request) => {
                let reply = self.outstanding_reply(&request.parent_session_id, &request.prompt_id);
                if reply.live_ids.is_empty() {
                    let _ = request.respond_to.send(reply);
                } else {
                    self.drain_waiters
                        .entry(PromptScope::new(
                            request.parent_session_id,
                            request.prompt_id,
                        ))
                        .or_default()
                        .push(request.respond_to);
                }
            }
            SubagentEvent::ClearUsageNotApplied(request) => {
                self.usage_not_applied_prompts.remove(&PromptScope::new(
                    request.parent_session_id,
                    request.prompt_id,
                ));
            }
            SubagentEvent::MarkUsageNotApplied(request) => {
                self.usage_not_applied_prompts.insert(PromptScope::new(
                    request.parent_session_id,
                    request.prompt_id,
                ));
                let _ = request.respond_to.send(());
            }
            SubagentEvent::RegistryCounts(request) => {
                let _ = request.respond_to.send(SubagentRegistryCounts {
                    pending: self.pending.len(),
                    active: self.active.len() + self.tearing_down_wake_run_count(),
                    completed: self.completed.len(),
                    queued: self.queued.len(),
                });
            }
            SubagentEvent::Inspect(request) => {
                self.handle_inspect(
                    request.subagent_id,
                    request.parent_session_id,
                    request.respond_to,
                );
            }
            SubagentEvent::SpawnedRefs(request) => {
                let mut refs: Vec<_> = self
                    .active
                    .values()
                    .filter(|child| {
                        child.request.parent_session_id == request.parent_session_id
                            && child.request.parent_prompt_id.as_deref() == Some(&request.prompt_id)
                    })
                    .map(|child| SpawnedSubagentRef {
                        subagent_id: child.request.id.clone(),
                        child_session_id: child.child_session_id.clone(),
                        subagent_type: child.request.subagent_type.clone(),
                        description: child.request.description.clone(),
                        persona: child.persona.clone(),
                        resumed_from: child.resumed_from.clone(),
                    })
                    .chain(
                        self.completed
                            .values()
                            .filter(|child| {
                                child.request.parent_session_id == request.parent_session_id
                                    && child.request.parent_prompt_id.as_deref()
                                        == Some(&request.prompt_id)
                            })
                            .map(|child| SpawnedSubagentRef {
                                subagent_id: child.request.id.clone(),
                                child_session_id: child.child_session_id.clone(),
                                subagent_type: child.request.subagent_type.clone(),
                                description: child.request.description.clone(),
                                persona: child.persona.clone(),
                                resumed_from: child.resumed_from.clone(),
                            }),
                    )
                    .collect();
                refs.sort_by(|a, b| a.subagent_id.cmp(&b.subagent_id));
                let _ = request.respond_to.send(refs);
            }
            SubagentEvent::HandOffForeground(request) => {
                let handed_off =
                    self.hand_off_prompt_foreground(&request.parent_session_id, &request.prompt_id);
                let _ = request.respond_to.send(handed_off);
            }
            SubagentEvent::ValidateType(request) => {
                self.validations.push(ReplyFuture {
                    future: Box::pin(
                        self.runner
                            .validate_type(request.subagent_type, request.parent_session_id),
                    ),
                    respond_to: Some(request.respond_to),
                });
            }
            SubagentEvent::DescribeType(request) => {
                self.descriptions.push(ReplyFuture {
                    future: Box::pin(self.runner.describe_type(
                        request.subagent_type,
                        request.harness_agent_type,
                        request.parent_session_id,
                    )),
                    respond_to: Some(request.respond_to),
                });
            }
            SubagentEvent::LoopUnitActive(request) => {
                let is_active = self.pending.values().any(|child| {
                    child.request.runtime_overrides.loop_task_id.as_deref()
                        == Some(&request.task_id)
                }) || self.active.values().any(|child| {
                    child.request.runtime_overrides.loop_task_id.as_deref()
                        == Some(&request.task_id)
                }) || self.queued.iter().any(|queued| {
                    queued.request.runtime_overrides.loop_task_id.as_deref()
                        == Some(&request.task_id)
                });
                let _ = request.respond_to.send(is_active);
            }
            SubagentEvent::FollowUp(request) => self.handle_follow_up(request),
            SubagentEvent::RecordOwnReport {
                subagent_id,
                respond_to,
            } => {
                let recorded = self.record_own_report(&subagent_id);
                let _ = respond_to.send(recorded);
            }
            SubagentEvent::L2CompletionDeliveries { respond_to } => {
                let _ = respond_to.send(self.l2_received_l3_completions.clone());
            }
            SubagentEvent::L2RecordedTask {
                subagent_id,
                respond_to,
            } => {
                let task_text = self.l2_task_text.get(&subagent_id).cloned();
                let actions = self
                    .l2_recorded_actions
                    .get(&subagent_id)
                    .cloned()
                    .unwrap_or_default();
                let _ = respond_to.send((task_text, actions));
            }
        }
    }

    fn evict_completed_overflow(&mut self) {
        while self.completed.len() > MAX_COMPLETED_ENTRIES {
            let Some(id) = self.completed_order.pop_front() else {
                break;
            };
            self.completed.remove(&id);
            self.skipped_metadata_wake_ids.remove(&id);
            self.reject_pending_wakes_for_id(&id);
            self.graph.remove(&id);
            self.clear_target_incarnation(&id);
        }
    }

    fn handle_terminal_published(&mut self, subagent_id: String) {
        self.reenter_root_and_granted_resolution_after_publication(subagent_id.clone());
        if !self.root_replay_holds_the_incarnation_granted_senders_pending(&subagent_id) {
            self.dispatch_default_root_parked_wakes(subagent_id);
        }
    }

    fn reject_pending_wakes_for_id(&mut self, subagent_id: &str) -> usize {
        let pending = self.pending_wakes.remove(subagent_id).unwrap_or_default();
        let count = pending.len();
        let skipped_metadata = self
            .pending
            .get(subagent_id)
            .is_some_and(|child| child.admit_continue_on_finish)
            || self
                .active
                .get(subagent_id)
                .is_some_and(|child| child.admit_continue_on_finish);
        for pending in pending {
            let outcome = if skipped_metadata {
                ActiveAgentMessageOutcome::Accepted {
                    message_id: format!("parent-agent-message-{}", uuid::Uuid::now_v7()),
                }
            } else {
                ActiveAgentMessageOutcome::NotActiveOrFinalizing
            };
            let _ = pending.ingress.request.respond_to.send(outcome);
        }
        count
    }

    /// Parked `pending_wakes` for this skipped-metadata id. The parked
    /// `spawn_ready` continue is admitted from `NoteSkippedMetadataWake`
    /// via `admit_spawn_ready_messages`, not by taking every spawn_ready row.
    fn accept_skipped_metadata_continue(&mut self, subagent_id: &str) {
        for pending in self.pending_wakes.remove(subagent_id).unwrap_or_default() {
            if self.fresh_continue_targets_skipped_metadata_wake(&pending.ingress.request) {
                self.handle_send_active_message(pending.ingress);
            } else {
                let _ = pending
                    .ingress
                    .request
                    .respond_to
                    .send(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
            }
        }
    }

    /// Ordinary completed runs `begin_terminalization`. Restore only when
    /// `pending_wake_must_restore` (uncommitted deferred / abort / rejected
    /// deferred). Sending every completed run through restore hangs ordinary
    /// completed-child wakes that still hold a displaced record.
    fn settle_completed_run(
        &mut self,
        id: String,
        output: std::thread::Result<ChildRunOutput<R::CompletionData>>,
    ) {
        match output {
            Ok(output) => {
                if self.pending_wake_must_restore(&id, &output.result) {
                    self.restore_or_settle_polled_wake_runs(vec![(id, Ok(output))]);
                } else {
                    self.begin_terminalization(&id, output);
                }
            }
            Err(_) => self.begin_panicked_terminalization(&id),
        }
    }

    /// A finished wake run that still holds the prior completion must restore
    /// it. Settling that run publishes `Running { turn_count: 1 }` and leaves
    /// unacked abort / rejected deferred without the prior snapshot.
    /// Ordinary completed-child wakes are not restored here.
    pub(super) fn restore_or_settle_polled_wake_runs(
        &mut self,
        ready: Vec<(
            String,
            std::thread::Result<ChildRunOutput<R::CompletionData>>,
        )>,
    ) {
        let mut rest = Vec::new();
        for (id, output) in ready {
            if self.child_noted_skipped_metadata(&id) {
                rest.push((id, output));
                continue;
            }
            let must_restore = match &output {
                Ok(output) => self.pending_wake_must_restore(&id, &output.result),
                Err(_) => {
                    self.pending
                        .get(&id)
                        .is_some_and(|child| child.wake_of.is_some())
                        || self.active.get(&id).is_some_and(|child| {
                            child.deferred_wake.is_some() && !child.admit_continue_on_finish
                        })
                }
            };
            if must_restore && self.restore_displaced_wake_run(&id) {
                continue;
            }
            if self.restore_stashed_reject_prior(&id) {
                continue;
            }
            rest.push((id, output));
        }
        self.settle_polled_runs(rest);
    }

    fn restore_displaced_wake_run(&mut self, id: &str) -> bool {
        if self.restore_prior_observers_on_pre_start_wake_exit(id) {
            return true;
        }
        // Abort stash is the push-back when drain already took the live field.
        let Some(displaced) = self.take_displaced_wake_for_abort(id) else {
            return false;
        };
        if let Some(child) = self.active.remove(id) {
            child.cancellation.cancel();
            child.control.cancel();
            drop(child);
        } else if let Some(child) = self.pending.remove(id) {
            child.cancellation.cancel();
            drop(child);
        }
        self.uncommitted_deferred_wakes.remove(id);
        self.restore_displaced_completion(displaced);
        self.running_count_changed();
        self.reject_spawn_ready_ids(&[id.to_owned()]);
        self.note_failed_wake_teardown_hold(id);
        true
    }

    fn child_noted_skipped_metadata(&self, subagent_id: &str) -> bool {
        self.skipped_metadata_wake_ids.contains(subagent_id)
            || self
                .pending
                .get(subagent_id)
                .is_some_and(|child| child.admit_continue_on_finish)
            || self
                .active
                .get(subagent_id)
                .is_some_and(|child| child.admit_continue_on_finish)
    }

    fn settle_polled_runs(
        &mut self,
        ready: Vec<(
            String,
            std::thread::Result<ChildRunOutput<R::CompletionData>>,
        )>,
    ) {
        for (id, output) in ready {
            match output {
                Ok(output) => self.begin_terminalization(&id, output),
                Err(_) => self.begin_panicked_terminalization(&id),
            }
        }
    }

    fn reject_pending_wakes_for_session(&mut self, parent_session_id: &str) -> usize {
        let doomed: Vec<String> = self
            .pending_wakes
            .keys()
            .filter(|subagent_id| {
                self.completed.get(*subagent_id).is_some_and(|completed| {
                    completed.request.parent_session_id == parent_session_id
                })
            })
            .cloned()
            .collect();
        doomed
            .iter()
            .map(|subagent_id| self.reject_pending_wakes_for_id(subagent_id))
            .sum()
    }

    fn handle_internal(&mut self, event: InternalEvent<R::Control>) {
        match event {
            InternalEvent::Started {
                subagent_id,
                child,
                defer_admission,
                admit_skipped_metadata,
                respond_to,
            } => {
                let StartedChild {
                    child_session_id,
                    persona,
                    resumed_from,
                    child_cwd,
                    worktree_path,
                    effective_model_id,
                    definition_background,
                    control,
                } = child;
                let Some(mut pending) = self.pending.remove(&subagent_id) else {
                    if admit_skipped_metadata {
                        self.admit_spawn_ready_messages(&subagent_id);
                        let _ = respond_to.send(true);
                    } else {
                        let _ = respond_to.send(false);
                    }
                    return;
                };
                if pending.cancellation.is_cancelled() {
                    if admit_skipped_metadata {
                        // A skipped metadata write still promotes. Drop the
                        // parked cancel so the wake is not terminal on insert.
                        pending.cancellation = tokio_util::sync::CancellationToken::new();
                    } else {
                        self.pending.insert(subagent_id.clone(), pending);
                        let _ = respond_to.send(false);
                        // Never becomes active: human parked sends are terminal.
                        self.reject_spawn_ready_ids(&[subagent_id]);
                        return;
                    }
                }
                let promoted_id = subagent_id.clone();
                #[cfg(not(test))]
                debug_assert_eq!(child_session_id, pending.request.id);
                if child_session_id != pending.request.id {
                    tracing::warn!(
                        subagent_id = %pending.request.id,
                        child_session_id,
                        "child session identity diverged; disabling agent messaging",
                    );
                }
                let is_wake_promotion = pending.wake_of.is_some();
                let admit_continue_on_finish =
                    pending.admit_continue_on_finish || admit_skipped_metadata;
                // Abort / rejected deferred / uncommitted settle still need
                // the displaced Completed snapshot after Started. Ordinary
                // `started()` success does not restore: that id is not in
                // `uncommitted_deferred_wakes`, so it still
                // `begin_terminalization`.
                let deferred_wake = Self::take_pending_wake_of(&mut pending);
                self.active.insert(
                    subagent_id,
                    ActiveChild {
                        request: pending.request,
                        started_at: pending.started_at,
                        cancellation: pending.cancellation,
                        spawn_reply: pending.spawn_reply,
                        foreground_deadline: pending.foreground_deadline,
                        handle_only: pending.handle_only,
                        definition_background,
                        explicitly_killed: pending.explicitly_killed,
                        disposition: pending.disposition,
                        child_session_id,
                        persona,
                        resumed_from,
                        child_cwd,
                        worktree_path,
                        effective_model_id,
                        attempt_id: pending.attempt_id,
                        generation: pending.generation,
                        agent_address: pending.agent_address,
                        spawner_session_id: pending.spawner_session_id,
                        active_messages: ActiveMessageLifecycle::default(),
                        deferred_wake,
                        admit_continue_on_finish,
                        control,
                    },
                );
                // After the child is live so retain can clone `deferred_wake`.
                if defer_admission {
                    self.note_uncommitted_deferred_wake(&promoted_id);
                }
                if is_wake_promotion {
                    if !defer_admission {
                        self.activate_wake_incarnation(&promoted_id);
                    }
                } else {
                    let _ = self.current_target_incarnation(&promoted_id);
                }
                let _ = respond_to.send(true);
                if !defer_admission {
                    self.admit_spawn_ready_messages(&promoted_id);
                }
            }
            InternalEvent::SettleDeferredStart {
                subagent_id,
                is_committed,
                respond_to,
            } => {
                // Reject owns deferred-admission settle (`handle_settle_deferred_start`
                // in `wake_reject.rs`). Abort owns persist-start fail before Started
                // and later abort of a committed-at-start wake
                // (`handle_abort_settle_deferred_start` in `wake_abort.rs`).
                // `rejected_deferred_start_already_restored` is true while
                // `pending.wake_of` is still Some; that must not steal
                // `is_committed: false` before Started into reject.
                if self.uncommitted_deferred_wakes.contains(&subagent_id)
                    || (is_committed && self.rejected_deferred_start_already_restored(&subagent_id))
                {
                    self.handle_settle_deferred_start(subagent_id, is_committed, respond_to);
                } else {
                    self.handle_abort_settle_deferred_start(subagent_id, is_committed, respond_to);
                }
            }
            InternalEvent::NoteSkippedMetadataWake {
                subagent_id,
                respond_to,
            } => {
                self.skipped_metadata_wake_ids.insert(subagent_id.clone());
                if let Some(child) = self.pending.get_mut(&subagent_id) {
                    child.admit_continue_on_finish = true;
                }
                if let Some(child) = self.active.get_mut(&subagent_id) {
                    child.admit_continue_on_finish = true;
                }
                // Flag the live skipped-metadata wake. Admit this id's parked
                // spawn_ready continue so acknowledge_initial completes
                // Accepted. Do not take every spawn_ready row.
                self.accept_skipped_metadata_continue(&subagent_id);
                self.admit_spawn_ready_messages(&subagent_id);
                let _ = respond_to.send(true);
            }
            InternalEvent::Finalizing {
                subagent_id,
                respond_to,
            } => self.handle_active_message_finalizing(subagent_id, respond_to),
            InternalEvent::DropSpawnerClaim { subagent_id } => {
                self.graph.drop_advertise(&subagent_id);
            }
            InternalEvent::ResolvedSubagentType {
                subagent_id,
                subagent_type,
                respond_to,
            } => {
                let updated = if let Some(child) = self.pending.get_mut(&subagent_id) {
                    child.request.subagent_type = subagent_type;
                    true
                } else if let Some(child) = self.active.get_mut(&subagent_id) {
                    child.request.subagent_type = subagent_type;
                    true
                } else if let Some(queued) = self
                    .queued
                    .iter_mut()
                    .find(|queued| queued.request.id == subagent_id)
                {
                    queued.request.subagent_type = subagent_type;
                    true
                } else {
                    false
                };
                let _ = respond_to.send(updated);
            }
            InternalEvent::ResumeSource {
                source_id,
                parent_session_id,
                respond_to,
            } => {
                let lookup = if self.resume_target_is_still_running(&source_id, &parent_session_id)
                {
                    SubagentResumeLookup::Active
                } else if let Some(child) = self.completed.get(&source_id).filter(|child| {
                    self.resume_source_visible(
                        &source_id,
                        &child.request,
                        parent_session_id.as_str(),
                    )
                }) {
                    SubagentResumeLookup::Completed(Box::new(SubagentResumeSource {
                        subagent_id: child.request.id.clone(),
                        child_session_id: child.child_session_id.clone(),
                        child_cwd: child.child_cwd.clone(),
                        worktree_path: child.worktree_path.clone(),
                        snapshot_ref: child.snapshot_ref.clone(),
                        subagent_type: child.request.subagent_type.clone(),
                        persona: child.persona.clone(),
                        model_id: Some(child.effective_model_id.clone()),
                    }))
                } else {
                    SubagentResumeLookup::Missing
                };
                let _ = respond_to.send(lookup);
            }
            InternalEvent::SpawnedChildStillRunning {
                subagent_id,
                respond_to,
            } => {
                let _ = respond_to.send(self.spawned_child_still_running(&subagent_id));
            }
        }
    }

    fn start_child(
        &mut self,
        request: SubagentRequest,
        spawn_reply: Option<oneshot::Sender<SubagentResult>>,
        registered_tx: Option<oneshot::Sender<()>>,
        origin: StartOrigin,
        agent_address: Option<AgentAddress>,
        spawner_session_id: Option<String>,
        wake_origin: Option<WakeOrigin>,
        wake_of: Option<DisplacedCompletedChild>,
    ) {
        let id = request.id.clone();
        // `CancellationToken::child_token`: parent cancel cancels this role.
        // `finish_child` cancels the child token, which does not cancel the parent,
        // so a finished role does not cancel the token later roles still hold.
        let cancellation = request.cancel_token.child_token();
        // `spawn_reply: None`: the caller was auto-backgrounded while queued.
        let handle_only = request.run_in_background || spawn_reply.is_none();
        let agent_address = agent_address.or_else(|| {
            xai_message_delivery_core::mint_child_address(
                request.owner.is_workflow(),
                uuid::Uuid::new_v4().as_u128(),
            )
        });
        let (queued_for, foreground_deadline) = match origin {
            StartOrigin::Direct => (
                None,
                (spawn_reply.is_some() && request.awaits_in_foreground())
                    .then(|| tokio::time::Instant::now() + self.config.foreground_budget),
            ),
            StartOrigin::Dequeued {
                queued_for,
                deadline,
            } => (Some(queued_for), deadline),
        };
        // Wake passes the completed record's spawner; a fresh spawn takes the
        // graph advertise target (main's lineage source of truth).
        let spawner_session_id =
            spawner_session_id.or_else(|| self.graph.advertise_target(&id).map(str::to_owned));
        let identity = super::agent_message_sender::AgentMessageSender::mint_for_child(
            self.agent_message_sender_factory.as_ref(),
            &id,
            !request.owner.is_workflow() && self.runner.supports_agent_message_sender(),
        );
        let attempt_id = identity.attempt_id;
        let generation = identity.generation;
        let agent_message_sender = identity.sender;
        self.pending.insert(
            id.clone(),
            PendingChild {
                request: request.clone(),
                started_at: std::time::Instant::now(),
                cancellation: cancellation.clone(),
                spawn_reply,
                foreground_deadline,
                handle_only,
                explicitly_killed: false,
                disposition: PendingDisposition::Live,
                launched: true,
                attempt_id: attempt_id.clone(),
                generation,
                agent_address: agent_address.clone(),
                spawner_session_id: spawner_session_id.clone(),
                wake_of,
                admit_continue_on_finish: false,
            },
        );
        self.retain_displaced_prior_for_abort(&id);
        self.running_count_changed();
        if let Some(tx) = registered_tx {
            let _ = tx.send(());
        }
        // Computed after the pending insert, so a non-workflow spawn counts
        // itself; max over launches gives a session's peak concurrency.
        let session_running = self.session_running_count(&request.parent_session_id);
        let reporter = ChildReporter {
            subagent_id: id.clone(),
            tx: self.internal_tx.clone(),
        };
        self.live_run_ids.insert(id.clone());
        self.release_abandoned_incarnation_pair_permits(&id);
        self.runs.push(TaggedFuture {
            subagent_id: id,
            future: Box::pin(
                std::panic::AssertUnwindSafe(self.runner.run(ChildRunRequest {
                    request,
                    cancellation,
                    reporter,
                    attempt_id,
                    generation,
                    agent_message_sender,
                    wake_origin,
                    queued_for,
                    session_running,
                    agent_address,
                    spawner_session_id,
                }))
                .catch_unwind(),
            ),
        });
    }

    /// Workflow agents draw from their run's own pool, not session slots.
    fn session_running_count(&self, parent_session_id: &str) -> usize {
        self.pending
            .values()
            .map(|child| &child.request)
            .chain(self.active.values().map(|child| &child.request))
            .filter(|request| {
                request.parent_session_id == parent_session_id && !request.owner.is_workflow()
            })
            .count()
    }

    fn live_turn_blocking_ids<'a>(
        &'a self,
        parent_session_id: &'a str,
        prompt_id: &'a str,
    ) -> impl Iterator<Item = &'a str> + 'a {
        self.pending
            .values()
            .filter(move |child| {
                request_in_scope(&child.request, parent_session_id, prompt_id) && !child.handle_only
            })
            .map(|child| child.request.id.as_str())
            .chain(
                self.active
                    .values()
                    .filter(move |child| {
                        request_in_scope(&child.request, parent_session_id, prompt_id)
                            && !child.handle_only
                            && !child.definition_background
                    })
                    .map(|child| child.request.id.as_str()),
            )
            .chain(
                self.queued
                    .iter()
                    .filter(move |queued| {
                        request_in_scope(&queued.request, parent_session_id, prompt_id)
                            && !queued.caller.is_backgrounded()
                            && !queued.request.run_in_background
                    })
                    .map(|queued| queued.request.id.as_str()),
            )
    }

    fn outstanding_reply(
        &self,
        parent_session_id: &str,
        prompt_id: &str,
    ) -> SubagentOutstandingReply {
        let mut live_ids: Vec<String> = self
            .live_turn_blocking_ids(parent_session_id, prompt_id)
            .map(str::to_owned)
            .collect();
        live_ids.sort();
        let scoped =
            |request: &SubagentRequest| request_in_scope(request, parent_session_id, prompt_id);
        let background_live = self
            .pending
            .values()
            .any(|child| scoped(&child.request) && child.handle_only)
            || self.active.values().any(|child| {
                scoped(&child.request) && (child.handle_only || child.definition_background)
            })
            || self.queued.iter().any(|queued| {
                scoped(&queued.request)
                    && (queued.request.run_in_background || queued.caller.is_backgrounded())
            });
        let scope = PromptScope::new(parent_session_id.to_owned(), prompt_id.to_owned());
        SubagentOutstandingReply {
            live_ids,
            background_live,
            subagent_usage_not_applied: self.usage_not_applied_prompts.contains(&scope),
        }
    }

    fn scope_has_live_turn_blocking(&self, parent_session_id: &str, prompt_id: &str) -> bool {
        self.live_turn_blocking_ids(parent_session_id, prompt_id)
            .next()
            .is_some()
    }

    /// Parking (the `WaitPromptDrained` arm) and this wake share the one actor
    /// loop, so a check-then-park never misses a wake and needs no lock.
    fn resolve_drain_waiters(&mut self) {
        if self.drain_waiters.is_empty() {
            return;
        }
        let mut parked = std::mem::take(&mut self.drain_waiters);
        parked.retain(|scope, waiters| {
            if self.scope_has_live_turn_blocking(&scope.parent_session_id, &scope.prompt_id) {
                waiters.retain(|w| !w.is_closed());
                return !waiters.is_empty();
            }
            let reply = self.outstanding_reply(&scope.parent_session_id, &scope.prompt_id);
            for respond_to in waiters.drain(..) {
                let _ = respond_to.send(reply.clone());
            }
            false
        });
        self.drain_waiters = parked;
    }

    /// The outer completion ends this loop iteration. Drop that id from every
    /// still-live child so `LoopUnitActive` is false after the completion.
    /// This does not `finish_child` and does not touch a no-report stay.
    fn clear_live_loop_task(&mut self, task_id: &str) {
        let clear = |loop_task_id: &mut Option<String>| {
            if loop_task_id.as_deref() == Some(task_id) {
                *loop_task_id = None;
            }
        };
        for child in self.pending.values_mut() {
            clear(&mut child.request.runtime_overrides.loop_task_id);
        }
        for child in self.active.values_mut() {
            clear(&mut child.request.runtime_overrides.loop_task_id);
        }
        for queued in self.queued.iter_mut() {
            clear(&mut queued.request.runtime_overrides.loop_task_id);
        }
    }

    fn begin_terminalization(&mut self, id: &str, mut output: ChildRunOutput<R::CompletionData>) {
        let loop_task_id = self
            .active
            .get(id)
            .and_then(|child| child.request.runtime_overrides.loop_task_id.clone())
            .or_else(|| {
                self.pending
                    .get(id)
                    .and_then(|child| child.request.runtime_overrides.loop_task_id.clone())
            });
        if let Some(task_id) = loop_task_id {
            self.clear_live_loop_task(&task_id);
        }
        // The report path is a finish signal. It must not change the task
        // answer the spawn caller, the snapshot, or the buffer observe.
        let (task_output, reported) = separate_own_report_marker(&output.result.output);
        output.result.output = task_output;
        // Nested agent still running: a successful turn delivers the notice
        // and parks in turn_end_held. Do not mark that coordinator finished.
        // A failed or cancelled result is terminal even while that nested
        // specialist is still running. finish_child publishes the report.
        // A path in this turn is not RecordOwnReport. Session shutdown is
        // `shutdown_session_on_turn_end`, not this function.
        if self.spawned_child_still_running(id) && output.result.success && !output.result.cancelled
        {
            self.append_l2_action_once(id, "wait");
            if !self.completion_notice_delivered.contains(id) {
                self.deliver_completion_notice_without_finish(id, &output);
                self.completion_notice_delivered.insert(id.to_owned());
            }
            if !self.own_report_written.contains(id) {
                self.turn_returned_without_report.insert(id.to_owned());
            }
            // The spawn caller is still waiting on this reply. Parking the
            // output without sending it waits out the 45s wake bound.
            // A child that was never admitted is not this stay. Finish it
            // below so the prior spawn oneshot completes.
            if self.active.contains_key(id) && !self.pending_wake_must_restore(id, &output.result) {
                self.release_spawn_waiter(id, &output.result);
                self.turn_end_held.insert(id.to_owned(), output);
                return;
            }
        }
        // No nested agent is still running. A true stay parks the output and
        // returns. Do not call finish_child. The spawn reply still goes out,
        // so `backend.spawn` does not sit until the 45s wake bound. A failed
        // run, a once-run role, and a turn that already named its report are
        // not this stay. Those fall through and terminalize. A run that
        // finished before admission is not an admitted L2 stay either.
        if self.active.contains_key(id)
            && !self.pending_wake_must_restore(id, &output.result)
            && self.l2_without_own_report_must_stay(id, &output, reported)
        {
            self.turn_returned_without_report.insert(id.to_owned());
            self.release_spawn_waiter(id, &output.result);
            self.turn_end_held.insert(id.to_owned(), output);
            return;
        }
        let Some(child) = self.active.get_mut(id) else {
            self.finish_child(id, output);
            return;
        };
        match child.active_messages.start_terminalizing() {
            Some(is_clean) => self.finish_terminalized_child(id, output, is_clean),
            None => {
                // Stays in `self.active` while buffered, so a parked drain keeps
                // counting it live until the last admission settles.
                // A successful run still answers the spawn waiter. Do not mark
                // `handle_only`: that drops the child from the live set before
                // deferred terminalization finalizes. `finish_child` is the
                // remove, and it runs only once that admission settles. A
                // failed run stays unanswered until then, so the reply includes
                // `cancelled`.
                let stays_turn_blocking = self
                    .active
                    .get(id)
                    .is_some_and(|child| !child.handle_only && !child.definition_background);
                if output.result.success {
                    self.release_spawn_reply(id, &output.result, false);
                }
                if stays_turn_blocking {
                    if let Some(child) = self.active.get_mut(id) {
                        child.handle_only = false;
                    }
                }
                self.terminal_outputs.insert(id.to_owned(), output);
            }
        }
    }

    fn release_spawn_waiter(&mut self, id: &str, result: &SubagentResult) {
        self.release_spawn_reply(id, result, true);
    }

    /// `mark_handle_only` stays false while a deferred terminalization still
    /// has an admission in flight. The child remains turn-blocking until that
    /// admission settles, which is what a parked drain counts.
    fn release_spawn_reply(&mut self, id: &str, result: &SubagentResult, mark_handle_only: bool) {
        if let Some(child) = self.active.get_mut(id) {
            if let Some(reply) = child.spawn_reply.take() {
                let _ = reply.send(result.clone());
                if mark_handle_only {
                    child.handle_only = true;
                }
            }
            self.deliver_join_spawn_replies(id, result);
            return;
        }
        // Still pending: the run finished before admission. Send the spawn
        // oneshot here too. Leaving it in `pending` waits out the 45s bound.
        if let Some(child) = self.pending.get_mut(id)
            && let Some(reply) = child.spawn_reply.take()
        {
            let _ = reply.send(result.clone());
            if mark_handle_only {
                child.handle_only = true;
            }
        }
        self.deliver_join_spawn_replies(id, result);
    }

    /// A failed or uncommitted wake still holds the prior completion. Finish
    /// that run so `finish_child` restores it. Do not park the output as
    /// `Running { turn_count: 1 }`. A skipped-metadata wake that was admitted
    /// keeps the new run. Ordinary completed-child wakes committed at start
    /// still hold `deferred_wake` for abort restore, but they are not in
    /// `uncommitted_deferred_wakes`, so success still `begin_terminalization`.
    fn pending_wake_must_restore(&self, id: &str, result: &SubagentResult) -> bool {
        if self.rejected_deferred_must_restore(id) {
            return true;
        }
        let uncommitted_deferred = self.uncommitted_deferred_wakes.contains(id)
            && self.active.get(id).is_some_and(|child| {
                child.deferred_wake.is_some() && !child.admit_continue_on_finish
            });
        if uncommitted_deferred {
            return true;
        }
        if result.success {
            return false;
        }
        self.pending
            .get(id)
            .is_some_and(|child| child.wake_of.is_some() && !child.admit_continue_on_finish)
            || self.active.get(id).is_some_and(|child| {
                child.deferred_wake.is_some() && !child.admit_continue_on_finish
            })
    }

    fn begin_panicked_terminalization(&mut self, id: &str) {
        let request = self
            .active
            .get(id)
            .map(|child| child.request.clone())
            .or_else(|| self.pending.get(id).map(|child| child.request.clone()));
        let Some(request) = request else {
            return;
        };
        tracing::error!(subagent_id = id, "subagent child runner panicked");
        self.begin_terminalization(
            id,
            ChildRunOutput {
                result: SubagentResult::failed(
                    request.id.clone(),
                    request.id,
                    "Subagent runtime panicked",
                ),
                completion_data: R::CompletionData::default(),
                snapshot_ref: None,
            },
        );
    }

    fn finish_terminalized_child(
        &mut self,
        id: &str,
        mut output: ChildRunOutput<R::CompletionData>,
        is_clean: bool,
    ) {
        if !is_clean {
            output.result.success = false;
            output.result.cancelled = true;
            output.result.error.get_or_insert_with(|| {
                "Active-message admission could not be proven settled".to_owned()
            });
            if let Some(child) = self.active.get_mut(id) {
                child.cancellation.cancel();
                child.control.cancel();
            }
        }
        self.finish_child(id, output);
    }

    fn finish_child(&mut self, id: &str, mut output: ChildRunOutput<R::CompletionData>) {
        // Parent bash must not stay scoped to this child's write set.
        restore_parent_write_set_on_child_finish(id);
        // Parked continues stay NotActiveOrFinalizing when the child leaves.
        // Admitting them on a skip note is too wide for failed-wake sends.
        // The skipped-metadata live continue is accepted on the fresh oneshot
        // while this child is still pending or active.
        self.reject_spawn_ready_ids(&[id.to_owned()]);
        let mut record = if let Some(child) = self.active.remove(id) {
            ChildRecord::Active(child)
        } else if let Some(child) = self.pending.remove(id) {
            ChildRecord::Pending(child)
        } else {
            // Pre-start / abandoned-incarnation rollback already restored.
            self.release_abandoned_incarnation_pair_permits(id);
            return;
        };

        let explicitly_killed = record.explicitly_killed();
        // Read the token before cancelling it. Cancelling first makes every
        // finish look user-cancelled, so wake_eligible stays false and a
        // later send cannot park.
        let (was_cancelled, disposition) = match &record {
            ChildRecord::Pending(child) => (child.cancellation.is_cancelled(), child.disposition),
            ChildRecord::Active(child) => (child.cancellation.is_cancelled(), child.disposition),
        };
        // A finished child must not keep sampling. This is the child token from
        // `start_child`, not the caller's parent token. Cancelling it stops this
        // role and does not cancel later roles that still hold the parent.
        match &record {
            ChildRecord::Pending(child) => child.cancellation.cancel(),
            ChildRecord::Active(child) => child.cancellation.cancel(),
        };
        // Abort / rejected deferred / uncommitted settle still hold the prior
        // completion on the live child. Restore it even when the new run
        // reports success, otherwise query stays Running. A skipped-metadata
        // wake that was admitted, and an ordinary completed-child wake
        // committed at start, keep the new run. The displaced snapshot still
        // survives Started so a failed committed-at-start abort can restore.
        let restore_uncommitted =
            self.wake_finish_must_restore_displaced(&record, id, output.result.success);
        if let Some(displaced) =
            record.take_failed_pre_start_wake(output.result.success && !restore_uncommitted)
        {
            self.restore_taken_wake_snapshot(
                id,
                displaced,
                explicitly_killed,
                disposition,
                output.result.error.as_ref(),
            );
            // restore_taken_wake_snapshot does not call restore_displaced_completion.
            self.answer_failed_pre_start_wake_continue(id);
            return;
        }
        if (restore_uncommitted || !output.result.success)
            && let Some(displaced) = self.take_displaced_wake_for_abort(id)
        {
            self.restore_taken_wake_snapshot(
                id,
                displaced,
                explicitly_killed,
                disposition,
                output.result.error.as_ref(),
            );
            // restore_taken_wake_snapshot does not call restore_displaced_completion.
            self.answer_failed_pre_start_wake_continue(id);
            return;
        }
        if self.restore_stashed_reject_prior_on_finish(
            id,
            output.result.success,
            explicitly_killed,
            disposition,
            output.result.error.as_ref(),
        ) {
            return;
        }

        let request = record.request().clone();
        let launched = match &record {
            ChildRecord::Active(_) => true,
            ChildRecord::Pending(child) => child.launched,
        };
        // Single owner for child-result failures after start. The TaskTool
        // detached waiter only logs join/transport errors.
        if launched
            && request.run_in_background
            && !output.result.success
            && !output.result.cancelled
        {
            tracing::error!(
                subagent_id = %id,
                subagent_type = %request.subagent_type,
                error = ?output.result.error,
                "background subagent failed after start",
            );
        }
        self.uncommitted_deferred_wakes.remove(id);
        self.clear_message_sender_attempt(id, &record);
        self.complete_target_incarnation(id);
        let (
            started_at,
            child_session_id,
            persona,
            resumed_from,
            child_cwd,
            worktree_path,
            effective_model_id,
            agent_address,
            spawner_session_id,
            mut spawn_reply,
            mut handle_only,
        ) = match record {
            ChildRecord::Pending(child) => (
                child.started_at,
                output.result.child_session_id.clone(),
                child.request.runtime_overrides.persona.clone(),
                child.request.resume_from.clone(),
                child.request.cwd.clone().unwrap_or_default(),
                output.result.worktree_path.clone(),
                String::new(),
                child.agent_address,
                child.spawner_session_id,
                child.spawn_reply,
                child.handle_only,
            ),
            ChildRecord::Active(child) => (
                child.started_at,
                child.child_session_id,
                child.persona,
                child.resumed_from,
                child.child_cwd,
                child.worktree_path,
                child.effective_model_id,
                child.agent_address,
                child.spawner_session_id,
                child.spawn_reply,
                child.handle_only,
            ),
        };

        output.result.subagent_type = request.subagent_type.clone();
        let persisted_output_ref = self.runner.persisted_output_ref(&output.completion_data);
        let completion_age = self.next_completion_age;
        self.next_completion_age = self
            .next_completion_age
            .checked_add(1)
            .expect("subagent completion age exhausted");
        let terminal_published = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut completed = CompletedChild {
            completion_age,
            terminal_published: Arc::clone(&terminal_published),
            request: request.clone(),
            started_at,
            child_session_id,
            persona,
            resumed_from,
            child_cwd,
            worktree_path,
            snapshot_ref: output.snapshot_ref,
            persisted_output_ref,
            effective_model_id,
            agent_address,
            spawner_session_id,
            wake_eligible: !explicitly_killed && !was_cancelled && !output.result.cancelled,
            result: output.result.clone(),
        };
        let snapshot = completed_snapshot(&completed, None);

        let mut waiter_delivered = false;
        for waiter in self.waiters.remove(id).unwrap_or_default() {
            waiter_delivered |= waiter.respond_to.send(Some(snapshot.clone())).is_ok();
        }

        let mut foreground_delivered = false;
        if let Some(respond_to) = spawn_reply.take() {
            let sent = respond_to.send(output.result.clone()).is_ok();
            if !handle_only {
                foreground_delivered = sent;
                handle_only = !sent;
            }
        } else if !handle_only {
            handle_only = true;
        }
        self.deliver_join_spawn_replies(id, &output.result);

        self.buffer_completion(&request, &output.result, &snapshot);
        if completed.persisted_output_ref.is_some() {
            completed.result.output = Arc::from("");
        }

        // Root-scoped: the root is never woken for a grandchild.
        let should_surface = request.surface_completion
            && handle_only
            && !output.result.cancelled
            && !waiter_delivered
            && !explicitly_killed;
        let disposition = CompletionDisposition {
            foreground_delivered,
            backgrounded: handle_only,
            waiter_delivered,
            explicitly_killed,
            should_surface,
            parked: false,
        };
        let finished_session = completed.child_session_id.clone();
        self.completed.insert(id.to_owned(), completed);
        self.completed_order.push_back(id.to_owned());
        self.purge_completions_for_spawner(&finished_session);
        self.running_count_changed();
        let workflow_run_id = request.owner.workflow_run_id().map(str::to_owned);
        let parent_session_id = request.parent_session_id.clone();
        let published_tx = self.terminal_published_tx.clone();
        let published_id = id.to_owned();
        self.runner.on_completed(
            ChildCompletion {
                request,
                result: output.result,
                snapshot,
                completion_data: output.completion_data,
                disposition,
            },
            Box::new(move || {
                terminal_published.store(true, std::sync::atomic::Ordering::Release);
                let _ = published_tx.send(published_id);
            }),
        );
        if let Some(run_id) = workflow_run_id {
            self.resolve_workflow_cancel_waiters(&run_id);
        }
        self.resolve_teardown_drain_waiters(&parent_session_id);
        self.start_queued_keeping_pre_start_observer_continues_parked();
        self.continue_coordinators_waiting_on(id);
    }

    /// Session id of an active coordinator, if this id is one.
    fn active_child_session_id(&self, id: &str) -> Option<&str> {
        let session_id = self.active.get(id)?.child_session_id.as_str();
        if session_id.is_empty() {
            None
        } else {
            Some(session_id)
        }
    }

    /// Nested spawn reparents `parent_session_id` to the root. Lineage stays
    /// on the spawn graph (`direct_spawner` / `is_ancestor` use the pre-reparent
    /// session id). A request that was not reparented still matches on
    /// `parent_session_id`.
    fn spawned_by_coordinator(
        &self,
        coordinator_id: &str,
        session_id: &str,
        child_id: &str,
        parent_session_id: &str,
    ) -> bool {
        child_id != coordinator_id
            && (parent_session_id == session_id
                || self.graph.direct_spawner(child_id) == Some(session_id)
                || self.graph.is_ancestor(child_id, session_id))
    }

    /// A nested agent this coordinator spawned is still pending, active, or queued.
    fn spawned_child_still_running(&self, coordinator_id: &str) -> bool {
        let Some(session_id) = self
            .active_child_session_id(coordinator_id)
            .map(str::to_owned)
        else {
            return false;
        };
        let live: Vec<(String, String)> = self
            .pending
            .values()
            .map(|child| {
                (
                    child.request.id.clone(),
                    child.request.parent_session_id.clone(),
                )
            })
            .chain(self.active.values().map(|child| {
                (
                    child.request.id.clone(),
                    child.request.parent_session_id.clone(),
                )
            }))
            .chain(self.queued.iter().map(|queued| {
                (
                    queued.request.id.clone(),
                    queued.request.parent_session_id.clone(),
                )
            }))
            .collect();
        live.iter().any(|(child_id, parent_session_id)| {
            self.spawned_by_coordinator(coordinator_id, &session_id, child_id, parent_session_id)
        })
    }

    /// The nested agent finished. Deliver that completion to the listed
    /// coordinator. Mark the coordinator finished only after its own report
    /// and only when no nested agent it spawned is still running.
    fn continue_coordinators_waiting_on(&mut self, finished_child_id: &str) {
        let parent_session_id = self
            .completed
            .get(finished_child_id)
            .map(|child| child.request.parent_session_id.clone())
            .unwrap_or_default();
        let held: Vec<String> = self.turn_end_held.keys().cloned().collect();
        let waiting: Vec<String> = held
            .into_iter()
            .filter(|id| {
                let Some(session_id) = self.active_child_session_id(id).map(str::to_owned) else {
                    return false;
                };
                self.spawned_by_coordinator(id, &session_id, finished_child_id, &parent_session_id)
            })
            .collect();
        for id in waiting {
            self.l2_received_l3_completions
                .push((id.clone(), finished_child_id.to_owned()));
            self.append_l2_action_once(&id, "read_l3_report");
            if let Some(coordinator) = self.active.get(&id) {
                coordinator.control.follow_up(format!(
                    "L3 completion report {finished_child_id}. A nested agent finished. Continue this coordinator."
                ));
            }
            if self.spawned_child_still_running(&id) {
                continue;
            }
            // RecordOwnReport is the own report. A path in the parked turn
            // must not complete this coordinator when the nested agent ends.
            if !self.own_report_written.contains(&id) {
                continue;
            }
            let Some(output) = self.turn_end_held.remove(&id) else {
                continue;
            };
            self.turn_returned_without_report.remove(&id);
            self.begin_terminalization(&id, output);
        }
    }

    /// Completion notice while a deeper agent is still running.
    /// Does not move the record to `completed` and does not cancel it.
    fn deliver_completion_notice_without_finish(
        &mut self,
        id: &str,
        output: &ChildRunOutput<R::CompletionData>,
    ) {
        let Some(child) = self.active.get(id) else {
            return;
        };
        let request = child.request.clone();
        let persona = child.persona.clone();
        let handle_only = child.handle_only;
        let explicitly_killed = child.explicitly_killed;
        let result = output.result.clone();
        let snapshot = terminal_snapshot(&request, &result, None, persona, 0);
        let should_surface =
            request.surface_completion && handle_only && !result.cancelled && !explicitly_killed;
        let disposition = CompletionDisposition {
            foreground_delivered: false,
            backgrounded: handle_only,
            waiter_delivered: false,
            explicitly_killed,
            should_surface,
            parked: true,
        };
        self.buffer_completion(&request, &result, &snapshot);
        self.runner.on_completed(
            ChildCompletion {
                request,
                result,
                snapshot,
                completion_data: R::CompletionData::default(),
                disposition,
            },
            Box::new(|| {}),
        );
    }

    fn coordinator_has_own_report(
        &self,
        id: &str,
        output: &ChildRunOutput<R::CompletionData>,
    ) -> bool {
        self.own_report_written.contains(id)
            || output_contains_own_report(output.result.output.as_ref())
    }

    /// Goal creation roles set `once_run`. They return to the planner.
    fn once_run_role(&self, id: &str) -> bool {
        let once_run = |request: &SubagentRequest| request.runtime_overrides.once_run;
        self.active
            .get(id)
            .is_some_and(|child| once_run(&child.request))
            || self
                .pending
                .get(id)
                .is_some_and(|child| once_run(&child.request))
    }

    /// An L3 has a direct spawner, depth of at least 2, or an immediate
    /// parent session. That specialist still finishes with no L2 report.
    fn is_l3_specialist(&self, id: &str) -> bool {
        if self.graph.direct_spawner(id).is_some() {
            return true;
        }
        let request = self
            .active
            .get(id)
            .map(|child| &child.request)
            .or_else(|| self.pending.get(id).map(|child| &child.request));
        request.is_some_and(|request| {
            request
                .runtime_overrides
                .spawn_depth
                .is_some_and(|depth| depth >= 2)
                || request
                    .runtime_overrides
                    .immediate_parent_session_id
                    .is_some()
        })
    }

    /// True when this coordinator has spawned a nested agent, including one
    /// that has already finished and is no longer running.
    fn spawned_any_nested(&self, coordinator_id: &str) -> bool {
        let Some(session_id) = self
            .active_child_session_id(coordinator_id)
            .map(str::to_owned)
        else {
            return false;
        };
        let spawned = |child_id: &str, parent_session_id: &str| {
            self.spawned_by_coordinator(coordinator_id, &session_id, child_id, parent_session_id)
        };
        self.pending
            .values()
            .any(|child| spawned(&child.request.id, &child.request.parent_session_id))
            || self
                .active
                .values()
                .any(|child| spawned(&child.request.id, &child.request.parent_session_id))
            || self
                .queued
                .iter()
                .any(|queued| spawned(&queued.request.id, &queued.request.parent_session_id))
            || self
                .completed
                .values()
                .any(|child| spawned(&child.request.id, &child.request.parent_session_id))
    }

    /// L2 only. A specialist is not held. A once-run goal role is not held:
    /// its result must reach the planner. `finish_child` then cancels that
    /// role's child token, not the planner token later roles still hold.
    /// Unique-while-live reserved descriptions (`goal achievement skeptic`,
    /// `goal summarizer`, Review-row text) are the same: wait success must
    /// `finish_child` so uniqueness occupancy is not a lie.
    /// An admitted L2 stays until its own report, including one that never
    /// spawned. A coordinator that spawned a nested agent stays until its own
    /// report, even when that agent is no longer running.
    fn l2_without_own_report_must_stay(
        &self,
        id: &str,
        output: &ChildRunOutput<R::CompletionData>,
        reported: bool,
    ) -> bool {
        // A runner panic or other failed result must terminalize. Holding it
        // for a later report leaves an uncertain admission parked forever.
        if !output.result.success
            || output.result.cancelled
            || self.is_l3_specialist(id)
            || self.once_run_role(id)
            || self.unique_while_live_role(id)
            || self
                .active
                .get(id)
                .is_some_and(|child| child.active_messages.has_in_flight())
        {
            return false;
        }
        if reported || self.coordinator_has_own_report(id, output) {
            return false;
        }
        self.l2_task_text.contains_key(id) || self.spawned_any_nested(id)
    }

    /// Root admit at depth 1. Production L1 leaves `spawn_depth` unset.
    /// A once-run goal role is not an L2 coordinator.
    /// Unique-while-live reserved descriptions occupy one live slot. They
    /// are not L2 coordinators held for an own report after wait success.
    fn admitted_root_is_l2(request: &SubagentRequest) -> bool {
        if request.runtime_overrides.once_run {
            return false;
        }
        if spawn::unique_while_live_task_description(&request.description) {
            return false;
        }
        if request
            .runtime_overrides
            .immediate_parent_session_id
            .is_some()
        {
            return false;
        }
        matches!(request.runtime_overrides.spawn_depth, None | Some(1))
    }

    fn unique_while_live_role(&self, id: &str) -> bool {
        let unique = |request: &SubagentRequest| {
            spawn::unique_while_live_task_description(&request.description)
        };
        self.active
            .get(id)
            .is_some_and(|child| unique(&child.request))
            || self
                .pending
                .get(id)
                .is_some_and(|child| unique(&child.request))
    }

    /// Store the L2 task text, or append `spawn` on the L2 that admitted an L3.
    fn note_admitted_child(&mut self, request: &SubagentRequest, spawner_child_id: Option<&str>) {
        match spawner_child_id {
            None if Self::admitted_root_is_l2(request) => {
                self.l2_task_text
                    .insert(request.id.clone(), super::CHILD_TASK_DESCRIPTION.to_owned());
            }
            Some(l2_id) if self.l2_task_text.contains_key(l2_id) => {
                self.append_l2_action_once(l2_id, "spawn");
            }
            None | Some(_) => {}
        }
    }

    /// Append one action for an L2 that already has task text. A repeat is a no-op.
    fn append_l2_action_once(&mut self, l2_id: &str, action: &str) {
        if !self.l2_task_text.contains_key(l2_id) {
            return;
        }
        let actions = self
            .l2_recorded_actions
            .entry(l2_id.to_owned())
            .or_default();
        if actions.iter().any(|existing| existing == action) {
            return;
        }
        actions.push(action.to_owned());
    }

    /// Record the coordinator's own report. Finished follows only when no
    /// nested agent it spawned is still running.
    fn record_own_report(&mut self, id: &str) -> bool {
        let known = self.active.contains_key(id)
            || self.turn_end_held.contains_key(id)
            || self.pending.contains_key(id)
            || self.completed.contains_key(id);
        if !known {
            return false;
        }
        self.append_l2_action_once(id, "write_l2_report");
        self.own_report_written.insert(id.to_owned());
        self.turn_returned_without_report.remove(id);
        if self.spawned_child_still_running(id) {
            return true;
        }
        if let Some(output) = self.turn_end_held.remove(id) {
            self.begin_terminalization(id, output);
        }
        true
    }

    fn cancel_one(
        &mut self,
        id: &str,
        parent_session_id: Option<&str>,
        explicit: bool,
    ) -> SubagentCancelOutcome {
        if !self.is_reachable_from_session(id, parent_session_id) {
            return SubagentCancelOutcome::NotFound;
        }
        // Parked turn_end_held coordinators stay in `active`. Hitting that
        // row first would Cancel an already-idle session and skip finish_child.
        // ChildControl::cancel sends Shutdown(CancelRunningTurn). finish_child
        // publishes Cancelled so SubagentFinished fires.
        if let Some(mut output) = self.turn_end_held.remove(id) {
            if let Some(child) = self.active.get_mut(id) {
                child.explicitly_killed |= explicit;
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                child.control.cancel();
            }
            self.turn_returned_without_report.remove(id);
            output.result.success = false;
            output.result.cancelled = true;
            output
                .result
                .error
                .get_or_insert_with(|| "cancelled".to_owned());
            self.finish_child(id, output);
            return SubagentCancelOutcome::Cancelled;
        }
        if let Some(child) = self.active.get_mut(id) {
            child.explicitly_killed |= explicit;
            child.disposition = PendingDisposition::Cancelled;
            child.cancellation.cancel();
            child.control.cancel();
            return SubagentCancelOutcome::Cancelled;
        }
        if self.pending.contains_key(id) {
            if let Some(child) = self.pending.get_mut(id) {
                child.explicitly_killed |= explicit;
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
            }
            // Pre-start wake: restore the prior Completed snapshot and answer
            // parked query waiters. `reject_spawn_ready_ids` skips while
            // `draining_wake_id` still matches the parked continue.
            if self.restore_prior_observers_on_pre_start_wake_exit(id) {
                return SubagentCancelOutcome::Cancelled;
            }
            self.reject_spawn_ready_ids(&[id.to_owned()]);
            return SubagentCancelOutcome::Cancelled;
        }
        if self.remove_queued(|request| request.id == id) > 0 {
            return SubagentCancelOutcome::Cancelled;
        }
        if let Some(child) = self.completed.get(id) {
            return SubagentCancelOutcome::AlreadyFinished {
                status: child.result.status().to_owned(),
            };
        }
        SubagentCancelOutcome::NotFound
    }

    fn cancel_parent_prompt(&mut self, parent_prompt_id: &str, parent_session_id: Option<&str>) {
        for child in self.active.values_mut() {
            if child.request.parent_prompt_id.as_deref() == Some(parent_prompt_id)
                && belongs_to_session(&child.request, parent_session_id)
            {
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                child.control.cancel();
            }
        }
        for child in self.pending.values_mut() {
            if child.request.parent_prompt_id.as_deref() == Some(parent_prompt_id)
                && belongs_to_session(&child.request, parent_session_id)
            {
                child.cancellation.cancel();
            }
        }
        self.remove_queued(|request| {
            request.parent_prompt_id.as_deref() == Some(parent_prompt_id)
                && belongs_to_session(request, parent_session_id)
        });
    }

    fn hand_off_prompt_foreground(
        &mut self,
        parent_session_id: &str,
        prompt_id: &str,
    ) -> Vec<HandedOffForegroundSubagent> {
        fn hand_off_children<'a, C: ForegroundChild + 'a>(
            children: impl Iterator<Item = &'a mut C>,
            parent_session_id: &str,
            prompt_id: &str,
        ) -> Vec<HandedOffForegroundSubagent> {
            children
                .filter_map(|child| {
                    let record = hand_off_record(
                        child.request(),
                        parent_session_id,
                        prompt_id,
                        HandedOffSubagentState::Running,
                    )?;
                    hand_off_to_background(child);
                    Some(record)
                })
                .collect()
        }
        let mut handed_off =
            hand_off_children(self.pending.values_mut(), parent_session_id, prompt_id);
        handed_off.extend(hand_off_children(
            self.active.values_mut(),
            parent_session_id,
            prompt_id,
        ));
        for queued in self.queued.iter_mut() {
            if let Some(record) = hand_off_record(
                &queued.request,
                parent_session_id,
                prompt_id,
                HandedOffSubagentState::Queued,
            ) {
                queued.caller = QueuedCaller::Backgrounded;
                handed_off.push(record);
            }
        }
        handed_off.extend(self.completed.values().filter_map(|child| {
            let state = if child.result.cancelled {
                HandedOffSubagentState::Cancelled
            } else {
                HandedOffSubagentState::Finished
            };
            hand_off_record(&child.request, parent_session_id, prompt_id, state)
        }));
        handed_off.sort_by(|a, b| a.subagent_id.cmp(&b.subagent_id));
        handed_off
    }

    fn teardown_session_children(&mut self, parent_session_id: &str) {
        let mut cancelled = self.reject_pending_wakes_for_session(parent_session_id);
        for child in self.active.values_mut() {
            if child.request.parent_session_id == parent_session_id {
                // Parent is gone: do not rebuffer this completion for a later
                // resume of the same session id.
                child.request.surface_completion = false;
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                child.control.cancel();
                cancelled += 1;
            }
        }
        let mut doomed = Vec::new();
        for child in self.pending.values_mut() {
            if child.request.parent_session_id == parent_session_id {
                child.request.surface_completion = false;
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                doomed.push(child.request.id.clone());
                cancelled += 1;
            }
        }
        self.reject_spawn_ready_ids(&doomed);
        // Parent is gone here too: a queued spawn's cancelled completion must
        // not be rebuffered for a later resume of the same session id.
        for queued in self.queued.iter_mut() {
            if queued.request.parent_session_id == parent_session_id {
                queued.request.surface_completion = false;
            }
        }
        cancelled += self.remove_queued(|request| request.parent_session_id == parent_session_id);
        if cancelled > 0 {
            tracing::info!(
                parent_session_id,
                cancelled,
                "cancelled subagents on session teardown"
            );
        }
    }

    /// Whether any child or parked wake still belongs to the session. Unlike
    /// [`Self::session_running_count`] it counts every owner, including workflow,
    /// since teardown drains all children and parked wake callers.
    fn session_has_children(&self, parent_session_id: &str) -> bool {
        self.active
            .values()
            .map(|child| &child.request)
            .chain(self.pending.values().map(|child| &child.request))
            .chain(self.queued.iter().map(|queued| queued.request.as_ref()))
            .any(|request| request.parent_session_id == parent_session_id)
            || self.pending_wakes.keys().any(|subagent_id| {
                self.completed.get(subagent_id).is_some_and(|completed| {
                    completed.request.parent_session_id == parent_session_id
                })
            })
    }

    /// Latch spawn admission closed for a delete-path teardown and park the
    /// responder until the last child drains (or the backstop deadline fires).
    fn begin_teardown_drain(&mut self, parent_session_id: String, respond_to: oneshot::Sender<()>) {
        let deadline = tokio::time::Instant::now() + TEARDOWN_DRAIN_MAX;
        self.spawn_blocked_sessions
            .insert(parent_session_id.clone());
        self.teardown_drains
            .entry(parent_session_id)
            .or_insert_with(|| TeardownDrain {
                waiters: Vec::new(),
                deadline,
            })
            .waiters
            .push(respond_to);
    }

    /// Clear a delete-path hold: reopen the session's spawn admission and
    /// resolve every parked drain responder.
    fn clear_teardown_drain(&mut self, parent_session_id: &str) {
        self.spawn_blocked_sessions.remove(parent_session_id);
        if let Some(drain) = self.teardown_drains.remove(parent_session_id) {
            for respond_to in drain.waiters {
                let _ = respond_to.send(());
            }
        }
    }

    fn resolve_teardown_drain_waiters(&mut self, parent_session_id: &str) {
        // Cheap precondition (one lookup) before the three-collection scan on
        // every child completion: only a delete-path teardown holds a drain.
        if !self.teardown_drains.contains_key(parent_session_id) {
            return;
        }
        if self.session_has_children(parent_session_id) {
            return;
        }
        self.clear_teardown_drain(parent_session_id);
    }

    /// All non-workflow children for the parent session (user Stop / Esc). Requires a concrete
    /// session id — unbound (`None`) is rejected so a wildcard cannot cancel every session on a
    /// shared coordinator.
    fn cancel_parent_session(&mut self, parent_session_id: Option<&str>) -> SubagentCancelOutcome {
        let Some(parent_session_id) = parent_session_id else {
            return SubagentCancelOutcome::NotFound;
        };
        self.spawn_blocked_sessions
            .insert(parent_session_id.to_owned());
        for child in self.active.values_mut() {
            if child.request.parent_session_id == parent_session_id
                && !child.request.owner.is_workflow()
            {
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                child.control.cancel();
            }
        }
        let mut doomed = Vec::new();
        for child in self.pending.values_mut() {
            if child.request.parent_session_id == parent_session_id
                && !child.request.owner.is_workflow()
            {
                child.disposition = PendingDisposition::Cancelled;
                child.cancellation.cancel();
                doomed.push(child.request.id.clone());
            }
        }
        self.reject_spawn_ready_ids(&doomed);
        self.remove_queued(|request| {
            request.parent_session_id == parent_session_id && !request.owner.is_workflow()
        });
        self.reject_pending_wakes_for_session(parent_session_id);
        SubagentCancelOutcome::Cancelled
    }

    fn cancel_workflow_children(&mut self, run_id: &str, parent_session_id: Option<&str>) {
        for child in self.active.values() {
            if child.request.owner.workflow_run_id() == Some(run_id)
                && belongs_to_session(&child.request, parent_session_id)
            {
                child.cancellation.cancel();
                child.control.cancel();
            }
        }
        let mut doomed = Vec::new();
        for child in self.pending.values() {
            if child.request.owner.workflow_run_id() == Some(run_id)
                && belongs_to_session(&child.request, parent_session_id)
            {
                child.cancellation.cancel();
                doomed.push(child.request.id.clone());
            }
        }
        self.reject_spawn_ready_ids(&doomed);
    }

    fn resolve_workflow_cancel_waiters(&mut self, run_id: &str) {
        if workflow_outstanding(&self.pending, &self.active, run_id) != 0 {
            return;
        }
        for respond_to in self
            .workflow_cancel_waiters
            .remove(run_id)
            .unwrap_or_default()
        {
            let _ = respond_to.send(SubagentCancelOutcome::Cancelled);
        }
    }

    fn next_deadline(&self) -> Option<tokio::time::Instant> {
        self.pending
            .values()
            .filter_map(|child| child.foreground_deadline)
            .chain(
                self.active
                    .values()
                    .filter_map(|child| child.foreground_deadline),
            )
            .chain(
                self.queued
                    .iter()
                    .filter_map(|queued| queued.caller.deadline()),
            )
            .chain(
                // Anchored to the last sweep, not `now`: a stream of other
                // wakes must not keep pushing the next sweep further out.
                (!self.queued.is_empty()).then(|| self.last_queued_reap + QUEUED_REAP_INTERVAL),
            )
            .chain(
                self.waiters
                    .values()
                    .flatten()
                    .map(|waiter| waiter.deadline),
            )
            .chain(
                self.queries_waiting_for_spawn
                    .values()
                    .flatten()
                    .map(|query| query.grace_deadline),
            )
            .chain(self.teardown_drains.values().map(|drain| drain.deadline))
            .chain(self.spawn_ready.deadlines())
            .min()
    }

    fn reap_abandoned_callers(&mut self) {
        self.last_queued_reap = tokio::time::Instant::now();
        for child in self.pending.values_mut() {
            background_if_caller_gone(child);
        }
        for child in self.active.values_mut() {
            background_if_caller_gone(child);
        }
        // The queued leg of the same sweep.
        for queued in self.queued.iter_mut() {
            if let QueuedCaller::Awaiting { result_tx, .. } = &queued.caller
                && result_tx.is_closed()
            {
                queued.caller = QueuedCaller::Backgrounded;
            }
        }
        self.remove_queued(|request| request.cancel_token.is_cancelled());
    }

    fn process_deadlines(&mut self) {
        self.reap_abandoned_callers();
        self.reap_queries_waiting_for_spawn();
        let now = tokio::time::Instant::now();
        self.expire_spawn_ready_messages(now);
        // Backstop: a delete-path hold whose drain deadline elapsed force-clears
        // so a child that never finishes cannot block spawns forever.
        let stale: Vec<String> = self
            .teardown_drains
            .iter()
            .filter(|(_, drain)| drain.deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            tracing::warn!(
                parent_session_id = %id,
                still_draining = self.session_has_children(&id),
                "teardown drain deadline elapsed; force-reopening spawn admission",
            );
            self.clear_teardown_drain(&id);
        }
        for child in self.pending.values_mut() {
            background_at_deadline(child, now, self.config.foreground_budget);
        }
        for child in self.active.values_mut() {
            background_at_deadline(child, now, self.config.foreground_budget);
        }
        // The spawn stays queued; only its caller is handed off.
        for queued in self.queued.iter_mut() {
            if queued
                .caller
                .deadline()
                .is_none_or(|deadline| deadline > now)
            {
                continue;
            }
            let caller = std::mem::replace(&mut queued.caller, QueuedCaller::Backgrounded);
            let Some(result_tx) = caller.into_spawn_reply() else {
                continue;
            };
            tracing::warn!(
                subagent_id = %queued.request.id,
                budget_ms = self.config.foreground_budget.as_millis() as u64,
                "queued subagent exceeded await budget; auto-backgrounding (spawn stays queued)",
            );
            let _ = result_tx.send(SubagentResult::backgrounded(
                queued.request.id.clone(),
                queued.request.id.clone(),
            ));
        }

        let ids: Vec<_> = self.waiters.keys().cloned().collect();
        // Pre-start observer restore while this poll answers due Query
        // waiters. Insert Completed then send ready_snapshot so
        // wake_tests.rs:528 cannot sit on a still-pending wake_of.
        for id in &ids {
            let _ = self.restore_prior_observers_on_pre_start_wake_exit(id);
        }
        for id in ids {
            let waiters = self.waiters.remove(&id).unwrap_or_default();
            let (due, live): (Vec<_>, Vec<_>) = waiters
                .into_iter()
                .partition(|waiter| waiter.deadline <= now);
            if !live.is_empty() {
                self.waiters.insert(id.clone(), live);
            }
            for waiter in due {
                if waiter.respond_to.is_closed() {
                    continue;
                }
                self.restore_aborted_prior_before_query(&id);
                // Leftover Running over a restored prior cannot win. Force-drop
                // so `active.contains_key` is false and this arm cannot
                // `queue_active_progress` `Running { turn_count: 1 }`.
                // process_deadlines already took this waiter out of
                // self.waiters; abort-19 restore sent the empty map.
                // Send waiter.respond_to Completed "completed output" via
                // respond_rejected_query_oneshot_with_restored_completed.
                // Do not snapshot-check then fall through to
                // queue_active_progress / pending ready_snapshot Running.
                self.force_drop_leftover_running_when_aborted_prior_exists(&id);
                if let Some(snapshot) = self.aborted_query_event_respond_snapshot(&id) {
                    let _ = waiter.respond_to.send(Some(snapshot));
                } else {
                    match self.respond_rejected_query_oneshot_with_restored_completed(
                        &id,
                        waiter.respond_to,
                    ) {
                        Ok(()) => {}
                        Err(respond_to) => {
                            if self.active.contains_key(&id) {
                                self.queue_active_progress(&id, ProgressTarget::Query(respond_to));
                            } else {
                                let _ = respond_to.send(self.ready_snapshot(&id));
                            }
                        }
                    }
                }
            }
        }
    }

    fn running_count_changed(&self) {
        self.runner
            .running_count_changed(self.pending.len() + self.active.len());
    }

    fn cancel_all_children(&self) {
        for child in self.active.values() {
            child.cancellation.cancel();
            child.control.cancel();
        }
        for child in self.pending.values() {
            child.cancellation.cancel();
        }
    }

    /// L1 follow-up onto a running L2, or L2 follow-up onto its running L3.
    /// L1 follow-up of a live L3 stays [`SubagentFollowUpOutcome::LiveL3Unbothered`].
    fn handle_follow_up(&mut self, request: SubagentFollowUpRequest) {
        let SubagentFollowUpRequest {
            subagent_id,
            text,
            parent_session_id,
            respond_to,
        } = request;
        if !self.config.parent_follow_up {
            let _ = respond_to.send(SubagentFollowUpOutcome::Disabled);
            return;
        }
        let Some(child) = self.active.get(&subagent_id) else {
            let known = self.pending.contains_key(&subagent_id)
                || self.completed.contains_key(&subagent_id)
                || self.queued.contains_id(&subagent_id);
            let _ = respond_to.send(if known {
                SubagentFollowUpOutcome::NotRunning
            } else {
                SubagentFollowUpOutcome::NotFound
            });
            return;
        };
        let caller = parent_session_id.as_deref();
        let is_l3 = child
            .request
            .runtime_overrides
            .spawn_depth
            .is_some_and(|depth| depth >= 2)
            || self.graph.direct_spawner(&subagent_id).is_some()
            || child
                .request
                .runtime_overrides
                .immediate_parent_session_id
                .is_some();
        if is_l3 {
            let l2_parent = self.graph.direct_spawner(&subagent_id).or(child
                .request
                .runtime_overrides
                .immediate_parent_session_id
                .as_deref());
            if caller.is_none() || caller != l2_parent {
                let _ = respond_to.send(SubagentFollowUpOutcome::LiveL3Unbothered);
                return;
            }
        } else if !belongs_to_session(&child.request, caller) {
            let _ = respond_to.send(SubagentFollowUpOutcome::NotThisParentsL2);
            return;
        }
        let child_session_id = child.child_session_id.clone();
        child.control.follow_up(text);
        let _ = respond_to.send(SubagentFollowUpOutcome::Queued { child_session_id });
    }

    /// `None` (an unbound backend) matches every child.
    fn is_reachable_from_session(&self, child_id: &str, session_id: Option<&str>) -> bool {
        session_id.is_none_or(|id| self.graph.is_reachable_from(child_id, id))
    }

    /// Pending, active, and queued sources are still running. Queued matches
    /// the query path's Initializing, not a missing id. GitHub #222: an L2
    /// may `resume_from` a completed L3 after compact, so reachability from
    /// the nested spawner counts the same as the reparented root session.
    fn resume_source_visible(
        &self,
        child_id: &str,
        request: &SubagentRequest,
        parent_session_id: &str,
    ) -> bool {
        belongs_to_session(request, Some(parent_session_id))
            || self.graph.is_reachable_from(child_id, parent_session_id)
    }

    fn resume_target_is_still_running(&self, source_id: &str, parent_session_id: &str) -> bool {
        let visible = |request: &SubagentRequest| {
            self.resume_source_visible(source_id, request, parent_session_id)
        };
        self.pending
            .get(source_id)
            .is_some_and(|child| visible(&child.request))
            || self
                .active
                .get(source_id)
                .is_some_and(|child| visible(&child.request))
            || self
                .queued
                .iter()
                .any(|queued| queued.request.id == source_id && visible(&queued.request))
    }

    pub(super) fn active_child_for_session(
        &self,
        session_id: &str,
    ) -> Option<&ActiveChild<R::Control>> {
        self.active
            .values()
            .find(|child| child.child_session_id == session_id)
    }
}

/// Root only by design; lineage never widens these scopes.
fn belongs_to_session(request: &SubagentRequest, parent_session_id: Option<&str>) -> bool {
    parent_session_id.is_none_or(|id| request.parent_session_id == id)
}

fn request_in_scope(request: &SubagentRequest, parent_session_id: &str, prompt_id: &str) -> bool {
    request.parent_session_id == parent_session_id
        && request.parent_prompt_id.as_deref() == Some(prompt_id)
        && !request.owner.is_workflow()
}

fn hand_off_record(
    request: &SubagentRequest,
    parent_session_id: &str,
    prompt_id: &str,
    state: HandedOffSubagentState,
) -> Option<HandedOffForegroundSubagent> {
    if request.run_in_background || !request_in_scope(request, parent_session_id, prompt_id) {
        return None;
    }
    let tool_call_id = request.tool_call_id.clone()?;
    Some(HandedOffForegroundSubagent {
        subagent_id: request.id.clone(),
        tool_call_id,
        description: request.description.clone(),
        state,
    })
}

/// Ready as soon as any still-foreground caller drops its spawn-reply receiver. The actor `select!` uses this so an
/// abandonment wakes the loop rather than waiting on the next command or the foreground deadline. Backgrounded children
/// are skipped: their callers no longer gate the turn, and a lingering closed reply on one must not busy-wake the loop.
fn poll_caller_abandoned<C: ChildControl>(
    pending: &mut HashMap<String, PendingChild>,
    active: &mut HashMap<String, ActiveChild<C>>,
    cx: &mut std::task::Context<'_>,
) -> std::task::Poll<()> {
    for child in pending.values_mut() {
        if !child.handle_only
            && let Some(reply) = child.spawn_reply.as_mut()
            && reply.poll_closed(cx).is_ready()
        {
            return std::task::Poll::Ready(());
        }
    }
    for child in active.values_mut() {
        if !child.handle_only
            && let Some(reply) = child.spawn_reply.as_mut()
            && reply.poll_closed(cx).is_ready()
        {
            return std::task::Poll::Ready(());
        }
    }
    std::task::Poll::Pending
}

impl<R: ChildRunner> Drop for SubagentCoordinator<R> {
    fn drop(&mut self) {
        // Not `remove_queued`: that routes through `finish_child`, which runs
        // host completion callbacks — off-limits from a destructor (the
        // host's storage may already be tearing down).
        self.resolve_queued_at_drop();
        for pending in self.pending_wakes.drain().flat_map(|(_, pending)| pending) {
            let _ = pending
                .ingress
                .request
                .respond_to
                .send(ActiveAgentMessageOutcome::NotActiveOrFinalizing);
        }
        self.cancel_all_children();
        self.active_messages.clear();
        self.spawn_ready.clear();
    }
}

#[cfg(test)]
#[path = "coordinator_live_child_turn_end.rs"]
mod coordinator_live_child_turn_end;
#[cfg(test)]
#[path = "coordinator_tests.rs"]
pub(super) mod tests;
#[cfg(test)]
#[path = "coordinator/wake_tests.rs"]
mod wake_tests;
