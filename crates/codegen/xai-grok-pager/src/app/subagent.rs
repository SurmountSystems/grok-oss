//! Tracking state for spawned child sessions.
//! [`SubagentInfo`] is the single source of truth, used by both the subagent pane (display) and the permission view (provenance labels).
//!
//! # Child-transcript replay and eviction
//!
//! - **replay**: read a child's persisted `updates.jsonl` and apply it to that child's view.
//!   [`ensure_subagent_child_replayed`] runs on fullscreen open and dashboard attach.
//!   [`replay_resumed_child_before_live_block`] runs only through its single funnel,
//!   the [`child_view_for_live_update_mut`](crate::app::agent_view::AgentView::child_view_for_live_update_mut) accessor.
//!   The funnel reads a resumed child's inherited history before its first live block closes the empty-view window.
//! - **evict**: drop a finished child's retained view once disk is proven able to rebuild it ([`evict_finished_child_view`]).
//!
//! The ordering rule both depend on: a replay may only append to a view that *shows nothing yet*.
//! Disk history can therefore never land after a live block.
//! A finished foreground child is reset to that state first; a child that is still running, or a background child, waits instead.
//!
//! The child's session stream is the only writer of its task prompt (the shell's `UserMessageChunk` echo, live and persisted); the pager seeds no copy.
//! A `UserPrompt` in a running child's view therefore means the live stream already reached it, and a fresh child's disk holds nothing newer.
//!
//! The spawn path itself never reads the child transcript (the MB-scale `updates.jsonl`), so a burst of spawns cannot block the UI thread.
//! The small `meta.json` enrichment ([`enrich_from_meta`]) is a separate, bounded read.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use serde::Deserialize;
use xai_grok_shell::session::storage::{
    ReplayEmission, ReplayLookupFallback, ReplayPathHint, ReplayedUpdate, replay_would_emit,
    stream_replay_updates_at_hinted,
};

mod lifecycle;
pub(crate) mod reasoning_stall;
mod reserved_occupancy;

#[cfg(test)]
pub(crate) use lifecycle::SUBAGENT_ATTEMPT_HISTORY_LIMIT;
pub(crate) use lifecycle::{
    AcceptedSubagentLifecycle, SubagentAttemptKey, SubagentLifecycleEffect,
    SubagentLifecycleReduction, SubagentLifecycleState, SubagentLifecycleTransition,
};
pub(crate) use reserved_occupancy::{
    nested_occupancy_row_should_persist, reserved_description_occupancy_is_completed,
};

#[derive(Debug, Clone)]
pub struct SubagentAttemptInfo {
    pub(crate) lifecycle: SubagentLifecycleState,
    pub persona: Option<Arc<str>>,
    pub role: Option<Arc<str>>,
    pub model: Option<Arc<str>>,
    /// "new" or "resumed".
    pub context_source: Option<Arc<str>>,
    pub resumed_from: Option<Arc<str>>,
    /// "read-only", "read-write", "execute", or "all".
    pub capability_mode: Option<Arc<str>>,
    pub workflow_run_id: Option<Arc<str>>,
    /// Whether the context was normalized into `<background_context>`.
    pub context_normalized: bool,
    pub parent_prompt_id: Option<Arc<str>>,
    /// Session that spawned this agent. L2s name the main thread. L3s name their L2.
    pub parent_session_id: Option<Arc<str>>,
    /// Nesting depth from the main thread. `1` is an L2. `2` is an L3 specialist.
    pub depth: Option<u32>,
    pub started_at: Instant,
    /// Latest progress/finish update, else `started_at`; the dashboard's "last activity" sort key.
    pub last_progress_at: Instant,
    /// Terminal status from `SubagentFinished`: "completed", "failed", or "cancelled".
    pub status: Option<Arc<str>>,
    pub error: Option<Arc<str>>,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: Option<u64>,
    pub tool_calls: Option<u32>,
    pub turns: Option<u32>,

    /// Live progress from `SubagentProgress`.
    pub turn_count: Option<u32>,
    pub tool_call_count: Option<u32>,
    /// Present usage: this nested session's live sampling window.
    pub tokens_used: Option<u64>,
    /// Past usage dropped by compact (`tokens_before - tokens_after` each time).
    /// Present plus past is this session's atomic total. Each unit once.
    pub tokens_past: u64,
    pub context_window_tokens: Option<u64>,
    /// 0-100.
    pub context_usage_pct: Option<u8>,
    pub tools_used: Vec<Arc<str>>,
    pub error_count: Option<u32>,
    /// Live activity label ("Thinking", "Running: cargo build") for the tasks pane and dashboard; cleared on `SubagentFinished`.
    pub activity_label: Option<String>,

    /// Affects scrollback rendering (background shows "started:"/"completed:").
    pub is_background: bool,

    /// Set on kill request, cleared on `SubagentFinished`.
    pub pending_kill: bool,
    /// Auto-clears `pending_kill` after a timeout so the user can retry if the kill notification is lost.
    pub kill_requested_at: Option<Instant>,

    /// Started row for the current attempt.
    pub scrollback_entry_id: Option<crate::scrollback::entry::EntryId>,
    /// Terminal row for the current background attempt.
    pub terminal_entry_id: Option<crate::scrollback::entry::EntryId>,
}

impl SubagentAttemptInfo {
    fn preserve_progress_from(&mut self, prior: &Self) {
        self.last_progress_at = prior.last_progress_at;
        self.duration_ms = prior.duration_ms;
        self.turn_count = prior.turn_count;
        self.tool_call_count = prior.tool_call_count;
        self.tokens_used = prior.tokens_used;
        self.context_window_tokens = prior.context_window_tokens;
        self.context_usage_pct = prior.context_usage_pct;
        self.tools_used.clone_from(&prior.tools_used);
        self.error_count = prior.error_count;
        self.activity_label.clone_from(&prior.activity_label);
    }

    pub(crate) fn terminal_update(
        &self,
        subagent_id: &str,
        child_session_id: &str,
        fallback_status: &str,
    ) -> xai_grok_shell::extensions::notification::SessionUpdate {
        xai_grok_shell::extensions::notification::SessionUpdate::SubagentFinished {
            subagent_id: subagent_id.to_owned(),
            attempt_id: self.lifecycle.current_attempt_id().map(str::to_owned),
            child_session_id: child_session_id.to_owned(),
            status: self.status.as_deref().unwrap_or(fallback_status).to_owned(),
            error: self.error.as_deref().map(str::to_owned),
            tool_calls: self.tool_calls.unwrap_or(0),
            turns: self.turns.unwrap_or(0),
            duration_ms: self.duration_ms.unwrap_or(0),
            tokens_used: self.tokens_used.unwrap_or(0),
            output: None,
            will_wake: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SubagentInfo {
    pub subagent_id: Arc<str>,
    pub child_session_id: Arc<str>,
    pub description: Arc<str>,
    pub subagent_type: Arc<str>,
    /// Host already exited. Occupancy restore must not clear this bit.
    /// Persist skips a finished host so a later load cannot revive it.
    pub finished: bool,
    /// Terminal status when the host has exited, for example "completed".
    pub status: Option<Arc<str>>,
    /// Occupancy snapshot restore stores `finished: false` and no host
    /// terminal status. Session `/clear` hides those leftover rows. A later
    /// ACP spawn clears this bit so a still-running nested writer stays.
    pub(crate) from_occupancy_restore: bool,
    pub attempt: SubagentAttemptInfo,
    pub(crate) completed_attempt_tokens: u64,
    pub(crate) sealed_attempt_tokens: HashMap<SubagentAttemptKey, u64>,

    /// Enriched from the on-disk `meta.json`.
    pub prompt: Option<Arc<str>>,
    pub child_cwd: Option<Arc<str>>,
    pub worktree_path: Option<Arc<str>>,

    pub(crate) transcript: ChildTranscript,
}

/// Where a child's authoritative transcript lives.
/// One state feeds both the replay-on-open and the eviction decision, so the two cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ChildTranscript {
    /// No disk copy proven yet: the next fullscreen open replays `updates.jsonl`.
    /// A failed read stays here, so a lagging persistence flush is retried.
    /// So does an empty read of a finished child, or of a still-running resumed child whose inherited history is expected on disk.
    #[default]
    NeedsReplay,
    /// An emitting replay proved disk reproduces the transcript: the retained view may be dropped and rebuilt.
    DiskBacked,
    /// A replay of a still-running child that inherits nothing found an empty disk.
    /// The result is cached so later opens skip the relocation scan.
    /// A resumed child never caches here: its inherited history is expected on disk, so an empty read stays `NeedsReplay` to retry.
    DiskEmptyWhileRunning,
    /// The in-memory view is the only copy (disk resolved to nothing while the view held content), so evicting it would lose the transcript.
    MemoryOnly,
}

/// Disk is only final once the child is terminal.
/// An empty read means "not written yet" for a running child and "nothing was ever written" for a finished one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildLifecycle {
    Running,
    Finished,
}

/// A resumed child inherits its source's persisted history, copied into its session dir at spawn.
/// An empty read while it runs is therefore transient ("not visible yet").
/// A fresh or forked child starts with an empty replay transcript, so an empty read is a settled negative worth caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildOrigin {
    Resumed,
    Fresh,
}

impl ChildTranscript {
    pub(crate) fn needs_replay(self) -> bool {
        matches!(self, Self::NeedsReplay)
    }

    pub(crate) fn evictable(self) -> bool {
        matches!(self, Self::DiskBacked)
    }

    /// Only an emitting replay proves the disk copy.
    /// An empty read caches the negative result only for a still-running child that inherits nothing.
    /// A resumed child's inherited history is expected on disk, so its empty-while-running read is transient and must stay `NeedsReplay`.
    fn record_replay(
        &mut self,
        outcome: &std::io::Result<ReplayEmission>,
        lifecycle: ChildLifecycle,
        origin: ChildOrigin,
    ) {
        debug_assert!(self.needs_replay());
        match (outcome, lifecycle, origin) {
            (Ok(ReplayEmission::Emitted), _, _) => *self = Self::DiskBacked,
            (Ok(ReplayEmission::Empty), ChildLifecycle::Running, ChildOrigin::Fresh) => {
                *self = Self::DiskEmptyWhileRunning
            }
            (Ok(ReplayEmission::Empty), ChildLifecycle::Running, ChildOrigin::Resumed)
            | (Ok(ReplayEmission::Empty), ChildLifecycle::Finished, _)
            | (Err(_), _, _) => {}
        }
    }

    /// The child is terminal, so disk is final and the cached empty read is worth one more try.
    /// A proven `DiskBacked` or `MemoryOnly` state is untouched.
    pub(crate) fn retry_disk_after_finish(&mut self) {
        if matches!(self, Self::DiskEmptyWhileRunning) {
            *self = Self::NeedsReplay;
        }
    }

    /// A new attempt can append beyond an earlier disk proof, so persistence must be proven again.
    pub(crate) fn begin_new_attempt(&mut self) {
        if matches!(self, Self::DiskBacked | Self::DiskEmptyWhileRunning) {
            *self = Self::NeedsReplay;
        }
    }

    /// A full parent replay means disk may now contain a tail that arrived while disconnected.
    pub(crate) fn begin_parent_replay(&mut self) {
        *self = Self::NeedsReplay;
    }

    /// The view was reset to the empty baseline: rebuild on next open.
    pub(crate) fn evicted(&mut self) {
        debug_assert!(
            !matches!(self, Self::MemoryOnly),
            "evicting a MemoryOnly transcript would lose its only copy"
        );
        *self = Self::NeedsReplay;
    }

    pub(crate) fn discovered_memory_only(&mut self) {
        debug_assert!(
            !self.evictable(),
            "must not downgrade a proven DiskBacked copy to MemoryOnly"
        );
        *self = Self::MemoryOnly;
    }
}

pub(crate) struct SubagentChildInfo {
    pub(crate) subagent_id: String,
    pub(crate) child_session_id: String,
    pub(crate) description: String,
    pub(crate) subagent_type: String,
}

impl SubagentInfo {
    pub(crate) fn from_spawn(
        prior: Option<Self>,
        child: SubagentChildInfo,
        mut attempt: SubagentAttemptInfo,
        is_new_attempt: bool,
    ) -> Self {
        match prior {
            Some(mut info) => {
                if is_new_attempt {
                    info.transcript.begin_new_attempt();
                } else {
                    attempt.preserve_progress_from(&info.attempt);
                }
                info.subagent_id = Arc::from(child.subagent_id);
                info.child_session_id = Arc::from(child.child_session_id);
                info.description = Arc::from(child.description);
                info.subagent_type = Arc::from(child.subagent_type);
                if is_new_attempt {
                    info.finished = false;
                    info.status = None;
                }
                // ACP spawn or progress confirms this host is live work.
                info.from_occupancy_restore = false;
                info.attempt = attempt;
                info
            }
            None => Self {
                subagent_id: Arc::from(child.subagent_id),
                child_session_id: Arc::from(child.child_session_id),
                description: Arc::from(child.description),
                subagent_type: Arc::from(child.subagent_type),
                finished: false,
                status: None,
                from_occupancy_restore: false,
                attempt,
                completed_attempt_tokens: 0,
                sealed_attempt_tokens: HashMap::new(),
                prompt: None,
                child_cwd: None,
                worktree_path: None,
                transcript: Default::default(),
            },
        }
    }

    pub(crate) fn seal_current_attempt_tokens(&mut self) {
        let Some(attempt_key) = self.attempt.lifecycle.current_attempt_key().cloned() else {
            return;
        };
        let tokens = self.attempt.tokens_used.unwrap_or(0);
        self.seal_attempt_tokens(attempt_key, tokens);
    }

    pub(crate) fn seal_attempt_tokens(&mut self, attempt_key: SubagentAttemptKey, tokens: u64) {
        let prior = self
            .sealed_attempt_tokens
            .insert(attempt_key, tokens)
            .unwrap_or(0);
        self.completed_attempt_tokens = self
            .completed_attempt_tokens
            .saturating_sub(prior)
            .saturating_add(tokens);
    }

    pub fn is_running(&self) -> bool {
        !self.finished && !self.attempt.lifecycle.is_finished()
    }

    /// Host exit status is `completed` on the attempt or the info row.
    pub(crate) fn terminal_status_is_completed(&self) -> bool {
        fn completed(status: &str) -> bool {
            status.eq_ignore_ascii_case("completed")
        }
        self.attempt.status.as_deref().is_some_and(completed)
            || self.status.as_deref().is_some_and(completed)
    }

    /// Host already reported a terminal status (`completed` / `failed` / `cancelled`).
    /// A stale `is_running()` bit must not keep that leftover row on the live list.
    pub(crate) fn has_terminal_host_status(&self) -> bool {
        fn terminal(status: &str) -> bool {
            status.eq_ignore_ascii_case("completed")
                || status.eq_ignore_ascii_case("failed")
                || status.eq_ignore_ascii_case("cancelled")
                || status.eq_ignore_ascii_case("canceled")
        }
        self.attempt.status.as_deref().is_some_and(terminal)
            || self.status.as_deref().is_some_and(terminal)
    }

    /// Dock `[clear]` and session `/clear` hide leftover finished rows,
    /// ghost running-looking rows whose host already reported a terminal
    /// status, and occupancy-dead stale-running rows with no host terminal
    /// status. A live row that was not occupancy-restored stays.
    pub(crate) fn should_hide_on_dock_clear(&self) -> bool {
        !self.is_running() || self.has_terminal_host_status() || self.from_occupancy_restore
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.attempt.lifecycle.is_finished()
    }

    #[cfg(test)]
    pub(crate) fn set_finished_for_test(&mut self, finished: bool) {
        self.attempt.lifecycle.set_finished_for_test(finished);
    }

    pub fn elapsed(&self) -> std::time::Duration {
        self.attempt.started_at.elapsed()
    }

    /// Uses the authoritative `duration_ms` from `SubagentFinished` when available, else the live wall-clock elapsed.
    pub fn display_elapsed(&self) -> std::time::Duration {
        // `finished` is the host-exit bit. Lifecycle can still look live when
        // a test or a late stamp sets `finished` and `duration_ms` together.
        if self.finished || self.is_finished() {
            self.attempt
                .duration_ms
                .map(std::time::Duration::from_millis)
                .unwrap_or_else(|| self.elapsed())
        } else {
            self.elapsed()
        }
    }

    /// Fold a compact into present plus past. Dropped units move to `tokens_past`
    /// so the surviving window is not counted twice.
    pub(crate) fn record_compact(&mut self, tokens_before: Option<u64>, tokens_after: u64) {
        if let Some(before) = tokens_before {
            self.attempt.tokens_past = self
                .attempt
                .tokens_past
                .saturating_add(before.saturating_sub(tokens_after));
        }
        self.attempt.tokens_used = Some(tokens_after);
    }

    /// Last operator-visible tool or progress for wait chrome.
    ///
    /// Prefers a real `activity_label`, then the last `tools_used` name, then
    /// a tool-call count. Generic `Waiting on task output` labels are not
    /// progress: nested progress often leaves that leftover while `tools_used`
    /// still names the last tool.
    pub(crate) fn wait_progress_label(&self) -> Option<String> {
        if let Some(label) = meaningful_wait_progress(self.attempt.activity_label.as_deref()) {
            return Some(label);
        }
        if let Some(tool) = self
            .attempt
            .tools_used
            .last()
            .map(|s| s.as_ref())
            .and_then(|s| meaningful_wait_progress(Some(s)))
        {
            return Some(tool);
        }
        match self.attempt.tool_call_count.or(self.attempt.tool_calls) {
            Some(1) => Some("1 tool".to_string()),
            Some(n) if n > 1 => Some(format!("{n} tools")),
            _ => None,
        }
    }
}

fn meaningful_wait_progress(label: Option<&str>) -> Option<String> {
    let label = label?.trim_end_matches('…').trim_end_matches("...").trim();
    if label.is_empty() {
        return None;
    }
    let lower = label.to_ascii_lowercase();
    if lower.contains("waiting on task output")
        || lower.contains("waiting for the model")
        || lower == "waiting"
        || lower.starts_with("preparing ")
        || lower == "preparing"
    {
        return None;
    }
    Some(label.to_string())
}

/// Pager-side slice of the shell's on-disk `SubagentMeta`.
#[derive(Debug, Deserialize)]
struct SubagentMetaSlice {
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    child_cwd: Option<String>,
    #[serde(default)]
    worktree_path: Option<String>,
    /// "running" | "completed" | "failed" | "cancelled"
    #[serde(default)]
    status: String,
    #[serde(default)]
    duration_ms: Option<u64>,
}

/// Grok home for the replay path (overridable in tests).
#[cfg(not(test))]
fn effective_grok_home() -> std::path::PathBuf {
    xai_grok_shell::util::grok_home::grok_home()
}

#[cfg(test)]
thread_local! {
    static REPLAY_GROK_HOME: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Override grok home for disk-replay unit tests (thread-local).
#[cfg(test)]
pub(crate) fn set_replay_grok_home_for_tests(home: Option<std::path::PathBuf>) {
    REPLAY_GROK_HOME.with(|h| *h.borrow_mut() = home);
}

#[cfg(test)]
fn effective_grok_home() -> std::path::PathBuf {
    if let Some(home) = REPLAY_GROK_HOME.with(|h| h.borrow().clone()) {
        return home;
    }
    xai_grok_shell::util::grok_home::grok_home()
}

/// Best-effort enrichment from the shell's on-disk `meta.json`.
pub(crate) fn enrich_from_meta(
    info: &mut SubagentInfo,
    parent_cwd: &std::path::Path,
    parent_session_id: &str,
) {
    enrich_from_meta_with_home(info, &effective_grok_home(), parent_cwd, parent_session_id);
}

fn enrich_from_meta_with_home(
    info: &mut SubagentInfo,
    grok_home: &std::path::Path,
    parent_cwd: &std::path::Path,
    parent_session_id: &str,
) {
    let meta_path = grok_home
        .join("sessions")
        .join(urlencoding::encode(&parent_cwd.to_string_lossy()).as_ref())
        .join(parent_session_id)
        .join("subagents")
        .join(info.subagent_id.as_ref())
        .join("meta.json");

    let content = match std::fs::read_to_string(&meta_path) {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!(error = %e, "meta.json not found");
            return;
        }
    };

    let meta: SubagentMetaSlice = match serde_json::from_str(&content) {
        Ok(m) => m,
        Err(e) => {
            tracing::debug!(error = %e, "meta.json parse failed");
            return;
        }
    };

    info.prompt = meta.prompt.map(Arc::from);
    info.child_cwd = meta.child_cwd.map(Arc::from);
    info.worktree_path = meta.worktree_path.map(Arc::from);
    // Resume replay can see completed/cancelled with no matching
    // subagent_finished. Finish the row so the TUI does not paint live 0s.
    if meta_status_is_host_exit(&meta.status) {
        apply_host_exit(info, meta.status.trim(), meta.duration_ms);
    }
}

fn meta_status_is_host_exit(status: &str) -> bool {
    matches!(status.trim(), "completed" | "failed" | "cancelled")
}

/// Occupancy snapshots always store `finished: false`. If `meta.json` already
/// says the host exited, the vacant restore row must not stay live Responding
/// with a climbing timer.
pub(crate) fn mark_finished_from_meta_if_host_exited(
    info: &mut SubagentInfo,
    parent_cwd: &std::path::Path,
    parent_session_id: &str,
) {
    if info.finished || info.is_finished() {
        return;
    }
    let meta_path = effective_grok_home()
        .join("sessions")
        .join(urlencoding::encode(&parent_cwd.to_string_lossy()).as_ref())
        .join(parent_session_id)
        .join("subagents")
        .join(info.subagent_id.as_ref())
        .join("meta.json");
    let Ok(content) = std::fs::read_to_string(&meta_path) else {
        return;
    };
    let Ok(meta) = serde_json::from_str::<SubagentMetaSlice>(&content) else {
        return;
    };
    if !meta_status_is_host_exit(&meta.status) {
        return;
    }
    apply_host_exit(info, meta.status.trim(), meta.duration_ms);
}

/// Host-exit stop used by occupancy restore and by Goal Done leftover rows.
pub(crate) fn apply_host_exit(info: &mut SubagentInfo, status: &str, duration_ms: Option<u64>) {
    info.finished = true;
    info.status = Some(Arc::from(status));
    info.attempt.status = Some(Arc::from(status));
    info.attempt.activity_label = None;
    if let Some(ms) = duration_ms {
        info.attempt.duration_ms = Some(ms);
    }
    let attempt_id = info
        .attempt
        .lifecycle
        .current_attempt_id()
        .map(str::to_owned);
    if let SubagentLifecycleReduction::Accepted(accepted) = info.attempt.lifecycle.reduce(
        SubagentLifecycleTransition::Finished,
        attempt_id.as_deref(),
        None,
    ) {
        info.attempt.lifecycle = accepted.into_state();
    }
}

/// Last usage.jsonl input_tokens for this nested session, if that file exists.
pub(crate) fn nested_session_usage_jsonl_path(
    parent_cwd: &std::path::Path,
    child_session_id: &str,
    child_cwd: Option<&str>,
) -> Option<std::path::PathBuf> {
    let home = effective_grok_home();
    let mut candidates = Vec::new();
    candidates.push(
        xai_grok_shell::util::grok_home::sessions_cwd_dir_in(
            &home,
            parent_cwd.to_string_lossy().as_ref(),
        )
        .join(child_session_id)
        .join("usage.jsonl"),
    );
    if let Some(cwd) = child_cwd.filter(|c| !c.is_empty()) {
        candidates.push(
            xai_grok_shell::util::grok_home::sessions_cwd_dir_in(&home, cwd)
                .join(child_session_id)
                .join("usage.jsonl"),
        );
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn nested_did_tool_work(info: &SubagentInfo) -> bool {
    info.attempt
        .tool_call_count
        .or(info.attempt.tool_calls)
        .is_some_and(|n| n > 0)
        || !info.attempt.tools_used.is_empty()
}

/// When host chrome is 0K/0K after tool work, fill present usage from the
/// last usage.jsonl input_tokens. Paint does not open that file.
pub(crate) fn apply_usage_jsonl_context_fallback(
    info: &mut SubagentInfo,
    parent_cwd: &std::path::Path,
) {
    if info.attempt.tokens_used.is_some_and(|n| n > 0) {
        return;
    }
    if !nested_did_tool_work(info) {
        return;
    }
    let Some(path) = nested_session_usage_jsonl_path(
        parent_cwd,
        info.child_session_id.as_ref(),
        info.child_cwd.as_deref(),
    ) else {
        return;
    };
    let Some(input) = xai_grok_shell::token_economy::last_input_tokens_from_usage_jsonl(&path)
    else {
        return;
    };
    info.attempt.tokens_used = Some(input);
    if info.attempt.context_window_tokens.is_none_or(|n| n == 0) {
        info.attempt.context_window_tokens = Some(200_000);
    }
}

/// Best-effort streamed replay of a child's inherited conversation.
/// `Err`: the read failed, so callers must not mark the child replayed.
/// The `child_cwd` hint skips the full relocation scan when it matches.
pub(crate) fn replay_inherited_updates(
    child_view: &mut crate::app::agent_view::AgentView,
    child_session_id: &str,
    parent_cwd: &std::path::Path,
    child_cwd: Option<&std::path::Path>,
    fallback: ReplayLookupFallback,
) -> std::io::Result<ReplayEmission> {
    let home = effective_grok_home();
    let hint = ReplayPathHint {
        parent_cwd: Some(parent_cwd),
        child_cwd,
        fallback,
    };
    #[cfg(test)]
    test_support::record_transcript_read();

    child_view
        .session
        .tracker
        .forget_pending_tools_absent_from_scrollback(&child_view.scrollback);
    child_view.scrollback.begin_batch();
    let outcome = stream_replay_updates_at_hinted(child_session_id, &home, hint, |update| {
        match update {
            ReplayedUpdate::Acp(update, meta) => {
                // Rebuilt entries keep their on-disk timestamps, not the rebuild time.
                let mut meta = crate::acp::meta::NotificationMeta::from_json(meta.as_ref());
                meta.is_replay = true;
                child_view
                    .session
                    .handle_update(update, &meta, &mut child_view.scrollback);
            }
            ReplayedUpdate::Xai(update) => {
                // Same window as `session/load`: historical xAI events must not start live commands
                // (family-switch compact) or defer compact outcomes to a turn that never comes.
                let was_loading = child_view.session.loading_replay;
                child_view.session.loading_replay = true;
                crate::app::acp_handler::apply_child_view_session_event(child_view, &update, false);
                child_view.session.loading_replay = was_loading;
            }
        }
    });
    child_view.scrollback.end_batch();
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(e) => {
            tracing::warn!(session_id = %child_session_id, error = %e, "failed to read updates for replay");
            return Err(e);
        }
    };

    // Purge only after real work: nothing emitted means nothing to reclaim.
    if outcome == ReplayEmission::Emitted {
        crate::memory_release::release_retained_memory("subagent-replay");
    }
    Ok(outcome)
}

/// Counts `updates.jsonl` open attempts (per thread) so a test can assert a path did no disk work.
#[cfg(test)]
pub(crate) mod test_support {
    use std::cell::Cell;

    thread_local! {
        static TRANSCRIPT_READS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_transcript_read() {
        TRANSCRIPT_READS.with(|c| c.set(c.get() + 1));
    }

    pub(crate) fn transcript_reads() -> usize {
        TRANSCRIPT_READS.with(Cell::get)
    }

    /// Baseline [`super::SubagentInfo`] fixture: a running, foreground, non-resumed "explore" child.
    /// Shared by the `#[path]`-included test modules (`subagent_tests`,
    /// `subagent_format_tests`, `subagent_hierarchy_tests`).
    pub(crate) fn make_info() -> super::SubagentInfo {
        let now = std::time::Instant::now();
        super::SubagentInfo {
            subagent_id: "sa-1".into(),
            child_session_id: "cs-1".into(),
            description: "test task".into(),
            subagent_type: "explore".into(),
            finished: false,
            status: None,
            from_occupancy_restore: false,
            attempt: super::SubagentAttemptInfo {
                lifecycle: crate::app::subagent::SubagentLifecycleState::running_legacy_for_test(),
                persona: None,
                role: None,
                model: None,
                context_source: None,
                resumed_from: None,
                capability_mode: None,
                workflow_run_id: None,
                context_normalized: false,
                parent_prompt_id: None,
                parent_session_id: None,
                depth: None,
                tokens_past: 0,
                started_at: now,
                last_progress_at: now,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: None,
                is_background: false,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id: None,
            },
            completed_attempt_tokens: 0,
            sealed_attempt_tokens: Default::default(),
            prompt: None,
            child_cwd: None,
            worktree_path: None,
            transcript: Default::default(),
        }
    }
}

/// True when a scrollback holds nothing but `TurnCompleted` footers.
/// A finalize recreates that content, so it must not pin the view `MemoryOnly`.
/// A `UserPrompt` counts as content: it came from the session stream and may be the only copy.
fn scrollback_is_footer_only(scrollback: &crate::scrollback::state::ScrollbackState) -> bool {
    for i in 0..scrollback.len() {
        let Some(entry) = scrollback.entry(i) else {
            continue;
        };
        match &entry.block {
            crate::scrollback::block::RenderBlock::SessionEvent(b)
                if matches!(
                    b.event,
                    crate::scrollback::blocks::SessionEvent::TurnCompleted { .. }
                ) => {}
            _ => return false,
        }
    }
    true
}

/// What [`ensure_subagent_child_replayed`] did with a child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(crate) enum ChildReplayOutcome {
    /// The replay emitted content; the disk copy is now recorded `DiskBacked`.
    Replayed,
    /// The read succeeded but found nothing on disk yet; the transcript stays unsettled so a later open retries.
    FoundNothingOnDisk,
    /// The read failed; the transcript stays `NeedsReplay` to retry.
    ReadFailed,
    /// The transcript is already accounted for, so nothing was read.
    NothingToRead,
    /// A running view already holds live blocks; disk is not read.
    ViewHoldsLiveBlocks,
    /// No `SubagentInfo` or no view under this id (pruned tab, stale id).
    UnknownChild,
}

/// Replay child `updates.jsonl` on fullscreen open (and dashboard attach) when not yet read.
/// A finished child always rebuilds from disk.
/// A running view is filled only while it still shows nothing.
pub(crate) fn ensure_subagent_child_replayed(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) -> ChildReplayOutcome {
    let Some(info) = parent.subagent_sessions.get(child_sid) else {
        return ChildReplayOutcome::UnknownChild;
    };
    if !info.transcript.needs_replay() {
        idle_finished_nested_overlay(parent, child_sid);
        return ChildReplayOutcome::NothingToRead;
    }
    let finished = info.is_finished();
    let is_background = info.attempt.is_background;
    let resumed = is_resumed_child(info);
    // A child that finished during a resume defers the live finalize; reapply the footer after load
    let finished_elapsed = finished
        .then_some(info.attempt.duration_ms)
        .flatten()
        .map(std::time::Duration::from_millis);
    let Some(child_view) = parent.subagent_views.get(child_sid) else {
        return ChildReplayOutcome::UnknownChild;
    };
    // Ordering barrier: a running view is filled only while it holds nothing.
    // A finished replayed child rebuilds because disk is now authoritative for the disconnected tail.
    if !finished && !child_view.scrollback.is_empty() {
        tracing::debug!(
            child_session_id = %child_sid,
            finished,
            is_background,
            "skipping child transcript replay: the view already holds live blocks"
        );
        return ChildReplayOutcome::ViewHoldsLiveBlocks;
    }
    // Reset to the evicted baseline first: the rebuild trusts disk only, never appending onto a stray or unpersisted live block
    let detached_state = if finished {
        let detached_state = detach_child_view_content(parent, child_sid);
        debug_assert!(
            parent
                .subagent_views
                .get(child_sid)
                .is_none_or(|view| view.scrollback.is_empty()),
            "the reset must leave the view empty, \
             or the replay below appends disk history after live blocks"
        );
        detached_state
    } else {
        None
    };
    // A finished rebuild or resumed source may be relocated
    // A running child stays hinted-only, since a copy with the same id under a foreign cwd is not its own
    let fallback = if finished || resumed {
        ReplayLookupFallback::Relocation
    } else {
        ReplayLookupFallback::HintedOnly
    };
    let outcome = replay_child_and_record_outcome(parent, child_sid, fallback);
    restore_or_finalize_after_replay(
        parent,
        child_sid,
        &outcome,
        detached_state,
        finished_elapsed,
    );
    let outcome = match outcome {
        Ok(ReplayEmission::Emitted) => ChildReplayOutcome::Replayed,
        Ok(ReplayEmission::Empty) => ChildReplayOutcome::FoundNothingOnDisk,
        Err(_) => ChildReplayOutcome::ReadFailed,
    };
    // Open goes through this replay. A finished child must not keep TurnRunning,
    // or the overlay title clock climbs from spawn instead of the host duration.
    idle_finished_nested_overlay(parent, child_sid);
    outcome
}

/// The tail of [`ensure_subagent_child_replayed`].
/// Given the replay outcome and the pre-reset detached content, it either restores that content or stamps the finished footer.
/// A read error, or a detached view that was only a footer, is left dropped and `NeedsReplay` so the next open retries.
fn restore_or_finalize_after_replay(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
    outcome: &std::io::Result<ReplayEmission>,
    detached_state: Option<crate::app::agent_view::ReplayRebuiltState>,
    finished_elapsed: Option<std::time::Duration>,
) {
    // A rebuild that emitted nothing keeps the only in-memory copy; a footer-only view is not content, so leave it dropped and NeedsReplay
    let restore = match outcome {
        Ok(ReplayEmission::Emitted) => false,
        Ok(ReplayEmission::Empty) => detached_state
            .as_ref()
            .is_some_and(|t| !scrollback_is_footer_only(&t.scrollback)),
        Err(_) => true,
    };
    let mut restored = false;
    if restore
        && let Some(detached_state) = detached_state
        && let Some(child_view) = parent.subagent_views.get_mut(child_sid)
    {
        child_view.restore_replay_rebuilt_state(detached_state);
        restored = true;
        // Populated restore after an empty read: this is the only copy, exempt from eviction.
        if matches!(outcome, Ok(ReplayEmission::Empty))
            && let Some(info) = parent.subagent_sessions.get_mut(child_sid)
        {
            info.transcript.discovered_memory_only();
        }
    }
    let parent_turn_running =
        parent.session.state.is_turn_running() || parent.session.state.is_cancelling();
    if let Some(child_view) = parent.subagent_views.get_mut(child_sid) {
        match finished_elapsed {
            // No footer on a failed rebuild (retry re-applies it) or restored content (already stamped; appending doubles it)
            Some(elapsed) if outcome.is_ok() && !restored => {
                finalize_finished_child_view(child_view, elapsed)
            }
            Some(_) => {}
            None if !parent_turn_running => {
                // Parent died mid-run with no live turn: sweep stuck running entries so they can't hold needs_animation() open forever
                child_view.scrollback.finish_all_running();
            }
            None => {}
        }
    }
}

fn is_resumed_child(info: &SubagentInfo) -> bool {
    info.attempt.resumed_from.is_some() || info.attempt.context_source.as_deref() == Some("resumed")
}

/// A resumed child's source transcript is copied into its session dir, and the live stream never repeats it.
/// A non-resumed child needs nothing: its `updates.jsonl` only ever holds blocks the live stream already delivered.
/// Idempotent and self-gating: only a resumed child still in `NeedsReplay` with an empty view is filled.
pub(crate) fn replay_resumed_child_before_live_block(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) {
    let Some(info) = parent.subagent_sessions.get(child_sid) else {
        return;
    };
    if !info.transcript.needs_replay() || !is_resumed_child(info) {
        return;
    }
    if !parent
        .subagent_views
        .get(child_sid)
        .is_some_and(|view| view.scrollback.is_empty())
    {
        return;
    }
    let _ = ensure_subagent_child_replayed(parent, child_sid);
}

/// Replay the child's on-disk transcript and record what the read proved on [`SubagentInfo::transcript`] (see [`ChildTranscript::record_replay`]).
fn replay_child_and_record_outcome(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
    fallback: ReplayLookupFallback,
) -> std::io::Result<ReplayEmission> {
    let parent_cwd = parent.session.cwd.clone();
    let child_cwd = parent
        .subagent_sessions
        .get(child_sid)
        .and_then(|info| info.child_cwd.clone());
    let mut outcome = Ok(ReplayEmission::Empty);
    if let Some(child_view) = parent.subagent_views.get_mut(child_sid) {
        outcome = replay_inherited_updates(
            child_view,
            child_sid,
            &parent_cwd,
            child_cwd.as_deref().map(std::path::Path::new),
            fallback,
        );
    }
    if let Some(info) = parent.subagent_sessions.get_mut(child_sid) {
        let lifecycle = if info.is_finished() {
            ChildLifecycle::Finished
        } else {
            ChildLifecycle::Running
        };
        let origin = if is_resumed_child(info) {
            ChildOrigin::Resumed
        } else {
            ChildOrigin::Fresh
        };
        info.transcript.record_replay(&outcome, lifecycle, origin);
    }
    outcome
}

/// Reset a child view to the empty baseline: detach every replay-rebuilt field and drop the media caches.
///
/// Returns the detached state so a rebuild that emitted nothing can restore it losslessly (eviction drops it instead).
#[must_use = "dropping the detached state destroys the only in-memory copy; eviction must drop it explicitly"]
fn detach_child_view_content(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) -> Option<crate::app::agent_view::ReplayRebuiltState> {
    let child_view = parent.subagent_views.get_mut(child_sid)?;
    let detached = child_view.take_replay_rebuilt_state();
    // Drop the byte cache and failed-load markers; keep inline_media_ids so transmitted placements stay valid and re-place from disk
    child_view.inline_media_cache = Default::default();
    child_view.inline_media_load_failed = Default::default();
    Some(detached)
}

/// Whether [`evict_finished_child_view`] dropped the retained view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(crate) enum EvictOutcome {
    /// The retained transcript was dropped; the first open rebuilds from disk.
    Evicted,
    /// A guard applied (open fullscreen, unfinished or background, memory-only, or an unproven disk probe); the caller must finalize in place.
    Retained,
}

/// Returns [`EvictOutcome::Retained`] when a guard applies and the caller must finalize in place.
/// The guards: the child open fullscreen, unfinished or background children, and memory-only transcripts.
/// A view holding content is dropped only once a disk probe proves the persisted transcript would emit.
pub(crate) fn evict_finished_child_view(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) -> EvictOutcome {
    if parent.active_subagent.as_deref() == Some(child_sid) {
        return EvictOutcome::Retained;
    }
    let Some(info) = parent.subagent_sessions.get(child_sid) else {
        return EvictOutcome::Retained;
    };
    if info.is_running()
        || info.attempt.is_background
        || matches!(info.transcript, ChildTranscript::MemoryOnly)
    {
        return EvictOutcome::Retained;
    }
    let Some(child_view) = parent.subagent_views.get(child_sid) else {
        if let Some(info) = parent.subagent_sessions.get_mut(child_sid) {
            info.transcript.evicted();
        }
        return EvictOutcome::Evicted;
    };
    // Purge only after a real drop: re-evicting a bare view frees nothing.
    let had_content =
        !child_view.scrollback.is_empty() || !child_view.inline_media_cache.is_empty();
    if !info.transcript.evictable() && had_content {
        let child_cwd = info.child_cwd.clone();
        // Hinted-only: the probe stays cheap; a relocated copy the hints miss is found by the open-path rebuild
        let hint = ReplayPathHint {
            parent_cwd: Some(&parent.session.cwd),
            child_cwd: child_cwd.as_deref().map(std::path::Path::new),
            fallback: ReplayLookupFallback::HintedOnly,
        };
        // Anything short of proof keeps the only copy as NeedsReplay, so a late flush is still picked up
        if !replay_would_emit(child_sid, &effective_grok_home(), hint).unwrap_or(false) {
            return EvictOutcome::Retained;
        }
    }
    if let Some(info) = parent.subagent_sessions.get_mut(child_sid) {
        info.transcript.evicted();
    }
    drop(detach_child_view_content(parent, child_sid));
    if had_content {
        // Deferred so the purge cost lands between frames, not inside this notification.
        crate::memory_release::request_release_after_draw("subagent-evict");
    }
    EvictOutcome::Evicted
}

/// Finalize a finished child view: end the turn and append the `TurnCompleted` footer.
/// Idempotent on a trailing turn-terminal marker. An earlier marker must not suppress a later footer.
pub(crate) fn finalize_finished_child_view(
    child_view: &mut crate::app::agent_view::AgentView,
    elapsed: std::time::Duration,
) {
    child_view
        .session
        .tracker
        .finish_turn(&mut child_view.scrollback);
    // finish_turn only reaches entries the tracker saw live; entries left running by a from-disk replay would otherwise animate forever
    child_view.scrollback.finish_all_running();
    let already_has_trailing_terminal = child_view.scrollback.last().is_some_and(|e| {
        matches!(
            &e.block,
            crate::scrollback::block::RenderBlock::SessionEvent(seb)
                if matches!(
                    seb.event,
                    crate::scrollback::blocks::SessionEvent::TurnCompleted { .. }
                        | crate::scrollback::blocks::SessionEvent::TurnCancelled { .. }
                        | crate::scrollback::blocks::SessionEvent::TurnFailed { .. }
                        | crate::scrollback::blocks::SessionEvent::TurnBlockedByHook { .. }
                )
        )
    });
    if already_has_trailing_terminal {
        return;
    }
    child_view
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::session_event(
            crate::scrollback::blocks::SessionEvent::TurnCompleted {
                elapsed: Some(elapsed),
            },
        ));
}

/// Reopening a finished nested overlay must idle leftover `TurnRunning`
/// instead of starting a climbing title clock. Does not push a second
/// `TurnCompleted` footer when the child is already idle.
pub(crate) fn idle_finished_nested_overlay(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) {
    let Some(info) = parent.subagent_sessions.get(child_sid) else {
        return;
    };
    if !info.is_finished() {
        return;
    }
    let elapsed = info
        .attempt
        .duration_ms
        .map(std::time::Duration::from_millis)
        .unwrap_or_else(|| info.display_elapsed());
    let Some(child_view) = parent.subagent_views.get_mut(child_sid) else {
        return;
    };
    if !child_view.session.state.is_busy() && child_view.session.tracker.activity().is_none() {
        return;
    }
    child_view.session.state = crate::app::agent::AgentState::Idle;
    finalize_finished_child_view(child_view, elapsed);
    child_view.mark_turn_finished(crate::app::cancel_latency::TurnEnd::Completed);
}

/// Nested child views never receive `PromptResponse`. ACP turn-end on the
/// child session must idle overlay chrome so last-assistant `Responding`
/// cannot keep a climbing clock and `[pause] [stop]`.
/// An active row keeps a live clock. A turn that ends before `SubagentFinished`
/// freezes `duration_ms` so a later overlay does not climb from spawn.
pub(crate) fn finish_nested_child_session_turn(
    parent: &mut crate::app::agent_view::AgentView,
    child_sid: &str,
) -> bool {
    let Some(child_view) = parent.subagent_views.get_mut(child_sid) else {
        return false;
    };
    let live =
        child_view.session.state.is_busy() || child_view.session.tracker.activity().is_some();
    if !live {
        return false;
    }
    child_view.session.finish_turn(&mut child_view.scrollback);
    child_view.scrollback.finish_all_running();
    child_view.mark_turn_finished(crate::app::cancel_latency::TurnEnd::Completed);
    if let Some(info) = parent.subagent_sessions.get_mut(child_sid)
        && !info.is_finished()
    {
        info.attempt.activity_label = None;
        if info.attempt.duration_ms.is_none() {
            info.attempt.duration_ms = Some(info.elapsed().as_millis() as u64);
        }
    }
    true
}

fn join_meta_parts(parts: &[Option<&str>]) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().flatten().collect();
    if non_empty.is_empty() {
        String::new()
    } else {
        non_empty.join(" \u{00b7} ")
    }
}

/// Collapse `(persona, role)` to one label when both name the same title.
/// Whitespace-only input counts as absent; the compare is ASCII (registry slugs).
fn dedup_persona_role<'a, 'b>(
    persona: Option<&'a str>,
    role: Option<&'b str>,
) -> (Option<&'a str>, Option<&'b str>) {
    let persona = persona.filter(|s| !s.trim().is_empty());
    let role = role.filter(|s| !s.trim().is_empty());
    match (persona, role) {
        (Some(p), Some(r)) if p.trim().eq_ignore_ascii_case(r.trim()) => (Some(p), None),
        _ => (persona, role),
    }
}

pub(crate) fn format_context_badge(info: &SubagentInfo) -> &str {
    match info.attempt.context_source.as_deref() {
        Some("resumed") => "resumed",
        Some("forked") => "forked",
        _ => "",
    }
}

/// Returns `(Some(tag), rest_after_close_bracket)` when the description begins with `[<non-empty>]`, else `(None, description)` unchanged.
pub(crate) fn parse_tag_prefix(description: &str) -> (Option<&str>, &str) {
    if let Some(rest) = description.strip_prefix('[')
        && let Some(close) = rest.find(']')
    {
        let Some(tag) = rest.get(..close) else {
            return (None, description);
        };
        let tag = tag.trim();
        if !tag.is_empty() {
            let after = rest.get(close + 1..).map_or("", |s| s.trim_start());
            return (Some(tag), after);
        }
    }
    (None, description)
}

/// `format_subagent_label`'s label, then the description in curly quotes when there is one, as the `Subagent`
/// scrollback row quotes it. Clamped by `clamp_activity_subject` (first line, 40 chars) rather than by width:
/// the label is fixed at spawn for rows built later, which have no width to truncate against.
pub(crate) fn subagent_display_label(info: &SubagentInfo) -> String {
    let (label, description) = format_subagent_label(info);
    if description.trim().is_empty() {
        label
    } else {
        format!(
            "{label} \u{201c}{}\u{201d}",
            crate::acp::tracker::clamp_activity_subject(&description)
        )
    }
}

/// Single consolidated label and display description for a subagent row.
/// The description always has the `[tag]` prefix stripped, used as the label or not, so callers never render bracket noise inline.
pub(crate) fn format_subagent_label(info: &SubagentInfo) -> (String, String) {
    let (tag, clean_desc) = parse_tag_prefix(&info.description);

    let raw_label = if let Some(p) = info
        .attempt
        .persona
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        p.to_string()
    } else if let Some(r) = info
        .attempt
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        r.to_string()
    } else if let Some(tag) = tag {
        tag.to_string()
    } else {
        "subagent".to_string()
    };

    // Iterating handles uppercase mappings that span several codepoints (`ß` becomes `SS`)
    let mut chars = raw_label.chars();
    let label = match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => raw_label,
    };

    (label, clean_desc.to_string())
}

/// Operator-facing dock kind, tasks type_label, and overlay title.
/// Layer (`L2` / `L3`) plus persona, role, or tag. Never a session id.
/// Generic fallback kind `"Subagent"` is omitted; the layer stands alone.
pub(crate) fn format_subagent_hierarchy_label(info: &SubagentInfo) -> (String, String) {
    let (kind, desc) = format_subagent_label(info);
    let layer = xai_grok_shell::session_bus::descendant_layer(info.attempt.depth);
    if kind.eq_ignore_ascii_case("Subagent") {
        (layer.to_string(), desc)
    } else {
        (format!("{layer} {kind}"), desc)
    }
}

/// Subagents list description using the full registry. The current label has
/// no compact-count suffix, so the registry does not change the pair.
pub(crate) fn format_subagent_label_among(
    info: &SubagentInfo,
    _all: &[&SubagentInfo],
) -> (String, String) {
    format_subagent_label(info)
}

/// Whitespace-collapsed prompt compare. The echoed task may wrap differently
/// from the `meta.json` text.
pub(crate) fn subagent_prompt_text_eq(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Running, non-workflow L2 rows for the L1 Subagents list.
///
/// L3 specialists stay in the registry so each L2 can report a count, but they
/// do not get their own L1 list rows. Two live L2s with the same trimmed
/// description collapse to the earliest row. Finished children are not listed.
/// An active row is in this list and shows a live clock. A finished row is not.
pub(crate) fn live_subagent_list<'a, I>(infos: I) -> Vec<&'a SubagentInfo>
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    let all: Vec<_> = infos.into_iter().collect();
    let child_ids: std::collections::HashSet<&str> = all
        .iter()
        .map(|info| info.child_session_id.as_ref())
        .collect();
    let mut live: Vec<_> = all
        .into_iter()
        .filter(|info| info.is_running() && info.attempt.workflow_run_id.is_none())
        .filter(|info| is_l2_list_row(info, &child_ids))
        .collect();
    live.sort_by_key(|info| info.attempt.started_at);
    dedupe_live_by_description(live)
}

fn dedupe_live_by_description<'a>(live: Vec<&'a SubagentInfo>) -> Vec<&'a SubagentInfo> {
    let mut seen = std::collections::HashSet::<&str>::new();
    let mut out = Vec::new();
    for info in live {
        let key = info.description.trim();
        if key.is_empty() {
            out.push(info);
            continue;
        }
        if seen.insert(key) {
            out.push(info);
        }
    }
    out
}

/// L2 for the main-thread list: spawned by the main session, not by another
/// subagent in this registry, and not depth 2 or deeper.
pub(crate) fn is_l2_list_row(
    info: &SubagentInfo,
    child_ids: &std::collections::HashSet<&str>,
) -> bool {
    if info.attempt.depth.is_some_and(|d| d >= 2) {
        return false;
    }
    !matches!(
        info.attempt.parent_session_id.as_deref(),
        Some(parent) if child_ids.contains(parent)
    )
}

/// True when this overlay child is an L2 coordinator the operator may ask.
///
/// Missing registry rows stay observational. Depth 2 or a parent that is
/// itself a listed child is an L3 specialist and stays unbothered.
pub(crate) fn overlay_child_is_l2_coordinator(
    sessions: &std::collections::HashMap<String, SubagentInfo>,
    child_sid: &str,
) -> bool {
    let Some(info) = sessions.get(child_sid) else {
        return false;
    };
    if info.attempt.depth.is_some_and(|d| d >= 2) {
        return false;
    }
    let child_ids: std::collections::HashSet<&str> = sessions
        .values()
        .map(|row| row.child_session_id.as_ref())
        .collect();
    is_l2_list_row(info, &child_ids)
}

/// Live L2 child session id when this registry has exactly one running L2.
pub(crate) fn unique_live_l2_session_id<'a, I>(infos: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    let all: Vec<&'a SubagentInfo> = infos.into_iter().collect();
    let child_ids: std::collections::HashSet<&str> = all
        .iter()
        .map(|info| info.child_session_id.as_ref())
        .collect();
    let mut live = all.into_iter().filter(|info| {
        info.is_running()
            && info.attempt.workflow_run_id.is_none()
            && is_l2_list_row(info, &child_ids)
    });
    let first = live.next()?;
    if live.next().is_some() {
        return None;
    }
    Some(first.child_session_id.as_ref())
}

/// Depth and stored parent for a spawn notification.
///
/// A parent already in this registry is nested: that row's depth plus one.
/// An open L2 overlay whose wire parent is L1 still stores L3 depth and
/// that L2 as parent. Overlay closed, wire parent not in the registry:
/// a unique L1-parented child stays an L2 so its lifecycle event lands on
/// L1 scrollback. Already-depth-2 rows still adopt the unique live L2 via
/// [`adopt_l1_named_l3_parent`].
pub(crate) fn spawn_depth_and_parent(
    sessions: &HashMap<String, SubagentInfo>,
    wire_parent: &str,
    overlay_l2: Option<&str>,
) -> (Option<u32>, String) {
    if let Some(parent) = sessions.get(wire_parent) {
        return (
            Some(parent.attempt.depth.unwrap_or(1).saturating_add(1)),
            wire_parent.to_string(),
        );
    }
    if let Some(l2_sid) = overlay_l2 {
        let nested = sessions
            .get(l2_sid)
            .and_then(|parent| parent.attempt.depth)
            .unwrap_or(1)
            .saturating_add(1);
        return (Some(nested), l2_sid.to_string());
    }
    (Some(1), wire_parent.to_string())
}

/// Rewrite an L3 whose wire parent is L1 onto the unique live L2.
///
/// Depth 2 stays. Parent becomes that L2. Missing unique L2 leaves the
/// row unchanged.
pub(crate) fn adopt_l1_named_l3_parent(
    info: &mut SubagentInfo,
    sessions: &HashMap<String, SubagentInfo>,
) {
    if !info.attempt.depth.is_some_and(|d| d >= 2) {
        return;
    }
    let parent = info.attempt.parent_session_id.as_deref();
    if parent.is_some_and(|p| {
        sessions
            .values()
            .any(|row| row.child_session_id.as_ref() == p)
    }) {
        return;
    }
    let Some(l2_sid) = unique_live_l2_session_id(sessions.values()) else {
        return;
    };
    info.attempt.parent_session_id = Some(Arc::from(l2_sid));
}

/// True when this running specialist lists under `l2_child_session_id`.
///
/// Direct parent match, or depth 2+ with a parent that is not a listed
/// child (wire parent L1) and this L2 is the unique live coordinator.
pub(crate) fn l3_belongs_under_l2<'a, I>(
    info: &SubagentInfo,
    l2_child_session_id: &str,
    infos: I,
) -> bool
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    if !info.is_running() || info.attempt.workflow_run_id.is_some() {
        return false;
    }
    if info.attempt.parent_session_id.as_deref() == Some(l2_child_session_id) {
        return true;
    }
    if !info.attempt.depth.is_some_and(|d| d >= 2) {
        return false;
    }
    let all: Vec<&'a SubagentInfo> = infos.into_iter().collect();
    let child_ids: std::collections::HashSet<&str> = all
        .iter()
        .map(|row| row.child_session_id.as_ref())
        .collect();
    let parent_is_listed = info
        .attempt
        .parent_session_id
        .as_deref()
        .is_some_and(|p| child_ids.contains(p));
    !parent_is_listed && unique_live_l2_session_id(all) == Some(l2_child_session_id)
}

/// Live L3 rows whose parent is this L2.
///
/// Running, non-workflow specialists spawned by `l2_child_session_id`.
/// An L3 whose parent_session_id is L1 but depth is L3 still lists under
/// the unique live L2. Overlay mirror, overlay wait count, and the L2
/// tasks list use this so L2-A never lists L2-B's specialists.
pub(crate) fn l3_rows_for_l2<'a, I>(infos: I, l2_child_session_id: &str) -> Vec<&'a SubagentInfo>
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    let all: Vec<&'a SubagentInfo> = infos.into_iter().collect();
    all.iter()
        .copied()
        .filter(|info| l3_belongs_under_l2(info, l2_child_session_id, all.iter().copied()))
        .collect()
}

/// How many live L3 specialists an L2 is using.
///
/// Counts running, non-workflow rows whose parent session is this L2.
pub(crate) fn live_l3_count<'a, I>(infos: I, l2_child_session_id: &str) -> usize
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    l3_rows_for_l2(infos, l2_child_session_id).len()
}

/// L2 row suffix: how many L3 specialists that coordinator is using.
pub(crate) fn format_live_l3_count(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 specialist".to_string()),
        n => Some(format!("{n} specialists")),
    }
}

/// Present plus past for one nested session. Each unit once.
///
/// `None` before the first usage tick and before any compact.
pub(crate) fn nested_session_present_plus_past(info: &SubagentInfo) -> Option<u64> {
    match (info.attempt.tokens_used, info.attempt.tokens_past) {
        (None, 0) => None,
        (present, past) => Some(present.unwrap_or(0).saturating_add(past)),
    }
}

/// L2 Subagents list row: that L2's present plus past plus every specialist
/// it spawned, each unit once.
///
/// Does not add a specialist that is already stored in the L2 window (L2
/// `tokens_used` / `tokens_past` stay this L2 only; specialists are extra
/// rows). Finished specialists still count: every specialist it spawned.
pub(crate) fn l2_present_plus_past_atomic_total<'a, I>(l2: &SubagentInfo, infos: I) -> Option<u64>
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    let own = nested_session_present_plus_past(l2);
    let mut specialist_total = 0u64;
    let mut any_specialist = false;
    for info in infos {
        if info.attempt.workflow_run_id.is_some() {
            continue;
        }
        if info.attempt.parent_session_id.as_deref() != Some(l2.child_session_id.as_ref()) {
            continue;
        }
        if let Some(usage) = nested_session_present_plus_past(info) {
            specialist_total = specialist_total.saturating_add(usage);
            any_specialist = true;
        }
    }
    match (own, any_specialist) {
        (None, false) => None,
        (own, _) => Some(own.unwrap_or(0).saturating_add(specialist_total)),
    }
}

/// Compact count for a Subagents list row.
///
/// L2: present plus past including specialists. L3: that specialist only.
pub(crate) fn subagent_list_row_usage(info: &SubagentInfo, all: &[&SubagentInfo]) -> Option<u64> {
    let child_ids: std::collections::HashSet<&str> = all
        .iter()
        .map(|row| row.child_session_id.as_ref())
        .collect();
    if is_l2_list_row(info, &child_ids) {
        l2_present_plus_past_atomic_total(info, all.iter().copied())
    } else {
        nested_session_present_plus_past(info)
    }
}

/// Sum each live nested session window once.
///
/// L1, L2, and L3 are separate sampling windows. One unit belongs to one
/// window. This total adds every live non-workflow nested session once. It
/// does not add an L3 both inside an L2 Subagents list figure and again here.
/// Do not feed this sum into the parent `239K / 500K` L1 context chip.
pub(crate) fn sum_live_nested_session_windows<'a, I>(infos: I) -> u64
where
    I: IntoIterator<Item = &'a SubagentInfo>,
{
    infos
        .into_iter()
        .filter(|info| info.is_running() && info.attempt.workflow_run_id.is_none())
        .filter_map(nested_session_present_plus_past)
        .fold(0u64, u64::saturating_add)
}

pub(crate) fn format_subagent_meta(
    persona: Option<&str>,
    role: Option<&str>,
    model: Option<&str>,
) -> String {
    let (persona, role) = dedup_persona_role(persona, role);
    let bare = join_meta_parts(&[persona, role, model]);
    if bare.is_empty() {
        bare
    } else {
        format!(" ({bare})")
    }
}

/// Concise display label for the subagent scrollback block and the fullscreen title bar.
/// Callers handle the `None` activity separately.
pub(crate) fn format_activity_label(activity: &crate::acp::tracker::TurnActivity) -> String {
    use crate::acp::tracker::TurnActivity;
    match activity {
        TurnActivity::Thinking => "Thinking".to_string(),
        TurnActivity::Responding => "Responding".to_string(),
        TurnActivity::ToolRunning { title, description } => {
            if let Some(desc) = description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                crate::acp::tracker::format_waiting_for_subject(desc)
            } else if title.is_empty() {
                "Running tool".to_string()
            } else {
                let first_line = title.lines().next().unwrap_or(title);
                let max_len = crate::acp::tracker::MAX_ACTIVITY_SUBJECT_CHARS;
                // Byte length is the char count for ASCII, so this skips the char walk for the common title
                if first_line.len() <= max_len {
                    format!("Running: {first_line}")
                } else {
                    let char_count = first_line.chars().count();
                    if char_count <= max_len {
                        format!("Running: {first_line}")
                    } else {
                        let truncated: String = first_line.chars().take(max_len).collect();
                        format!("Running: {truncated}\u{2026}")
                    }
                }
            }
        }
        TurnActivity::AutoCompacting => "Compacting".to_string(),
        TurnActivity::Retrying {
            attempt,
            max_retries,
            ..
        } => crate::app::error_display::retry_clause(
            *attempt,
            *max_retries,
            crate::app::error_display::RetryLabelStyle::Compact,
        ),
        TurnActivity::WritingToolCall(writing) => writing.label(),
        TurnActivity::Waiting(reason) => reason.label(),
    }
}

#[cfg(test)]
#[path = "subagent_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "subagent_format_tests.rs"]
mod format_tests;

#[cfg(test)]
#[path = "subagent_hierarchy_tests.rs"]
mod subagent_hierarchy_tests;
