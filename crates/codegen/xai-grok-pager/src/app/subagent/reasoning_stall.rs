//! Nested-subagent reasoning-stall watchdog.
//!
//! Side map lives here, not on [`super::SubagentAttemptInfo`].
//! [`crate::app::app_view::AppView::tick`] will call [`tick_reasoning_stall`].
//! Nudge is [`Effect::SendInterject`] (`x.ai/interject`). Kill is
//! [`Effect::KillSubagent`] (`x.ai/subagent/cancel`) on the parent session.
//! One 10-minute `SendInterject` only. A later 10-minute interval is not
//! another nudge. After the nudge, trailing idle text and a turn restart
//! from that interject are not progress and must not reset the 15-minute
//! kill clock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema as acp;

use crate::app::actions::Effect;
use crate::app::agent::AgentId;
use crate::scrollback::{RenderBlock, ScrollbackState};
use crate::unified_log as ulog;

use super::SubagentAttemptInfo;

thread_local! {
    static APP_STALL_MAP: RefCell<ReasoningStallMap> = RefCell::new(ReasoningStallMap::default());
}

/// AppView::tick uses this map. Tests pass their own [`ReasoningStallMap`].
pub(crate) fn with_app_stall_map<R>(f: impl FnOnce(&mut ReasoningStallMap) -> R) -> R {
    APP_STALL_MAP.with(|cell| f(&mut cell.borrow_mut()))
}

/// Visible assistant text. Thinking blocks do not count.
pub(crate) fn non_reasoning_output_len(scrollback: &ScrollbackState) -> usize {
    let mut n = 0usize;
    for i in 0..scrollback.len() {
        let Some(entry) = scrollback.entry(i) else {
            continue;
        };
        match &entry.block {
            RenderBlock::AgentMessage(message) => n += message.text().len(),
            RenderBlock::Thinking(_) => {}
            _ => {}
        }
    }
    n
}

const NUDGE_TEXT: &str = "You have been reasoning for ten minutes with no tool call, no turn advance, and no non-reasoning output. Stop restating the same paragraph. Take a concrete next step or finish.";

/// Nudge a nested child that has made no real progress.
pub(crate) const NUDGE_AFTER: Duration = Duration::from_secs(10 * 60);
/// Kill that nested child if it is still stalled after the nudge.
pub(crate) const KILL_AFTER: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone)]
pub(crate) struct ReasoningStallEntry {
    pub last_tool_call_count: Option<u32>,
    pub last_turn_count: Option<u32>,
    pub last_real_progress_at: Instant,
    pub nudged: bool,
    pub stall_reason: Option<String>,
    last_non_reasoning_output_len: Option<usize>,
    /// Wait-tool finish for the parent. Kill does not stamp `attempt.status`
    /// while the row is still running (that hides a live dock row).
    parent_finish: Option<&'static str>,
}

#[derive(Debug, Default)]
pub(crate) struct ReasoningStallMap {
    entries: HashMap<String, ReasoningStallEntry>,
}

impl ReasoningStallMap {
    pub(crate) fn get(&self, subagent_id: &str) -> Option<&ReasoningStallEntry> {
        self.entries.get(subagent_id)
    }

    /// Drop the stall clock for a finished child so a later tick of the same
    /// id starts fresh.
    pub(crate) fn forget(&mut self, subagent_id: &str) {
        self.entries.remove(subagent_id);
    }

    /// Parent wait-tool finish after kill: cancelled or blocked, not a nudge.
    pub(crate) fn parent_finish(&self, subagent_id: &str) -> Option<&str> {
        self.entries
            .get(subagent_id)
            .and_then(|entry| entry.parent_finish)
    }
}

pub(crate) struct ReasoningStallTick<'a> {
    pub now: Instant,
    pub agent_id: AgentId,
    pub parent_session_id: acp::SessionId,
    pub child_session_id: acp::SessionId,
    pub subagent_id: &'a str,
    /// Counts and lifecycle are read. Kill stamps `pending_kill` and
    /// `kill_requested_at` the way `dispatch_kill_subagent` does.
    pub info: &'a mut SubagentAttemptInfo,
    /// Non-reasoning output length when the child view is already readable.
    pub non_reasoning_output_len: Option<usize>,
    /// True while the child is running a tool, writing a tool call, or
    /// waiting on a running nested L3. Before the first nudge, cargo-class
    /// busy resets the stall clock and sends no nudge or kill. Hung nested
    /// Edit (`Running: Edit ...`) is busy but not cargo-class, so it must
    /// not reset the clock. After the first nudge this does not clear
    /// `nudged` and does not restart the kill clock.
    pub busy_with_work: bool,
    /// False for a live L3: do not `SendInterject` at 10 minutes. Kill at
    /// 15 minutes is unchanged. `AppView::apply_reasoning_stall` sets this.
    pub allow_interject_nudge: bool,
}

/// Watchdog step. Real progress is `tool_call_count`, `turn_count`,
/// cargo-class `busy_with_work`, or non-reasoning output length before
/// the 10-minute nudge. Hung nested Edit is `busy_with_work` from
/// `ToolRunning` but is not cargo-class, so it does not reset
/// `last_real_progress_at`. Reasoning-only `last_progress_at` is not
/// progress. After the first nudge, a later tool call, `busy_with_work`,
/// trailing idle text, or a turn restart from that `SendInterject` must
/// not clear `nudged` and must not reset the 15-minute kill clock. Kill
/// is 15 minutes from last **pre-nudge** real progress. One 10-minute
/// `SendInterject` only; a later 10-minute interval is not another
/// nudge. Live L3 still skips `SendInterject` when
/// `allow_interject_nudge` is false.
pub(crate) fn tick_reasoning_stall(
    map: &mut ReasoningStallMap,
    tick: ReasoningStallTick<'_>,
) -> Vec<Effect> {
    if tick.info.pending_kill {
        return Vec::new();
    }

    let tools = tick.info.tool_call_count;
    let turns = tick.info.turn_count;
    let output = tick.non_reasoning_output_len;
    let entry = map
        .entries
        .entry(tick.subagent_id.to_owned())
        .or_insert_with(|| ReasoningStallEntry {
            last_tool_call_count: tools,
            last_turn_count: turns,
            last_real_progress_at: tick.now,
            nudged: false,
            stall_reason: None,
            last_non_reasoning_output_len: output,
            parent_finish: None,
        });

    let trailing_idle_after_nudge =
        entry.nudged && output_advanced(entry.last_non_reasoning_output_len, output);
    let turn_after_nudge = entry.nudged && count_advanced(entry.last_turn_count, turns);
    let tool_after_nudge = entry.nudged && count_advanced(entry.last_tool_call_count, tools);
    // After the first nudge, later tool calls and busy_with_work are not
    // progress. Kill stays 15 minutes from last pre-nudge real progress.
    // Hung nested Edit is ToolRunning so busy_with_work is true; it is
    // not cargo-class and must not reset the stall clock.
    let busy_progress =
        tick.busy_with_work && !activity_label_is_hung_edit(tick.info.activity_label.as_deref());
    let progressed = !entry.nudged
        && (busy_progress
            || count_advanced(entry.last_tool_call_count, tools)
            || count_advanced(entry.last_turn_count, turns)
            || output_advanced(entry.last_non_reasoning_output_len, output));
    if trailing_idle_after_nudge {
        entry.last_non_reasoning_output_len = output;
    }
    if turn_after_nudge {
        entry.last_turn_count = turns;
    }
    if tool_after_nudge {
        entry.last_tool_call_count = tools;
    }
    if progressed {
        entry.last_tool_call_count = tools;
        entry.last_turn_count = turns;
        entry.last_non_reasoning_output_len = output;
        entry.last_real_progress_at = tick.now;
        entry.nudged = false;
        entry.stall_reason = None;
        entry.parent_finish = None;
        return Vec::new();
    }

    let stalled_for = tick
        .now
        .saturating_duration_since(entry.last_real_progress_at);
    if stalled_for >= KILL_AFTER {
        tick.info.pending_kill = true;
        tick.info.kill_requested_at = Some(tick.now);
        // Parent wait-tool finish is cancelled. Do not stamp attempt.status
        // while the row is still running.
        entry.parent_finish = Some("cancelled");
        entry.stall_reason =
            Some("no tool call, turn, or non-reasoning output for 15 minutes".to_owned());
        return vec![Effect::KillSubagent {
            session_id: tick.parent_session_id,
            subagent_id: tick.subagent_id.to_owned(),
            attempt_id: tick.info.lifecycle.current_attempt_id().map(str::to_owned),
        }];
    }
    if stalled_for >= NUDGE_AFTER && !entry.nudged {
        entry.nudged = true;
        entry.stall_reason =
            Some("no tool call, turn, or non-reasoning output for 10 minutes".to_owned());
        if !tick.allow_interject_nudge {
            ulog::warn(
                "subagent.reasoning_stall_l3_nudge_skipped",
                Some(tick.child_session_id.0.as_ref()),
                Some(serde_json::json!({
                    "subagent_id": tick.subagent_id,
                    "parent_session_id": tick.parent_session_id.0.as_ref(),
                })),
            );
            return Vec::new();
        }
        return vec![Effect::SendInterject {
            agent_id: tick.agent_id,
            session_id: tick.child_session_id,
            text: NUDGE_TEXT.to_owned(),
            interjection_id: uuid::Uuid::new_v4().to_string(),
            blocks: None,
        }];
    }
    Vec::new()
}

fn count_advanced(prev: Option<u32>, next: Option<u32>) -> bool {
    match (prev, next) {
        (Some(prev), Some(next)) => next > prev,
        (None, Some(next)) => next > 0,
        _ => false,
    }
}

fn output_advanced(prev: Option<usize>, next: Option<usize>) -> bool {
    match (prev, next) {
        (Some(prev), Some(next)) => next > prev,
        (None, Some(next)) => next > 0,
        _ => false,
    }
}

/// `format_activity_label` paints `Running: {title}` for `ToolRunning`.
/// Hung nested Edit is that paint with an Edit title, not cargo.
fn activity_label_is_hung_edit(label: Option<&str>) -> bool {
    let Some(title) = label.and_then(|s| s.strip_prefix("Running: ")) else {
        return false;
    };
    title == "Edit" || title.starts_with("Edit ") || title == "edit" || title.starts_with("edit ")
}

/// Kill is a cancelled or blocked finish for the parent, not another nudge.
pub(crate) fn stall_parent_finish_is_cancelled_or_blocked(status: Option<&str>) -> bool {
    matches!(status, Some("cancelled" | "blocked"))
}

#[cfg(test)]
#[path = "reasoning_stall_watchdog_tests.rs"]
mod reasoning_stall_watchdog_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::subagent::SubagentLifecycleState;
    use std::sync::Arc;

    const SUBAGENT: &str = "sa-stall-1";

    fn parent_sid() -> acp::SessionId {
        acp::SessionId::new("parent-session")
    }

    fn child_sid() -> acp::SessionId {
        acp::SessionId::new("child-session")
    }

    fn attempt(now: Instant) -> SubagentAttemptInfo {
        SubagentAttemptInfo {
            lifecycle: SubagentLifecycleState::running_legacy_for_test(),
            persona: None,
            role: None,
            model: None,
            context_source: None,
            resumed_from: None,
            capability_mode: None,
            workflow_run_id: None,
            context_normalized: false,
            parent_prompt_id: None,
            parent_session_id: Some(Arc::from("parent-session")),
            depth: Some(2),
            started_at: now,
            last_progress_at: now,
            status: None,
            error: None,
            duration_ms: None,
            tool_calls: None,
            turns: None,
            turn_count: Some(0),
            tool_call_count: Some(0),
            tokens_used: None,
            tokens_past: 0,
            context_window_tokens: None,
            context_usage_pct: None,
            tools_used: Vec::new(),
            error_count: None,
            activity_label: Some("Thinking".into()),
            is_background: false,
            pending_kill: false,
            kill_requested_at: None,
            scrollback_entry_id: None,
            terminal_entry_id: None,
        }
    }

    fn tick(
        map: &mut ReasoningStallMap,
        now: Instant,
        info: &mut SubagentAttemptInfo,
        output_len: Option<usize>,
    ) -> Vec<Effect> {
        tick_busy(map, now, info, output_len, false)
    }

    fn tick_busy(
        map: &mut ReasoningStallMap,
        now: Instant,
        info: &mut SubagentAttemptInfo,
        output_len: Option<usize>,
        busy_with_work: bool,
    ) -> Vec<Effect> {
        tick_reasoning_stall(
            map,
            ReasoningStallTick {
                now,
                agent_id: AgentId(7),
                parent_session_id: parent_sid(),
                child_session_id: child_sid(),
                subagent_id: SUBAGENT,
                info,
                non_reasoning_output_len: output_len,
                busy_with_work,
                allow_interject_nudge: true,
            },
        )
    }

    fn assert_no_nudge_or_kill(effects: &[Effect], child: &acp::SessionId) {
        assert_eq!(
            send_interject_count(effects, child),
            0,
            "must not SendInterject while the stall clock is disarmed or fresh, got {effects:?}"
        );
        assert!(
            effects
                .iter()
                .all(|effect| !matches!(effect, Effect::KillSubagent { .. })),
            "must not KillSubagent while the stall clock is disarmed or fresh, got {effects:?}"
        );
        assert_eq!(send_prompt_count(effects), 0);
    }

    fn send_interject_count(effects: &[Effect], child: &acp::SessionId) -> usize {
        effects
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    Effect::SendInterject { session_id, .. } if session_id == child
                )
            })
            .count()
    }

    fn send_prompt_count(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::SendPrompt { .. }))
            .count()
    }

    fn kill_matches(effect: &Effect, parent: &acp::SessionId, attempt_id: Option<&str>) -> bool {
        matches!(
            effect,
            Effect::KillSubagent {
                session_id,
                subagent_id,
                attempt_id: got_attempt,
            } if session_id == parent
                && subagent_id == SUBAGENT
                && got_attempt.as_deref() == attempt_id
        )
    }

    #[test]
    fn stalled_reasoning_nested_child_is_nudged_then_killed() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        let mut map = ReasoningStallMap::default();
        let child = child_sid();
        let parent = parent_sid();
        let mut all = Vec::new();

        all.extend(tick(&mut map, t0, &mut info, Some(0)));
        assert_eq!(
            send_interject_count(&all, &child),
            0,
            "first observation is not a nudge"
        );

        let t_reason = t0 + Duration::from_secs(60);
        info.last_progress_at = t_reason;
        all.extend(tick(&mut map, t_reason, &mut info, Some(0)));
        assert_eq!(
            send_interject_count(&all, &child),
            0,
            "reasoning-only last_progress_at is not real progress and is not a nudge yet"
        );

        let t_nudge = t0 + NUDGE_AFTER;
        info.last_progress_at = t_nudge;
        let nudged = tick(&mut map, t_nudge, &mut info, Some(0));
        assert_eq!(
            send_prompt_count(&nudged),
            0,
            "nudge must not be SendPrompt; that queues behind a stuck turn"
        );
        assert_eq!(
            send_interject_count(&nudged, &child),
            1,
            "nudge at 10 minutes is SendInterject to the child session"
        );
        assert!(
            nudged
                .iter()
                .all(|effect| { !matches!(effect, Effect::KillSubagent { .. }) }),
            "kill is at 15 minutes, not at the nudge"
        );
        all.extend(nudged);

        let t_nudge_again = t_nudge + Duration::from_secs(1);
        info.last_progress_at = t_nudge_again;
        let second = tick(&mut map, t_nudge_again, &mut info, Some(0));
        assert_eq!(
            send_interject_count(&second, &child),
            0,
            "SendInterject exactly once"
        );
        all.extend(second);
        assert_eq!(send_interject_count(&all, &child), 1);
        assert_eq!(send_prompt_count(&all), 0);

        let t_kill = t0 + KILL_AFTER;
        info.last_progress_at = t_kill;
        let killed = tick(&mut map, t_kill, &mut info, Some(0));
        let attempt_id = info.lifecycle.current_attempt_id().map(str::to_owned);
        assert!(
            killed
                .iter()
                .any(|effect| kill_matches(effect, &parent, attempt_id.as_deref())),
            "kill at 15 minutes is KillSubagent on the parent session, got {killed:?}"
        );
        assert!(
            info.pending_kill,
            "kill stamps pending_kill like dispatch_kill_subagent"
        );
        assert_eq!(
            info.kill_requested_at,
            Some(t_kill),
            "kill stamps kill_requested_at like dispatch_kill_subagent"
        );
        let reason = map
            .get(SUBAGENT)
            .and_then(|entry| entry.stall_reason.as_deref());
        assert!(
            reason.is_some_and(|s| !s.is_empty()),
            "side map holds the stall reason at kill"
        );

        info.error = Some(Arc::from("reasoning stall"));
        let reason_after_local_error = map
            .get(SUBAGENT)
            .and_then(|entry| entry.stall_reason.as_deref());
        assert_eq!(
            reason_after_local_error, reason,
            "mutating local info.error does not send SubagentFinished failed and must not drop the stall reason"
        );
        assert_eq!(
            send_interject_count(&all, &child),
            1,
            "SendInterject stays exactly once through kill"
        );
    }

    #[test]
    fn nested_child_with_recent_tool_call_is_not_killed() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        info.tool_call_count = Some(1);
        info.turn_count = Some(1);
        let mut map = ReasoningStallMap::default();
        let child = child_sid();

        let at_start = tick(&mut map, t0, &mut info, Some(0));
        assert_eq!(send_interject_count(&at_start, &child), 0);
        assert!(
            at_start
                .iter()
                .all(|effect| !matches!(effect, Effect::KillSubagent { .. }))
        );

        let t_tool = t0 + NUDGE_AFTER;
        info.tool_call_count = Some(2);
        info.last_progress_at = t_tool;
        let at_tool = tick(&mut map, t_tool, &mut info, Some(0));
        assert_eq!(
            send_interject_count(&at_tool, &child),
            0,
            "a recent tool call is not a nudge"
        );
        assert!(
            at_tool
                .iter()
                .all(|effect| !matches!(effect, Effect::KillSubagent { .. })),
            "a recent tool call is not a kill"
        );
        assert_eq!(send_prompt_count(&at_tool), 0);

        let t_later = t0 + KILL_AFTER;
        info.last_progress_at = t_later;
        let at_later = tick(&mut map, t_later, &mut info, Some(0));
        assert_eq!(
            send_interject_count(&at_later, &child),
            0,
            "progress at the 10-minute mark means 15 minutes from start is not a stall"
        );
        assert!(
            at_later
                .iter()
                .all(|effect| !matches!(effect, Effect::KillSubagent { .. })),
            "a nested child with a recent tool call is left running"
        );
        assert!(!info.pending_kill);
        assert!(info.kill_requested_at.is_none());
    }

    #[test]
    fn reasoning_stall_does_not_nudge_or_kill_while_a_tool_is_running() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        info.activity_label = Some("Running: cargo".into());
        let mut map = ReasoningStallMap::default();
        let child = child_sid();

        let at_start = tick_busy(&mut map, t0, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_start, &child);

        let t_nudge = t0 + NUDGE_AFTER;
        info.last_progress_at = t_nudge;
        let at_nudge = tick_busy(&mut map, t_nudge, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_nudge, &child);

        let t_kill = t0 + KILL_AFTER;
        info.last_progress_at = t_kill;
        let at_kill = tick_busy(&mut map, t_kill, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_kill, &child);
        assert!(
            !info.pending_kill,
            "a child running a tool must not be pending_kill"
        );
        assert!(
            info.kill_requested_at.is_none(),
            "a child running a tool must not stamp kill_requested_at"
        );
    }

    #[test]
    fn reasoning_stall_does_not_nudge_or_kill_while_an_l3_is_running() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        info.depth = Some(2);
        info.activity_label = Some("Waiting on nested specialist".into());
        let mut map = ReasoningStallMap::default();
        let child = child_sid();

        let at_start = tick_busy(&mut map, t0, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_start, &child);

        let t_nudge = t0 + NUDGE_AFTER;
        info.last_progress_at = t_nudge;
        let at_nudge = tick_busy(&mut map, t_nudge, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_nudge, &child);

        let t_kill = t0 + KILL_AFTER;
        info.last_progress_at = t_kill;
        let at_kill = tick_busy(&mut map, t_kill, &mut info, Some(0), true);
        assert_no_nudge_or_kill(&at_kill, &child);
        assert!(
            !info.pending_kill,
            "a child waiting on a running L3 must not be pending_kill"
        );
        assert!(
            info.kill_requested_at.is_none(),
            "a child waiting on a running L3 must not stamp kill_requested_at"
        );
    }

    #[test]
    fn reasoning_stall_still_kills_a_child_that_only_reasons_after_earlier_tool_calls() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        info.tool_call_count = Some(1);
        info.turn_count = Some(1);
        let mut map = ReasoningStallMap::default();
        let child = child_sid();
        let parent = parent_sid();

        let at_start = tick(&mut map, t0, &mut info, Some(0));
        assert_no_nudge_or_kill(&at_start, &child);

        let t_tool = t0 + Duration::from_secs(30);
        info.tool_call_count = Some(2);
        info.last_progress_at = t_tool;
        let at_tool = tick(&mut map, t_tool, &mut info, Some(0));
        assert_no_nudge_or_kill(&at_tool, &child);

        let t_nudge = t_tool + NUDGE_AFTER;
        info.last_progress_at = t_nudge;
        let nudged = tick(&mut map, t_nudge, &mut info, Some(0));
        assert_eq!(
            send_interject_count(&nudged, &child),
            1,
            "after earlier tool calls, a reasoning-only stall still nudges at 10 minutes from last real progress"
        );
        assert!(
            nudged
                .iter()
                .all(|effect| !matches!(effect, Effect::KillSubagent { .. })),
            "kill is at 15 minutes from last real progress, not at the nudge"
        );

        let t_kill = t_tool + KILL_AFTER;
        info.last_progress_at = t_kill;
        let killed = tick(&mut map, t_kill, &mut info, Some(0));
        let attempt_id = info.lifecycle.current_attempt_id().map(str::to_owned);
        assert!(
            killed
                .iter()
                .any(|effect| kill_matches(effect, &parent, attempt_id.as_deref())),
            "earlier tool calls do not grant a forever exemption; kill after 15 minutes of reasoning-only stall, got {killed:?}"
        );
        assert!(
            info.pending_kill,
            "kill stamps pending_kill like dispatch_kill_subagent"
        );
        assert_eq!(
            info.kill_requested_at,
            Some(t_kill),
            "kill stamps kill_requested_at like dispatch_kill_subagent"
        );
    }

    #[test]
    fn reasoning_stall_forgets_finished_children() {
        let t0 = Instant::now();
        let mut info = attempt(t0);
        let mut map = ReasoningStallMap::default();
        let child = child_sid();
        let parent = parent_sid();

        let at_start = tick(&mut map, t0, &mut info, Some(0));
        assert_no_nudge_or_kill(&at_start, &child);

        map.forget(SUBAGENT);

        let t_later = t0 + KILL_AFTER;
        info.last_progress_at = t_later;
        let after_forget = tick(&mut map, t_later, &mut info, Some(0));
        assert_no_nudge_or_kill(&after_forget, &child);
        assert!(
            !info.pending_kill,
            "a later tick after forget must start a fresh clock and must not inherit the old elapsed time"
        );
        assert!(info.kill_requested_at.is_none());

        let t_kill = t_later + KILL_AFTER;
        info.last_progress_at = t_kill;
        let killed = tick(&mut map, t_kill, &mut info, Some(0));
        let attempt_id = info.lifecycle.current_attempt_id().map(str::to_owned);
        assert!(
            killed
                .iter()
                .any(|effect| kill_matches(effect, &parent, attempt_id.as_deref())),
            "after forget, the fresh clock still kills after a full stall, got {killed:?}"
        );
        assert!(info.pending_kill);
        assert_eq!(info.kill_requested_at, Some(t_kill));
    }
}
