//! Named skip Query leftover Completed waits for WakeStart on disk.
//!
//! skip-32 waited for `persist_start` WakeStart (prior+1 `next_trace_turn`,
//! new parseable `attempt_id`) on the ChannelBackend send / continue-Accept
//! path. That parked the live send oneshot, so parent usage ack exceeded
//! 45s. skip-33 Accepts at skip-10 promptly. This wait is the Query
//! leftover Completed arm, after reject-first and abort else-if, BEFORE
//! the Query oneshot is answered. Do not send leftover Completed through
//! abort restore: that returns Ok on `"completed output"` and skips the
//! wait. Abort leftover and reject leftover never note skip-10, so they
//! never enter. skip-24 unpublished / setup-fail complete_first never
//! note skip-10. Do not restore skip-8/9/13. Bound stays 45s. `TEST_WAIT`
//! stays 1s.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::{ChildRunner, CompletedChild};
use crate::implementations::grok_build::task::types::{SubagentQueryRequest, SubagentSnapshot};

/// Query-path wait for `persist_start` WakeStart after skip-10. Not skip-8
/// unbounded 1ms. Not skip-9/13 250ms. Not 100ms. Not the 5s Query park.
/// Not `TEST_WAIT`. Not the 45s wake bound. Not on the start-send oneshot.
const SKIP_33_QUERY_WAKE_START_PUBLISH_WAIT: Duration = Duration::from_millis(1500);

impl<R: ChildRunner> SubagentCoordinator<R> {
    fn named_skip_session_cwd(&self, subagent_id: &str) -> Option<String> {
        let from_completed = |completed: &CompletedChild| {
            if !completed.child_cwd.is_empty() {
                Some(completed.child_cwd.clone())
            } else {
                completed.request.cwd.clone().filter(|cwd| !cwd.is_empty())
            }
        };
        if let Some(child) = self.pending.get(subagent_id) {
            if let Some(cwd) = child
                .wake_of
                .as_ref()
                .and_then(|displaced| from_completed(&displaced.completed))
            {
                return Some(cwd);
            }
            if let Some(cwd) = child.request.cwd.clone().filter(|cwd| !cwd.is_empty()) {
                return Some(cwd);
            }
        }
        if let Some(child) = self.active.get(subagent_id) {
            if !child.child_cwd.is_empty() {
                return Some(child.child_cwd.clone());
            }
            if let Some(cwd) = child
                .deferred_wake
                .as_ref()
                .and_then(|displaced| from_completed(&displaced.completed))
            {
                return Some(cwd);
            }
            if let Some(cwd) = child.request.cwd.clone().filter(|cwd| !cwd.is_empty()) {
                return Some(cwd);
            }
        }
        self.completed.get(subagent_id).and_then(from_completed)
    }

    fn named_skip_summary_path(&self, subagent_id: &str) -> Option<PathBuf> {
        let cwd = self.named_skip_session_cwd(subagent_id)?;
        Some(
            xai_grok_config::sessions_cwd_dir(&cwd)
                .join(subagent_id)
                .join("summary.json"),
        )
    }

    fn named_skip_wake_attempt_id(&self, subagent_id: &str) -> Option<String> {
        self.pending
            .get(subagent_id)
            .map(|child| child.attempt_id.to_string())
            .or_else(|| {
                self.active
                    .get(subagent_id)
                    .map(|child| child.attempt_id.to_string())
            })
    }

    fn named_skip_summary_fields(path: &Path) -> Option<(u64, String)> {
        let bytes = std::fs::read(path).ok()?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let next_trace_turn = value.get("next_trace_turn")?.as_u64()?;
        let attempt_id = value.get("attempt_id")?.as_str()?.to_owned();
        Some((next_trace_turn, attempt_id))
    }

    /// Leftover `summary.json` before `persist_start`. None when the new
    /// wake attempt is already on disk. Abort leftover and reject leftover
    /// never wait, so they never capture this.
    fn named_skip_leftover_summary_turn(&self, subagent_id: &str) -> Option<u64> {
        let expected = self.named_skip_wake_attempt_id(subagent_id)?;
        let path = self.named_skip_summary_path(subagent_id)?;
        let (turn, attempt) = Self::named_skip_summary_fields(&path)?;
        if attempt == expected {
            None
        } else {
            Some(turn)
        }
    }

    /// `persist_start` writes WakeStart (`next_trace_turn` prior+1, the
    /// pending wake `attempt_id`) after skip-10. Matching that new
    /// attempt and the bumped turn is the published start. Prior leftover
    /// still has the old attempt. Reject leftover never notes skip-10
    /// and never waits.
    fn named_skip_wake_start_published(&self, subagent_id: &str, prior_turn: Option<u64>) -> bool {
        let Some(expected) = self.named_skip_wake_attempt_id(subagent_id) else {
            return false;
        };
        let Some(path) = self.named_skip_summary_path(subagent_id) else {
            return false;
        };
        let Some((turn, attempt)) = Self::named_skip_summary_fields(&path) else {
            return false;
        };
        if attempt != expected {
            return false;
        }
        if xai_message_delivery_core::AttemptId::parse(&attempt).is_none() {
            return false;
        }
        match prior_turn {
            Some(prior) => turn == prior.saturating_add(1),
            None => true,
        }
    }

    /// Query leftover Completed: wait until `persist_start` has published
    /// the new attempt so the named test still reads prior+1 from
    /// `summary.json` after Query returns. Process already-queued internals
    /// so the second skip-10 note at `handle_request.rs:1273` is not stuck.
    /// Poll the parked continue so the worker can leave the first skip-10
    /// await and reach `persist_start`. Abort leftover and reject leftover
    /// never enter: skip-10 is false. Do not write summary.json here: that
    /// races `update_wake_start_locked` and WakeAbort restores prior.
    /// Not on the ChannelBackend start-send oneshot.
    fn wait_for_named_skip_wake_start_publication(&mut self, subagent_id: &str) {
        if !self.child_noted_skipped_metadata(subagent_id) {
            return;
        }
        let prior_turn = self.named_skip_leftover_summary_turn(subagent_id);
        if self.named_skip_wake_start_published(subagent_id, prior_turn) {
            return;
        }
        let deadline = Instant::now() + SKIP_33_QUERY_WAKE_START_PUBLISH_WAIT;
        while Instant::now() < deadline {
            let _ = self.handle_internal_already_queued();
            self.poll_parked_continue_to_start();
            if self.named_skip_wake_start_published(subagent_id, prior_turn) {
                return;
            }
            std::thread::yield_now();
        }
    }

    /// Leftover Completed after ordinary spawn (`"completed output"`).
    /// After skip-10 the live wake sits in pending/active; leftover is on
    /// `completed[id]`, `pending.wake_of`, or `active.deferred_wake`.
    /// `handle_query` would park Running on that live row. This is the
    /// leftover Completed send that still leaves meta.json prior and
    /// `"prior output sentinel"`. Not abort restore: that mutates abort
    /// prior and would return Ok before persist_start.
    fn named_skip_leftover_completed_snapshot(&self, id: &str) -> Option<SubagentSnapshot> {
        let leftover = if let Some(child) = self.completed.get(id) {
            child
        } else if let Some(displaced) = self
            .pending
            .get(id)
            .and_then(|child| child.wake_of.as_ref())
        {
            &displaced.completed
        } else {
            let displaced = self
                .active
                .get(id)
                .and_then(|child| child.deferred_wake.as_ref())?;
            &displaced.completed
        };
        if leftover.result.success
            && !leftover.request.owner.is_workflow()
            && !leftover.result.output.is_empty()
        {
            Some(self.completed_snapshot_for_query(leftover))
        } else {
            None
        }
    }

    /// Query else after reject-first / abort else-if / observer park.
    /// skip-10: wait for persist_start WakeStart, then leftover Completed.
    /// Do not abort-restore skip-10 leftover (Ok on `"completed output"`
    /// skips the wait). Reject leftover never notes skip-10. Non-skip-10
    /// keeps abort restore Ok.
    pub(super) fn answer_named_skip_query_after_wake_start_publication(
        &mut self,
        query: SubagentQueryRequest,
    ) {
        if self.child_noted_skipped_metadata(&query.subagent_id) {
            self.wait_for_named_skip_wake_start_publication(&query.subagent_id);
            if let Some(snapshot) = self.named_skip_leftover_completed_snapshot(&query.subagent_id)
            {
                let _ = query.respond_to.send(Some(snapshot));
                return;
            }
            self.handle_query(
                query.subagent_id,
                query.parent_session_id,
                query.block,
                query.timeout_ms,
                query.respond_to,
            );
            return;
        }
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
    }
}
