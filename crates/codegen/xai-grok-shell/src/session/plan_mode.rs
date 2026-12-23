//! Plan mode state machine and prompt text generation.
//!
//! This module contains the [`PlanModeTracker`] struct that manages the full plan mode lifecycle for a session.
//! It is designed to be testable in isolation: pure state machine logic, with no references to `SessionActor`, conversation history, or async I/O.
//!
//! The `SessionActor` owns one `PlanModeTracker` (behind a `Mutex`).
//! It calls the tracker's methods at the appropriate points (`handle_session_mode`, `handle_prompt`, `handle_completion`, `run_compact`).
use std::path::{Path, PathBuf};
/// Lives alongside `session_yolo_mode` and `active_agent_type`: it is session-scoped mutable state, not part of AgentDefinition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlanModeState {
    /// Normal operating mode. No plan mode constraints.
    Inactive,
    /// Client toggled plan mode ON, but no prompt has been sent yet.
    /// The model does not know about plan mode yet.
    /// Transitions: -> Active (first user prompt triggers injection) -> Inactive (client toggles off before any prompt).
    Pending,
    /// Plan mode is active. The model has received plan mode instructions
    /// (either via system-reminder injection or via EnterPlanMode tool result).
    /// Write tools are blocked except the session plan file and every non-Rust
    /// file under a home `.agents/plans/` directory or a home `.agents/reports/`
    /// directory outside the workspace. Those two homes stay writable even when
    /// plan.md does not name the path. Replacing plan.md does not revoke that
    /// exemption. A path inside the workspace stays refused. Rust source stays
    /// refused.
    ///
    /// Transitions:
    ///   -> Inactive    (ExitPlanMode approved, or user toggles off when idle)
    ///   -> ExitPending (user toggles off while a turn is in-flight)
    Active,
    /// Client toggled plan mode OFF while Active and a model turn is in-flight.
    /// We need to wait for the current turn to finish (or cancel it), then cleanly exit.
    /// Transitions: -> Inactive (after turn completes, exit attachment injected).
    ExitPending,
}
pub struct PlanModeTracker {
    state: PlanModeState,
    /// Used for reentry detection: if true and we enter Active again, inject the reentry reminder instead of the standard one.
    was_previously_active: bool,
    /// An even count means the full reminder, an odd count the sparse one. Reset on compaction.
    reminder_count: u32,
    /// Flag: inject a plan_mode_exit reminder on the next turn.
    /// Set only when the model has no in-context exit signal: user-initiated exits (toggle) and exits queued via [`Self::queue_exit_reminder`].
    pending_exit_reminder: bool,
    /// `exit_plan_mode` approval UI is outstanding (client has not answered).
    /// Persisted so resume can restore approval chrome.
    awaiting_plan_approval: bool,
    /// Approve / Quit already decided this plan. Leftover plan.md must not re-present Plan ready.
    plan_decision_resolved: bool,
    /// Rendered activation reminder buffered by a mid-turn toggle ([`Self::activate_mid_turn`]).
    /// While set, the model has NOT seen plan mode yet.
    /// A toggle-off withdraws it and rolls the activation back instead of deferring an exit the model never knew about.
    pending_activation: Option<PendingActivation>,
    /// Session plan file. An existing `plan.md` stays, because the open
    /// approval panel still reads it. A session directory with no `plan.md`
    /// gets `plan-<ulid>.md` so a new plan does not replace an older one.
    plan_file_path: PathBuf,
    /// Workspace root for the plan-mode write gate. A path inside this root
    /// is refused except the session plan file. `None` does not treat a path
    /// as inside the workspace.
    workspace_root: Option<PathBuf>,
}
/// `plan.md` when that file is already in `session_dir`, or when the
/// directory is not on disk yet. Otherwise `plan-<ulid>.md` from the existing
/// `ulid::mint` helper, which does not replace an older plan and is not the
/// fixed name `secondary-plan.md`.
fn plan_file_path_for(session_dir: &Path) -> PathBuf {
    let legacy = session_dir.join("plan.md");
    if legacy.is_file() || !session_dir.is_dir() {
        return legacy;
    }
    let mut path = session_dir.join(format!("plan-{}.md", xai_grok_tools::util::ulid::mint()));
    if path.exists() {
        path = session_dir.join(format!("plan-{}.md", xai_grok_tools::util::ulid::mint()));
    }
    path
}

/// Named snapshot path when that file exists, else [`plan_file_path_for`].
fn restore_plan_file_path(session_dir: &Path, plan_file: Option<&str>) -> PathBuf {
    if let Some(name) = plan_file {
        if crate::session::plan_file::is_session_plan_basename(name) {
            let path = session_dir.join(name);
            if path.is_file() {
                return path;
            }
        }
    }
    plan_file_path_for(session_dir)
}

/// A buffered mid-turn activation reminder plus the state needed to roll the activation back if it is withdrawn before delivery.
struct PendingActivation {
    /// Pre-wrapped `<system-reminder>` text, ready to push verbatim.
    text: String,
    /// `was_previously_active` before this activation, restored on withdrawal so a rolled-back activation doesn't fake a reentry.
    prior_was_previously_active: bool,
}
/// Persisted to `plan_mode.json` in the session directory and restored on session reload/resume so plan mode survives process restarts.
/// Optional `plan_file` is the basename of the session plan file (`plan.md` or
/// `plan-<ulid>.md`). `from_snapshot` uses that path when the file exists,
/// otherwise `plan_file_path_for`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlanModeSnapshot {
    pub state: PlanModeState,
    pub was_previously_active: bool,
    pub reminder_count: u32,
    pub pending_exit_reminder: bool,
    /// Client was shown `exit_plan_mode` approval but has not answered yet.
    /// Survives process restart so the pager can restore approval chrome without treating every Active session that has a plan.md as pending.
    #[serde(default)]
    pub awaiting_plan_approval: bool,
    /// Approve / Quit already decided this plan. Survives rebuild so leftover
    /// plan.md does not re-present Plan ready.
    #[serde(default)]
    pub plan_decision_resolved: bool,
    /// Basename of the session plan file. Missing on legacy snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_file: Option<String>,
}
impl PlanModeTracker {
    /// Create a new tracker. `session_dir` is the session's storage
    /// directory (e.g., `~/.grok/sessions/<encoded-cwd>/<session-id>/`).
    pub fn new(session_dir: PathBuf) -> Self {
        Self {
            state: PlanModeState::Inactive,
            was_previously_active: false,
            reminder_count: 0,
            pending_exit_reminder: false,
            awaiting_plan_approval: false,
            plan_decision_resolved: false,
            pending_activation: None,
            plan_file_path: plan_file_path_for(&session_dir),
            workspace_root: None,
        }
    }
    /// `session_dir` is used to recompute `plan_file_path`.
    /// Transient states depend on in-flight client/turn interactions that don't survive a restart, so they are collapsed:
    /// `Pending` becomes `Inactive`, and `ExitPending` becomes `Inactive` with the exit reminder set.
    pub(crate) fn from_snapshot(session_dir: PathBuf, mut snapshot: PlanModeSnapshot) -> Self {
        match snapshot.state {
            PlanModeState::Pending => {
                snapshot.state = PlanModeState::Inactive;
            }
            PlanModeState::ExitPending => {
                snapshot.state = PlanModeState::Inactive;
                snapshot.pending_exit_reminder = true;
            }
            _ => {}
        }
        Self {
            state: snapshot.state,
            was_previously_active: snapshot.was_previously_active,
            reminder_count: snapshot.reminder_count,
            pending_exit_reminder: snapshot.pending_exit_reminder,
            awaiting_plan_approval: snapshot.awaiting_plan_approval,
            plan_decision_resolved: snapshot.plan_decision_resolved,
            pending_activation: None,
            plan_file_path: restore_plan_file_path(&session_dir, snapshot.plan_file.as_deref()),
            workspace_root: None,
        }
    }
    /// Workspace root the write gate uses. A home `.agents/plans/` or
    /// `.agents/reports/` path outside this root may be written even when
    /// plan.md does not name it. A path inside this root stays refused
    /// except the session plan file.
    pub(crate) fn set_workspace_root(&mut self, workspace_root: PathBuf) {
        self.workspace_root = Some(workspace_root);
    }
    /// Mark that the client is waiting on plan approval (`exit_plan_mode` parked).
    pub(crate) fn set_awaiting_plan_approval(&mut self, awaiting: bool) {
        self.awaiting_plan_approval = awaiting;
        if awaiting {
            self.plan_decision_resolved = false;
        }
    }
    /// Whether approval is outstanding (also true after resume from snapshot).
    pub(crate) fn is_awaiting_plan_approval(&self) -> bool {
        self.awaiting_plan_approval
    }
    /// Approve or Quit already decided this plan.
    pub(crate) fn is_plan_decision_resolved(&self) -> bool {
        self.plan_decision_resolved
    }
    pub fn snapshot(&self) -> PlanModeSnapshot {
        PlanModeSnapshot {
            state: self.state,
            was_previously_active: self.was_previously_active,
            awaiting_plan_approval: self.awaiting_plan_approval,
            plan_decision_resolved: self.plan_decision_resolved,
            reminder_count: self.reminder_count,
            pending_exit_reminder: self.pending_exit_reminder,
            plan_file: self
                .plan_file_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned),
        }
    }
    pub fn state(&self) -> PlanModeState {
        self.state
    }
    pub fn is_active(&self) -> bool {
        self.state == PlanModeState::Active
    }
    /// Writing (`Active`) or presenting (`awaiting_plan_approval`). Nested
    /// explore and implement jobs must not start in this window.
    pub(crate) fn is_writing_or_presenting(&self) -> bool {
        self.is_active() || self.awaiting_plan_approval
    }
    /// The prompt-mode mirrors follow the tracker, never the other way round.
    /// A restored tracker is the only thing that knows a resumed session is still planning.
    /// Seeding a mirror `Agent` under a restored `Active` makes the first prompt resolve `Agent` and reconcile the plan mode away.
    pub(crate) fn session_prompt_mode(&self) -> PromptMode {
        if self.is_active() {
            PromptMode::Plan
        } else {
            PromptMode::Agent
        }
    }
    pub fn plan_file_path(&self) -> &Path {
        &self.plan_file_path
    }
    /// Returns `true` when plan mode is active and this edit may proceed
    /// without a permission prompt. The session plan file stays writable.
    /// A non-Rust write under the home reports directory
    /// (`/home/hunter/.agents/reports/` or `~/.agents/reports/`) proceeds
    /// even when plan.md does not name that path. The home plans directory
    /// stays writable the same way. Replacing plan.md does not revoke either
    /// directory. A living document the plan names under `.agents/reports/`
    /// or `.agents/plans/` outside the workspace may still be written. A path
    /// inside the workspace stays refused, except the session plan file. A
    /// Rust source edit stays refused.
    pub(crate) fn should_auto_approve_edit(&self, edit_path: &Path) -> bool {
        if !self.is_active() {
            return false;
        }
        if extension_is_rs(edit_path) {
            return false;
        }
        if is_plan_file_write(edit_path, &self.plan_file_path) {
            return true;
        }
        if path_is_inside_workspace(edit_path, self.workspace_root.as_deref()) {
            return false;
        }
        if is_home_agents_plans_or_reports(edit_path) {
            return true;
        }
        living_report_the_plan_names(edit_path, &self.plan_file_path)
    }
    /// Whether the next reminder should be the full variant.
    pub(crate) fn should_use_full_reminder(&self) -> bool {
        self.reminder_count.is_multiple_of(2)
    }
    pub(crate) fn has_pending_exit_reminder(&self) -> bool {
        self.pending_exit_reminder
    }
    pub(crate) fn is_reentry(&self) -> bool {
        self.was_previously_active && self.state == PlanModeState::Pending
    }
    /// Client toggled plan mode ON.
    /// Returns true if state actually changed.
    /// Handles re-entry from `ExitPending` by cancelling the deferred exit and returning directly to `Active` (the model already has plan mode context).
    pub(crate) fn enter_pending(&mut self) -> bool {
        match self.state {
            PlanModeState::Inactive => {
                self.state = PlanModeState::Pending;
                self.pending_exit_reminder = false;
                true
            }
            PlanModeState::ExitPending => {
                self.state = PlanModeState::Active;
                self.pending_exit_reminder = false;
                true
            }
            _ => false,
        }
    }
    /// First user prompt while Pending: activate plan mode.
    /// Returns true if state actually changed.
    pub fn activate(&mut self) -> bool {
        if self.state != PlanModeState::Pending {
            return false;
        }
        self.state = PlanModeState::Active;
        self.was_previously_active = true;
        self.reminder_count = 0;
        true
    }
    /// Mid-turn toggle: activate immediately and buffer the pre-rendered activation reminder.
    /// Only valid from `Pending` (a re-entry from `ExitPending` needs no reminder).
    /// The reminder is recorded (alternation counter) at delivery ([`Self::take_pending_activation`]), not here.
    pub(crate) fn activate_mid_turn(&mut self, rendered_reminder: String) -> bool {
        if self.state != PlanModeState::Pending {
            return false;
        }
        let prior_was_previously_active = self.was_previously_active;
        self.state = PlanModeState::Active;
        self.was_previously_active = true;
        self.reminder_count = 0;
        self.pending_activation = Some(PendingActivation {
            text: rendered_reminder,
            prior_was_previously_active,
        });
        true
    }
    /// Take the buffered mid-turn activation reminder for delivery.
    /// The caller pushes it into the conversation and then calls [`Self::record_reminder_injected`].
    pub(crate) fn take_pending_activation(&mut self) -> Option<String> {
        self.pending_activation.take().map(|p| p.text)
    }
    pub fn has_pending_activation(&self) -> bool {
        self.pending_activation.is_some()
    }
    /// Agent called EnterPlanMode tool: go directly to Active.
    /// Returns true if state actually changed.
    pub(crate) fn activate_from_tool(&mut self) -> bool {
        if self.state != PlanModeState::Inactive {
            return false;
        }
        self.state = PlanModeState::Active;
        self.was_previously_active = true;
        self.reminder_count = 0;
        self.pending_exit_reminder = false;
        true
    }
    /// Does NOT set `pending_exit_reminder`: callers must ensure the model gets an in-context exit signal.
    /// Either push a tool result that states the exit, or explicitly call [`Self::queue_exit_reminder`] when the result text carries no such signal.
    /// A reminder queued here would only drain at the next turn start, arriving a turn late and stale.
    pub(crate) fn deactivate_approved(&mut self) -> bool {
        if self.state != PlanModeState::Active {
            return false;
        }
        self.state = PlanModeState::Inactive;
        self.reminder_count = 0;
        self.awaiting_plan_approval = false;
        self.plan_decision_resolved = true;
        self.pending_activation = None;
        true
    }
    /// Client toggled plan mode OFF.
    /// `turn_in_flight`: whether a model turn is currently running.
    pub(crate) fn user_exit(&mut self, turn_in_flight: bool) {
        self.awaiting_plan_approval = false;
        self.plan_decision_resolved = true;
        if let Some(pending) = self.pending_activation.take()
            && self.state == PlanModeState::Active
        {
            self.state = PlanModeState::Inactive;
            self.was_previously_active = pending.prior_was_previously_active;
            return;
        }
        match self.state {
            PlanModeState::Pending => {
                self.state = PlanModeState::Inactive;
            }
            PlanModeState::Active => {
                if turn_in_flight {
                    self.state = PlanModeState::ExitPending;
                } else {
                    self.state = PlanModeState::Inactive;
                    self.pending_exit_reminder = true;
                }
            }
            _ => {}
        }
    }
    /// Current turn completed while in ExitPending.
    pub(crate) fn complete_deferred_exit(&mut self) {
        if self.state != PlanModeState::ExitPending {
            return;
        }
        self.state = PlanModeState::Inactive;
        self.pending_exit_reminder = true;
    }
    /// Queue the one-shot exit reminder for the next turn.
    /// For exit paths whose tool result carries no exit signal (the compat harness).
    /// Policy and rationale live on the bridge's `queue_exit_reminder_on_approved_exit` flag.
    pub(crate) fn queue_exit_reminder(&mut self) {
        self.pending_exit_reminder = true;
    }
    /// Called after injecting a per-turn reminder.
    pub(crate) fn record_reminder_injected(&mut self) {
        self.reminder_count += 1;
    }
    /// Called after injecting the exit reminder.
    pub(crate) fn clear_pending_exit_reminder(&mut self) {
        self.pending_exit_reminder = false;
    }
    /// Called after compaction. Resets reminder counter so next injection is the full variant.
    pub(crate) fn reset_after_compaction(&mut self) {
        if self.state == PlanModeState::Active {
            self.reminder_count = 0;
            self.pending_activation = None;
        }
    }
}
/// Operator contract injected into plan-mode prompt instructions.
/// Nested explore and implement jobs start after Approve, not while writing or presenting.
macro_rules! plan_mode_no_nested_spawn_until_approve {
    () => {
        "While `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve."
    };
}
pub(crate) const PLAN_MODE_NO_NESTED_SPAWN_UNTIL_APPROVE: &str =
    plan_mode_no_nested_spawn_until_approve!();
/// Crate-local dual-pin of project AGENTS.md heading
/// "Nested explore and implement start after Approve".
/// Crane's cargo source filter drops repo-root AGENTS.md; this ships under `/crates/`.
pub(crate) const PLAN_MODE_AGENTS_MD_PIN: &str = concat!(
    "### Nested explore and implement start after Approve\n\n",
    plan_mode_no_nested_spawn_until_approve!(),
    "\n",
);
/// Returns a MiniJinja template string with `${{ tools.by_kind.X }}` and `${{ plan_path }}` / `${{ plan_has_content }}` placeholders.
/// The caller must render it via `TemplateRenderer::render_with_extra()` passing.
/// ```json { "plan_path": "/path/to/plan.md", "plan_has_content": true } ```.
pub(crate) fn plan_mode_reminder_full_template() -> &'static str {
    concat!(
        "\
Plan mode is active. Do not make any edits or writes to the system.

The first section of the plan is Read this first. List every open question there as a plain bullet. A question that appears only under a later heading is incomplete.

## Plan File:
${%- if plan_has_content %}
A plan file exists at ${{ plan_path }}. \
You can read it and make edits using the ${{ tools.by_kind.edit }} tool.
${%- else %}
No plan written yet. Write your plan to ${{ plan_path }} \
using the ${{ tools.by_kind.edit }} tool.
${%- endif %}

You should build your plan by writing to or editing this file. \
plan.md stays the main plan file. Every file under the home .agents/plans/ directory and every file under the home .agents/reports/ directory may be written while plan mode is active, even when this plan does not name that path. Replacing plan.md does not revoke that exemption. A path inside the workspace stays refused. Do not edit Rust source.

Put open questions as plain bullets in the plan file or freeform chat. \
Do not use ${{ tools.by_kind.ask_user }} multi-choice questionnaires for plan \
clarifications. When the plan is ready, end your turn with ${{ tools.by_kind.exit_plan }} \
to present it for approval.

When the work has more than one contract and those contracts do not share a file, the plan starts them together. Do not number them so one waits until the previous one finishes. Do not write that a product fix runs after a failing check. A check is the one builder job. The writers do not wait for it. The green check runs once, after those writers have landed.

",
        plan_mode_no_nested_spawn_until_approve!(),
        " Write plan.md from Operator evidence, present, and wait for Approve. One already-named command, one already-named file read, the asked-for report, and one already-named one-line edit stay allowed."
    )
}
/// Static string for alternating turns (when `reminder_count` is odd) to save tokens.
/// No MiniJinja placeholders: plan path and tool names are only in the full reminder.
pub(crate) fn plan_mode_reminder_sparse_template() -> &'static str {
    concat!(
        "\
Plan mode is still active.

The first section of the plan is Read this first. List every open question there as a plain bullet. A question that appears only under a later heading is incomplete.

Do not make any edits or writes except the plan file or a file under the home .agents/plans/ directory or the home .agents/reports/ directory outside the workspace. Those two homes stay writable after this plan is replaced, even when the plan does not name the path. A path inside the workspace stays refused. Other paths stay refused.

",
        plan_mode_no_nested_spawn_until_approve!()
    )
}
/// Returns a MiniJinja template string injected when entering plan mode for the second or later time in the same session.
/// Render via `TemplateRenderer::render_with_extra()` with `{ "plan_path": "..." }`.
pub(crate) fn plan_mode_reentry_reminder_template() -> &'static str {
    concat!(
        "\
## Returning to Plan Mode

The first section of the plan is Read this first. List every open question there as a plain bullet. A question that appears only under a later heading is incomplete.

You are entering plan mode again after having previously exited it. \
A plan file exists at ${{ plan_path }} from your previous planning session.

Put open questions as plain bullets in the plan file or freeform chat. \
Do not use ${{ tools.by_kind.ask_user }} multi-choice questionnaires for plan \
clarifications. When the plan is ready, end your turn with ${{ tools.by_kind.exit_plan }} \
to present it for approval.

When the work has more than one contract and those contracts do not share a file, the plan starts them together. Do not number them so one waits until the previous one finishes. Do not write that a product fix runs after a failing check. A check is the one builder job. The writers do not wait for it. The green check runs once, after those writers have landed.

",
        plan_mode_no_nested_spawn_until_approve!(),
        " Write plan.md from Operator evidence, present, and wait for Approve. One already-named command, one already-named file read, the asked-for report, and one already-named one-line edit stay allowed."
    )
}
/// One complete sentence naming the full path plan mode blocked.
/// The sentence does not shorten the path and does not say the tool
/// misclassified it.
pub(crate) fn plan_mode_blocked_write_sentence(edit_path: &Path) -> String {
    format!(
        "Rejected: plan mode blocked the write to {}.",
        edit_path.display()
    )
}
/// Returns a MiniJinja template string injected once after exiting plan mode (user-initiated exit via toggle).
/// Contains no placeholders.
pub(crate) fn plan_mode_exit_reminder_template() -> &'static str {
    "\
You have exited plan mode. You can now make edits, run tools, and take actions."
}
/// Session `plan.md` beside a tracker path. A thoughtful `plan-<ulid>.md`
/// does not replace this file. When the tracker already points at `plan.md`,
/// this is that same path.
pub(crate) fn main_plan_file_path(plan_file: &Path) -> PathBuf {
    if plan_file.file_name().and_then(|name| name.to_str()) == Some("plan.md") {
        return plan_file.to_path_buf();
    }
    plan_file
        .parent()
        .map(|dir| dir.join("plan.md"))
        .unwrap_or_else(|| plan_file.to_path_buf())
}
/// `target_path` is the absolute path the tool is trying to write to.
/// `plan_file` is the absolute path from [`PlanModeTracker::plan_file_path`].
/// The tracker path and `plan.md` in that same directory are both the plan
/// file. A new session still uses `plan-<ulid>.md` when the directory has no
/// `plan.md`. This does not put every new plan back on the single name
/// `plan.md`.
pub(crate) fn is_plan_file_write(target_path: &Path, plan_file: &Path) -> bool {
    target_path == plan_file || target_path == main_plan_file_path(plan_file)
}

fn path_is_inside_workspace(edit_path: &Path, workspace_root: Option<&Path>) -> bool {
    let Some(root) = workspace_root else {
        return false;
    };
    if root.as_os_str().is_empty() {
        return false;
    }
    edit_path.starts_with(root) && edit_path != root
}

fn has_agents_plans_or_reports(path: &Path) -> bool {
    let mut components = path.components();
    while let Some(component) = components.next() {
        if component_is(component, ".agents")
            && components
                .next()
                .is_some_and(|next| component_is(next, "reports") || component_is(next, "plans"))
        {
            return true;
        }
    }
    false
}

fn component_is(component: std::path::Component<'_>, name: &str) -> bool {
    matches!(component, std::path::Component::Normal(text) if text == name)
}

fn extension_is_rs(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
}

/// The home plans directory and the home reports directory. On this machine
/// the reports directory is `/home/hunter/.agents/reports/`. `~/.agents/reports/`
/// is that same directory when `HOME` is `/home/hunter`, and a path that still
/// starts with `~/.agents/reports/` counts too. Replacing plan.md does not
/// revoke this. A reports path inside the workspace is refused before this runs.
fn is_home_agents_plans_or_reports(edit_path: &Path) -> bool {
    if is_under_directory(edit_path, Path::new("/home/hunter/.agents/reports"))
        || is_under_directory(edit_path, Path::new("/home/hunter/.agents/plans"))
    {
        return true;
    }
    if let Some(home) = nonempty_home_dir() {
        if is_under_directory(edit_path, &home.join(".agents").join("reports"))
            || is_under_directory(edit_path, &home.join(".agents").join("plans"))
        {
            return true;
        }
    }
    is_tilde_home_agents(edit_path)
}

fn nonempty_home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home))
}

fn is_under_directory(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir) && path != dir
}

fn is_tilde_home_agents(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    for prefix in ["~/.agents/reports/", "~/.agents/plans/"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            if !rest.is_empty() {
                return true;
            }
        }
    }
    false
}

/// A living document beside plan.md: the plan names this exact path, the
/// path is under `.agents/reports/` or `.agents/plans/`, and it is not Rust
/// source. The home directories are allowed before this runs, so those writes
/// do not need the plan to name the path. The caller refuses a path inside
/// the workspace before this runs.
fn living_report_the_plan_names(edit_path: &Path, plan_file: &Path) -> bool {
    if !has_agents_plans_or_reports(edit_path) || extension_is_rs(edit_path) {
        return false;
    }
    let Some(path_token) = edit_path.to_str() else {
        return false;
    };
    let Ok(plan_text) = std::fs::read_to_string(plan_file) else {
        return false;
    };
    plan_text_names_bounded_path(&plan_text, path_token)
}

fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | '~' | '+' | '@' | '%')
}

fn plan_text_names_bounded_path(plan_text: &str, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let mut search_from = 0;
    while let Some(rel) = plan_text[search_from..].find(path) {
        let at = search_from + rel;
        let before_ok = match plan_text[..at].chars().next_back() {
            None => true,
            Some(c) => !is_path_char(c),
        };
        let end = at + path.len();
        if before_ok && path_token_does_not_continue(plan_text, end) {
            return true;
        }
        let step = plan_text[at..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        search_from = at + step;
    }
    false
}

fn path_token_does_not_continue(text: &str, end: usize) -> bool {
    let mut chars = text[end..].chars();
    match chars.next() {
        None => true,
        Some('.') => match chars.next() {
            None => true,
            Some(c) if c.is_whitespace() => true,
            Some(c) if is_path_char(c) => false,
            Some(_) => true,
        },
        Some(c) if is_path_char(c) => false,
        Some(_) => true,
    }
}

/// Session `plan_mode.json` path under `$GROK_HOME/sessions/<cwd>/<id>/`.
pub fn plan_mode_json_path(cwd: &str, session_id: &str) -> Option<PathBuf> {
    let sid = session_id.trim();
    if sid.is_empty() || sid.contains('/') || sid.contains('\\') || sid.contains("..") {
        return None;
    }
    Some(
        crate::util::grok_home::sessions_cwd_dir(cwd)
            .join(sid)
            .join("plan_mode.json"),
    )
}

fn load_plan_mode_snapshot(cwd: &str, session_id: &str) -> Option<PlanModeSnapshot> {
    let path = plan_mode_json_path(cwd, session_id)?;
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Load persisted Approve/Quit sticky for a rebuilt pager process.
pub fn load_plan_decision_resolved(cwd: &str, session_id: &str) -> bool {
    load_plan_mode_snapshot(cwd, session_id).is_some_and(|s| s.plan_decision_resolved)
}

/// Parked `exit_plan_mode` from disk. Wins over a leftover resolved bit so
/// `--continue` can re-issue the waiter when the operator has not decided.
pub fn load_awaiting_plan_approval(cwd: &str, session_id: &str) -> bool {
    load_plan_mode_snapshot(cwd, session_id).is_some_and(|s| s.awaiting_plan_approval)
}

/// Merge `plan_decision_resolved` into `plan_mode.json` without clobbering
/// other snapshot fields the shell owns.
pub fn persist_plan_decision_resolved(cwd: &str, session_id: &str, resolved: bool) {
    let Some(path) = plan_mode_json_path(cwd, session_id) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "plan_decision_resolved".into(),
            serde_json::Value::Bool(resolved),
        );
        if resolved {
            obj.insert(
                "awaiting_plan_approval".into(),
                serde_json::Value::Bool(false),
            );
        }
        if !obj.contains_key("state") {
            obj.insert("state".into(), serde_json::Value::String("Active".into()));
        }
        if !obj.contains_key("was_previously_active") {
            obj.insert(
                "was_previously_active".into(),
                serde_json::Value::Bool(true),
            );
        }
        if !obj.contains_key("reminder_count") {
            obj.insert("reminder_count".into(), serde_json::json!(0));
        }
        if !obj.contains_key("pending_exit_reminder") {
            obj.insert(
                "pending_exit_reminder".into(),
                serde_json::Value::Bool(false),
            );
        }
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&value) {
        let _ = std::fs::write(path, bytes);
    }
}
/// Whether the path's final component ends with a markdown suffix (case-insensitive).
/// Suffixes align with client / workspace `MARKDOWN_SUFFIXES`: `.md`, `.markdown`, `.mdown`, `.mkd`, `.mkdn`, `.mdx`.
/// In plan mode the shell rejects `Write` and `StrReplace` when this is false.
pub(crate) fn is_markdown_file_path(path: &Path) -> bool {
    const MARKDOWN_SUFFIXES: &[&str] = &[".md", ".markdown", ".mdown", ".mkd", ".mkdn", ".mdx"];
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let bytes = name.as_bytes();
    MARKDOWN_SUFFIXES.iter().any(|suffix| {
        let suffix = suffix.as_bytes();
        let Some(start) = bytes.len().checked_sub(suffix.len()) else {
            return false;
        };
        bytes
            .get(start..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
    })
}
/// An empty pre-seeded plan file (created by enter_plan_mode) reports false so the reminder still tells the model to write its plan.
/// Divergence: uses `metadata().len() > 0` (cheap per-turn stat), so a whitespace-only file counts as content here.
/// `exit_plan_mode` trims and treats such a file as empty; harmless because the seed is always `b""`.
pub(crate) async fn plan_file_has_content(path: &std::path::Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .map(|m| m.len() > 0)
        .unwrap_or(false)
}
/// The prompt mode sent by the client in `_meta.mode`.
/// Determines whether the prompt expects tool use / file edits (`Agent`) or is read-only (`Ask` / `Plan`).
/// Used to decide whether a forked session needs worktrees or can run in read-only mode.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, strum::Display,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PromptMode {
    /// Full agent with tool use and file edits.
    #[default]
    Agent,
    /// Question-answering only, no tool use.
    Ask,
    /// Planning/reasoning only, no tool use.
    Plan,
}
impl PromptMode {
    /// Parse from the `_meta.mode` string. Unknown values default to `Agent`.
    pub(crate) fn from_meta_str(s: &str) -> Self {
        match s {
            "ask" => Self::Ask,
            "plan" => Self::Plan,
            _ => Self::Agent,
        }
    }
    /// Whether this mode is read-only (no file mutations expected).
    pub fn is_read_only(self) -> bool {
        matches!(self, Self::Ask | Self::Plan)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn test_tracker() -> PlanModeTracker {
        PlanModeTracker::new(PathBuf::from("/tmp/test-session"))
    }
    #[test]
    fn user_initiated_lifecycle() {
        let mut t = test_tracker();
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(t.enter_pending());
        assert_eq!(t.state(), PlanModeState::Pending);
        assert!(t.activate());
        assert_eq!(t.state(), PlanModeState::Active);
        assert!(t.deactivate_approved());
        assert_eq!(t.state(), PlanModeState::Inactive);
    }
    #[test]
    fn user_exit_while_turn_in_flight() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(true);
        assert_eq!(t.state(), PlanModeState::ExitPending);
        t.complete_deferred_exit();
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(t.has_pending_exit_reminder());
    }
    #[test]
    fn pending_cancel_is_clean() {
        let mut t = test_tracker();
        t.enter_pending();
        t.user_exit(false);
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn agent_initiated_skips_pending() {
        let mut t = test_tracker();
        assert!(t.activate_from_tool());
        assert_eq!(t.state(), PlanModeState::Active);
    }
    #[test]
    fn reentry_detected() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.deactivate_approved();
        t.enter_pending();
        assert!(t.is_reentry());
    }
    #[test]
    fn reminder_alternation() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        assert!(t.should_use_full_reminder());
        t.record_reminder_injected();
        assert!(!t.should_use_full_reminder());
        t.record_reminder_injected();
        assert!(t.should_use_full_reminder());
    }
    #[test]
    fn plan_file_in_session_dir() {
        let t = PlanModeTracker::new(PathBuf::from("/home/user/.grok/sessions/proj/abc-123"));
        assert_eq!(
            t.plan_file_path(),
            Path::new("/home/user/.grok/sessions/proj/abc-123/plan.md")
        );
    }
    /// Owed outcome: a new plan uses a thoughtful filename and does not
    /// replace an older plan. Two plans in one session must keep two files.
    /// Neither name is `plan.md`. An in-progress session that already has
    /// `plan.md` still loads that file. Surmount named tests are Operator
    /// contracts. Do not fit this assert to a fixed `plan.md` path or to
    /// SpaceXAI paint.
    #[test]
    fn a_new_plan_uses_a_thoughtful_filename_and_does_not_replace_an_older_plan() {
        let skill_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../xai-grok-bundle/skills/plan/SKILL.md");
        let skill = std::fs::read_to_string(&skill_path)
            .unwrap_or_else(|err| panic!("plan skill {}: {err}", skill_path.display()));
        assert!(
            skill.contains("new plan uses a thoughtful filename"),
            "the plan skill must say a new plan uses a thoughtful filename"
        );
        assert!(
            skill.contains("does not replace an older plan"),
            "the plan skill must say a new plan does not replace an older plan"
        );
        assert!(
            skill.contains("existing Rust function"),
            "the plan skill must say to call an existing Rust function"
        );
        assert!(
            skill.contains("one-off Python or bash script"),
            "the plan skill must forbid a one-off Python or bash script"
        );
        assert!(
            skill.contains("Grok OSS vs SpaceXAI"),
            "the plan skill must cite the FORK.md Grok OSS vs SpaceXAI rows"
        );
        assert!(
            skill.contains("Do not fit a Surmount assert to upstream paint"),
            "the plan skill must not tell an agent to fit a Surmount assert to upstream paint"
        );

        let session = tempfile::tempdir().expect("session dir");
        let session_dir = session.path().to_path_buf();
        let older = PlanModeTracker::new(session_dir.clone());
        let older_path = older.plan_file_path().to_path_buf();
        std::fs::write(&older_path, "# Older plan\nheader credits click\n").expect("write older");

        let newer = PlanModeTracker::new(session_dir);
        let newer_path = newer.plan_file_path().to_path_buf();
        std::fs::write(&newer_path, "# Newer plan\nnamed plan files\n").expect("write newer");

        let older_name = older_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let newer_name = newer_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        assert_ne!(
            older_path, newer_path,
            "two plans in one session must keep two files; both still go to {older_name}"
        );
        assert_ne!(
            older_name, "plan.md",
            "a new plan uses a thoughtful filename, not plan.md (got {older_name})"
        );
        assert_ne!(
            newer_name, "plan.md",
            "a new plan uses a thoughtful filename, not plan.md (got {newer_name})"
        );
        assert_ne!(
            older_name, "secondary-plan.md",
            "a fixed secondary name is not a thoughtful filename (got {older_name})"
        );
        let kept = std::fs::read_to_string(&older_path).unwrap_or_default();
        assert!(
            kept.contains("header credits click"),
            "the older plan must stay. plan.md overwrote it: {kept}"
        );
        let files: Vec<_> = std::fs::read_dir(session.path())
            .expect("read session")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert!(
            files.len() >= 2,
            "two plans in one session must keep two files, got {files:?}"
        );
    }
    #[test]
    fn compaction_resets_to_full_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.record_reminder_injected();
        t.reset_after_compaction();
        assert!(t.should_use_full_reminder());
    }
    #[test]
    fn midturn_activation_buffers_and_delivers_exactly_once() {
        let mut t = test_tracker();
        t.enter_pending();
        assert!(t.activate_mid_turn("reminder text".into()));
        assert_eq!(t.state(), PlanModeState::Active);
        assert!(t.has_pending_activation());
        assert!(t.should_use_full_reminder());
        assert_eq!(
            t.take_pending_activation().as_deref(),
            Some("reminder text")
        );
        assert!(!t.has_pending_activation());
        t.record_reminder_injected();
        assert!(!t.should_use_full_reminder());
        assert_eq!(t.take_pending_activation(), None);
        assert_eq!(t.take_pending_activation(), None);
    }
    #[test]
    fn midturn_activation_requires_pending() {
        let mut t = test_tracker();
        assert!(!t.activate_mid_turn("x".into()));
        t.enter_pending();
        t.activate();
        assert!(!t.activate_mid_turn("dup".into()));
        assert!(!t.has_pending_activation());
        t.user_exit(true);
        assert!(!t.activate_mid_turn("x".into()));
        assert!(!t.has_pending_activation());
    }
    #[test]
    fn user_exit_withdraws_undelivered_activation() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate_mid_turn("reminder text".into());
        t.user_exit(true);
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(!t.has_pending_activation());
        assert!(!t.has_pending_exit_reminder());
        t.enter_pending();
        assert!(!t.is_reentry());
    }
    #[test]
    fn user_exit_after_delivery_defers_exit_normally() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate_mid_turn("reminder text".into());
        t.take_pending_activation();
        t.record_reminder_injected();
        t.user_exit(true);
        assert_eq!(t.state(), PlanModeState::ExitPending);
    }
    #[test]
    fn withdrawal_preserves_real_reentry_flag() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.deactivate_approved();
        t.enter_pending();
        t.activate_mid_turn("reminder text".into());
        t.user_exit(true);
        t.enter_pending();
        assert!(t.is_reentry());
    }
    #[test]
    fn compaction_drops_undelivered_activation() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate_mid_turn("reminder text".into());
        t.reset_after_compaction();
        assert!(!t.has_pending_activation());
        assert_eq!(t.state(), PlanModeState::Active);
    }
    use std::collections::HashMap;
    use xai_grok_tools::types::template_renderer::TemplateRenderer;
    use xai_grok_tools::types::tool::ToolKind;
    /// Build a test TemplateRenderer with standard Grok Build tool mappings.
    fn test_renderer() -> TemplateRenderer {
        let tools: HashMap<ToolKind, String> = [
            (ToolKind::Edit, "search_replace".to_owned()),
            (ToolKind::Read, "read_file".to_owned()),
            (ToolKind::List, "list_dir".to_owned()),
            (ToolKind::Search, "grep".to_owned()),
            (ToolKind::AskUser, "ask_user_question".to_owned()),
            (ToolKind::ExitPlan, "exit_plan_mode".to_owned()),
        ]
        .into();
        TemplateRenderer::new(tools, HashMap::new())
    }
    /// Build a TemplateRenderer with custom (non-default) tool names.
    fn custom_renderer() -> TemplateRenderer {
        let tools: HashMap<ToolKind, String> = [
            (ToolKind::Edit, "EditFile".to_owned()),
            (ToolKind::Read, "ReadFile".to_owned()),
            (ToolKind::List, "ListFiles".to_owned()),
            (ToolKind::Search, "SearchContent".to_owned()),
            (ToolKind::AskUser, "AskUser".to_owned()),
            (ToolKind::ExitPlan, "FinishPlan".to_owned()),
        ]
        .into();
        TemplateRenderer::new(tools, HashMap::new())
    }
    fn render(
        renderer: &TemplateRenderer,
        template: &str,
        plan_path: &str,
        plan_has_content: bool,
    ) -> String {
        let extra = serde_json::json!({
            "plan_path": plan_path,
            "plan_has_content": plan_has_content,
        });
        renderer.render_with_extra(template, &extra).unwrap()
    }
    #[test]
    fn full_reminder_interpolates_plan_path_and_edit_tool() {
        let r = test_renderer();
        let with_plan = render(
            &r,
            plan_mode_reminder_full_template(),
            "/tmp/session/plan.md",
            true,
        );
        assert!(with_plan.contains(
            "plan.md stays the main plan file. Every file under the home .agents/plans/ directory and every file under the home .agents/reports/ directory may be written while plan mode is active, even when this plan does not name that path. Replacing plan.md does not revoke that exemption. A path inside the workspace stays refused. Do not edit Rust source."
        ));
        let without_plan = render(
            &r,
            plan_mode_reminder_full_template(),
            "/tmp/session/plan.md",
            false,
        );
        assert_ne!(
            with_plan, without_plan,
            "plan_has_content must change the compiled reminder"
        );
        for text in [&with_plan, &without_plan] {
            assert!(text.contains("/tmp/session/plan.md"));
            assert!(text.contains("search_replace"));
            assert!(!text.contains("${{"));
        }
    }
    #[test]
    fn full_reminder_resolves_all_tool_names() {
        let r = test_renderer();
        let text = render(&r, plan_mode_reminder_full_template(), "/tmp/plan.md", true);
        assert!(text.contains("search_replace"));
        assert!(text.contains("ask_user_question"));
        assert!(text.contains("exit_plan_mode"));
        assert!(
            !text.contains("${{"),
            "unresolved template placeholder found"
        );
    }
    #[test]
    fn full_reminder_with_custom_tool_names() {
        let r = custom_renderer();
        let text = render(&r, plan_mode_reminder_full_template(), "/tmp/plan.md", true);
        assert!(text.contains("EditFile"));
        assert!(text.contains("AskUser"));
        assert!(text.contains("FinishPlan"));
        assert!(!text.contains("search_replace"));
        assert!(!text.contains("ask_user_question"));
        assert!(!text.contains("exit_plan_mode"));
    }
    #[test]
    fn sparse_reminder_does_not_interpolate() {
        let r = test_renderer();
        let text = render(
            &r,
            plan_mode_reminder_sparse_template(),
            "/tmp/plan.md",
            false,
        );
        assert_eq!(
            text,
            "Plan mode is still active.\n\nThe first section of the plan is Read this first. List every open question there as a plain bullet. A question that appears only under a later heading is incomplete.\n\nDo not make any edits or writes except the plan file or a file under the home .agents/plans/ directory or the home .agents/reports/ directory outside the workspace. Those two homes stay writable after this plan is replaced, even when the plan does not name the path. A path inside the workspace stays refused. Other paths stay refused.\n\nWhile `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve."
        );
        assert!(!text.contains("/tmp/plan.md"));
        assert!(!text.contains("exit_plan_mode"));
        assert!(!text.contains("${{"));
    }
    #[test]
    fn sparse_reminder_ignores_custom_tool_names() {
        let r = custom_renderer();
        let text = render(
            &r,
            plan_mode_reminder_sparse_template(),
            "/tmp/plan.md",
            false,
        );
        assert!(!text.contains("AskUser"));
        assert!(!text.contains("FinishPlan"));
        assert!(!text.contains("${{"));
    }
    #[test]
    fn reentry_reminder_renders() {
        let r = test_renderer();
        let text = render(
            &r,
            plan_mode_reentry_reminder_template(),
            "/tmp/plan.md",
            false,
        );
        assert!(text.contains("/tmp/plan.md"));
        assert!(text.contains("exit_plan_mode"));
        assert!(text.contains("Do not use ask_user_question multi-choice questionnaires"));
        assert!(!text.contains("to clarify requirements"));
        assert!(!text.contains("${{"));
    }
    /// Owed outcome: when the work has more than one contract and those
    /// contracts do not share a file, the plan starts them together.
    /// A check is the one builder job. The writers do not wait for it.
    #[test]
    fn plan_instructions_start_disjoint_contracts_together() {
        const START_TOGETHER: &str = "When the work has more than one contract and those contracts do not share a file, the plan starts them together. Do not number them so one waits until the previous one finishes. Do not write that a product fix runs after a failing check. A check is the one builder job. The writers do not wait for it. The green check runs once, after those writers have landed.";
        const SERIAL_ASSUMPTION: &str = "the product fix runs after the failing check";
        let renderer = test_renderer();
        let full = render(
            &renderer,
            plan_mode_reminder_full_template(),
            "/tmp/session/plan.md",
            false,
        );
        let reentry = render(
            &renderer,
            plan_mode_reentry_reminder_template(),
            "/tmp/session/plan.md",
            false,
        );
        let skill_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../xai-grok-bundle/skills/plan/SKILL.md");
        let skill = std::fs::read_to_string(&skill_path)
            .unwrap_or_else(|err| panic!("plan skill {}: {err}", skill_path.display()));
        let entered = xai_grok_tools::types::output::ToolOutput::EnterPlanMode(
            xai_grok_tools::types::output::EnterPlanModeOutput::Entered {
                message: "entered-msg-token".into(),
                plan_file_path: "/tmp/session/plan.md".into(),
                tool_hints: xai_grok_tools::types::output::EnterPlanModeToolHints::default(),
                plan_file_seed: xai_grok_tools::types::output::PlanFileSeedStatus::Empty,
            },
        )
        .to_prompt_format();
        for (which, loaded) in [
            ("plan-mode reminder", full.as_str()),
            ("plan-mode reentry reminder", reentry.as_str()),
            ("bundled plan skill", skill.as_str()),
            ("enter_plan_mode prompt", entered.as_str()),
        ] {
            assert!(
                loaded.contains(START_TOGETHER),
                "{which} must start disjoint contracts together. Owed outcome: when the work has more than one contract and those contracts do not share a file, the plan starts them together. Got: {loaded}"
            );
            assert!(
                !loaded.contains(SERIAL_ASSUMPTION),
                "{which} must not say the product fix runs after the failing check. Got: {loaded}"
            );
        }
        assert!(
            full.contains("Do not use ask_user_question multi-choice questionnaires"),
            "plan-mode reminder must still ban the questionnaire modal"
        );
        assert!(
            full.contains("to present it for approval"),
            "plan-mode reminder must still present the plan for approval"
        );
        assert!(
            skill.contains("Present is not Approve"),
            "the plan skill must still say present is not Approve"
        );
        assert!(
            skill.contains("Empty Enter does not approve"),
            "the plan skill must still say empty Enter does not approve"
        );
        assert!(
            skill.contains("Approve, Comment, Revise, and Exit"),
            "the plan skill must still name Approve, Comment, Revise, and Exit"
        );
        assert!(
            skill.contains("Do not use a questionnaire modal"),
            "the plan skill must still ban the questionnaire modal"
        );
        assert!(
            skill.contains("The Operator's words are the spec"),
            "the plan skill must still say the Operator's words are the spec"
        );
    }
    /// Operator contract: while `plan_mode_active` is writing or presenting,
    /// nested explore and implement jobs are not started. Nested research and
    /// implement start after Approve. The plan skill does not tell L1 to spawn
    /// those jobs during `/plan`.
    #[test]
    fn plan_instructions_do_not_spawn_explore_until_approve() {
        const CONTRACT: &str = "While `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve.";
        const SKILL_CONTRACT: &str =
            "the plan skill does not tell L1 to spawn those jobs during /plan";
        assert_eq!(
            PLAN_MODE_NO_NESTED_SPAWN_UNTIL_APPROVE, CONTRACT,
            "plan-mode prompt instructions must ship the Operator contract as one product string"
        );
        let renderer = test_renderer();
        let full = render(
            &renderer,
            plan_mode_reminder_full_template(),
            "/tmp/session/plan.md",
            false,
        );
        let sparse = render(
            &renderer,
            plan_mode_reminder_sparse_template(),
            "/tmp/session/plan.md",
            false,
        );
        let reentry = render(
            &renderer,
            plan_mode_reentry_reminder_template(),
            "/tmp/session/plan.md",
            false,
        );
        let skill_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../xai-grok-bundle/skills/plan/SKILL.md");
        let skill = std::fs::read_to_string(&skill_path)
            .unwrap_or_else(|err| panic!("plan skill {}: {err}", skill_path.display()));
        let agents_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../AGENTS.md");
        // Prefer repo-root AGENTS.md. Crane's cargo source filter drops that
        // file, so Nix uses the crate pin that ships under /crates/.
        let agents = std::fs::read_to_string(&agents_path)
            .unwrap_or_else(|_| PLAN_MODE_AGENTS_MD_PIN.to_string());
        let entered = xai_grok_tools::types::output::ToolOutput::EnterPlanMode(
            xai_grok_tools::types::output::EnterPlanModeOutput::Entered {
                message: "entered-msg-token".into(),
                plan_file_path: "/tmp/session/plan.md".into(),
                tool_hints: xai_grok_tools::types::output::EnterPlanModeToolHints::default(),
                plan_file_seed: xai_grok_tools::types::output::PlanFileSeedStatus::Empty,
            },
        )
        .to_prompt_format();
        for (which, loaded) in [
            ("plan-mode reminder", full.as_str()),
            ("plan-mode sparse reminder", sparse.as_str()),
            ("plan-mode reentry reminder", reentry.as_str()),
            ("bundled plan skill", skill.as_str()),
            ("enter_plan_mode prompt", entered.as_str()),
        ] {
            assert!(
                loaded.contains(CONTRACT),
                "{which} must quote the Operator contract: while plan_mode_active is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve. Got: {loaded}"
            );
        }
        assert!(
            agents.contains("Nested explore and implement start after Approve"),
            "project AGENTS.md must keep the Nested explore and implement start after Approve heading. {CONTRACT} Got: {agents}"
        );
        assert!(
            agents.contains(CONTRACT),
            "project AGENTS.md must quote the Operator contract so it matches the plan skill. Got: {agents}"
        );
        assert!(
            skill.contains(
                "Write `plan.md` from Operator evidence, present, wait for Approve, then spawn"
            ),
            "the plan skill must tell L1 to write, present, and wait for Approve before spawn. {SKILL_CONTRACT}. Got: {skill}"
        );
        assert!(
            !skill.contains("Use `explore` subagents"),
            "{SKILL_CONTRACT}. Got: {skill}"
        );
    }
    /// The first instruction after the title line names Read this first.
    /// A question that appears only under a later heading is incomplete.
    #[test]
    fn plan_reminder_puts_open_questions_in_read_this_first() {
        const SENTENCE: &str = "The first section of the plan is Read this first. List every open question there as a plain bullet. A question that appears only under a later heading is incomplete.";
        let renderer = test_renderer();
        let full = render(
            &renderer,
            plan_mode_reminder_full_template(),
            "/tmp/session/plan.md",
            false,
        );
        let sparse = render(
            &renderer,
            plan_mode_reminder_sparse_template(),
            "/tmp/session/plan.md",
            false,
        );
        let reentry = render(
            &renderer,
            plan_mode_reentry_reminder_template(),
            "/tmp/session/plan.md",
            false,
        );
        let skill_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../xai-grok-bundle/skills/plan/SKILL.md");
        let skill = std::fs::read_to_string(&skill_path)
            .unwrap_or_else(|err| panic!("plan skill {}: {err}", skill_path.display()));
        let entered = xai_grok_tools::types::output::ToolOutput::EnterPlanMode(
            xai_grok_tools::types::output::EnterPlanModeOutput::Entered {
                message: "entered-msg-token".into(),
                plan_file_path: "/tmp/session/plan.md".into(),
                tool_hints: xai_grok_tools::types::output::EnterPlanModeToolHints::default(),
                plan_file_seed: xai_grok_tools::types::output::PlanFileSeedStatus::Empty,
            },
        )
        .to_prompt_format();
        for (which, loaded) in [
            ("plan-mode reminder", full.as_str()),
            ("plan-mode sparse reminder", sparse.as_str()),
            ("plan-mode reentry reminder", reentry.as_str()),
            ("bundled plan skill", skill.as_str()),
            ("enter_plan_mode prompt", entered.as_str()),
        ] {
            let first = first_instruction_after_title(loaded);
            assert_eq!(
                first, SENTENCE,
                "{which} must put the Read this first sentence first after the title line. Got first instruction: {first}"
            );
            assert!(
                loaded.contains(SENTENCE),
                "{which} must contain the Read this first sentence"
            );
        }
        for (which, loaded) in [
            ("plan-mode reminder", full.as_str()),
            ("plan-mode reentry reminder", reentry.as_str()),
        ] {
            let sentence_at = loaded
                .find(SENTENCE)
                .unwrap_or_else(|| panic!("{which} dropped the Read this first sentence"));
            let older_at = loaded
                .find("Put open questions as plain bullets")
                .unwrap_or_else(|| panic!("{which} dropped Put open questions as plain bullets"));
            assert!(
                sentence_at < older_at,
                "{which} must put the Read this first sentence before Put open questions as plain bullets"
            );
        }
    }
    /// A plan that names `/tmp/home/.agents/plans/example.md` is writable when
    /// the workspace root is `/tmp/workspace`.
    #[test]
    fn named_home_agents_plans_path_is_writable_in_plan_mode() {
        let named = Path::new("/tmp/home/.agents/plans/example.md");
        let workspace = Path::new("/tmp/workspace");
        let tracker = active_tracker_whose_plan_names(named, workspace);
        assert!(
            tracker.should_auto_approve_edit(named),
            "a plan that names {} must be writable when the workspace root is {}",
            named.display(),
            workspace.display()
        );
    }
    /// A reports path inside the workspace stays refused, even when the plan
    /// names it.
    #[test]
    fn repo_agents_reports_path_stays_refused_in_plan_mode() {
        let named = Path::new("/tmp/workspace/.agents/reports/note.md");
        let workspace = Path::new("/tmp/workspace");
        let tracker = active_tracker_whose_plan_names(named, workspace);
        assert!(
            !tracker.should_auto_approve_edit(named),
            "{} stays refused when the workspace root is {}",
            named.display(),
            workspace.display()
        );
    }
    /// A write under `/home/hunter/.agents/reports/` and a write under
    /// `/home/hunter/.agents/plans/` stay allowed after plan.md is replaced
    /// with text that does not name either path. A path inside the repo
    /// stays refused.
    #[test]
    fn plan_mode_home_report_write_survives_replacing_the_plan() {
        let report = Path::new("/home/hunter/.agents/reports/plan-mode-home-report-probe.md");
        let home_plan = Path::new("/home/hunter/.agents/plans/plan-mode-home-plan-probe.md");
        let workspace = Path::new("/home/hunter/Projects/surmount/grok-build");
        let repo_path = workspace.join("RESIDUAL.md");
        let dir = tempfile::tempdir().expect("session dir");
        let session = dir.path().to_path_buf();
        let plan_path = session.join("plan.md");
        std::fs::write(
            &plan_path,
            format!(
                "# Plan\n\nThe report is {}.\nThe plan note is {}.\n",
                report.display(),
                home_plan.display()
            ),
        )
        .expect("write plan");
        let mut tracker = PlanModeTracker::new(session);
        tracker.set_workspace_root(workspace.to_path_buf());
        assert!(tracker.enter_pending());
        assert!(tracker.activate());
        assert_eq!(
            tracker.plan_file_path(),
            plan_path.as_path(),
            "the tracker must read the plan file that this test replaces"
        );
        let replacement =
            "# Plan\n\nShip the composer outline. This file does not point at a home report.\n";
        assert!(!replacement.contains("/home/hunter/.agents/reports/"));
        assert!(!replacement.contains("plan-mode-home-report-probe.md"));
        assert!(!replacement.contains("/home/hunter/.agents/plans/"));
        assert!(!replacement.contains("plan-mode-home-plan-probe.md"));
        std::fs::write(&plan_path, replacement).expect("replace plan");
        let plan_text = std::fs::read_to_string(&plan_path).expect("read replaced plan");
        assert!(!plan_text.contains("/home/hunter/.agents/reports/"));
        assert!(!plan_text.contains("plan-mode-home-report-probe.md"));
        assert!(!plan_text.contains("/home/hunter/.agents/plans/"));
        assert!(!plan_text.contains("plan-mode-home-plan-probe.md"));
        assert!(
            tracker.should_auto_approve_edit(report),
            "home report write was blocked after the plan text no longer contains the path: {}",
            report.display()
        );
        assert!(
            tracker.should_auto_approve_edit(home_plan),
            "home plans write was blocked after the plan text no longer contains the path: {}",
            home_plan.display()
        );
        assert!(
            tracker.should_auto_approve_edit(Path::new(
                "~/.agents/reports/plan-mode-home-report-probe.md"
            )),
            "a ~/.agents/reports/ write stays allowed when the plan does not name it"
        );
        assert!(
            !tracker.should_auto_approve_edit(&repo_path),
            "{} stays refused while plan mode is on",
            repo_path.display()
        );
        let refused = plan_mode_blocked_write_sentence(&repo_path);
        assert!(
            refused.contains(&repo_path.display().to_string()),
            "refusal must name the full path: {refused}"
        );
        assert!(
            refused.ends_with('.'),
            "refusal must be one complete sentence: {refused}"
        );
        assert!(!refused.contains("misclassified"), "{refused}");
        assert!(
            !refused.contains("under ~/. "),
            "refusal must not stop at a broken home prefix: {refused}"
        );
        assert_eq!(
            refused.matches(". ").count(),
            0,
            "refusal must be one sentence, not several: {refused}"
        );
    }
    fn body_after_frontmatter(text: &str) -> &str {
        let start = text.trim_start();
        let Some(rest) = start
            .strip_prefix("---\n")
            .or_else(|| start.strip_prefix("---\r\n"))
        else {
            return text;
        };
        if let Some(end) = rest.find("\n---\n") {
            return rest[end + "\n---\n".len()..].trim_start();
        }
        if let Some(end) = rest.find("\n---\r\n") {
            return rest[end + "\n---\r\n".len()..].trim_start();
        }
        text
    }
    fn first_instruction_after_title(text: &str) -> &str {
        let body = body_after_frontmatter(text);
        let mut lines = body.lines().filter(|line| !line.trim().is_empty());
        let _title = lines.next().unwrap_or("");
        lines.next().map(str::trim).unwrap_or("")
    }
    fn active_tracker_whose_plan_names(named: &Path, workspace: &Path) -> PlanModeTracker {
        let dir = tempfile::tempdir().expect("session dir");
        let session = dir.path().to_path_buf();
        std::fs::write(
            session.join("plan.md"),
            format!("# Plan\n\nThe living file is {}.\n", named.display()),
        )
        .expect("write plan");
        let mut tracker = PlanModeTracker::new(session);
        tracker.set_workspace_root(workspace.to_path_buf());
        assert!(tracker.enter_pending());
        assert!(tracker.activate());
        let _persist = dir.keep();
        tracker
    }
    #[test]
    fn reentry_reminder_with_custom_names() {
        let r = custom_renderer();
        let text = render(
            &r,
            plan_mode_reentry_reminder_template(),
            "/tmp/plan.md",
            false,
        );
        assert!(text.contains("FinishPlan"));
        assert!(text.contains("AskUser"));
        assert!(!text.contains("exit_plan_mode"));
        assert!(!text.contains("ask_user_question"));
    }
    #[test]
    fn exit_reminder_renders() {
        let r = test_renderer();
        let text = render(
            &r,
            plan_mode_exit_reminder_template(),
            "/tmp/plan.md",
            false,
        );
        assert!(!text.contains("/tmp/plan.md"));
        assert!(!text.contains("${{"));
    }
    #[test]
    fn edit_rejected_template_renders() {
        let path = Path::new("/tmp/workspace/src/lib.rs");
        let text = plan_mode_blocked_write_sentence(path);
        assert_eq!(
            text,
            "Rejected: plan mode blocked the write to /tmp/workspace/src/lib.rs."
        );
        assert!(!text.contains("under ~/."));
        assert!(!text.contains("misclassified"));
    }
    #[test]
    fn templates_are_static_with_no_hardcoded_tool_names() {
        let hardcoded_names = [
            "search_replace",
            "read_file",
            "list_dir",
            "grep",
            "ask_user_question",
            "exit_plan_mode",
        ];
        let templates = [
            plan_mode_reminder_full_template(),
            plan_mode_reminder_sparse_template(),
            plan_mode_reentry_reminder_template(),
            plan_mode_exit_reminder_template(),
        ];
        for template in &templates {
            for name in &hardcoded_names {
                assert!(
                    !template.contains(name),
                    "template contains hardcoded tool name '{name}': {template:.80}..."
                );
            }
        }
    }
    #[test]
    fn is_plan_file_write_exact_match() {
        let plan = Path::new("/home/user/.grok/sessions/proj/abc/plan.md");
        let target = Path::new("/home/user/.grok/sessions/proj/abc/plan.md");
        assert!(is_plan_file_write(target, plan));
    }
    #[test]
    fn is_plan_file_write_different_path() {
        let plan = Path::new("/home/user/.grok/sessions/proj/abc/plan.md");
        let target = Path::new("/home/user/project/src/main.rs");
        assert!(!is_plan_file_write(target, plan));
    }
    /// A thoughtful `plan-<ulid>.md` stays the tracker path. `plan.md` in that
    /// same directory is still the main plan file the edit gate must allow,
    /// and the rejection must name that path.
    #[test]
    fn is_plan_file_write_accepts_plan_md_beside_a_thoughtful_name() {
        let thoughtful = Path::new("/tmp/test-session/plan-01M4EQ09QMP7BG3MK6TNEKNT9P.md");
        let main = Path::new("/tmp/test-session/plan.md");
        assert!(is_plan_file_write(thoughtful, thoughtful));
        assert!(
            is_plan_file_write(main, thoughtful),
            "plan.md beside the tracker path is the main plan file"
        );
        assert!(
            !is_plan_file_write(Path::new("/tmp/src/main.rs"), thoughtful),
            "a path outside the session plan file stays refused"
        );
        assert_eq!(main_plan_file_path(thoughtful), main);
        assert_eq!(main_plan_file_path(main), main);
    }
    #[test]
    fn is_markdown_file_path_recognizes_extensions() {
        assert!(is_markdown_file_path(Path::new("/x/plan.md")));
        assert!(is_markdown_file_path(Path::new("notes.MDX")));
        assert!(is_markdown_file_path(Path::new("readme.markdown")));
        assert!(is_markdown_file_path(Path::new("/a/guide.mdown")));
        assert!(is_markdown_file_path(Path::new("x.mkd")));
        assert!(is_markdown_file_path(Path::new("x.MKDN")));
        assert!(!is_markdown_file_path(Path::new("/src/lib.rs")));
        assert!(!is_markdown_file_path(Path::new("/no-extension")));
        assert!(!is_markdown_file_path(Path::new("/src/notmd.rs")));
        assert!(!is_markdown_file_path(Path::new("企业AI决策清单.html")));
        assert!(is_markdown_file_path(Path::new("企业AI决策清单.md")));
        assert!(is_markdown_file_path(Path::new("计划.markdown")));
        assert!(!is_markdown_file_path(Path::new("md")));
        assert!(!is_markdown_file_path(Path::new("x")));
    }
    #[test]
    fn auto_approve_edit_when_active_and_plan_file() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        let plan = t.plan_file_path().to_path_buf();
        assert!(t.should_auto_approve_edit(&plan));
    }
    #[test]
    fn no_auto_approve_edit_when_active_but_different_file() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        assert!(!t.should_auto_approve_edit(Path::new("/some/other/file.rs")));
    }
    #[test]
    fn no_auto_approve_edit_when_inactive() {
        let t = test_tracker();
        let plan = t.plan_file_path().to_path_buf();
        assert!(!t.should_auto_approve_edit(&plan));
    }
    #[test]
    fn no_auto_approve_edit_when_pending() {
        let mut t = test_tracker();
        t.enter_pending();
        let plan = t.plan_file_path().to_path_buf();
        assert!(!t.should_auto_approve_edit(&plan));
    }
    #[test]
    fn double_enter_pending_is_noop() {
        let mut t = test_tracker();
        assert!(t.enter_pending());
        assert!(!t.enter_pending());
        assert_eq!(t.state(), PlanModeState::Pending);
    }
    #[test]
    fn activate_from_inactive_only() {
        let mut t = test_tracker();
        assert!(!t.activate());
        assert_eq!(t.state(), PlanModeState::Inactive);
    }
    #[test]
    fn activate_from_tool_when_already_active() {
        let mut t = test_tracker();
        t.activate_from_tool();
        assert!(!t.activate_from_tool());
        assert_eq!(t.state(), PlanModeState::Active);
    }
    #[test]
    fn deactivate_when_not_active() {
        let mut t = test_tracker();
        assert!(!t.deactivate_approved());
        assert_eq!(t.state(), PlanModeState::Inactive);
    }
    #[test]
    fn user_exit_from_inactive_is_noop() {
        let mut t = test_tracker();
        t.user_exit(false);
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn complete_deferred_exit_when_not_exit_pending_is_noop() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.complete_deferred_exit();
        assert_eq!(t.state(), PlanModeState::Active);
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn user_exit_while_idle_sets_exit_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(false);
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(t.has_pending_exit_reminder());
        t.clear_pending_exit_reminder();
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn enter_pending_clears_pending_exit_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(false);
        assert!(t.has_pending_exit_reminder());
        t.enter_pending();
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn activate_from_tool_clears_pending_exit_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(false);
        assert!(t.has_pending_exit_reminder());
        t.activate_from_tool();
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn deactivate_approved_does_not_set_pending_exit_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        assert!(!t.has_pending_exit_reminder());
        t.deactivate_approved();
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn queue_exit_reminder_arms_flag() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.deactivate_approved();
        assert!(!t.has_pending_exit_reminder());
        t.queue_exit_reminder();
        assert!(t.has_pending_exit_reminder());
        t.clear_pending_exit_reminder();
        assert!(!t.has_pending_exit_reminder());
    }
    #[test]
    fn compaction_reset_only_when_active() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.record_reminder_injected();
        t.deactivate_approved();
        t.reset_after_compaction();
    }
    #[test]
    fn snapshot_round_trip_active() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.record_reminder_injected();
        let snap = t.snapshot();
        assert_eq!(snap.state, PlanModeState::Active);
        assert!(snap.was_previously_active);
        assert_eq!(snap.reminder_count, 1);
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), snap);
        assert_eq!(restored.state(), PlanModeState::Active);
        assert!(!restored.should_use_full_reminder());
    }
    /// A resumed session that was planning still reports `Plan`.
    /// The mirrors are seeded from this at spawn.
    /// Seeding `Agent` instead makes the first prompt resolve `Agent`, reconcile, and drop the plan mode silently.
    #[test]
    fn session_prompt_mode_follows_a_restored_active_tracker() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test"), t.snapshot());
        assert_eq!(restored.state(), PlanModeState::Active);
        assert_eq!(restored.session_prompt_mode(), PromptMode::Plan);
        assert_eq!(
            test_tracker().session_prompt_mode(),
            PromptMode::Agent,
            "an inactive tracker is agent mode"
        );
    }
    #[test]
    fn snapshot_pending_collapses_to_inactive() {
        let mut t = test_tracker();
        t.enter_pending();
        let snap = t.snapshot();
        assert_eq!(snap.state, PlanModeState::Pending);
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), snap);
        assert_eq!(restored.state(), PlanModeState::Inactive);
    }
    #[test]
    fn snapshot_exit_pending_collapses_to_inactive_with_reminder() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(true);
        let snap = t.snapshot();
        assert_eq!(snap.state, PlanModeState::ExitPending);
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), snap);
        assert_eq!(restored.state(), PlanModeState::Inactive);
        assert!(restored.has_pending_exit_reminder());
    }
    #[test]
    fn snapshot_inactive_restores_cleanly() {
        let t = test_tracker();
        let snap = t.snapshot();
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), snap);
        assert_eq!(restored.state(), PlanModeState::Inactive);
        assert!(!restored.has_pending_exit_reminder());
    }
    #[test]
    fn reenter_from_exit_pending_cancels_deferred_exit() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.user_exit(true);
        assert_eq!(t.state(), PlanModeState::ExitPending);
        assert!(t.enter_pending());
        assert_eq!(t.state(), PlanModeState::Active);
        assert!(!t.has_pending_exit_reminder());
        t.complete_deferred_exit();
        assert_eq!(t.state(), PlanModeState::Active);
    }
    #[test]
    fn was_previously_active_persists_through_agent_exit() {
        let mut t = test_tracker();
        t.activate_from_tool();
        assert!(t.is_active());
        t.deactivate_approved();
        assert_eq!(t.state(), PlanModeState::Inactive);
        t.enter_pending();
        assert!(t.is_reentry());
    }
    #[test]
    fn full_lifecycle_with_exit_pending() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        assert!(t.should_use_full_reminder());
        t.record_reminder_injected();
        assert!(!t.should_use_full_reminder());
        t.record_reminder_injected();
        t.user_exit(true);
        assert_eq!(t.state(), PlanModeState::ExitPending);
        t.complete_deferred_exit();
        assert_eq!(t.state(), PlanModeState::Inactive);
        assert!(t.has_pending_exit_reminder());
        t.clear_pending_exit_reminder();
        assert!(!t.has_pending_exit_reminder());
        t.enter_pending();
        assert!(t.is_reentry());
        t.activate();
        assert_eq!(t.state(), PlanModeState::Active);
        assert!(t.should_use_full_reminder());
    }
    #[test]
    fn test_prompt_mode_from_meta_str_known_values() {
        assert_eq!(PromptMode::from_meta_str("ask"), PromptMode::Ask);
        assert_eq!(PromptMode::from_meta_str("plan"), PromptMode::Plan);
        assert_eq!(PromptMode::from_meta_str("agent"), PromptMode::Agent);
    }
    #[test]
    fn test_prompt_mode_from_meta_str_unknown_defaults_to_agent() {
        assert_eq!(PromptMode::from_meta_str(""), PromptMode::Agent);
        assert_eq!(PromptMode::from_meta_str("unknown"), PromptMode::Agent);
        assert_eq!(PromptMode::from_meta_str("ASK"), PromptMode::Agent);
        assert_eq!(PromptMode::from_meta_str("Plan"), PromptMode::Agent);
        assert_eq!(PromptMode::from_meta_str("code"), PromptMode::Agent);
    }
    #[test]
    fn test_prompt_mode_is_read_only() {
        assert!(!PromptMode::Agent.is_read_only());
        assert!(PromptMode::Ask.is_read_only());
        assert!(PromptMode::Plan.is_read_only());
    }
    #[test]
    fn test_prompt_mode_default_is_agent() {
        assert_eq!(PromptMode::default(), PromptMode::Agent);
    }
    #[test]
    fn test_prompt_mode_serde_round_trip() {
        for mode in [PromptMode::Agent, PromptMode::Ask, PromptMode::Plan] {
            let json = serde_json::to_string(&mode).unwrap();
            let deserialized: PromptMode = serde_json::from_str(&json).unwrap();
            assert_eq!(deserialized, mode, "round-trip failed for {json}");
        }
    }
    #[test]
    fn test_prompt_mode_serde_snake_case() {
        assert_eq!(
            serde_json::to_string(&PromptMode::Agent).unwrap(),
            r#""agent""#
        );
        assert_eq!(serde_json::to_string(&PromptMode::Ask).unwrap(), r#""ask""#);
        assert_eq!(
            serde_json::to_string(&PromptMode::Plan).unwrap(),
            r#""plan""#
        );
    }
    #[test]
    fn awaiting_plan_approval_survives_snapshot_round_trip() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.set_awaiting_plan_approval(true);
        assert!(t.is_awaiting_plan_approval());
        let restored =
            PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), t.snapshot());
        assert_eq!(restored.state(), PlanModeState::Active);
        assert!(restored.is_awaiting_plan_approval());
    }
    #[test]
    fn deactivate_approved_clears_awaiting_flag() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.set_awaiting_plan_approval(true);
        t.deactivate_approved();
        assert!(!t.is_awaiting_plan_approval());
    }
    #[test]
    fn user_exit_clears_awaiting_flag() {
        let mut t = test_tracker();
        t.enter_pending();
        t.activate();
        t.set_awaiting_plan_approval(true);
        t.user_exit(false);
        assert!(!t.is_awaiting_plan_approval());
    }
    #[test]
    fn snapshot_without_awaiting_field_defaults_false() {
        let legacy = r#"{
            "state": "Active",
            "was_previously_active": true,
            "reminder_count": 0,
            "pending_exit_reminder": false
        }"#;
        let snapshot: PlanModeSnapshot = serde_json::from_str(legacy).unwrap();
        assert!(!snapshot.awaiting_plan_approval);
        assert!(!snapshot.plan_decision_resolved);
        let restored = PlanModeTracker::from_snapshot(PathBuf::from("/tmp/test-session"), snapshot);
        assert!(!restored.is_awaiting_plan_approval());
    }

    /// `plan_file_path_for` names must be session plan files (`plan.md` or
    /// `plan-<ulid>.md`).
    #[test]
    fn plan_file_path_for_names_are_session_plan_files() {
        let missing = PathBuf::from("/tmp/grok-plan-placeholder-red-missing-session");
        let legacy = plan_file_path_for(&missing);
        assert_eq!(legacy.file_name().and_then(|n| n.to_str()), Some("plan.md"));
        assert!(
            xai_chat_state::is_session_plan_file(legacy.to_str().expect("utf8 plan.md path")),
            "legacy plan.md must be a session plan file"
        );

        let dir = tempfile::TempDir::new().expect("temp session dir");
        let minted = plan_file_path_for(dir.path());
        let name = minted
            .file_name()
            .and_then(|n| n.to_str())
            .expect("utf8 minted name");
        assert!(
            name.starts_with("plan-") && name.ends_with(".md"),
            "empty session dir mints plan-<ulid>.md, got {name}"
        );
        assert!(
            xai_chat_state::is_session_plan_file(minted.to_str().expect("utf8 minted path")),
            "minted {name} must be a session plan file"
        );
    }
}
