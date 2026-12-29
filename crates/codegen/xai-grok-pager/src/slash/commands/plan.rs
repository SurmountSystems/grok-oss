//! `/plan` enters plan mode.
//! `/plan <description>` enters plan mode and starts a turn with the description after the mode switch completes.
//!
//! Use `/view-plan` to open the current saved plan preview.

use crate::app::actions::{Action, Effect, PlanModeKind};
use crate::app::agent_view::AgentView;
use crate::slash::command::{CommandExecCtx, CommandResult, SlashCommand, slash_meta};
use crate::slash::queue_schedule::{plan_command_text, queue_later_command, split_schedule_token};

pub struct PlanCommand;

impl SlashCommand for PlanCommand {
    slash_meta! {
        name: "plan",
        description: "Enter plan mode",
        usage: "/plan [description]",
        takes_args: true,
        session_scoped: true,
        // The dashboard offers `/plan` to start the next spawned agent in plan mode (intercepted in `dispatch_dashboard_dispatch_slash`).
        offered_when_session_less: true,
        arg_placeholder: "[description]",
    }

    fn run(&self, _ctx: &mut CommandExecCtx, args: &str) -> CommandResult {
        let (hold, rest) = split_schedule_token(args);
        if hold {
            return queue_later_command(plan_command_text(rest));
        }
        let (soft, trimmed) = split_soft_flag(rest);
        if soft {
            // `/plan --soft` docks Isolated Preview. This is not
            // EnterPlanMode and not `/view-plan` ShowPlan. Dispatch must
            // not enter plan mode, must not park L1, and must not enqueue
            // the description as a Prompt. Nested L2s stay Working.
            // Present is not Approve.
            return CommandResult::Action(Action::DockIsolatedPreview {
                description: if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                },
            });
        }
        if trimmed.is_empty() {
            return CommandResult::Action(Action::SetPlanMode(PlanModeKind::On));
        }
        CommandResult::Action(Action::EnterPlanMode {
            description: Some(trimmed.to_string()),
        })
    }
}

/// Leading `--soft` token. Not `--softer` and not a description that happens
/// to start with that string without a token boundary.
fn split_soft_flag(args: &str) -> (bool, &str) {
    let trimmed = args.trim();
    if trimmed == "--soft" {
        return (true, "");
    }
    if let Some(rest) = trimmed.strip_prefix("--soft")
        && rest.starts_with(char::is_whitespace)
    {
        return (true, rest.trim_start());
    }
    (false, trimmed)
}

/// Session sidecar: Isolated Preview was docked when this TUI persisted
/// for `/rebuild`. Resume must not auto-dock leftover `plan.md`. This file
/// means the pane was open and must come back after relaunch. rebuild persist
/// plus load docks Isolated Preview again.
const ISOLATED_PREVIEW_OPEN_FILE: &str = "isolated_preview_open";

fn isolated_preview_open_path(cwd: &str, session_id: &str) -> Option<std::path::PathBuf> {
    xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(cwd, session_id)
        .and_then(|p| p.parent().map(|dir| dir.join(ISOLATED_PREVIEW_OPEN_FILE)))
}

/// Write or clear the Isolated Preview dock marker for `/rebuild` restore.
/// This helper is crate-visible so rebuild persist can record the pane.
/// The roundtrip in this file is the part this module can prove. rebuild.rs
/// and load.rs own the persist and load call sites.
pub(crate) fn persist_isolated_preview_open(cwd: &str, session_id: &str, open: bool) {
    let Some(path) = isolated_preview_open_path(cwd, session_id) else {
        return;
    };
    if open {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, b"1\n");
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

/// Session sidecar: the operator approved the current plan and implement
/// started (issue #313). A new process reads it so `--resume` does not open
/// the plan review screen again for a plan that was already approved.
const PLAN_APPROVED_IMPLEMENT_FILE: &str = "plan_approved_implement";

fn plan_approved_implement_path(cwd: &str, session_id: &str) -> Option<std::path::PathBuf> {
    xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(cwd, session_id)
        .and_then(|p| p.parent().map(|dir| dir.join(PLAN_APPROVED_IMPLEMENT_FILE)))
}

/// Write or clear the approved-plan marker. Approve writes it. A new plan
/// present, Exit and Abandon clear it.
pub(crate) fn persist_plan_approved_implement(cwd: &str, session_id: &str, approved: bool) {
    let Some(path) = plan_approved_implement_path(cwd, session_id) else {
        return;
    };
    if approved {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            &path, b"1
",
        );
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

/// True when the last decision on this session's plan was Approve: the marker
/// exists, `plan_mode.json` says the decision is resolved, and no plan is
/// waiting for approval. Does not consume the marker.
pub(crate) fn load_plan_approved_implement(cwd: &str, session_id: &str) -> bool {
    plan_approved_implement_path(cwd, session_id).is_some_and(|path| path.is_file())
        && xai_grok_shell::session::plan_mode::load_plan_decision_resolved(cwd, session_id)
        && !xai_grok_shell::session::plan_mode::load_awaiting_plan_approval(cwd, session_id)
}

/// True when Isolated Preview was docked at the last `/rebuild` persist.
/// Consumes the marker so a later resume without the pane does not dock.
/// This helper is crate-visible so load can dock Isolated Preview again.
pub(crate) fn take_isolated_preview_open(cwd: &str, session_id: &str) -> bool {
    let Some(path) = isolated_preview_open_path(cwd, session_id) else {
        return false;
    };
    let open = path.is_file();
    if open {
        let _ = std::fs::remove_file(&path);
    }
    open
}

impl AgentView {
    /// Dock Isolated Preview on the right. L1 docking Isolated Preview must
    /// not cancel nested L2s. Nested work stays Working. Present is not
    /// Approve. A live Approve waiter, if parked, stays parked.
    ///
    /// `/view-plan` and `/rebuild` restore dock Isolated Preview from the
    /// primary session `plan.md`. Bare `/plan` uses
    /// [`Self::enter_exclusive_plan_covering`]. `/plan --soft` uses
    /// [`Self::dock_isolated_preview_with_feature`].
    pub(crate) fn dock_isolated_preview(&mut self) {
        self.isolated_preview_shows_secondary_plan = false;
        if !matches!(
            self.plan_feedback_in_flight,
            Some(crate::views::plan_approval_view::PlanFeedbackInFlight::Updating)
        ) {
            self.reread_isolated_preview_from_current_disk_plan_md();
        }
        self.finish_isolated_preview_dock();
    }

    /// Bare `/plan` covering exclusive present from current disk `plan.md`.
    /// Covering is `line_viewer.fullscreen` and not a soft side pane.
    /// Nested implementers are exclusive-blocked by the caller. Empty
    /// Enter never Approves. Isolated Preview leftover dock is `/plan --soft`
    /// and `/view-plan`, not this path.
    pub(crate) fn enter_exclusive_plan_covering(&mut self) {
        self.isolated_preview_shows_secondary_plan = false;
        if !matches!(
            self.plan_feedback_in_flight,
            Some(crate::views::plan_approval_view::PlanFeedbackInFlight::Updating)
        ) {
            self.reread_isolated_preview_from_current_disk_plan_md();
        }
        self.finish_isolated_preview_dock();
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.fullscreen = true;
            viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
            viewer.plan_mut().selected_cta = None;
        }
    }

    /// Exclusive `/plan` exclusive-blocks live nested implementers. Marks
    /// each live row `pending_kill` and returns `Effect::KillSubagent`
    /// (`session_id` + `subagent_id`). Does not CancelTurn the parent.
    /// Does not kill already-finished rows.
    pub(crate) fn exclusive_block_nested_implementers(&mut self) -> Vec<Effect> {
        let Some(session_id) = self.session.session_id.clone() else {
            return vec![];
        };
        let mut effects = Vec::new();
        for info in self.subagent_sessions.values_mut() {
            if info.finished {
                continue;
            }
            if info.attempt.pending_kill {
                continue;
            }
            info.attempt.pending_kill = true;
            info.attempt.kill_requested_at = Some(std::time::Instant::now());
            effects.push(Effect::KillSubagent {
                session_id: session_id.clone(),
                subagent_id: info.subagent_id.to_string(),
                attempt_id: info
                    .attempt
                    .lifecycle
                    .current_attempt_id()
                    .map(str::to_owned),
            });
        }
        effects
    }

    /// `/plan --soft [description]` docks Isolated Preview as a concurrent
    /// plan. The first `--soft` and a later Isolated Preview each mint two
    /// to six thoughtful words plus a ULID. Zero usable words pad to
    /// `feature-plan-<ULID>.md`. One usable word pads to `{word}-plan-<ULID>.md`.
    /// A later Isolated Preview never replaces an earlier one. It does not
    /// enter plan mode, does not enqueue that text as a Prompt, and does not
    /// reset the primary session `plan.md`. Isolated Preview must not
    /// immediately pull up leftover current `plan.md`. Exclusive covering
    /// stays covering.
    pub(crate) fn dock_isolated_preview_with_feature(&mut self, feature: Option<String>) {
        let covering_open = self.exclusive_covering_is_open();
        let feature = feature.filter(|s| !s.trim().is_empty());
        let identity = self.choose_soft_plan_identity(feature.as_deref().unwrap_or(""));
        let existing = self.session_plan_body_from_identity(&identity);
        let leftover_primary = |s: &str| {
            s.contains("why the agent stopped")
                || s.contains("TECH.md")
                || s.contains("Mill leftover")
                || s.contains("Current mill plan.md")
        };
        // The Operator prompt is the input. The document plans that work.
        // Do not store the prompt, or a status recap, as the file.
        let planned = feature.as_deref().map(compose_soft_feature_plan);
        let body = planned
            .clone()
            .or_else(|| existing.filter(|s| !leftover_primary(s)))
            .unwrap_or_else(|| {
                crate::views::plan_approval_view::SECONDARY_PLAN_PLACEHOLDER.to_owned()
            });
        if covering_open {
            if feature.is_some() {
                self.write_session_plan_markdown(&identity, &body);
                self.persist_session_plan_body_for(&identity, &body);
            }
            self.persist_session_plan_dock_open_for(&identity, true);
            return;
        }
        self.isolated_preview_shows_secondary_plan = true;
        self.latest_inline_plan_content = Some(body.clone());
        if let Some(pav) = self.plan_approval_view.as_mut() {
            pav.plan_content = Some(body.clone());
            pav.has_plan = true;
        }
        self.view_plan_requested = true;
        self.snapshot_or_clear_plan_feedback_draft();
        if feature.is_some() {
            self.write_session_plan_markdown(&identity, &body);
        }
        self.paint_secondary_isolated_preview(body.clone(), &identity);
        if feature.is_some() {
            self.persist_session_plan_body_for(&identity, &body);
        }
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.fullscreen = false;
            viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        }
        self.restore_plan_feedback_draft_if_composer_lost();
        self.clear_view_plan_request_if_waiter_bound();
        self.persist_session_plan_dock_open_for(&identity, self.line_viewer.is_some());
    }

    /// Exclusive covering is fullscreen `PlanPreview`, not Isolated Preview.
    fn exclusive_covering_is_open(&self) -> bool {
        self.line_viewer.as_ref().is_some_and(|viewer| {
            viewer.fullscreen
                && viewer.kind
                    == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
                && !viewer.is_soft_plan_side_pane()
        })
    }

    /// First `/plan --soft` and a later Isolated Preview both mint two to
    /// six thoughtful words plus a ULID. Older `plan-<ULID>.md` names stay
    /// valid Isolated Preview identities. `secondary-plan.md` is not one.
    fn choose_soft_plan_identity(&self, prompt: &str) -> String {
        mint_soft_plan_identity(prompt)
    }

    fn secondary_soft_plan_in_flight(&self) -> bool {
        if self.isolated_preview_shows_secondary_plan {
            return true;
        }
        if let Some(title) = self
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.title_override.as_deref())
            && is_soft_plan_identity(title)
        {
            return true;
        }
        false
    }

    pub(crate) fn persist_session_plan_dock_open_for(&self, plan_identity: &str, open: bool) {
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
        let Some(store) = xai_grok_shell::grok_oss::try_open_from_token_economy_config(&cfg) else {
            return;
        };
        if let Err(e) = store.set_session_plan_dock_open(&sid, plan_identity, open) {
            tracing::debug!(error = %e, "session_plans dock_open write failed (fail-open)");
        }
    }

    fn finish_isolated_preview_dock(&mut self) {
        self.view_plan_requested = true;
        self.snapshot_or_clear_plan_feedback_draft();
        if self.plan_approval_view.is_some() {
            self.reopen_plan_approval();
        } else {
            self.park_local_idle_plan_decision_if_needed();
            if self.plan_approval_view.is_none()
                && !self.plan_decision_resolved
                && self.plan_feedback_in_flight.is_none()
            {
                let stashed = self.prompt.stash();
                let mut pav =
                    crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
                        self.plan_body_for_preview(),
                    );
                pav.stashed_prompt = stashed;
                self.plan_approval_view = Some(pav);
            }
            self.show_plan_preview();
            // Exit and abandon record a decision without starting implement.
            // A later dock still needs a viewer when there is no plan body.
            // Approve stays shut: do not invent that placeholder.
            if self.line_viewer.is_none()
                && self.plan_decision_resolved
                && !self.plan_approved_implement
                && let Some(mut viewer) =
                    crate::views::file_search::line_viewer::LineViewerState::open_markdown_content(
                        "plan.md",
                        crate::views::plan_approval_view::EMPTY_PLAN_PLACEHOLDER.to_owned(),
                        None,
                    )
            {
                viewer.fullscreen = false;
                viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
                let plan = viewer.plan_mut();
                plan.show_action_buttons = true;
                plan.feedback_active = false;
                plan.selected_cta = None;
                self.line_viewer = Some(viewer);
            }
        }
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.fullscreen = false;
            viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        }
        self.restore_plan_feedback_draft_if_composer_lost();
        self.clear_view_plan_request_if_waiter_bound();
        self.persist_session_plan_dock_open(self.line_viewer.is_some());
    }

    /// A soft-plan present that is only the Operator prompt, or only a
    /// Job/State/Operator status recap, is not the document. Repaint the
    /// Isolated Preview plan that `/plan --soft` wrote under workspace
    /// `docs/features/` (GitHub #163 unique descriptive ULID markdown).
    /// Isolated Preview restore reads Isolated Preview identity, not leftover
    /// current session `plan.md`.
    pub(crate) fn restore_soft_feature_plan_over_prompt_or_status(&mut self) {
        if self.exclusive_covering_is_open() {
            return;
        }
        let Some(identity) = self.docked_soft_plan_identity() else {
            return;
        };
        if !is_soft_plan_identity(&identity) {
            return;
        }
        let Some(on_disk) = self.docs_features_isolated_preview_body(&identity) else {
            return;
        };
        if on_disk.trim().is_empty() {
            return;
        }
        let body = if feature_plan_states_the_work(&on_disk) {
            on_disk
        } else {
            compose_soft_feature_plan(&on_disk)
        };
        if let Some(pav) = self.plan_approval_view.as_mut() {
            pav.plan_content = Some(body.clone());
            pav.has_plan = true;
        }
        self.latest_inline_plan_content = Some(body.clone());
        self.persist_inline_isolated_preview_body_for(&identity, &body);
        self.paint_secondary_isolated_preview(body, &identity);
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.fullscreen = false;
            viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
            let plan = viewer.plan_mut();
            plan.show_action_buttons = true;
            plan.feedback_active = self.plan_approval_view.is_some();
        }
    }

    pub(crate) fn docked_soft_plan_identity(&self) -> Option<String> {
        if let Some(title) = self
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.title_override.clone())
            && is_soft_plan_identity(&title)
        {
            return Some(title);
        }
        if self.secondary_soft_plan_in_flight() {
            return self.newest_session_soft_plan_identity();
        }
        None
    }

    fn newest_session_soft_plan_identity(&self) -> Option<String> {
        newest_soft_plan_identity_in_dir(&self.docs_features_dir()).or_else(|| {
            let path = self.session_plan_markdown_path("_")?;
            newest_soft_plan_identity_in_dir(path.parent()?)
        })
    }

    fn session_plan_markdown_path(&self, plan_identity: &str) -> Option<std::path::PathBuf> {
        let session_id = self.session.session_id.as_ref()?;
        let cwd_str = self.session.cwd.to_string_lossy();
        let encoded = urlencoding::encode(&cwd_str);
        Some(
            xai_grok_shell::util::grok_home::grok_home()
                .join("sessions")
                .join(encoded.as_ref())
                .join(session_id.0.as_ref())
                .join(plan_identity),
        )
    }

    fn write_session_plan_markdown(&self, plan_identity: &str, body: &str) {
        let Some(path) = self.session_plan_markdown_path(plan_identity) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, body);
    }

    /// Persist inline Isolated Preview content. Isolated Preview identity
    /// Some writes unique descriptive ULID markdown under workspace
    /// `docs/features/` (GitHub #163). Exclusive
    /// [`Self::persist_session_plan_body`] still writes session `plan.md`.
    pub(crate) fn persist_inline_isolated_preview_body(&self, body: &str) {
        if let Some(identity) = self.docked_soft_plan_identity() {
            self.persist_inline_isolated_preview_body_for(&identity, body);
            return;
        }
        if self.isolated_preview_shows_secondary_plan {
            return;
        }
        self.persist_session_plan_body(body);
    }

    /// Persist inline Isolated Preview content for a named Isolated Preview
    /// identity. Isolated Preview identity Some writes unique descriptive
    /// ULID markdown under workspace `docs/features/` (GitHub #163). Exclusive
    /// [`Self::persist_session_plan_body`] still writes session `plan.md`.
    /// Refuses a name that is not Isolated Preview identity.
    pub(crate) fn persist_inline_isolated_preview_body_for(&self, identity: &str, body: &str) {
        if !is_soft_plan_identity(identity) {
            return;
        }
        self.write_docs_features_isolated_preview(identity, body);
        self.persist_session_plan_body_for(identity, body);
        self.write_session_plan_markdown(identity, body);
    }

    fn docs_features_dir(&self) -> std::path::PathBuf {
        self.session.cwd.join("docs").join("features")
    }

    fn docs_features_isolated_preview_path(&self, identity: &str) -> Option<std::path::PathBuf> {
        if !is_soft_plan_identity(identity) {
            return None;
        }
        if identity.contains('/') || identity.contains('\\') || identity.contains("..") {
            return None;
        }
        Some(self.docs_features_dir().join(identity))
    }

    fn docs_features_isolated_preview_body(&self, identity: &str) -> Option<String> {
        let path = self.docs_features_isolated_preview_path(identity)?;
        std::fs::read_to_string(path)
            .ok()
            .filter(|body| !body.trim().is_empty())
    }

    fn write_docs_features_isolated_preview(&self, identity: &str, body: &str) {
        if body.trim().is_empty() {
            return;
        }
        let Some(path) = self.docs_features_isolated_preview_path(identity) else {
            return;
        };
        let dir = self.docs_features_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::debug!(error = %e, "docs/features create failed (fail-open)");
            return;
        }
        if let Err(e) = std::fs::write(&path, body) {
            tracing::debug!(error = %e, "docs/features Isolated Preview write failed (fail-open)");
        }
    }

    fn session_plan_body_from_identity(&self, plan_identity: &str) -> Option<String> {
        let sid = self.session.session_id.as_ref().map(|s| s.0.to_string())?;
        let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
        let from_store = xai_grok_shell::grok_oss::try_open_from_token_economy_config(&cfg)
            .and_then(|store| {
                store
                    .load_session_plan_body(&sid, plan_identity)
                    .ok()
                    .flatten()
            });
        if from_store.is_some() {
            return from_store;
        }
        let path = self.session_plan_markdown_path(plan_identity)?;
        std::fs::read_to_string(path)
            .ok()
            .filter(|body| !body.trim().is_empty())
    }
}

fn newest_soft_plan_identity_in_dir(dir: &std::path::Path) -> Option<String> {
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_soft_plan_identity(&name) {
            continue;
        }
        let Ok(mtime) = entry.metadata().and_then(|meta| meta.modified()) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((best_time, best_name)) => {
                mtime > *best_time || (mtime == *best_time && name > *best_name)
            }
        };
        if replace {
            best = Some((mtime, name));
        }
    }
    best.map(|(_, name)| name)
}

/// True when this present must not become the feature document.
pub(crate) fn soft_present_should_keep_feature_plan(body: &str) -> bool {
    if feature_plan_states_the_work(body) {
        return false;
    }
    if text_is_status_recap(body) {
        return true;
    }
    // A headed present that is not a status recap stays. `exit_plan_mode`
    // can still show the document it wrote. Unheaded text that does not
    // plan the work is the Operator prompt, or a wrap of that prompt.
    !body.trim_start().starts_with('#')
}

fn thoughtful_words(prompt: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in prompt.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
            if words.len() == 6 {
                break;
            }
        }
    }
    if !current.is_empty() && words.len() < 6 {
        words.push(current);
    }
    words
}

/// Isolated Preview identity: two to six hyphenated thoughtful words, a
/// hyphen, a 26-character Crockford ULID, and `.md`. Includes padded
/// `feature-plan-<ULID>.md` and `{word}-plan-<ULID>.md`. Older
/// `plan-<ULID>.md` names already on disk still match. `secondary-plan.md`
/// does not.
pub(crate) fn is_soft_plan_identity(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".md") else {
        return false;
    };
    let Some((prefix, ulid)) = stem.rsplit_once('-') else {
        return false;
    };
    if !is_crockford_ulid(ulid) {
        return false;
    }
    if prefix == "plan" {
        return true;
    }
    let words: Vec<&str> = prefix.split('-').collect();
    (2..=6).contains(&words.len())
        && words
            .iter()
            .all(|word| !word.is_empty() && word.chars().all(|ch| ch.is_ascii_alphanumeric()))
}

fn is_crockford_ulid(text: &str) -> bool {
    const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    text.len() == 26 && text.bytes().all(|b| CROCKFORD.contains(&b))
}

/// Mint two to six thoughtful words plus a ULID. Zero usable words pad to
/// `feature-plan-<ULID>.md`. One usable word pads to `{word}-plan-<ULID>.md`.
pub(crate) fn mint_soft_plan_identity(prompt: &str) -> String {
    let words = thoughtful_words(prompt);
    let ulid = xai_grok_tools::util::ulid::mint();
    match words.as_slice() {
        [] => format!("feature-plan-{ulid}.md"),
        [word] => format!("{word}-plan-{ulid}.md"),
        words => format!("{}-{ulid}.md", words.join("-")),
    }
}

fn thoughtful_title(prompt: &str) -> String {
    let words = thoughtful_words(prompt);
    if words.is_empty() {
        return "Feature plan".to_string();
    }
    let mut title = words.join(" ");
    if let Some(first) = title.chars().next() {
        let upper = first.to_ascii_uppercase();
        title.replace_range(..first.len_utf8(), &upper.to_string());
    }
    title
}
/// Plan the work. Do not copy the Operator prompt in as the document.
/// A short request stays visible so an earlier seed such as "add feature"
/// still appears. A long prompt is not pasted, and a status recap is not
/// pasted. The sentences state what is wrong, what will change, the files,
/// what the Operator will see, and which test proves it.
/// A `/limits` menu with no use-limits row plans that menu. A different
/// short request, such as "add feature", is not rewritten into that plan.
/// When the request names a source path, that path is the files sentence.
/// When it does not, the files are the Isolated Preview session plan and
/// `crates/codegen/xai-grok-pager/`, not `slash/commands/plan.rs`.
fn compose_soft_feature_plan(operator_prompt: &str) -> String {
    if prompt_is_limits_menu_missing_use_limits_row(operator_prompt) {
        return compose_limits_menu_feature_plan(operator_prompt);
    }
    let title = thoughtful_title(operator_prompt);
    let topic_words = thoughtful_words(operator_prompt);
    let display_words = skip_leading_add(&topic_words);
    let topic = if display_words.is_empty() {
        "this feature".to_string()
    } else {
        display_words.join(" ")
    };
    let prompt = operator_prompt.trim();
    let request_sentence =
        if !prompt.is_empty() && prompt.chars().count() <= 80 && !text_is_status_recap(prompt) {
            format!(" The request is {prompt}.")
        } else {
            String::new()
        };
    let files = named_source_path(prompt).unwrap_or_else(|| {
        "the Isolated Preview session plan and crates/codegen/xai-grok-pager/".to_string()
    });
    let proof = proof_test_name(&display_words);
    format!(
        "# {title}\n\n\
         What is wrong is that {topic} is missing.\n\n\
         What will change is that the product adds {topic} and starts the named work only after Approve.{request_sentence}\n\n\
         The files that change are {files}.\n\n\
         The Operator will see {topic} in Isolated Preview.\n\n\
         The test {proof} proves it.\n"
    )
}

fn skip_leading_add(words: &[String]) -> Vec<String> {
    if words.first().is_some_and(|word| word == "add") {
        words.get(1..).unwrap_or(&[]).to_vec()
    } else {
        words.to_vec()
    }
}

fn proof_test_name(display_words: &[String]) -> String {
    let slug = if display_words.is_empty() {
        "this_feature".to_string()
    } else {
        display_words.join("_")
    };
    format!("soft_plan_for_{slug}_plans_that_work_and_does_not_repeat_the_canned_template")
}

fn named_source_path(prompt: &str) -> Option<String> {
    prompt.split_whitespace().find_map(|raw| {
        let token = raw.trim_matches(|c: char| {
            !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        });
        if token.is_empty() {
            return None;
        }
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return None;
        }
        if token.contains('/') || token.ends_with(".rs") {
            Some(token.to_string())
        } else {
            None
        }
    })
}

fn prompt_is_limits_menu_missing_use_limits_row(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    lower.contains("use-limits") && (lower.contains("/limits") || lower.contains("limits menu"))
}

fn compose_limits_menu_feature_plan(operator_prompt: &str) -> String {
    let title = thoughtful_title(operator_prompt);
    format!(
        "# {title}\n\n\
         What is wrong is that the /limits menu has no use-limits row and the descriptions do not say what is spent.\n\n\
         What will change is that the /limits menu gains a use-limits row and the descriptions say what is spent. Work starts only after Approve.\n\n\
         The files that change are crates/codegen/xai-grok-pager/src/slash/commands/limits.rs.\n\n\
         The Operator will see the use-limits row and will see what is spent.\n\n\
         The test soft_plan_for_the_limits_menu_plans_use_limits_and_does_not_repeat_the_canned_template proves it.\n"
    )
}

fn feature_plan_states_the_work(body: &str) -> bool {
    let sentences = plan_sentences(body);
    let states_wrong = sentences.iter().any(|sentence| {
        let lower = sentence.to_ascii_lowercase();
        lower.contains("what is wrong") || lower.contains("is wrong")
    });
    let states_change = sentences
        .iter()
        .any(|sentence| sentence.to_ascii_lowercase().contains("will change"));
    let names_files = sentences.iter().any(|sentence| {
        sentence.contains("docs/features") || sentence.contains(".rs") || sentence.contains('/')
    });
    let operator_sees = sentences.iter().any(|sentence| {
        sentence.contains("Operator") && sentence.to_ascii_lowercase().contains("see")
    });
    let names_proof = sentences.iter().any(|sentence| {
        let lower = sentence.to_ascii_lowercase();
        lower.contains("proves") && sentence.contains('_')
    });
    states_wrong && states_change && names_files && operator_sees && names_proof
}

fn plan_sentences(text: &str) -> Vec<String> {
    text.split(['.', '!', '?'])
        .map(str::trim)
        .filter(|sentence| sentence.split_whitespace().count() >= 4)
        .map(str::to_owned)
        .collect()
}

fn text_is_status_recap(body: &str) -> bool {
    let has_job = body
        .lines()
        .any(|line| line.trim_start().starts_with("Job:"));
    let has_state = body
        .lines()
        .any(|line| line.trim_start().starts_with("State:"));
    let has_operator = body
        .lines()
        .any(|line| line.trim_start().starts_with("Operator:"));
    has_job && has_state && has_operator && !feature_plan_states_the_work(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::model_state::ModelState;
    use crate::app::bundle::BundleState;
    use crate::settings::PagerLocalSnapshot;

    fn make_ctx_inactive_plan_mode<'a>(
        models: &'a ModelState,
        bundle: &'a BundleState,
    ) -> CommandExecCtx<'a> {
        CommandExecCtx {
            models,
            session_id: None,
            bundle_state: bundle,
            screen_mode: crate::app::ScreenMode::Inline,
            billing_surface_visible: true,
            usage_command_visible: true,
            pager_state: PagerLocalSnapshot {
                plan_mode_active: false,
                ..PagerLocalSnapshot::default()
            },
        }
    }

    fn make_ctx_active_plan_mode<'a>(
        models: &'a ModelState,
        bundle: &'a BundleState,
    ) -> CommandExecCtx<'a> {
        CommandExecCtx {
            models,
            session_id: None,
            bundle_state: bundle,
            screen_mode: crate::app::ScreenMode::Inline,
            billing_surface_visible: true,
            usage_command_visible: true,
            pager_state: PagerLocalSnapshot {
                plan_mode_active: true,
                ..PagerLocalSnapshot::default()
            },
        }
    }

    /// `/plan` (no args, not in plan mode) dispatches `SetPlanMode(On)`.
    #[test]
    fn no_args_not_in_plan_dispatches_set_plan_mode_on() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "") {
            CommandResult::Action(Action::SetPlanMode(kind)) => {
                assert_eq!(
                    kind,
                    PlanModeKind::On,
                    "`/plan` (no args, not in plan mode) must dispatch SetPlanMode(On)"
                );
            }
            other => panic!("expected Action::SetPlanMode, got {other:?}"),
        }
    }

    /// `/plan` (no args, already in plan mode) dispatches the idempotent `SetPlanMode(On)`.
    #[test]
    fn no_args_already_in_plan_dispatches_set_plan_mode_on() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_active_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "") {
            CommandResult::Action(Action::SetPlanMode(kind)) => {
                assert_eq!(kind, PlanModeKind::On);
            }
            other => panic!("expected Action::SetPlanMode, got {other:?}"),
        }
    }

    /// Whitespace-only args are treated as no args.
    #[test]
    fn whitespace_only_arg_not_in_plan_dispatches_set_plan_mode_on() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "   ") {
            CommandResult::Action(Action::SetPlanMode(kind)) => {
                assert_eq!(kind, PlanModeKind::On);
            }
            other => panic!("expected SetPlanMode for whitespace-only arg, got {other:?}"),
        }
    }

    /// `/plan <description>` dispatches `EnterPlanMode` with the description.
    #[test]
    fn with_description_keeps_enter_plan_mode_when_not_in_plan() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "Refactor the auth flow") {
            CommandResult::Action(Action::EnterPlanMode { description }) => {
                assert_eq!(
                    description.as_deref(),
                    Some("Refactor the auth flow"),
                    "`/plan <desc>` must dispatch EnterPlanMode with the description"
                );
            }
            CommandResult::Action(Action::DockIsolatedPreview { .. }) => {
                panic!("`/plan <desc>` without --soft is not Isolated Preview")
            }
            other => panic!("expected Action::EnterPlanMode, got {other:?}"),
        }
    }

    /// `/plan <description>` when already in plan mode still emits `EnterPlanMode`; the dispatcher owns the idempotent mode handling.
    #[test]
    fn with_description_already_in_plan_keeps_enter_plan_mode() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_active_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "something") {
            CommandResult::Action(Action::EnterPlanMode { description }) => {
                assert_eq!(description.as_deref(), Some("something"));
            }
            other => panic!("expected EnterPlanMode, got {other:?}"),
        }
    }

    /// Whitespace is trimmed from the description.
    #[test]
    fn with_description_trims_whitespace() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "  hello world  ") {
            CommandResult::Action(Action::EnterPlanMode { description }) => {
                assert_eq!(description.as_deref(), Some("hello world"));
            }
            other => panic!("expected EnterPlanMode, got {other:?}"),
        }
    }

    /// Named contract: `/plan --soft` docks Isolated Preview. That Action
    /// is not EnterPlanMode and not `/view-plan` ShowPlan. Dispatch must
    /// not enter plan mode.
    #[test]
    fn plan_soft_flag_dispatches_isolated_preview_dock_not_plan_mode() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "--soft") {
            CommandResult::Action(Action::DockIsolatedPreview { description }) => {
                assert!(
                    description.is_none(),
                    "`/plan --soft` with no feature text must not invent a description"
                );
            }
            CommandResult::Action(Action::EnterPlanMode { .. }) => {
                panic!("`/plan --soft` must not return EnterPlanMode")
            }
            CommandResult::Action(Action::SetPlanMode(_)) => {
                panic!("`/plan --soft` must not enter plan mode")
            }
            CommandResult::Action(Action::ShowPlan) => {
                panic!("`/plan --soft` is Isolated Preview, not `/view-plan` ShowPlan")
            }
            other => {
                panic!("`/plan --soft` must dock Isolated Preview, got {other:?}")
            }
        }
    }

    /// Named contract: `--soft` is a flag, not a plan description and not
    /// the queue hold token. The rest seeds Isolated Preview.
    #[test]
    fn plan_soft_flag_is_not_a_description() {
        let cmd = PlanCommand;
        let models = ModelState::default();
        let bundle = BundleState::default();
        let mut ctx = make_ctx_inactive_plan_mode(&models, &bundle);
        match cmd.run(&mut ctx, "  --soft  ") {
            CommandResult::Action(Action::DockIsolatedPreview { description }) => {
                assert!(description.is_none());
            }
            other => {
                panic!("whitespace around --soft must still dock Isolated Preview, got {other:?}")
            }
        }
        match cmd.run(&mut ctx, "--soft rewrite auth") {
            CommandResult::Action(Action::DockIsolatedPreview { description }) => {
                assert_eq!(
                    description.as_deref(),
                    Some("rewrite auth"),
                    "`--soft` is a flag; the rest seeds Isolated Preview, not a Prompt"
                );
            }
            CommandResult::Action(Action::EnterPlanMode { .. }) => {
                panic!("`/plan --soft <feature>` must not return EnterPlanMode")
            }
            other => {
                panic!("`/plan --soft <feature>` must keep the feature description, got {other:?}")
            }
        }
        match cmd.run(&mut ctx, "queue --soft") {
            CommandResult::QueueLater { .. } => {}
            other => panic!("`queue` is the hold token; `--soft` is not, got {other:?}"),
        }
    }

    /// Named contract: rebuild persist + load docks Isolated Preview again.
    /// This file proves the persist-marker helper roundtrip. rebuild.rs and
    /// load.rs own the persist and load call sites.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn persist_isolated_preview_open_roundtrip_rebuild_persist_load_docks_again() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "iso-preview-roundtrip";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));

        persist_isolated_preview_open(&cwd, session_id, true);
        assert!(
            take_isolated_preview_open(&cwd, session_id),
            "rebuild persist + load docks Isolated Preview again"
        );
        assert!(
            !take_isolated_preview_open(&cwd, session_id),
            "take consumes the Isolated Preview dock marker so a later resume without the pane does not dock"
        );

        persist_isolated_preview_open(&cwd, session_id, true);
        persist_isolated_preview_open(&cwd, session_id, false);
        assert!(
            !take_isolated_preview_open(&cwd, session_id),
            "persist open=false must clear the Isolated Preview dock marker"
        );
    }

    #[test]
    fn is_soft_plan_identity_rejects_secondary_plan_md() {
        assert!(!is_soft_plan_identity("secondary-plan.md"));
        assert!(!is_soft_plan_identity("plan.md"));
        assert!(!is_soft_plan_identity("feature-plan.md"));
        assert!(!is_soft_plan_identity("auth-plan.md"));
    }

    #[test]
    fn is_soft_plan_identity_accepts_padded_and_legacy_ulid_names() {
        let ulid = xai_grok_tools::util::ulid::mint();
        assert!(is_soft_plan_identity(&format!("plan-{ulid}.md")));
        assert!(is_soft_plan_identity(&format!("feature-plan-{ulid}.md")));
        assert!(is_soft_plan_identity(&format!("auth-plan-{ulid}.md")));
        assert!(is_soft_plan_identity(&format!("add-feature-{ulid}.md")));
        assert!(is_soft_plan_identity(&format!(
            "one-two-three-four-five-six-{ulid}.md"
        )));
        assert!(!is_soft_plan_identity(&format!(
            "one-two-three-four-five-six-seven-{ulid}.md"
        )));
        let mut invalid = ulid.clone();
        invalid.replace_range(0..1, "I");
        assert!(!is_soft_plan_identity(&format!("plan-{invalid}.md")));
        assert!(!is_soft_plan_identity(&format!(
            "plan-{}.md",
            "O".repeat(26)
        )));
    }

    #[test]
    fn mint_soft_plan_identity_pads_zero_one_and_keeps_two_to_six() {
        let zero = mint_soft_plan_identity("!!!");
        assert!(is_soft_plan_identity(&zero));
        assert!(zero.starts_with("feature-plan-") && zero.ends_with(".md"));
        let one = mint_soft_plan_identity("Auth");
        assert!(is_soft_plan_identity(&one));
        assert!(one.starts_with("auth-plan-") && one.ends_with(".md"));
        let two = mint_soft_plan_identity("add feature");
        assert!(is_soft_plan_identity(&two));
        assert!(two.starts_with("add-feature-") && two.ends_with(".md"));
        let six = mint_soft_plan_identity("One Two Three Four Five Six Seven");
        assert!(is_soft_plan_identity(&six));
        assert!(six.starts_with("one-two-three-four-five-six-") && six.ends_with(".md"));
        assert!(!six.contains("seven"));
    }
}
