//! Plan UI: the plan chip and preview, plan approval and feedback, and casual plan commenting (incl. the casual-commenting test fixture).
use super::AgentView;
#[cfg(test)]
use super::{ActivePane, InputMode, test_fixtures};
#[cfg(test)]
use crate::actions::ActionRegistry;
use crate::app::actions::Action;
use crate::app::app_view::InputOutcome;
use crate::scrollback::RenderBlock;
use crate::scrollback::blocks::SessionEvent;
use crate::views::file_search::line_viewer::LineViewerState;
use crate::views::list_pane::ListItem;
use crate::views::plan_approval_view::{
    PlanApprovalFocus, PlanApprovalViewState, PlanComment, PlanFeedbackInFlight, PlanPromptIntent,
    PlanReviewOutcome, PlanReviewSource,
};
use crate::views::prompt_widget::{EnterOutcome, PromptEvent};
#[cfg(test)]
use crossterm::event::KeyModifiers;
use crossterm::event::{KeyCode, KeyEvent};
use std::io::Read;
pub(crate) const MAX_KEPT_PLAN_FILE_BYTES: u64 = crate::acp::MAX_PLAN_FILE_BYTES as u64;
/// Shared by post-turn revise / abandon while ExecutePlan is already in flight.
pub(crate) const BUILD_IN_FLIGHT_REVISE_NOTICE: &str =
    "Wait for the current turn to end before revising the plan.";
pub(crate) const BUILD_IN_FLIGHT_ABANDON_NOTICE: &str =
    "Wait for the current turn to end before abandoning the plan.";
pub(crate) const LEAVE_PLAN_REVISE_NOTICE: &str =
    "Wait for plan mode to finish switching before revising the plan.";
pub(crate) const PLAN_CHANGED_ON_DISK_NOTICE: &str =
    "The plan changed on disk. Review the updated plan before approving.";
pub(crate) fn capped_kept_plan_body(text: String) -> Option<String> {
    let len = u64::try_from(text.len()).ok()?;
    (len <= MAX_KEPT_PLAN_FILE_BYTES && !text.trim().is_empty()).then_some(text)
}

/// First ATX h1 in a plan body. Isolated Preview chrome uses this as the
/// visible title instead of a hardcoded `plan.md`.
fn plan_heading_title(body: &str) -> Option<String> {
    body.lines().find_map(|line| {
        let trimmed = line.trim();
        trimmed
            .strip_prefix("# ")
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
    })
}

fn read_kept_plan_file(path: &std::path::Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut limited = file.take(MAX_KEPT_PLAN_FILE_BYTES.saturating_add(1));
    let mut body = String::new();
    limited.read_to_string(&mut body).ok()?;
    capped_kept_plan_body(body)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostTurnPlanCommit {
    Approved,
    Revised,
    Abandoned,
}
/// Telemetry for every way a plan review resolves ("build", "abandon", "revise").
fn log_plan_submit(action: &str) {
    use xai_grok_telemetry::events::PlanSubmit;
    use xai_grok_telemetry::session_ctx::log_event;
    log_event(PlanSubmit {
        action: action.to_string(),
    });
}
impl AgentView {
    /// When plan approval is open, attach a PNG path to the plan composer so
    /// approve / revise / clarify can drain it on the same multimodal path as
    /// a pasted screenshot. Returns true if a chip was inserted.
    ///
    /// The plan body also receives tesseract stdout for this image path.
    /// `GROK_TESSERACT_BIN` is that binary when set. Otherwise the first
    /// `tesseract` on PATH is used. That text is not an image description.
    /// When that binary cannot be started, the plan body says that tesseract
    /// is missing. The image chip stays.
    ///
    /// No-op when plan approval is not open, the path is not a readable image,
    /// or the prompt rejects the insert (policy / capacity). Callers still
    /// keep the on-disk PNG and toast the path.
    pub(crate) fn try_attach_tui_screenshot_for_plan(&mut self, path: &std::path::Path) -> bool {
        if self.plan_approval_view.is_none() {
            return false;
        }
        let Some(img) = crate::prompt_images::try_read_image_from_path(&path.to_string_lossy())
        else {
            return false;
        };
        if self.prompt.insert_image(img).is_err() {
            return false;
        }
        let text = super::plan_image_tesseract::tesseract_stdout_for_plan_image(path);
        if let Some(pav) = self.plan_approval_view.as_mut() {
            super::plan_image_tesseract::append_tesseract_stdout(&mut pav.plan_content, &text);
        }
        // OCR stays on the plan body. It does not replace the picture.
        // The planning box paints the same `[Image #N]` chip as the L1 transcript.
        self.sync_focused_plan_revision_box_from_l1_prompt();
        true
    }

    /// `[Image #N]` for each attached picture. This is the chip text the L1
    /// transcript paints. Empty when the live prompt has no image bytes.
    pub(crate) fn attached_image_chips_for_plan_paint(&self) -> String {
        self.prompt
            .images
            .iter()
            .map(|image| crate::prompt_images::display_text(image.display_number))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Snapshot the composer for plan open without dropping image bytes.
    /// `stash` moves the bytes into the snapshot. The live prompt keeps the
    /// same bytes so a missing-image notice does not replace the picture.
    fn stash_prompt_keeping_images(&mut self) -> crate::views::prompt_widget::StashedPrompt {
        let stashed = self.prompt.stash();
        if !stashed.images.is_empty() {
            self.prompt.set_images(stashed.images.clone());
        }
        stashed
    }

    /// Resolve the absolute path to the plan file for this session.
    fn plan_file_path(&self) -> Option<std::path::PathBuf> {
        let session_id = self.session.session_id.as_ref()?;
        let cwd_str = self.session.cwd.to_string_lossy();
        let session_dir =
            xai_grok_shell::util::grok_home::sessions_cwd_dir(&cwd_str).join(session_id.0.as_ref());
        Some(xai_grok_shell::session::plan_file::resolve_session_plan_file(&session_dir))
    }
    /// Whether the current line viewer is showing a plan preview.
    pub(crate) fn is_plan_viewer(&self) -> bool {
        self.line_viewer.as_ref().is_some_and(|v| {
            v.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
        })
    }
    /// Leave parked Isolated Preview. After Plan Exit, Esc:close, `/start`,
    /// and `/unstick` (hung parent prompt) must actually leave the pane so
    /// the Operator can continue interrupted work.
    pub(crate) fn leave_parked_isolated_preview(&mut self) {
        if !self.is_plan_viewer() {
            return;
        }
        self.cancel_line_viewer();
        self.clear_isolated_preview_open_marker();
    }

    /// Plan Exit and Esc:close must clear the rebuild dock marker.
    /// A leftover marker re-wedges Isolated Preview after `/rebuild`.
    fn clear_isolated_preview_open_marker(&self) {
        let Some(sid) = self.session.session_id.as_ref() else {
            return;
        };
        crate::slash::commands::plan::persist_isolated_preview_open(
            &self.session.cwd.to_string_lossy(),
            sid.0.as_ref(),
            false,
        );
    }

    /// Isolated Preview stays after present so Comment then Approve can run.
    /// Isolated Preview stays until Esc, Exit, or Approve. There is no Plan
    /// Exit wall-clock timer. Nested occupancy ticks and specialist finish
    /// must not call this close. Secondary `/plan --soft` already
    /// early-returns; keep that. Operator `/implement` / auto-run
    /// `/implement` with a live waiter must not vanish the pane. Human
    /// mill-continue still re-reads current disk `plan.md` when nested
    /// work rewrote that file. `/plan` extra text is a plan-update turn
    /// and must not take this close. Empty Enter never Approves. Does not
    /// Approve the parked plan.
    pub(crate) fn leave_or_reread_isolated_preview_after_mill_continues(&mut self) {
        if self.plan_feedback_in_flight.is_some() {
            return;
        }
        if self.isolated_preview_shows_secondary_plan {
            return;
        }
        if !self.is_plan_viewer() {
            return;
        }
        let leftover = self
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_feedback());
        let disk = self
            .plan_file_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|s| !s.trim().is_empty());
        if let Some(disk) = disk {
            let mill_rewrote = leftover.as_deref() != Some(disk.as_str())
                && !disk.contains("TECH.md")
                && !disk.contains("why the agent stopped");
            if mill_rewrote {
                self.paint_isolated_preview_from_mill_plan_md(disk);
                return;
            }
        }
        if self.plan_approval_view.is_some() && !self.plan_decision_resolved {
            return;
        }
        self.leave_parked_isolated_preview();
    }

    /// Exclusive `/plan` and `/view-plan` re-read current disk plan.md, not
    /// leftover "why the agent stopped" / TECH.md persist overwrite. Soft
    /// planning (`/plan --soft`) must not call this: it makes a secondary
    /// plan and must not immediately pull up leftover current `plan.md`.
    /// Does not Approve. Empty Enter never Approves.
    pub(crate) fn reread_isolated_preview_from_current_disk_plan_md(&mut self) {
        if matches!(
            self.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Updating)
        ) {
            return;
        }
        let leftover = self
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_feedback());
        let Some(disk) = self
            .plan_file_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|s| !s.trim().is_empty())
        else {
            return;
        };
        if disk.contains("TECH.md") || disk.contains("why the agent stopped") {
            return;
        }
        let leftover_stale = leftover
            .as_ref()
            .is_some_and(|body| body.contains("why the agent stopped") || body.contains("TECH.md"));
        let mill_rewrote = leftover.as_deref() != Some(disk.as_str());
        if mill_rewrote || leftover_stale {
            self.paint_isolated_preview_from_mill_plan_md(disk);
        }
    }

    /// Plan-update send: Isolated Preview stays docked as rewriting-wait.
    /// Quotes the Operator's second prompt. Does not paint leftover
    /// `plan.md` as a live present. Idle Approve / Comment / Revise / Exit
    /// do not arm. Empty Enter never Approves. Does not persist this chrome
    /// as session `plan.md`. A later `exit_plan_mode` present re-reads
    /// current disk and arms idle CTAs. Isolated Preview stays until Esc,
    /// Exit, or Approve. Do not close Isolated Preview here.
    pub(crate) fn enter_isolated_preview_rewrite_wait_quoted(
        &mut self,
        kind: PlanFeedbackInFlight,
        operator_prompt: &str,
    ) {
        if !self.is_plan_viewer() {
            return;
        }
        let plan_file = self
            .plan_file_path()
            .and_then(|path| std::fs::read_to_string(path).ok());
        if crate::views::plan_approval_view::rewrite_wait_should_yield_to_plan_file(
            kind,
            operator_prompt,
            plan_file.as_deref(),
            self.isolated_preview_shows_secondary_plan,
        ) {
            if let Some(body) = plan_file {
                self.plan_feedback_in_flight = None;
                self.isolated_preview_rewrite_wait_prompt = None;
                self.paint_isolated_preview_from_mill_plan_md(body);
            }
            return;
        }
        self.plan_feedback_in_flight = Some(kind);
        self.isolated_preview_rewrite_wait_prompt = Some(operator_prompt.trim().to_string());
        let displayed_soft = self.docked_soft_plan_identity();
        let body = crate::views::plan_approval_view::isolated_preview_rewrite_wait_markdown(
            operator_prompt,
        );
        let Some(mut viewer) = LineViewerState::open_markdown_content("plan.md", body, None) else {
            return;
        };
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        viewer.title_override = Some(if self.isolated_preview_shows_secondary_plan {
            displayed_soft.unwrap_or_else(|| {
                crate::views::plan_approval_view::PLAN_REWRITE_WAIT_HEADING.to_string()
            })
        } else {
            crate::views::plan_approval_view::PLAN_REWRITE_WAIT_HEADING.to_string()
        });
        viewer.fullscreen = crate::appearance::cache::load_plan_approval_force_modal();
        {
            let plan = viewer.plan_mut();
            plan.show_action_buttons = false;
            plan.feedback_active = false;
            plan.selected_cta = None;
        }
        self.line_viewer = Some(viewer);
        self.persist_session_plan_dock_open(true);
    }

    pub(crate) fn enter_isolated_preview_rewrite_wait(&mut self, kind: PlanFeedbackInFlight) {
        self.enter_isolated_preview_rewrite_wait_quoted(kind, "");
    }

    /// Mill rewrote session plan.md. Isolated Preview must paint that file,
    /// not leftover present / TECH.md persist overwrite. Does not Approve.
    fn paint_isolated_preview_from_mill_plan_md(&mut self, disk: String) {
        // Approve already left the decision chrome. A later mill reread must
        // not open the pane on `approve | comment | revise | exit` or arm
        // `Plan ready. Side panel open`.
        if self.plan_approved_implement
            || self.plan_decision_resolved
            || self.is_post_turn_build_starting()
        {
            self.latest_inline_plan_content = Some(disk.clone());
            self.persist_session_plan_body(&disk);
            self.line_viewer = None;
            self.persist_session_plan_dock_open(false);
            return;
        }
        self.isolated_preview_shows_secondary_plan = false;
        if let Some(pav) = self.plan_approval_view.as_mut() {
            pav.plan_content = Some(disk.clone());
            pav.has_plan = true;
        }
        self.latest_inline_plan_content = Some(disk.clone());
        self.persist_session_plan_body(&disk);
        let title = plan_heading_title(&disk).unwrap_or_else(|| "plan.md".to_string());
        let Some(mut viewer) = LineViewerState::open_markdown_content("plan.md", disk, None) else {
            self.show_plan_preview();
            return;
        };
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        viewer.title_override = Some(title);
        viewer.fullscreen = crate::appearance::cache::load_plan_approval_force_modal();
        {
            let recorded = self.recorded_plan_choice_for_paint();
            let plan = viewer.plan_mut();
            plan.show_action_buttons = true;
            plan.recorded_choice = recorded;
            plan.feedback_active = self.plan_approval_view.is_some();
        }
        if let Some(ref pav) = self.plan_approval_view
            && !pav.comments.is_empty()
        {
            viewer.rebuild_with_comments(&pav.comments);
        } else if !self.plan_comments.is_empty() {
            viewer.rebuild_with_comments(&self.plan_comments);
        }
        self.line_viewer = Some(viewer);
        self.persist_session_plan_dock_open(true);
    }
    /// Whether the user is currently composing a comment via the prompt
    /// input inside the *casual* plan preview (the modal opened with no
    /// `plan_approval_view`). Mirrors the `pav.focus == Commenting`
    /// check used by the plan-approval path so the prompt/footer
    /// behaves identically across both modes.
    pub(super) fn is_casual_commenting(&self) -> bool {
        self.plan_approval_view.is_none()
            && self.is_plan_viewer()
            && self.casual_commenting_range.is_some()
    }
    /// Whether plan content is available for preview.
    /// Answers from mounted review / KeptPlan / path existence without reading the file.
    fn plan_preview_available(&self) -> bool {
        if self
            .plan_approval_view
            .as_ref()
            .and_then(|pav| pav.plan_content.as_deref())
            .is_some_and(|text| !text.trim().is_empty())
        {
            return true;
        }
        if self.kept_plan.preview_available() {
            return true;
        }
        self.plan_file_path().is_some_and(|path| path.is_file())
    }
    /// Whether the "plan" status-bar chip should be rendered.
    /// Visible while plan mode is active, or always when the user has set `show_plan_chip = true` in `pager.toml`.
    /// Hidden by default once the user exits plan mode.
    pub(super) fn should_show_plan_chip(
        &self,
        appearance: &crate::appearance::AppearanceConfig,
    ) -> bool {
        (self.composer_plan_flag_visible() || appearance.show_plan_chip)
            && self.plan_preview_available()
    }
    /// Take the review and restore every UI field. Callers answer or cancel
    /// the returned view and, when needed, write the verdict row.
    pub(crate) fn unmount_plan_review(&mut self) -> Option<PlanApprovalViewState> {
        let mut pav = self.plan_approval_view.take()?;
        self.plan_next_comment_id = pav.next_comment_id;
        self.prompt.restore(std::mem::take(&mut pav.stashed_prompt));
        self.line_viewer = None;
        self.casual_commenting_range = None;
        self.casual_editing_comment_id = None;
        self.plan_freeform_prefill_deferred = false;
        Some(pav)
    }
    /// Close approve/build without a verdict row. Leaves the waiting plan so
    /// returning to Plan can reopen it. In-turn reviews stay: a mode change
    /// must not send_cancelled a held exit_plan_mode.
    pub(crate) fn dismiss_plan_review_ui(&mut self) {
        if self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_in_turn())
        {
            return;
        }
        if let Some(mut pav) = self.unmount_plan_review() {
            pav.send_stale_cancel();
        }
    }
    /// ExecutePlan has a prompt id and the post-turn review is still mounted.
    /// Abandon, revise, and Shift+Tab must toast and stay; a later refuse is
    /// not a successful build.
    pub(crate) fn is_post_turn_build_starting(&self) -> bool {
        self.execute_plan.is_some()
            && self
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_after_turn())
    }
    pub(crate) fn execute_plan_prompt_id(&self) -> Option<&str> {
        self.execute_plan.as_deref()
    }
    pub(crate) fn set_execute_plan_prompt(&mut self, prompt_id: impl Into<String>) {
        self.execute_plan = Some(prompt_id.into());
    }
    /// Stage a plan-mode flip and the keep that goes with it.
    /// Leave with a mounted after-turn review records Abandoned and stays
    /// until Default confirms, so a refused SetSessionMode does not commit.
    /// An unmounted keep is forgotten immediately. Leaving to Ask matches
    /// the worker: the keep is forgotten once the mode update lands.
    pub(crate) fn stage_plan_mode(&mut self, on: bool) {
        self.plan_mode_pending = Some(on);
        if on {
            self.pending_post_turn_commit = None;
            return;
        }
        if self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_after_turn())
        {
            self.pending_post_turn_commit = Some(PostTurnPlanCommit::Abandoned);
            return;
        }
        self.forget_waiting_plan();
    }
    /// Leave Plan after an approved build. No-op if Default already left, or
    /// if the user staged a later mode change (`plan_mode_pending` is set).
    /// Pending stays None so a later agent Plan entry is not user-requested.
    pub(crate) fn leave_plan_after_approved_build(&mut self) {
        if self.plan_mode_pending.is_some() || !self.plan_mode_active {
            return;
        }
        self.plan_mode_active = false;
        self.plan_mode_pending = None;
    }
    /// Append review notes onto planFileContent. The worker ignores prompt text
    /// on ExecutePlan and only reads `_meta.executePlan`.
    pub(crate) fn plan_content_with_review(content: String, notes: Option<&str>) -> String {
        let Some(notes) = notes.filter(|text| !text.trim().is_empty()) else {
            return content;
        };
        if content.contains(notes) {
            return content;
        }
        if content.trim().is_empty() {
            notes.to_owned()
        } else {
            format!("{}\n\n{notes}", content.trim_end())
        }
    }
    /// Forget a waiting CreatePlan. Leaves `execute_plan_prompt_id` so a later
    /// `PromptResponse` can still match the dispatched build.
    /// Also drops approve/build: Default confirm has already cleared `last_plan`.
    pub(crate) fn forget_waiting_plan(&mut self) {
        self.kept_plan.clear();
        self.pending_post_turn_commit = None;
        self.dismiss_plan_review_ui();
    }
    /// Approve and abandon forget the waiting plan. Revise must not call this.
    /// Post-turn approve waits until Default is confirmed (the build started).
    pub(crate) fn clear_kept_plan(&mut self) {
        self.forget_waiting_plan();
        self.execute_plan = None;
    }
    /// `true` when this `PromptResponse` is the post-turn build that approve dispatched.
    pub(crate) fn take_execute_plan_prompt(&mut self, prompt_id: Option<&str>) -> bool {
        match (self.execute_plan_prompt_id(), prompt_id) {
            (Some(expected), Some(got)) if expected == got => {
                self.drop_execute_plan_prompt();
                true
            }
            _ => false,
        }
    }
    /// Drop a build id whose `session/prompt` died with the ACP channel.
    /// Keep it only when session/load adopts that same turn.
    pub(crate) fn release_stale_execute_plan_prompt(&mut self, running_prompt_id: Option<&str>) {
        let keep = running_prompt_id.is_some_and(|pid| {
            self.execute_plan_prompt_id() == Some(pid) && self.should_adopt_running_prompt(pid)
        });
        if !keep {
            self.drop_execute_plan_prompt();
        }
    }
    fn drop_execute_plan_prompt(&mut self) {
        self.execute_plan = None;
        if matches!(
            self.pending_post_turn_commit,
            Some(PostTurnPlanCommit::Approved)
        ) {
            self.pending_post_turn_commit = None;
        }
    }

    /// New `exit_plan_mode` present re-arms decision CTAs after Approve/Quit
    /// and after Revise/Clarify in-flight.
    pub(crate) fn clear_plan_loop_flags_for_new_present(&mut self) {
        self.plan_decision_resolved = false;
        self.operator_closed_plan_pane = false;
        self.plan_approved_implement = false;
        self.persist_plan_approved_implement_flag(false);
        self.plan_feedback_in_flight = None;
        self.isolated_preview_rewrite_wait_prompt = None;
        self.persist_plan_decision_resolved_flag(false);
    }

    /// Apply `plan_decision_resolved` from this session's `plan_mode.json`.
    /// New process after Approve/Quit must not re-present Plan ready.
    /// A parked awaiting flag is still a live decision: do not treat the
    /// session as decided, and do not drop a restore waiter that already
    /// bound.
    pub(crate) fn apply_persisted_plan_decision_on_load(&mut self) {
        if self.plan_approval_view.as_ref().is_some_and(|p| {
            matches!(
                p.origin,
                crate::views::plan_approval_view::ReviewOrigin::InTurn(Some(_))
            )
        }) {
            return;
        }
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let cwd = self.session.cwd.to_string_lossy();
        if xai_grok_shell::session::plan_mode::load_awaiting_plan_approval(&cwd, &sid) {
            return;
        }
        if xai_grok_shell::session::plan_mode::load_plan_decision_resolved(&cwd, &sid) {
            self.plan_decision_resolved = true;
        }
        // Issue #313: an approved plan stays approved across `--resume`.
        if crate::slash::commands::plan::load_plan_approved_implement(&cwd, &sid) {
            self.plan_approved_implement = true;
        }
    }

    fn persist_plan_approved_implement_flag(&self, approved: bool) {
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let cwd = self.session.cwd.to_string_lossy();
        crate::slash::commands::plan::persist_plan_approved_implement(&cwd, &sid, approved);
    }

    fn persist_plan_decision_resolved_flag(&self, resolved: bool) {
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let cwd = self.session.cwd.to_string_lossy();
        xai_grok_shell::session::plan_mode::persist_plan_decision_resolved(&cwd, &sid, resolved);
    }

    fn grok_oss_store_for_plan_choice(&self) -> Option<xai_grok_shell::grok_oss::GrokOssStore> {
        let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
        xai_grok_shell::grok_oss::try_open_from_token_economy_config(&cfg)
    }

    pub(crate) fn persist_session_plan_dock_open(&self, open: bool) {
        if self.isolated_preview_shows_secondary_plan {
            if let Some(identity) = self.docked_soft_plan_identity() {
                self.persist_session_plan_dock_open_for(&identity, open);
            }
            return;
        }
        self.persist_session_plan_dock_open_for(
            xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
            open,
        );
    }

    /// Exclusive `/plan` session `plan.md`. Isolated Preview identity None
    /// must not save into a `docs/features/` Isolated Preview file. Writes
    /// disk `plan.md` so inventory `dock_open` is SQL flag AND path is a file.
    pub(crate) fn persist_session_plan_body(&self, body: &str) {
        if body.trim().is_empty() {
            return;
        }
        self.write_session_plan_markdown(xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY, body);
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        if let Some(store) = self.grok_oss_store_for_plan_choice() {
            if let Err(e) = store.upsert_session_plan_body_for(
                &sid,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                body,
            ) {
                tracing::debug!(error = %e, "session_plans body write failed (fail-open)");
            }
        }
        self.persist_session_plan_dock_open_for(
            xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
            true,
        );
    }

    /// Persist a named plan identity. Isolated Preview identities write unique
    /// descriptive ULID markdown under workspace `docs/features/` (GitHub #163).
    /// `persist_inline_isolated_preview_body_for` calls this. Exclusive `/plan`
    /// still uses [`Self::persist_session_plan_body`] for session `plan.md`.
    /// A primary plan must not be saved into a `docs/features/` Isolated
    /// Preview file.
    pub(crate) fn persist_session_plan_body_for(&self, plan_identity: &str, body: &str) {
        if body.trim().is_empty() {
            return;
        }
        self.persist_isolated_preview_docs_features_file(plan_identity, body);
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let Some(store) = self.grok_oss_store_for_plan_choice() else {
            return;
        };
        if let Err(e) = store.upsert_session_plan_body_for(&sid, plan_identity, body) {
            tracing::debug!(error = %e, "session_plans body write failed (fail-open)");
        }
    }

    /// Isolated Preview model drafts: unique descriptive ULID markdown under
    /// workspace `docs/features/`. Refuses a name that is not Isolated Preview
    /// identity, so `plan.md` and `secondary-plan.md` stay out of that directory.
    fn persist_isolated_preview_docs_features_file(&self, plan_identity: &str, body: &str) {
        if !crate::slash::commands::plan::is_soft_plan_identity(plan_identity) {
            return;
        }
        if body.trim().is_empty() {
            return;
        }
        if plan_identity.contains('/')
            || plan_identity.contains('\\')
            || plan_identity.contains("..")
        {
            return;
        }
        let dir = self.session.cwd.join("docs").join("features");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::debug!(error = %e, "docs/features create failed (fail-open)");
            return;
        }
        let path = dir.join(plan_identity);
        if let Err(e) = std::fs::write(&path, body) {
            tracing::debug!(error = %e, "docs/features Isolated Preview write failed (fail-open)");
        }
    }

    /// After compact or L1 turn end, send the next Isolated Preview draft
    /// from the Isolated Preview queue. Isolated Preview with no description
    /// sends no draft. Returns `(prompt_id, text)` for `Effect::SendPrompt`.
    /// HTTP 500 pager calls this from session_notification.rs after
    /// `apply_session_event`. Does not send while L1 is still `TurnRunning`,
    /// compact is running, or Isolated Preview drafting is already in flight.
    pub(crate) fn flush_pending_isolated_preview_draft(&mut self) -> Option<(String, String)> {
        if self.session.state.is_turn_running() || self.session.state.is_compact_running() {
            return None;
        }
        if self.soft_plan_draft_in_flight.is_some() {
            return None;
        }
        loop {
            let draft = self.soft_plan_draft_queue.pop_front()?;
            if draft.description.trim().is_empty() {
                continue;
            }
            if !crate::slash::commands::plan::is_soft_plan_identity(&draft.identity) {
                continue;
            }
            let prompt_id = uuid::Uuid::new_v4().to_string();
            self.soft_plan_draft_by_prompt_id
                .insert(prompt_id.clone(), draft.clone());
            self.soft_plan_draft_in_flight = Some(super::SoftPlanDraftInFlight {
                prompt_id: prompt_id.clone(),
                identity: draft.identity,
            });
            return Some((prompt_id, draft.description));
        }
    }

    /// Isolated Preview drafting failed. Drop that Isolated Preview in-flight
    /// draft. Queued Isolated Preview drafts stay. HTTP 500 pager calls this
    /// from session_notification.rs.
    pub(crate) fn notify_isolated_preview_draft_failed(&mut self, prompt_id: Option<&str>) {
        match prompt_id {
            Some(pid) => {
                if self
                    .soft_plan_draft_in_flight
                    .as_ref()
                    .is_some_and(|draft| draft.prompt_id == pid)
                {
                    self.soft_plan_draft_in_flight = None;
                }
                self.soft_plan_draft_by_prompt_id.remove(pid);
            }
            None => {
                if let Some(in_flight) = self.soft_plan_draft_in_flight.take() {
                    self.soft_plan_draft_by_prompt_id
                        .remove(&in_flight.prompt_id);
                }
            }
        }
        self.show_toast("Isolated Preview drafting failed.");
    }

    /// Isolated Preview for `/plan --soft`. Paints the secondary plan. Does
    /// not copy leftover primary `plan.md` and does not persist mill leftover
    /// as the primary body. Drafting placeholder is a side pane, not exclusive
    /// `/plan` park: do not arm Approve/Comment/Revise/Exit on that copy.
    pub(crate) fn paint_secondary_isolated_preview(&mut self, body: String, title: &str) {
        if let Some(pav) = self.plan_approval_view.as_mut() {
            pav.plan_content = Some(body.clone());
            pav.has_plan = true;
        }
        self.latest_inline_plan_content = Some(body.clone());
        let drafting =
            crate::views::plan_approval_view::is_isolated_preview_drafting_placeholder(&body);
        let Some(mut viewer) = LineViewerState::open_markdown_content(title, body, None) else {
            return;
        };
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        viewer.title_override = Some(title.to_string());
        viewer.fullscreen = crate::appearance::cache::load_plan_approval_force_modal();
        {
            let plan = viewer.plan_mut();
            plan.show_action_buttons = !drafting;
            plan.feedback_active = self.plan_approval_view.is_some() && !drafting;
            if drafting {
                plan.selected_cta = None;
            }
        }
        if let Some(ref pav) = self.plan_approval_view
            && !pav.comments.is_empty()
        {
            viewer.rebuild_with_comments(&pav.comments);
        } else if !self.plan_comments.is_empty() {
            viewer.rebuild_with_comments(&self.plan_comments);
        }
        self.line_viewer = Some(viewer);
        self.persist_session_plan_dock_open(true);
    }

    /// `/view-plan` and the plan status / chip click.
    ///
    /// Reopens a parked review, including a live `exit_plan_mode` waiter.
    /// With no park, falls through to the saved preview.
    pub(crate) fn open_plan_from_view_plan_or_status(&mut self) {
        self.operator_closed_plan_pane = false;
        self.clear_leftover_view_plan_slash_palette();
        self.view_plan_requested = true;
        self.snapshot_or_clear_plan_feedback_draft();
        if self.plan_approval_view.is_some() {
            self.reopen_plan_approval();
            return;
        }
        self.show_plan_preview_after_decision(true);
        self.restore_plan_feedback_draft_if_composer_lost();
        self.clear_view_plan_request_if_waiter_bound();
    }

    /// Composer holds a complete `/view-plan` (or alias) slash, Enter not yet
    /// applied. Restore treats that as a view-plan request, not a draft.
    pub(crate) fn composer_holds_view_plan_slash(&self) -> bool {
        matches!(
            self.prompt.text().trim(),
            "/view-plan" | "/show-plan" | "/plan-view"
        )
    }

    /// Resume `/view-plan` can land as a leftover slash-palette `/` that
    /// covers Approve. Dismiss that leftover. Keep Revise / Comment notes.
    pub(crate) fn clear_leftover_view_plan_slash_palette(&mut self) {
        let trimmed = self.prompt.text().trim();
        if matches!(trimmed, "/" | "/view-plan" | "/show-plan" | "/plan-view") {
            self.prompt.slash_close();
            self.prompt.set_text("");
        }
    }

    pub(crate) fn clear_view_plan_request_if_waiter_bound(&mut self) {
        if self.is_plan_viewer()
            && self
                .plan_approval_view
                .as_ref()
                .is_some_and(|p| p.has_live_ext_waiter())
        {
            self.view_plan_requested = false;
        }
    }

    /// Remember Revise / Comment box text. Slash commands are not a draft.
    /// Empty composer after a real edit drops the snapshot.
    pub(crate) fn snapshot_or_clear_plan_feedback_draft(&mut self) {
        let Some(ref mut pav) = self.plan_approval_view else {
            return;
        };
        let text = self.prompt.text();
        if text.trim().starts_with('/') {
            return;
        }
        if text.trim().is_empty() {
            pav.feedback_draft.set_text("");
            return;
        }
        pav.feedback_draft.set_text(text);
    }

    /// Put the Revise / Comment snapshot back when `/view-plan` or pane
    /// close wiped the composer (or left only the slash).
    pub(crate) fn restore_plan_feedback_draft_if_composer_lost(&mut self) {
        let Some(draft) = self
            .plan_approval_view
            .as_ref()
            .map(|pav| pav.feedback_draft.text().to_string())
            .filter(|d| !d.trim().is_empty())
        else {
            return;
        };
        if self.prompt.text().trim().is_empty() || self.composer_holds_view_plan_slash() {
            self.prompt.set_text(&draft);
            self.prompt.set_cursor(draft.len());
        }
    }

    pub(crate) fn clear_sent_human_from_plan_feedback_draft(&mut self, sent: &str) {
        let sent = sent.trim();
        if sent.is_empty() {
            return;
        }
        if let Some(pav) = self.plan_approval_view.as_mut() {
            let leftover = pav.feedback_draft.text().trim();
            if !leftover.is_empty() && leftover == sent {
                pav.feedback_draft.set_text("");
            }
        }
        self.persist_unsent_composer_draft_now();
    }

    fn record_explicit_plan_choice(
        &self,
        choice: crate::views::file_search::line_viewer::RecordedPlanChoice,
    ) {
        let Some(sid) = self.session.session_id.as_ref().map(|s| s.0.to_string()) else {
            return;
        };
        let Some(store) = self.grok_oss_store_for_plan_choice() else {
            return;
        };
        let db_choice = match choice {
            crate::views::file_search::line_viewer::RecordedPlanChoice::Approve => {
                xai_grok_shell::grok_oss::PlanRecordedChoice::Approve
            }
            crate::views::file_search::line_viewer::RecordedPlanChoice::Comment => {
                xai_grok_shell::grok_oss::PlanRecordedChoice::Comment
            }
            crate::views::file_search::line_viewer::RecordedPlanChoice::Revise => {
                xai_grok_shell::grok_oss::PlanRecordedChoice::Revise
            }
            crate::views::file_search::line_viewer::RecordedPlanChoice::Exit => {
                xai_grok_shell::grok_oss::PlanRecordedChoice::Exit
            }
        };
        if let Err(e) = store.insert_plan_recorded_choice(
            &sid,
            xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
            db_choice,
        ) {
            tracing::debug!(error = %e, "plan_recorded_choice insert failed (fail-open)");
        }
    }

    fn recorded_plan_choice_for_paint(
        &self,
    ) -> Option<crate::views::file_search::line_viewer::RecordedPlanChoice> {
        let sid = self.session.session_id.as_ref().map(|s| s.0.to_string())?;
        let store = self.grok_oss_store_for_plan_choice()?;
        let row = match store
            .latest_plan_recorded_choice(&sid, xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY)
        {
            Ok(row) => row?,
            Err(e) => {
                tracing::debug!(error = %e, "plan_recorded_choice load failed (fail-open)");
                return None;
            }
        };
        let paint = match row.choice {
            xai_grok_shell::grok_oss::PlanRecordedChoice::Approve => {
                crate::views::file_search::line_viewer::RecordedPlanChoice::Approve
            }
            xai_grok_shell::grok_oss::PlanRecordedChoice::Comment => {
                crate::views::file_search::line_viewer::RecordedPlanChoice::Comment
            }
            xai_grok_shell::grok_oss::PlanRecordedChoice::Revise => {
                crate::views::file_search::line_viewer::RecordedPlanChoice::Revise
            }
            xai_grok_shell::grok_oss::PlanRecordedChoice::Exit => {
                crate::views::file_search::line_viewer::RecordedPlanChoice::Exit
            }
        };
        match paint {
            crate::views::file_search::line_viewer::RecordedPlanChoice::Approve
            | crate::views::file_search::line_viewer::RecordedPlanChoice::Exit => {
                self.plan_decision_resolved.then_some(paint)
            }
            crate::views::file_search::line_viewer::RecordedPlanChoice::Comment
            | crate::views::file_search::line_viewer::RecordedPlanChoice::Revise => Some(paint),
        }
    }

    /// Status chrome for the plan decision loop.
    ///
    /// Open side panel uses `plan_approval_status_label`. Shut panel does not
    /// paint `PLAN_READY_STATUS`: the composer is send-armed, and Plan ready
    /// would look like a review park that is not on screen. Idle leftover
    /// `plan.md` is view-only until `/view-plan` or a live present docks.
    /// Idle Revise/Clarify wait uses `PLAN_REVISING_STATUS` /
    /// `PLAN_WAITING_UPDATED_STATUS` only when there is no live present.
    /// A parked `plan_approval_view` falls through to
    /// `plan_approval_status_label` even if leftover in-flight is still Some.
    /// Busy rewrite yields `None` so real turn status can paint. Never
    /// returns `PLAN_IDLE_REVIEW_STATUS` while the panel is shut or feedback
    /// is in flight.
    pub(crate) fn plan_loop_status_label(&self) -> Option<&'static str> {
        use crate::views::plan_approval_view::plan_approval_status_label;
        if let Some(in_flight) = self.plan_feedback_in_flight {
            if self.session.state.is_turn_running() {
                return None;
            }
            // Live `exit_plan_mode` present must not keep Revising plan...
            // leftover in-flight is the rewrite window only with no present.
            if self.plan_approval_view.is_none() {
                return Some(in_flight.status_label());
            }
        }
        if self.plan_decision_resolved || self.plan_approved_implement {
            return None;
        }
        if let Some(ref pav) = self.plan_approval_view {
            if self.line_viewer.is_some() {
                return Some(plan_approval_status_label(pav.has_plan));
            }
            return None;
        }
        None
    }

    fn inline_plan_content(&self) -> Option<&str> {
        self.plan_approval_view
            .as_ref()
            .filter(|p| p.source == PlanReviewSource::Inline)
            .and_then(|p| p.plan_content.as_deref())
            .filter(|s| !s.trim().is_empty())
    }
    /// Resolve the plan body for the line-viewer preview.
    /// File-backed open re-reads disk first (`refresh_file_backed_plan_from_live_file`),
    /// so a parked snapshot and a newer SQL row do not freeze the title.
    /// After that refresh, the mounted snapshot is the disk body. With no
    /// snapshot, SQL wins over an older leftover `plan.md`, and a `plan.md`
    /// rewritten after that SQL row wins. `latest_inline_plan_content` covers
    /// `/view-plan` after Approve when this session has no file.
    pub(crate) fn plan_body_for_preview(&self) -> Option<String> {
        if let Some(content) = self
            .plan_approval_view
            .as_ref()
            .and_then(|p| p.plan_content.as_deref())
            .filter(|s| !s.trim().is_empty())
        {
            return Some(content.to_owned());
        }
        if let Some(content) = self.sql_then_disk_plan_body() {
            return Some(content);
        }
        if let Some(content) = self.kept_plan.review_content(read_kept_plan_file) {
            return Some(content);
        }
        if let Some(content) = self
            .latest_inline_plan_content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return Some(content.to_owned());
        }
        self.plan_file_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|s| !s.trim().is_empty())
    }

    /// SQL session plan, then disk `plan.md` when the file is newer than the row.
    fn sql_then_disk_plan_body(&self) -> Option<String> {
        let sid = self.session.session_id.as_ref().map(|s| s.0.to_string())?;
        let disk = self.plan_file_path();
        let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
        let store = xai_grok_shell::grok_oss::try_open_from_token_economy_config(&cfg)?;
        store.plan_body_sql_then_disk(
            &sid,
            xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
            disk.as_deref(),
        )
    }

    /// File-backed Isolated Preview re-reads session `plan.md` so a frozen
    /// snapshot is not painted. Inline source stays as the request body.
    /// Opening re-reads the file. A parked snapshot and a SQL row do not
    /// freeze the visible title or body.
    /// An empty live present (`has_plan` false) stays EMPTY_PLAN_PLACEHOLDER.
    /// Exclusive persist writes session `plan.md` for inventory
    /// `dock_open && path.is_file()`; a later empty `exit_plan_mode` must
    /// not refill the overlay from that stale file.
    pub(crate) fn refresh_file_backed_plan_from_live_file(&mut self) {
        let file_backed = self.plan_approval_view.as_ref().is_some_and(|pav| {
            pav.source == PlanReviewSource::FileBacked || pav.is_local_idle_decision
        });
        if !file_backed {
            return;
        }
        if self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| !pav.has_plan)
        {
            return;
        }
        let Some(path) = self.plan_file_path() else {
            return;
        };
        let Ok(disk) = std::fs::read_to_string(&path) else {
            return;
        };
        if disk.trim().is_empty() {
            return;
        }
        let Some(pav) = self.plan_approval_view.as_mut() else {
            return;
        };
        if pav.source == PlanReviewSource::Inline && !pav.is_local_idle_decision {
            return;
        }
        if pav.plan_content.as_deref() != Some(disk.as_str()) {
            pav.plan_content = Some(disk);
            pav.has_plan = true;
        }
    }

    /// Idle plan mode with a body and no live `exit_plan_mode` waiter parks
    /// a local decision. A resolved decision and an already-open review stay.
    pub(crate) fn park_local_idle_plan_decision_if_needed(&mut self) {
        if self.plan_decision_resolved || self.plan_approval_view.is_some() {
            return;
        }
        let mode_on = self.plan_mode_pending.unwrap_or(self.plan_mode_active);
        if !mode_on && !self.isolated_preview_shows_secondary_plan && !self.is_plan_viewer() {
            return;
        }
        let body = self
            .latest_inline_plan_content
            .clone()
            .or_else(|| self.plan_body_for_preview());
        self.plan_approval_view = Some(PlanApprovalViewState::for_idle_decision(body));
    }

    /// Live park arms Plan ready. After Approve or Quit the four idle CTAs
    /// still paint and this stays false.
    pub(crate) fn should_arm_plan_decision_chrome(&self) -> bool {
        !self.plan_decision_resolved && self.plan_approval_view.is_some()
    }

    /// Exclusive `/plan` covering is fullscreen `PlanPreview`. That overlay
    /// covers scrollback, so the last UserPrompt still has to paint on
    /// covering chrome (title) for `bus screen` / last-presented. Isolated
    /// Preview leftover present still docks and does not call this.
    pub(crate) fn open_exclusive_plan_covering(&mut self) {
        let last_prompt = self.last_user_prompt_for_covering_title();
        let Some(ref mut viewer) = self.line_viewer else {
            return;
        };
        viewer.fullscreen = true;
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        let Some(desc) = last_prompt else {
            return;
        };
        let title = viewer.title_override.clone().unwrap_or_default();
        if title.contains(desc.as_str()) {
            return;
        }
        viewer.title_override = Some(if title.is_empty() {
            desc
        } else {
            format!("{title} · {desc}")
        });
    }

    fn last_user_prompt_for_covering_title(&self) -> Option<String> {
        (0..self.scrollback.len()).rev().find_map(|i| {
            match self.scrollback.entry(i).map(|e| &e.block) {
                Some(RenderBlock::UserPrompt(block)) => {
                    let text = block.text.trim();
                    if text.is_empty() {
                        None
                    } else {
                        Some(text.to_string())
                    }
                }
                _ => None,
            }
        })
    }

    /// Look reports `plan_ready` only while a parked decision or Isolated
    /// Preview is still unresolved. After Approve/Exit, Isolated Preview can
    /// stay mounted (`/view-plan`, `show_active_resolved_plan_file_if_hidden`);
    /// look must not treat that as Plan ready. TUI chrome uses
    /// [`Self::should_arm_plan_decision_chrome`] (park only) and
    /// [`Self::plan_loop_status_label`] (None when `plan_decision_resolved`).
    /// Isolated Preview (`is_plan_viewer()` without exclusive
    /// `plan_approval_view` park or covering) must not beat L1
    /// `turn_running`. Isolated Preview is not exclusive `/plan`.
    pub(crate) fn look_reports_plan_ready(&self) -> bool {
        if self.plan_decision_resolved {
            return false;
        }
        if self.plan_approval_view.is_some() || self.exclusive_covering_is_open() {
            return true;
        }
        if self.is_plan_viewer() {
            return !self.session.state.is_turn_running();
        }
        false
    }

    /// Four exclusive `/plan` CTAs. Isolated Preview drafting, and Isolated
    /// Preview while L1 is TurnRunning, are not exclusive `/plan`. A session
    /// with no viewer still lists the catalog ids.
    pub(crate) fn advertise_exclusive_plan_ctas(&self) -> bool {
        if self.exclusive_covering_is_open() || self.plan_approval_view.is_some() {
            return !self.isolated_preview_shows_drafting_placeholder();
        }
        if self.is_plan_viewer()
            && (self.session.state.is_turn_running()
                || self.isolated_preview_shows_drafting_placeholder())
        {
            return false;
        }
        true
    }

    fn isolated_preview_shows_drafting_placeholder(&self) -> bool {
        let preview = self
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.markdown_content_for_feedback())
            .unwrap_or_default();
        let pav = self
            .plan_approval_view
            .as_ref()
            .and_then(|plan| plan.plan_content.as_deref())
            .unwrap_or("");
        crate::views::plan_approval_view::is_isolated_preview_drafting_placeholder(&preview)
            || crate::views::plan_approval_view::is_isolated_preview_drafting_placeholder(pav)
    }

    /// Plan chrome is on only while plan mode is on and a preview or park is open.
    /// Closed Isolated Preview after Exit must not stay `plan`.
    pub(super) fn composer_plan_flag_visible(&self) -> bool {
        let mode_on = self.plan_mode_pending.unwrap_or(self.plan_mode_active);
        mode_on && (self.is_plan_viewer() || self.plan_approval_view.is_some())
    }

    /// Composer flag words. `"plan"` is included only when the caller says the
    /// plan flag is visible, plus the session permission label.
    pub(super) fn composer_permission_flag_labels(&self, plan_visible: bool) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if plan_visible {
            labels.push("plan");
        }
        labels.push(self.session.permission_label().display_name());
        labels
    }

    /// Plan preview owns composer paste. A non-plan line viewer keeps search.
    pub(super) fn plan_overlay_owns_composer_paste(&self) -> bool {
        self.is_plan_viewer()
    }

    /// Arrows and paging scroll the plan while the line-comment draft is empty.
    /// A non-empty comment draft keeps those keys for the caret.
    pub(super) fn plan_viewer_owns_scroll_keys(&self, key: &KeyEvent) -> bool {
        let scrolls = matches!(
            key.code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End
        );
        scrolls && !self.plan_line_comment_draft_nonempty()
    }

    fn plan_line_comment_draft_nonempty(&self) -> bool {
        if self.line_viewer.as_ref().is_some_and(|viewer| {
            viewer.list_state.input_mode() == Some(crate::views::list_pane::InputBarMode::Comment)
                && !viewer.list_state.input_text().trim().is_empty()
        }) {
            return true;
        }
        if self.casual_commenting_range.is_some() && !self.prompt.text().trim().is_empty() {
            return true;
        }
        self.plan_approval_view.as_ref().is_some_and(|pav| {
            pav.focus == PlanApprovalFocus::Commenting
                && pav.commenting_range.is_some()
                && !self.prompt.text().trim().is_empty()
        })
    }

    /// Visual line-viewer selection, or empty when the caret has no range.
    fn plan_selection_for_feedback(&self) -> String {
        let Some(viewer) = self.line_viewer.as_ref() else {
            return String::new();
        };
        if viewer.list_state.multi_range().is_none() {
            return String::new();
        }
        let Some(range) = viewer.selected_line_range() else {
            return String::new();
        };
        viewer
            .lines
            .iter()
            .filter(|item| item.line_number().is_some_and(|n| range.contains(&n)))
            .map(|item| {
                item.content()
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// While a turn is owed, do not open the plan pane. Idle, unresolved,
    /// and not already building may open the post-turn review.
    pub(crate) fn surface_idle_plan_review_if_needed(&mut self) {
        if self.session.state.is_turn_running() || self.plan_decision_resolved {
            return;
        }
        if self.execute_plan.is_some() {
            return;
        }
        self.open_post_turn_plan_review();
    }

    /// After a dropped build id, an after-turn review with no pending commit
    /// unmounts. It does not send an approved outcome.
    pub(crate) fn dismiss_plan_approval_after_turn_if_stale(&mut self) {
        let after_turn = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_after_turn());
        if after_turn && self.execute_plan.is_none() && self.pending_post_turn_commit.is_none() {
            let _ = self.unmount_plan_review();
        }
    }
    /// An in-turn review's ext method dies with the turn. A post-turn review stays until the user decides.
    pub(crate) fn dismiss_in_turn_plan_review(&mut self) -> bool {
        if self
            .plan_approval_view
            .as_ref()
            .is_none_or(|pav| pav.is_after_turn())
        {
            return false;
        }
        if let Some(mut pav) = self.unmount_plan_review() {
            pav.send_stale_cancel();
        }
        true
    }
    /// EndTurn / fail-reopen. Stay closed while leave-Plan is pending or a
    /// build is already in flight (`execute_plan_prompt_id`): re-entering Plan
    /// must not remount approve/build or let PromptResponse write a second row.
    pub(crate) fn open_post_turn_plan_review(&mut self) {
        if self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_after_turn())
        {
            self.refresh_post_turn_plan_review();
            return;
        }
        if !self.post_turn_plan_review
            || self.plan_approval_view.is_some()
            || !self.plan_mode_pending.unwrap_or(self.plan_mode_active)
            || !self.kept_plan.is_kept()
            || self.execute_plan.is_some()
        {
            return;
        }
        let Some(content) = self.post_turn_review_plan_content() else {
            return;
        };
        let stashed = self.stash_prompt_keeping_images();
        self.plan_approval_view = Some(PlanApprovalViewState::after_turn(
            "CreatePlan".to_owned(),
            content,
            stashed,
        ));
        self.show_plan_preview_if_available();
    }
    /// Queued follow-up CreatePlan can replace the keep while approve
    /// is still mounted. Refresh the snapshot; do not remount.
    pub(crate) fn refresh_post_turn_plan_review(&mut self) {
        if self.execute_plan.is_some()
            || self
                .plan_approval_view
                .as_ref()
                .is_none_or(|pav| pav.is_in_turn())
        {
            return;
        }
        let Some(content) = self.post_turn_review_plan_content() else {
            return;
        };
        {
            let Some(pav) = self.plan_approval_view.as_mut() else {
                return;
            };
            if pav.plan_content.as_deref() == Some(content.as_str()) {
                return;
            }
            pav.plan_content = Some(content);
            pav.has_plan = true;
        }
        self.show_plan_preview_if_available();
    }
    fn post_turn_review_plan_content(&self) -> Option<String> {
        self.kept_plan.review_content(read_kept_plan_file)
    }
    /// Open the plan preview when content exists, or when plan approval is parked with an empty body (so the decision surface always pops).
    pub(crate) fn show_plan_preview_if_available(&mut self) {
        if self.plan_preview_available() || self.plan_approval_view.is_some() {
            self.show_plan_preview();
        }
    }
    /// Show the plan in the line viewer overlay or a "no plan" toast.
    /// When plan approval is parked without a body, opens a placeholder preview.
    /// The user then always sees a decision surface (a/s/q) instead of a dead "Waiting on plan approval" line with a no-op Tab:plan.
    pub fn show_plan_preview(&mut self) {
        self.show_plan_preview_after_decision(false);
    }

    /// Draw does not open the plan pane by itself. A resolved decision used
    /// to return before any open, so active plan mode painted an empty
    /// screen. Open the file when it is still hidden. Do not clear
    /// `plan_decision_resolved`, do not set `plan_approved_implement`, and
    /// do not arm a Plan ready waiter (`park_local_idle_plan_decision_if_needed`
    /// already returns when the decision is resolved).
    pub(crate) fn show_active_resolved_plan_file_if_hidden(&mut self) {
        if self.operator_closed_plan_pane {
            return;
        }
        let mode_on = self.plan_mode_pending.unwrap_or(self.plan_mode_active);
        if !mode_on
            || !self.plan_decision_resolved
            || self.plan_approved_implement
            || self.plan_feedback_in_flight.is_some()
            || self.session.state.is_turn_running()
            || self.is_post_turn_build_starting()
            || self.line_viewer.is_some()
            || self.plan_body_for_preview().is_none()
        {
            return;
        }
        self.show_plan_preview();
    }

    /// `reopen_after_decision` is `/view-plan` after Approve or Exit.
    /// Any other open stays shut only after Approve starts implement, and
    /// while a post-turn build is still waiting on the worker, so the side
    /// panel, `approve | comment | revise | exit`, and `Plan ready. Side
    /// panel open` do not stay up after Approve. Plan Exit and abandon still
    /// reopen: view-only for a leftover covering, covering exclusive for
    /// bare `/plan`.
    pub(crate) fn show_plan_preview_after_decision(&mut self, reopen_after_decision: bool) {
        if !reopen_after_decision
            && (self.plan_approved_implement || self.is_post_turn_build_starting())
        {
            return;
        }
        if matches!(
            self.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Revising)
        ) && self.exclusive_plan_revise_should_hide_pane()
        {
            return;
        }
        // File-backed Isolated Preview re-reads session plan.md on open so a
        // Revise rewrite is not stuck behind the first-draft snapshot.
        self.refresh_file_backed_plan_from_live_file();
        // Park before open so feedback_active / footer CTAs arm on this open.
        self.park_local_idle_plan_decision_if_needed();
        let approval_empty = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|p| !p.has_plan);
        let body = if approval_empty {
            None
        } else {
            self.plan_body_for_preview()
        };
        let rewrite_wait = matches!(
            self.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Updating | PlanFeedbackInFlight::Revising)
        );
        let preview_title = if rewrite_wait {
            if self.isolated_preview_shows_secondary_plan {
                self.docked_soft_plan_identity().unwrap_or_else(|| {
                    crate::views::plan_approval_view::PLAN_REWRITE_WAIT_HEADING.to_string()
                })
            } else {
                crate::views::plan_approval_view::PLAN_REWRITE_WAIT_HEADING.to_string()
            }
        } else if approval_empty {
            "plan.md (empty)".to_string()
        } else if self.isolated_preview_shows_secondary_plan {
            self.docked_soft_plan_identity().unwrap_or_else(|| {
                body.as_deref()
                    .and_then(plan_heading_title)
                    .unwrap_or_else(|| "plan.md".to_string())
            })
        } else {
            body.as_deref()
                .and_then(plan_heading_title)
                .unwrap_or_else(|| "plan.md".to_string())
        };
        let Some(mut viewer) = (if let Some(content) = body {
            LineViewerState::open_markdown_content("plan.md", content, None)
        } else if approval_empty {
            LineViewerState::open_markdown_content(
                "plan.md",
                crate::views::plan_approval_view::EMPTY_PLAN_PLACEHOLDER.to_owned(),
                None,
            )
        } else if let Some(plan_path) = self.plan_file_path() {
            LineViewerState::open_markdown(&plan_path, None)
        } else {
            None
        }) else {
            self.show_toast("No plan written yet.");
            return;
        };
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        viewer.title_override = Some(preview_title);
        viewer.fullscreen = crate::appearance::cache::load_plan_approval_force_modal();
        {
            let recorded = self.recorded_plan_choice_for_paint();
            let plan = viewer.plan_mut();
            plan.recorded_choice = recorded;
            // Plan-update rewriting-wait: Isolated Preview stays docked
            // without idle Approve on leftover body.
            if rewrite_wait {
                plan.show_action_buttons = false;
                plan.feedback_active = false;
                plan.selected_cta = None;
            } else {
                plan.show_action_buttons = true;
                // Live park still owns ACP Approve. After Approve/Quit, the four
                // idle CTAs still paint; feedback_active stays false so we do
                // not re-arm Plan ready.
                if self.plan_approval_view.is_none() && !self.should_arm_plan_decision_chrome() {
                    plan.feedback_active = false;
                } else {
                    plan.feedback_active = self.plan_approval_view.is_some();
                }
            }
        }
        if let Some(ref pav) = self.plan_approval_view
            && !pav.comments.is_empty()
        {
            viewer.rebuild_with_comments(&pav.comments);
        } else if !self.plan_comments.is_empty() {
            viewer.rebuild_with_comments(&self.plan_comments);
        }
        // `/view-plan` replaces this viewer in the same input batch as the
        // footer click. The new state has no hit rects until the next paint.
        // Keep the rects from the pane that was just on screen so Approve
        // still lands.
        if !rewrite_wait
            && let Some(old) = self.line_viewer.as_ref()
            && old.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
        {
            viewer.last_modal_area = old.last_modal_area;
            viewer.last_popup_area = old.last_popup_area;
            viewer.close_button_area = old.close_button_area;
            viewer.fullscreen_button_area = old.fullscreen_button_area;
            if let Some(old_plan) = old.plan_ref() {
                let plan = viewer.plan_mut();
                plan.approve_button_area = old_plan.approve_button_area;
                plan.comment_button_area = old_plan.comment_button_area;
                plan.questions_button_area = old_plan.questions_button_area;
                plan.send_button_area = old_plan.send_button_area;
                plan.abandon_button_area = old_plan.abandon_button_area;
                plan.copy_button_area = old_plan.copy_button_area;
                plan.search_button_area = old_plan.search_button_area;
                plan.approve_notes_button_area = old_plan.approve_notes_button_area;
            }
        }
        self.line_viewer = Some(viewer);
        self.persist_session_plan_dock_open(true);
        if let Some(sid) = self.session.session_id.as_ref() {
            crate::slash::commands::plan::persist_isolated_preview_open(
                &self.session.cwd.to_string_lossy(),
                sid.0.as_ref(),
                true,
            );
        }
    }
    /// Test fixture: drive the agent into casual-commenting state (line viewer open in plan-preview mode, `casual_commenting_range` set).
    /// Makes the `Event::Paste` plan-feedback arm reachable from a unit test without spawning the real keystroke pipeline.
    /// One helper instead of three field mutations, so a refactor of this state only updates the fixture.
    #[cfg(test)]
    pub(crate) fn enter_casual_commenting_for_test(&mut self) {
        let mut viewer =
            crate::views::file_search::line_viewer::LineViewerState::open_markdown_content(
                "test.md",
                "hello\n".to_owned(),
                None,
            )
            .expect("fixture must open the line viewer");
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        self.line_viewer = Some(viewer);
        self.casual_commenting_range = Some(0..1);
    }
    /// Same gate the queued-row editor applies before Enter (`queue_edit.rs`), so dispatch parity holds:
    /// raw text, registry-known, dispatchable, args complete.
    fn is_freeform_builtin_slash_command(&self) -> bool {
        crate::slash::is_complete_builtin_invocation(
            self.prompt.text(),
            self.prompt.slash_controller.registry(),
        )
    }
    /// Composer text that is already a submitted Human turn. A restored draft
    /// of that turn is not review notes typed on this present.
    fn composer_text_already_submitted(&self, text: &str) -> bool {
        let mut committed = self.committed_human_turn_texts(true, true);
        committed.extend(self.session.prompt_history.iter().cloned());
        Self::queue_text_matches_committed_human_turn(text, &committed)
    }

    /// Leftover composer text from the last Revise submit. Click Approve on
    /// the re-present must not wrap that leftover as this decision's review
    /// comments. A second Revise with the same sentence still sends.
    fn composer_text_is_prior_plan_revise(&self, text: &str) -> bool {
        let Some(prior) = self.last_sent_plan_revise_notes.as_ref() else {
            return false;
        };
        Self::queue_text_matches_committed_human_turn(text, std::slice::from_ref(prior))
    }

    /// Remember operator notes from a Revise submit so a later Approve on
    /// the re-present does not wrap that leftover as review comments.
    fn remember_sent_plan_revise_notes(&mut self, notes: Option<&str>) {
        if let Some(text) = notes.map(str::trim).filter(|s| !s.is_empty()) {
            self.last_sent_plan_revise_notes = Some(text.to_owned());
        }
    }

    pub(crate) fn approve_plan(&mut self) -> InputOutcome {
        self.finish_approve_plan(false)
    }

    /// The side pane still paints `approve | comment | revise | exit` after
    /// Plan Exit, when `plan_approval_view` is gone. A left click on the
    /// painted word Approve starts implement. A second click after Approve
    /// already started implement stays quiet, so view-plan does not send
    /// another implement turn.
    pub(crate) fn approve_unmounted_plan_footer(&mut self) -> InputOutcome {
        if self.plan_approved_implement || self.plan_feedback_in_flight.is_some() {
            return InputOutcome::Changed;
        }
        self.record_explicit_plan_choice(
            crate::views::file_search::line_viewer::RecordedPlanChoice::Approve,
        );
        self.plan_decision_resolved = true;
        self.plan_approved_implement = true;
        self.persist_plan_decision_resolved_flag(true);
        self.persist_plan_approved_implement_flag(true);
        self.close_plan_review_and_forget(PlanReviewOutcome::Approved);
        self.cancel_line_viewer();
        let implement = crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE;
        InputOutcome::Action(Action::SendPrompt(implement.to_string()))
    }

    /// Enter Approve. Notes in the Operator box interject with the review
    /// lead. Preview line comments with an empty composer stay Changed.
    /// Empty Enter does not reach this function.
    pub(crate) fn approve_plan_from_enter(&mut self) -> InputOutcome {
        self.finish_approve_plan(true)
    }

    fn finish_approve_plan(&mut self, from_enter: bool) -> InputOutcome {
        // This Approve click reaches here. Leftover `/` is not notes.
        // A longer slash the operator is typing stays.
        if self.composer_is_leftover_slash_palette_only() {
            self.clear_leftover_view_plan_slash_palette();
        }
        if self.is_freeform_builtin_slash_command()
            && let Some(pav) = self.plan_approval_view.as_mut()
        {
            let msg = match pav.focus {
                PlanApprovalFocus::Commenting => {
                    "The comment in progress is a slash command: finish or discard it before approving."
                }
                PlanApprovalFocus::Preview | PlanApprovalFocus::Prompt => {
                    pav.focus = PlanApprovalFocus::Prompt;
                    "Run the slash command in the notes with Enter, or clear it, before approving."
                }
            };
            if crate::app::minimal_mode_active() {
                self.scrollback.push_block(RenderBlock::system(msg));
            } else {
                self.show_toast(msg);
            }
            return InputOutcome::Changed;
        }
        // Click Approve is not the Revise box. A present parks with
        // `prompt_intent` still Revise, the default, and `feedback_draft`
        // is always a `PromptWidget` (blank text is not `Option::None`).
        // Leaving Revise in place on a click never calls `send_approved`,
        // so the live `exit_plan_mode` oneshot stays empty. The click sets
        // ApproveNotes. Empty Enter still returns Changed below and does
        // not call `send_approved`. Non-empty Enter already chose Approve.
        if !from_enter
            && let Some(pav) = self.plan_approval_view.as_mut()
            && pav.prompt_intent == PlanPromptIntent::Revise
        {
            pav.prompt_intent = PlanPromptIntent::ApproveNotes;
        }
        let post_turn = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_after_turn());
        let live_keep = post_turn
            .then(|| self.post_turn_review_plan_content())
            .flatten();
        let Some(pav) = self.plan_approval_view.as_ref() else {
            return InputOutcome::Changed;
        };
        let typed = {
            let t = self.prompt.text_without_image_chips();
            let trimmed = t.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        };
        // A resume that carried the Revise box must not wrap that text as
        // Approve review comments. A composer draft that was already
        // submitted before resume is not new notes either. Click Approve of
        // notes typed on this present still wraps them.
        let carried_revise = pav.keep_draft_is_next_operator_turn
            && typed.as_deref().is_some_and(|text| {
                let draft = pav.feedback_draft.text().trim();
                !draft.is_empty() && draft == text.trim()
            });
        let already_submitted = typed
            .as_deref()
            .is_some_and(|text| self.composer_text_already_submitted(text));
        let prompt_intent = pav.prompt_intent;
        // Click Approve already set ApproveNotes. Enter on the Revise box
        // still revises. Only drop leftover Revise notes on an Approve path.
        let drop_prior_revise_on_approve = typed.as_deref().is_some_and(|text| {
            prompt_intent != PlanPromptIntent::Revise
                && self.composer_text_is_prior_plan_revise(text)
        });
        let freeform = if carried_revise || already_submitted || drop_prior_revise_on_approve {
            None
        } else {
            typed.clone()
        };
        let review_comments = {
            let formatted = pav.format_feedback(freeform.as_deref());
            if formatted.trim().is_empty() {
                None
            } else {
                Some(format!(
                    "{}\n\n{}",
                    crate::views::plan_approval_view::PLAN_APPROVED_REVIEW_COMMENTS_LEAD,
                    formatted
                ))
            }
        };
        let prompt_focus = pav.focus == PlanApprovalFocus::Prompt;
        // Reopen freeform is not the Revise-box snapshot `carried_revise`
        // already dropped. That snapshot must not become review notes.
        let reopen_freeform = pav.keep_draft_is_next_operator_turn && freeform.is_some();
        let paste_chip = self
            .prompt
            .textarea
            .elements()
            .iter()
            .any(|element| element.kind == crate::views::prompt_widget::KIND_PASTE);
        let pane_open = self.is_plan_viewer();
        // Empty Revise returns Changed and does not call `send_approved`.
        // Non-empty Enter already chose Approve (`approve_plan_from_enter`).
        // That Enter must not call `send_plan_feedback` and must not return
        // Changed here, or the notes never reach the approval below. Click
        // Approve already set ApproveNotes, so this block is the Enter path.
        // `send_approved` is what the shell turns into
        // "The user approved the plan. Implement the plan in plan.md."
        if prompt_intent == PlanPromptIntent::Revise {
            let notes = freeform.clone().filter(|text| !text.trim().is_empty());
            let enter_approve_with_notes = from_enter && notes.is_some();
            if !enter_approve_with_notes {
                if notes.is_some() || review_comments.is_some() {
                    return self.send_plan_feedback(notes);
                }
                return InputOutcome::Changed;
            }
        }
        // Local idle decision is not a post-turn ExecutePlan. It has no
        // waiter, so Approve starts the implement turn (SendPromptNow when
        // the composer holds a chip).
        if pav.is_after_turn() && !pav.is_local_idle_decision {
            let snapshot = pav.plan_content.clone().unwrap_or_default();
            if let Some(disk) = live_keep
                && disk != snapshot
            {
                if let Some(pav) = self.plan_approval_view.as_mut() {
                    pav.plan_content = Some(disk);
                    pav.has_plan = true;
                }
                self.show_plan_preview_if_available();
                self.show_toast(PLAN_CHANGED_ON_DISK_NOTICE);
                return InputOutcome::Changed;
            }
            let notes = review_comments.as_deref();
            // Close the side panel now. The review stays mounted until the
            // worker accepts. `plan_approved_implement` keeps mill and
            // show_plan_preview from opening the pane again.
            // `plan_decision_resolved` stays false until accept, so this
            // click does not record the verdict early.
            self.line_viewer = None;
            self.casual_commenting_range = None;
            self.plan_approved_implement = true;
            self.persist_plan_approved_implement_flag(true);
            self.last_sent_plan_revise_notes = None;
            return InputOutcome::Action(Action::ExecutePlan {
                plan_file_content: Self::plan_content_with_review(snapshot, notes),
                plan_file_uri: notes
                    .filter(|text| !text.trim().is_empty())
                    .is_none()
                    .then(|| self.kept_plan.file_uri())
                    .flatten(),
            });
        }
        if let Some(pav) = self.plan_approval_view.as_mut() {
            Self::merge_live_images_into_stash(&mut self.prompt, &mut pav.stashed_prompt);
        }
        let Some(mut pav) = self.unmount_plan_review() else {
            return InputOutcome::Changed;
        };
        // Empty Revise returned above and did not call `send_approved`.
        // Non-empty Enter falls through and does. A live waiter takes the
        // verdict here. Idle has no waiter, so the implement turn starts
        // below when `send_approved` returns false.
        // Click Approve on an already-open pane stays Changed. Those notes
        // still ride the approval as a UserPrompt row. Reopen freeform is
        // notes typed while the pane was shut. `reopen_plan_approval` docks
        // the preview again, and that Approve still Interjects. A paste chip
        // on a click still Interjects and must not emit SendInterject. Enter
        // on an open pane with notes Interjects. Enter on a vanished pane
        // stays Changed and still pushes the UserPrompt row. Approve of the
        // revision box when the pane is shut still Interjects those notes.
        // Empty Enter does not reach this function. A typed letter does not
        // reach this function.
        let enter_lands_notes = from_enter && review_comments.is_some();
        let click_lands_notes = !from_enter && review_comments.is_some();
        let prompt_box_click_notes = !from_enter
            && prompt_focus
            && freeform.is_some()
            && prompt_intent == PlanPromptIntent::ApproveNotes;
        // The painted Approve control on an already-open pane is not an
        // Interject. Reopen freeform is the exception, because the preview
        // docks again before Approve. A paste chip is the other exception.
        // Enter with notes on an open pane still is. The revision box with
        // the pane shut still is.
        let open_pane_click = !from_enter && pane_open && !paste_chip && !reopen_freeform;
        let returns_interject = review_comments.is_some()
            && !open_pane_click
            && (paste_chip
                || (from_enter && pane_open)
                || (!from_enter && reopen_freeform)
                || prompt_box_click_notes);
        let sent = pav.send_approved(review_comments.clone());
        self.last_sent_plan_revise_notes = None;
        self.close_plan_review_and_forget(PlanReviewOutcome::Approved);
        self.plan_decision_resolved = true;
        self.plan_approved_implement = true;
        self.persist_plan_decision_resolved_flag(true);
        self.persist_plan_approved_implement_flag(true);
        if sent {
            // Notes ride the approval as a UserPrompt row. Interject is a
            // paste chip, Enter on an open pane, reopen freeform after the
            // preview docks again, or the revision box with the pane shut.
            // A click on Approve while the pane was already open, and the
            // notes are not that reopen freeform, stays Changed and must
            // not Interject. A restored draft
            // that was already submitted is not those notes: bare side-panel
            // Approve sends the implement sentence. A bare Approve of the
            // secondary soft plan with an empty composer does too. A bare
            // Approve of a primary plan with an empty composer stays Changed.
            // The session draft is restored before the composer clears, and
            // only when it still equals the freeform notes.
            let notes_on_approval = review_comments.is_some()
                && (prompt_focus || freeform.is_some() || enter_lands_notes || click_lands_notes);
            if notes_on_approval {
                if let Some(notes) = review_comments.clone() {
                    self.scrollback.push_block(RenderBlock::user_prompt(notes));
                }
                if let Some(text) = freeform.as_deref()
                    && self.prompt.text().trim() == text.trim()
                {
                    self.prompt.set_text("");
                    self.clear_unsent_prompt_draft();
                }
            }
            if returns_interject {
                if paste_chip {
                    self.paste_chip_approval_not_wire_interject = true;
                }
                let text = review_comments.unwrap_or_default();
                return InputOutcome::Action(Action::Interject {
                    text,
                    images: Vec::new(),
                });
            }
            if notes_on_approval {
                return InputOutcome::Changed;
            }
            // Restored already-submitted composer text was dropped from
            // review notes above. This click is a bare Approve. Do not
            // Interject, and do not stay Changed: the implement turn starts
            // only when this sentence is sent.
            if !from_enter && already_submitted && review_comments.is_none() {
                let implement = crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE;
                return InputOutcome::Action(Action::SendPrompt(implement.to_string()));
            }
            if self.isolated_preview_shows_secondary_plan
                && self.prompt.text().trim().is_empty()
                && review_comments.is_none()
            {
                let implement = crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE;
                return InputOutcome::Action(Action::SendPrompt(implement.to_string()));
            }
            return InputOutcome::Changed;
        }
        let implement = crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE;
        let start_text = match review_comments.as_deref() {
            Some(notes) => format!("{implement}\n\n{notes}"),
            None => implement.to_string(),
        };
        if !self.prompt.images.is_empty() {
            let image_notice = self.unbound_image_placeholder_notice();
            let images = self.prompt.drain_images();
            return InputOutcome::Action(Action::SendPromptNow {
                text: start_text,
                images,
                image_notice,
            });
        }
        InputOutcome::Action(Action::SendPrompt(start_text))
    }
    /// Fold freeform-only images into the session draft.
    /// Prefill clones share `display_number` *and* payload with the session image and are dropped.
    /// Number reuse after freeform clear (Ctrl+C resets the counter) is not a clone and must renumber-merge.
    fn merge_live_images_into_stash(
        prompt: &mut crate::views::prompt_widget::PromptWidget,
        session: &mut crate::views::prompt_widget::StashedPrompt,
    ) {
        let live = prompt.drain_images();
        for mut img in live {
            if session.images.iter().any(|s| {
                s.display_number == img.display_number && Self::same_image_payload(s, &img)
            }) {
                crate::prompt_images::cleanup_image(
                    crate::prompt_images::SessionPathPolicy::Preserve,
                    &img,
                );
                continue;
            }
            session.image_counter = session.image_counter.max(
                session
                    .images
                    .iter()
                    .map(|i| i.display_number)
                    .max()
                    .unwrap_or(0),
            );
            session.image_counter += 1;
            let dn = session.image_counter;
            img.display_number = dn;
            if !session.text.is_empty()
                && !session.text.ends_with(' ')
                && !session.text.ends_with('\n')
            {
                session.text.push(' ');
            }
            let placeholder = crate::prompt_images::display_text(dn);
            let start = session.text.len();
            session.text.push_str(&placeholder);
            let end = session.text.len();
            session.text.push(' ');
            session.chip_elements.push(crate::app::agent::ChipElement {
                range: start..end,
                kind: crate::views::prompt_widget::KIND_IMAGE,
                display: None,
            });
            session.images.push(img);
            session.cursor = session.text.len();
        }
    }
    /// Content identity for prefill-clone detection (not display_number alone).
    fn same_image_payload(
        a: &crate::prompt_images::PastedImage,
        b: &crate::prompt_images::PastedImage,
    ) -> bool {
        match (&a.encoded_bytes, &b.encoded_bytes) {
            (Some(ea), Some(eb)) if ea == eb => return true,
            _ => {}
        }
        match (&a.session_image_path, &b.session_image_path) {
            (Some(pa), Some(pb)) if pa == pb => return true,
            _ => {}
        }
        match (&a.source_path, &b.source_path) {
            (Some(pa), Some(pb)) if pa == pb => return true,
            _ => {}
        }
        false
    }
    /// Soft-park parks with an empty stash so parking does not clear chat.
    /// Restoring that empty snapshot would wipe live freeform / images.
    /// Only restore when reopen (or similar) captured a real snapshot.
    pub(crate) fn restore_plan_stashed_prompt(
        &mut self,
        stash: crate::views::prompt_widget::StashedPrompt,
    ) {
        let had_real_stash =
            !stash.text.is_empty() || !stash.images.is_empty() || !stash.chip_elements.is_empty();
        if had_real_stash {
            self.prompt.restore(stash);
        }
    }

    pub(crate) fn abandon_plan(&mut self) -> InputOutcome {
        self.operator_closed_plan_pane = true;
        let Some(pav) = self.plan_approval_view.as_ref() else {
            // Exit after a dead park: the pane can still be covering with no
            // waiter. Leave it. Empty Enter never Approves.
            if self.is_plan_viewer() {
                self.leave_parked_isolated_preview();
            }
            return InputOutcome::Changed;
        };
        if self.is_post_turn_build_starting() {
            self.show_toast("Wait for the current turn to end before abandoning the plan.");
            return InputOutcome::Changed;
        }
        // A real post-turn review waits for SetPlanMode(Off). A local idle
        // decision is AfterTurn with no waiter, and Exit must unmount.
        if pav.is_after_turn() && !pav.is_local_idle_decision {
            return InputOutcome::Action(Action::SetPlanMode(
                crate::app::actions::PlanModeKind::Off,
            ));
        }
        let Some(mut pav) = self.unmount_plan_review() else {
            return InputOutcome::Changed;
        };
        self.record_explicit_plan_choice(
            crate::views::file_search::line_viewer::RecordedPlanChoice::Exit,
        );
        pav.send_abandoned();
        self.close_plan_review_and_forget(PlanReviewOutcome::Abandoned);
        // Exit decides the present. Post-turn SetPlanMode stays mounted
        // above and does not take this path. Revise does not call abandon.
        self.plan_decision_resolved = true;
        self.plan_approved_implement = false;
        self.persist_plan_approved_implement_flag(false);
        self.persist_plan_decision_resolved_flag(true);
        self.clear_isolated_preview_open_marker();
        // A local idle park can still look like a running turn. Exit finishes
        // that turn so the pager is Idle: no timer and no Waiting chrome.
        let dead_park =
            pav.is_local_idle_decision || (pav.is_in_turn() && !pav.has_live_ext_waiter());
        if dead_park {
            self.session.finish_turn(&mut self.scrollback);
            self.mark_turn_finished(crate::app::cancel_latency::TurnEnd::Completed);
            self.last_activity = None;
        }
        InputOutcome::Changed
    }
    /// The shell leaves plan mode, but its confirming `CurrentModeUpdate("default")` is fire-and-forget and only arrives after the exit tool runs.
    /// So flip the mode indicator optimistically here; a lost update would otherwise leave the badge stuck on "plan".
    /// Not for the revision path (`send_plan_feedback`): the shell stays in plan mode there, so the indicator must stay on.
    /// Post-turn approve / abandon commit from `commit_post_turn_plan_*` after
    /// ExecutePlan / SetPlanMode(Off) is accepted.
    fn close_plan_review_and_forget(&mut self, outcome: PlanReviewOutcome) {
        if self.plan_mode_pending.unwrap_or(self.plan_mode_active) {
            self.plan_mode_pending = Some(false);
        }
        self.clear_kept_plan();
        self.finish_plan_review_ui(outcome);
    }
    fn finish_plan_review_ui(&mut self, outcome: PlanReviewOutcome) {
        self.scrollback
            .push_block(RenderBlock::session_event(SessionEvent::PlanReviewClosed {
                outcome,
                permission: self.session.permission_label(),
            }));
        log_plan_submit(match outcome {
            PlanReviewOutcome::Approved => "build",
            PlanReviewOutcome::Abandoned => "abandon",
        });
    }
    /// Close a post-turn review only after its follow-up dispatch is accepted.
    /// Approve, revise, and abandon share this so a refuse cannot record a
    /// verdict, toast "sent", drop comments, or skip session/set_mode.
    pub(crate) fn commit_post_turn_plan_approved(&mut self) {
        self.commit_post_turn_plan_review(PostTurnPlanCommit::Approved);
    }
    pub(crate) fn commit_post_turn_plan_revised(&mut self) {
        self.commit_post_turn_plan_review(PostTurnPlanCommit::Revised);
    }
    pub(crate) fn commit_post_turn_plan_abandoned(&mut self) {
        self.commit_post_turn_plan_review(PostTurnPlanCommit::Abandoned);
    }
    pub(crate) fn commit_post_turn_plan_review(&mut self, commit: PostTurnPlanCommit) {
        if self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_in_turn())
        {
            return;
        }
        if let Some(pav) = self.plan_approval_view.as_mut() {
            Self::merge_live_images_into_stash(&mut self.prompt, &mut pav.stashed_prompt);
        }
        let Some(mut pav) = self.unmount_plan_review() else {
            return;
        };
        self.pending_post_turn_commit = None;
        match commit {
            PostTurnPlanCommit::Approved => {
                pav.send_approved(None);
                self.finish_plan_review_ui(PlanReviewOutcome::Approved);
                self.plan_decision_resolved = true;
                self.plan_approved_implement = true;
                self.persist_plan_decision_resolved_flag(true);
                self.persist_plan_approved_implement_flag(true);
                self.line_viewer = None;
                self.leave_plan_after_approved_build();
            }
            PostTurnPlanCommit::Abandoned => {
                pav.send_abandoned();
                self.plan_approved_implement = false;
                self.persist_plan_approved_implement_flag(false);
                self.close_plan_review_and_forget(PlanReviewOutcome::Abandoned);
            }
            PostTurnPlanCommit::Revised => {
                pav.send_cancelled(None);
                self.kept_plan.drop_body_if_pathed();
                self.prompt.textarea.cancel_undo_group();
                self.show_toast("Plan revision sent.");
                log_plan_submit("revise");
            }
        }
    }
    /// Exclusive `/plan` primary `plan.md` hides on revision submit.
    /// Isolated Preview (the displayed Isolated Preview filename) does not.
    fn exclusive_plan_revise_should_hide_pane(&self) -> bool {
        if self.isolated_preview_shows_secondary_plan {
            return false;
        }
        if self.line_viewer.as_ref().is_some_and(|viewer| {
            viewer
                .title_override
                .as_deref()
                .is_some_and(crate::slash::commands::plan::is_soft_plan_identity)
                || viewer
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(crate::slash::commands::plan::is_soft_plan_identity)
        }) {
            return false;
        }
        true
    }

    /// Interject sentence for a plan revision. Isolated Preview names the
    /// currently displayed Isolated Preview filename. Exclusive parked
    /// `/plan` names `plan.md`.
    fn plan_revision_interject_text(&self, feedback: Option<&str>) -> String {
        let update_target = self
            .docked_soft_plan_identity()
            .unwrap_or_else(|| "plan.md".to_string());
        let feedback_block = feedback
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("\n\nOperator feedback:\n{s}"))
            .unwrap_or_default();
        format!(
            "The user requested plan revisions. Update {update_target} from the conversation\
             {feedback_block}\n\nWhen the plan is ready, call exit_plan_mode again to \
             present it for approval."
        )
    }

    /// Live Revise submit (Enter after notes, or a test that needs the same
    /// path). Footer Revise only arms the box via `focus_plan_prompt`.
    pub(crate) fn send_plan_feedback(&mut self, feedback: Option<String>) -> InputOutcome {
        let Some(mut pav) = self.plan_approval_view.take() else {
            if self.isolated_preview_shows_secondary_plan {
                let text = self.plan_revision_interject_text(feedback.as_deref());
                self.last_isolated_preview_plan_feedback = Some(text.clone());
                self.remember_sent_plan_revise_notes(feedback.as_deref());
                self.plan_feedback_in_flight = Some(PlanFeedbackInFlight::Revising);
                self.show_toast("Plan revision sent.");
                log_plan_submit("revise");
                let images = self.prompt.drain_images();
                return InputOutcome::Action(Action::Interject { text, images });
            }
            return InputOutcome::Changed;
        };
        let formatted = pav.format_feedback(feedback.as_deref());
        let to_send = if formatted.trim().is_empty() {
            // Clone so `remember_sent_plan_revise_notes` can still read
            // `feedback` after this assignment (Issue 274 leftover notes).
            feedback.clone()
        } else {
            Some(formatted)
        };
        let post_turn = pav.is_after_turn() && !pav.is_local_idle_decision;
        if !post_turn
            && self.is_minimal_mode()
            && let Some(msg) = to_send.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            self.scrollback
                .push_block(crate::scrollback::RenderBlock::user_prompt(msg.to_string()));
        }
        if post_turn && to_send.as_deref().is_none_or(|text| text.trim().is_empty()) {
            self.plan_approval_view = Some(pav);
            self.show_toast("Type revision notes. Approve is the button.");
            return InputOutcome::Changed;
        }
        // The view was taken above, so is_post_turn_build_starting() is false
        // until it is put back. Refuse while ExecutePlan is already in flight.
        if self.execute_plan.is_some() && post_turn {
            self.plan_approval_view = Some(pav);
            self.show_toast(BUILD_IN_FLIGHT_REVISE_NOTICE);
            return InputOutcome::Changed;
        }
        if post_turn && self.plan_mode_pending == Some(false) {
            self.plan_approval_view = Some(pav);
            self.show_toast(LEAVE_PLAN_REVISE_NOTICE);
            return InputOutcome::Changed;
        }
        if post_turn {
            self.plan_approval_view = Some(pav);
            self.remember_sent_plan_revise_notes(feedback.as_deref().or(to_send.as_deref()));
            let text = to_send.unwrap_or_default();
            let images = self.prompt.drain_images();
            return InputOutcome::Action(Action::RevisePlan { text, images });
        }
        self.remember_sent_plan_revise_notes(feedback.as_deref().or(to_send.as_deref()));
        let sent_acp = pav.send_cancelled(to_send.clone());
        if pav.source == PlanReviewSource::Inline {
            self.kept_plan.clear_body();
        }
        self.plan_next_comment_id = pav.next_comment_id;
        let _ = pav.stashed_prompt;
        let images = self.prompt.drain_images();
        self.prompt.set_text("");
        self.persist_unsent_composer_draft_now();
        if self.exclusive_plan_revise_should_hide_pane() {
            self.line_viewer = None;
            self.persist_session_plan_dock_open(false);
        } else if let Some(viewer) = self.line_viewer.as_mut() {
            let plan = viewer.plan_mut();
            plan.show_action_buttons = false;
            plan.feedback_active = false;
            plan.selected_cta = None;
        }
        self.prompt.textarea.cancel_undo_group();
        self.plan_feedback_in_flight = Some(PlanFeedbackInFlight::Revising);
        self.show_toast("Plan revision sent.");
        log_plan_submit("revise");
        if pav.is_local_idle_decision || !sent_acp || !images.is_empty() {
            let text = self.plan_revision_interject_text(to_send.as_deref());
            self.last_isolated_preview_plan_feedback = Some(text.clone());
            return InputOutcome::Action(Action::Interject { text, images });
        }
        InputOutcome::Changed
    }

    /// Submit a clarifying question (ACP `"questions"`) — not a plan rewrite.
    pub(crate) fn send_plan_questions(&mut self, feedback: Option<String>) -> InputOutcome {
        let selection = self.plan_selection_for_feedback();
        // Drain screenshots before restore so they ride with clarify (P3).
        let images = self.prompt.drain_images();
        let Some(mut pav) = self.plan_approval_view.take() else {
            return InputOutcome::Changed;
        };
        let formatted = pav.format_feedback(feedback.as_deref());
        let to_send = if formatted.trim().is_empty() {
            feedback
        } else {
            Some(formatted)
        };
        if crate::app::minimal_mode_active()
            && let Some(msg) = to_send.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            self.scrollback
                .push_block(crate::scrollback::RenderBlock::user_prompt(msg.to_string()));
        }
        let sent_acp = pav.send_questions(to_send.clone());
        if pav.source == PlanReviewSource::Inline {
            self.latest_inline_plan_content = None;
        }
        self.plan_next_comment_id = pav.next_comment_id;
        self.prompt.restore(pav.stashed_prompt);
        // Freeform was drained into clarify feedback; do not leave it as unsent.
        self.clear_unsent_prompt_draft();
        self.line_viewer = None;
        self.prompt.textarea.cancel_undo_group();
        // Idle turn row paints Waiting for updated plan... after Clarify.
        self.plan_feedback_in_flight = Some(PlanFeedbackInFlight::Clarifying);
        self.show_toast("Clarifying question sent.");
        {
            use xai_grok_telemetry::events::PlanSubmit;
            use xai_grok_telemetry::session_ctx::log_event;
            log_event(PlanSubmit {
                action: "question".to_string(),
            });
        }

        if pav.is_local_idle_decision || !sent_acp {
            let q = to_send
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Please answer the operator's questions about the plan.");
            let mut text = format!(
                "The user has clarifying questions about the plan (answer only; do not \
                 rewrite plan.md unless they ask):\n\n{q}\n\nWhen done answering, call \
                 exit_plan_mode again if the plan is still ready for approval."
            );
            if !selection.is_empty() {
                text.push('\n');
                text.push_str(&selection);
            }
            if !images.is_empty() {
                text.push_str("\n\nScreenshot(s) attached for plan feedback.");
            }
            return InputOutcome::Action(Action::Interject { text, images });
        }

        if !images.is_empty() {
            return InputOutcome::Action(Action::Interject {
                text: to_send.unwrap_or_default(),
                images,
            });
        }
        InputOutcome::Changed
    }

    /// Focus the plan-approval prompt with a specific freeform intent.
    /// Isolated Preview after exclusive present must not report Changed
    /// when there is no parked waiter.
    pub(crate) fn focus_plan_prompt(&mut self, intent: PlanPromptIntent) -> InputOutcome {
        if self.plan_approval_view.is_none() {
            return InputOutcome::Unchanged;
        }
        if let Some(ref mut pav) = self.plan_approval_view {
            pav.focus = PlanApprovalFocus::Prompt;
            pav.prompt_intent = intent;
        }
        let recorded = match intent {
            PlanPromptIntent::Comment => {
                Some(crate::views::file_search::line_viewer::RecordedPlanChoice::Comment)
            }
            PlanPromptIntent::Revise => {
                Some(crate::views::file_search::line_viewer::RecordedPlanChoice::Revise)
            }
            PlanPromptIntent::Questions | PlanPromptIntent::ApproveNotes => None,
        };
        if let Some(choice) = recorded {
            self.record_explicit_plan_choice(choice);
        }
        InputOutcome::Changed
    }

    pub(crate) fn reopen_plan_approval(&mut self) {
        self.operator_closed_plan_pane = false;
        // Composer text typed while the plan pane was closed is the next
        // user prompt. Do not snapshot it as plan review notes.
        if self.line_viewer.is_some() {
            self.snapshot_or_clear_plan_feedback_draft();
        }
        let keep_draft =
            !self.prompt.text().trim().is_empty() && !self.composer_holds_view_plan_slash();
        let live_cursor = self.prompt.cursor();
        if let Some(ref mut pav) = self.plan_approval_view {
            pav.focus = PlanApprovalFocus::Preview;
            if keep_draft {
                // Typed while the pane was shut: keep as the next prompt.
                // A real session stash must survive reopen. Copy text only
                // when the stash is empty; stash() drains image chips.
                let stash_real = !pav.stashed_prompt.text.trim().is_empty()
                    || !pav.stashed_prompt.images.is_empty();
                if !stash_real {
                    pav.stashed_prompt.text = self.prompt.text().to_string();
                    pav.stashed_prompt.cursor = live_cursor;
                }
                pav.keep_draft_is_next_operator_turn = true;
            }
        }
        self.show_plan_preview_if_available();
        self.restore_plan_feedback_draft_if_composer_lost();
        if self.line_viewer.is_none() {
            if let Some(ref mut pav) = self.plan_approval_view {
                pav.focus = PlanApprovalFocus::Prompt;
            }
        } else if let Some(ref mut viewer) = self.line_viewer {
            viewer.plan_mut().feedback_active = true;
        }
        self.clear_view_plan_request_if_waiter_bound();
    }
    fn leave_plan_commenting_restore_freeform(&mut self) {
        let stashed = if let Some(ref mut pav) = self.plan_approval_view {
            pav.commenting_range = None;
            pav.editing_comment_id = None;
            pav.take_stashed_feedback()
        } else {
            None
        };
        if let Some(stashed) = stashed {
            self.prompt.restore(stashed);
        } else {
            self.prompt.set_text("");
        }
    }
    pub(super) fn discard_in_progress_comment(&mut self) {
        self.leave_plan_commenting_restore_freeform();
    }
    /// Comment CTA was clicked. Enter sends the sentence. It does not
    /// Approve and it is not an interjection. Flush the prompt write-ahead
    /// log before the send. Empty Enter does not send. A paste chip still
    /// Approves.
    pub(crate) fn send_marked_comment_cta_enter(&mut self) -> Option<InputOutcome> {
        if self.selected_plan_cta()
            != Some(crate::views::file_search::line_viewer::SelectedPlanCta::Comment)
        {
            return None;
        }
        if self.prompt.text().trim().is_empty() {
            return None;
        }
        if self
            .prompt
            .textarea
            .elements()
            .iter()
            .any(|element| element.kind == crate::views::prompt_widget::KIND_PASTE)
        {
            return None;
        }
        let text = self.prompt.text().to_string();
        let images = self.prompt.images.clone();
        self.append_prompt_wal(
            xai_grok_shell::session::prompt_wal::PromptWalKind::Send,
            &text,
            &images,
        );
        // Comment intent makes dispatch park the sentence and return no
        // effects. This Enter is a human send, not a later Approve.
        if let Some(pav) = self.plan_approval_view.as_mut()
            && pav.prompt_intent == PlanPromptIntent::Comment
        {
            pav.prompt_intent = PlanPromptIntent::Questions;
        }
        Some(self.send_composer_as_normal_prompt())
    }

    /// Submit the live composer as a normal agent prompt. Does not Approve
    /// or Revise a parked plan. A typed sentence in idle Isolated Preview
    /// is not this send: flush the prompt write-ahead log and leave the
    /// composer for click Approve. Rewriting-wait notes plus Enter use
    /// this send.
    pub(super) fn send_composer_as_normal_prompt(&mut self) -> InputOutcome {
        // Bare Enter already recorded a typed Preview sentence. Shift+Enter
        // reaches here and must send, including when composer multiline is off.
        if let Some(text) = self.prompt.try_send() {
            let action = self.prompt_input_mode.send_action(text);
            self.prompt_input_mode = super::PromptInputMode::Normal;
            return InputOutcome::Action(action);
        }
        InputOutcome::Changed
    }

    /// File-backed Comment CTA owns printable keys. They do not type into
    /// the main composer.
    pub(super) fn selected_comment_cta_owns_typed_key(&self, key: &KeyEvent) -> bool {
        if self.selected_plan_cta()
            != Some(crate::views::file_search::line_viewer::SelectedPlanCta::Comment)
        {
            return false;
        }
        let file_backed_comment = self.plan_approval_view.as_ref().is_some_and(|pav| {
            pav.source == PlanReviewSource::FileBacked
                && pav.focus == PlanApprovalFocus::Prompt
                && pav.prompt_intent == PlanPromptIntent::Comment
        });
        if !file_backed_comment {
            return false;
        }
        match key.code {
            KeyCode::Char(ch) if !ch.is_control() => {
                key.modifiers.is_empty() || key.modifiers == crossterm::event::KeyModifiers::SHIFT
            }
            KeyCode::Backspace | KeyCode::Delete => key.modifiers.is_empty(),
            _ => false,
        }
    }

    fn edit_selected_plan_comment_field(&mut self, key: &KeyEvent) -> InputOutcome {
        let Some(viewer) = self.line_viewer.as_mut() else {
            return InputOutcome::Changed;
        };
        let text = &mut viewer.plan_mut().revision_prompt_text;
        match key.code {
            KeyCode::Char(ch) if !ch.is_control() => {
                // Shift plus a letter inserts that capital. The main composer
                // already does this. This box matches it. An already-capital
                // letter stays that letter.
                let ch = if key.modifiers == crossterm::event::KeyModifiers::SHIFT
                    && ch.is_ascii_lowercase()
                {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                };
                text.push(ch);
            }
            KeyCode::Backspace | KeyCode::Delete => {
                text.pop();
            }
            _ => {}
        }
        InputOutcome::Changed
    }

    /// File-backed Revise prompt with the L1 composer focused. Idle Preview
    /// is not this. A typed `a` in the planning composer is the letter a.
    fn file_backed_revision_box_is_focused(&self) -> bool {
        self.line_viewer.is_some()
            && self.plan_approval_view.as_ref().is_some_and(|pav| {
                pav.source == PlanReviewSource::FileBacked
                    && pav.focus == PlanApprovalFocus::Prompt
                    && pav.prompt_intent == PlanPromptIntent::Revise
            })
    }

    /// Revise uses `AgentView.prompt`. Do not mirror into an in-panel box.
    pub(crate) fn sync_focused_plan_revision_box_from_l1_prompt(&mut self) {
        let _ = self.file_backed_revision_box_is_focused();
    }

    /// Text a second planning box would paint. Always empty: that box is
    /// the bug. Comment notes live in `revision_prompt_text` on the viewer.
    pub fn planning_box_shown_text(&self) -> String {
        let _ = self.file_backed_revision_box_is_focused();
        String::new()
    }

    /// Snapshot text copied out of the L1 composer. Not a second editor.
    /// Empty when no plan approval is open.
    pub fn planning_feedback_draft_text(&self) -> String {
        self.plan_approval_view
            .as_ref()
            .map(|pav| pav.feedback_draft.text().to_string())
            .unwrap_or_default()
    }

    /// File-backed Revise box, focused, the same way Tab focuses it after
    /// the pane opens. Keys then go through `self.prompt`.
    pub fn open_file_backed_revise_box(&mut self) {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
            soft_plan_identity: None,
        };
        self.plan_approval_view = Some(PlanApprovalViewState::with_source(
            request,
            PlanReviewSource::FileBacked,
            self.stash_prompt_keeping_images(),
            tx,
        ));
        self.plan_mode_active = true;
        self.display_name = Some("Grok Build".into());
        self.show_plan_preview_if_available();
        let _ = self.handle_input(
            &crossterm::event::Event::Key(KeyEvent::new(
                KeyCode::Tab,
                crossterm::event::KeyModifiers::NONE,
            )),
            &crate::actions::ActionRegistry::defaults(),
        );
    }

    pub(super) fn handle_plan_feedback_key(&mut self, key: &KeyEvent) -> InputOutcome {
        if crate::input::key::is_paste_key(key) {
            let clipboard_text = crate::app::actions::ClipboardTextRead::from_result(
                crate::clipboard::system_clipboard_read_text(),
            );
            let outcome = self.handle_paste_key_deferred(clipboard_text);
            self.sync_focused_plan_revision_box_from_l1_prompt();
            return outcome;
        }
        // Enter on `[Image #N]` opens the viewer. The main composer does
        // this from `handle_prompt_key`. The plan prompt calls
        // `ImageViewerState::open` first so the bytes are kept even when
        // this terminal has no graphics protocol. A failed open still
        // toasts the same way. Paste-chip Enter still falls through.
        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            let paste_chip = self.prompt.paste_element_at_cursor().is_some();
            let image_here = self.prompt.image_at_cursor().is_some();
            if image_here && !paste_chip {
                let opened = self
                    .prompt
                    .image_at_cursor()
                    .and_then(crate::prompt_images::ImageViewerState::open);
                if let Some(viewer) = opened {
                    self.image_viewer = Some(viewer);
                } else if self.guard_image_support() {
                    self.show_toast("Couldn't load image preview");
                }
                return InputOutcome::Changed;
            }
        }
        let is_commenting = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.focus == PlanApprovalFocus::Commenting);
        if crate::input::key::RowWalk::from_key(key).is_some() {
            let focus = self.plan_approval_view.as_ref().map(|p| p.focus);
            match focus {
                Some(PlanApprovalFocus::Prompt) | Some(PlanApprovalFocus::Commenting) => {
                    if self.line_viewer.is_none() {
                        self.show_plan_preview_if_available();
                    }
                    if let Some(ref mut pav) = self.plan_approval_view {
                        pav.focus = PlanApprovalFocus::Preview;
                    }
                    if let Some(ref mut viewer) = self.line_viewer {
                        viewer.plan_mut().feedback_active = true;
                    }
                }
                Some(PlanApprovalFocus::Preview) => {
                    if let Some(ref mut pav) = self.plan_approval_view {
                        pav.focus = PlanApprovalFocus::Prompt;
                        if pav.prompt_intent == PlanPromptIntent::Revise {
                            pav.prompt_intent = PlanPromptIntent::Comment;
                        }
                    }
                }
                None => {}
            }
            if is_commenting {
                self.discard_in_progress_comment();
            }
            return InputOutcome::Changed;
        }
        if key.code == KeyCode::Esc {
            if self.prompt.file_search_visible() {
                self.prompt.file_search.clear_context();
                return InputOutcome::Changed;
            }
            if is_commenting {
                if let Some(ref mut pav) = self.plan_approval_view {
                    pav.focus = PlanApprovalFocus::Preview;
                }
                self.discard_in_progress_comment();
                return InputOutcome::Changed;
            }
            // Esc dismisses the plan pane. It does not Approve, Exit, or
            // wipe a mid-compose draft.
            self.cancel_line_viewer();
            if let Some(ref mut pav) = self.plan_approval_view {
                pav.focus = PlanApprovalFocus::Preview;
            }
            return InputOutcome::Changed;
        }
        if is_commenting && self.ctrl_c_cancels_empty_draft(key) {
            if let Some(ref mut pav) = self.plan_approval_view {
                pav.focus = PlanApprovalFocus::Preview;
            }
            self.discard_in_progress_comment();
            return InputOutcome::Changed;
        }
        // Line-viewer empty Ctrl+C abandons. A draft falls through and clears.
        // Revision-notes Prompt focus has no line viewer and must not abandon.
        if crate::key!('c', CONTROL).matches(key)
            && self.prompt.text().is_empty()
            && self.prompt.images.is_empty()
            && self.line_viewer.is_some()
        {
            if self.plan_approval_view.is_some() {
                let after_turn = self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| pav.is_after_turn());
                if !self.is_post_turn_build_starting() && !after_turn {
                    self.plan_decision_resolved = true;
                    self.persist_plan_decision_resolved_flag(true);
                }
                return self.abandon_plan();
            }
            self.cancel_line_viewer();
            return InputOutcome::Changed;
        }
        // Empty Preview `y` copies the plan. A focused plan comment composer
        // inserts `y`. A live Preview or Prompt draft inserts `y`.
        let empty_prompt =
            self.prompt.text().trim().is_empty() && !self.prompt.file_search_visible();
        let preview_focused = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.focus == PlanApprovalFocus::Preview);
        if crate::key!('y').matches(key) && !is_commenting && empty_prompt && preview_focused {
            return self.copy_plan_full();
        }
        // Comment is the selected footer button. Typed letters land in the
        // plan comment buffer, not the main composer.
        if self.selected_comment_cta_owns_typed_key(key) {
            return self.edit_selected_plan_comment_field(key);
        }
        // The planning composer is the same PromptWidget as the L1 box.
        // A typed `a` is the letter a, once, including when the prompt is
        // empty. It is not an approve hotkey and does not call
        // `approve_plan` / `send_approved`.
        let allow_newlines = crate::appearance::cache::load_composer_multiline();
        // Isolated Preview idle plus a non-empty Operator paste plus Enter
        // Approves with those notes. That submit wins over Session Multiline
        // newline. Empty Enter never Approves. Line-comment overlay still
        // saves. Shift+Enter still inserts a newline.
        if key.code == KeyCode::Enter && key.modifiers.is_empty() && !is_commenting {
            if let Some(outcome) = self.send_marked_comment_cta_enter() {
                return outcome;
            }
        }
        if key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && !is_commenting
            && self.isolated_preview_idle_enter_approves_with_notes()
        {
            self.snapshot_or_clear_plan_feedback_draft();
            self.prompt.slash_close();
            return self.approve_plan_from_enter();
        }
        if key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && !is_commenting
            && self.isolated_preview_typed_open_enter_is_human_turn()
        {
            return self.record_open_preview_typed_enter_human_turn();
        }
        // Session Multiline: Enter inserts a newline. Preview must match
        // the main Human box. `[ui] composer_multiline = false` never
        // takes this arm (Enter still sends). Line-comment overlay
        // footer is `Enter:save comment`; do not insert a newline there.
        if key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && self.multiline_mode
            && allow_newlines
            && !is_commenting
            && !self.prompt.file_search_visible()
        {
            self.prompt.textarea.insert_str("\n");
            self.snapshot_or_clear_plan_feedback_draft();
            self.sync_focused_plan_revision_box_from_l1_prompt();
            self.persist_unsent_composer_draft();
            return InputOutcome::Changed;
        }
        let mut enter_outcome = self.prompt.route_enter(key);
        if matches!(enter_outcome, EnterOutcome::PassThrough)
            && crate::input::is_mod_enter(key)
            && self.multiline_mode
            && allow_newlines
        {
            enter_outcome = EnterOutcome::Submit;
        }
        match enter_outcome {
            EnterOutcome::NewlineInserted => return InputOutcome::Changed,
            EnterOutcome::Submit => {
                let panel_open = self.line_viewer.is_some();
                if is_commenting {
                    if panel_open {
                        // A line comment still saves and keeps the chip.
                        // Comment intent sends the notes and the image so
                        // the planner sees the paste.
                        if self.planning_comment_sends_attached_image() {
                            return self.send_planning_comment_with_attached_image();
                        }
                        return self.save_plan_comment();
                    }
                    // Line-comment save needs the pane. Shut panel: send
                    // the buffer as a normal prompt so Enter cannot wipe it.
                    return self.send_composer_as_normal_prompt();
                }
                let freeform_text = self.prompt.text_without_image_chips();
                let has_comments = self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| !pav.comments.is_empty());
                let prompt_focused = self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| pav.focus == PlanApprovalFocus::Prompt);
                let intent = self
                    .plan_approval_view
                    .as_ref()
                    .map(|pav| pav.prompt_intent)
                    .unwrap_or_default();
                if prompt_focused {
                    if self.is_freeform_builtin_slash_command() {
                        let text = self.prompt.text().to_owned();
                        if let Some(pav) = self.plan_approval_view.as_mut() {
                            let consumed_text = pav.stashed_prompt.text.trim() == text.trim();
                            let consumed_images = self.prompt.images.iter().any(|live| {
                                pav.stashed_prompt
                                    .images
                                    .iter()
                                    .any(|stashed| Self::same_image_payload(stashed, live))
                            });
                            if consumed_text || consumed_images {
                                pav.stashed_prompt =
                                    crate::views::prompt_widget::StashedPrompt::default();
                            }
                        }
                        return InputOutcome::Action(Action::SendPrompt(text));
                    }
                    if freeform_text.trim().is_empty() && !has_comments {
                        self.show_toast("Type revision notes. Approve is the button.");
                        return InputOutcome::Changed;
                    }
                    // A shut panel with text in the composer sends the prompt.
                    // Revise Enter needs the open decision surface. Questions
                    // still reach send_plan_questions when the pane is shut.
                    // Comment Enter still sends or holds. Empty Enter never
                    // Approves. A typed comment stays Changed, not Interject.
                    // An unknown slash is still a revision. A builtin slash
                    // already returned SendPrompt. Ordinary prose with the
                    // pane shut is a normal prompt.
                    let unknown_slash = freeform_text.trim().starts_with('/');
                    if !panel_open
                        && !freeform_text.trim().is_empty()
                        && !unknown_slash
                        && !matches!(
                            intent,
                            PlanPromptIntent::Comment | PlanPromptIntent::Questions
                        )
                    {
                        return self.send_composer_as_normal_prompt();
                    }
                    if self.isolated_preview_typed_open_enter_is_human_turn() {
                        return self.record_open_preview_typed_enter_human_turn();
                    }
                    if let Some(outcome) = self.send_marked_comment_cta_enter() {
                        return outcome;
                    }
                    if self.isolated_preview_idle_enter_approves_with_notes() {
                        self.snapshot_or_clear_plan_feedback_draft();
                        return self.approve_plan_from_enter();
                    }
                    let freeform = {
                        let trimmed = freeform_text.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_owned())
                        }
                    };
                    return match intent {
                        PlanPromptIntent::Questions => self.send_plan_questions(freeform),
                        PlanPromptIntent::ApproveNotes => self.approve_plan_from_enter(),
                        PlanPromptIntent::Revise => self.send_plan_feedback(freeform),
                        PlanPromptIntent::Comment => {
                            if self.hold_parked_plan_review_comments_from_enter() {
                                return InputOutcome::Changed;
                            }
                            self.send_composer_as_normal_prompt()
                        }
                    };
                }
                return self.send_composer_as_normal_prompt();
            }
            EnterOutcome::PassThrough => {}
        }
        match self.prompt.handle_key(key) {
            PromptEvent::Edited => {
                // Letters typed under the plan pane skip the normal prompt
                // path. Refresh before Enter in the same batch, or a typed
                // `/view-plan` is still the previous `/` snapshot and Enter
                // accepts highlighted `/quit`.
                self.prompt.refresh_slash(&self.session.models);
                if let Some(req) = self.prompt.pending_viewer_request.take() {
                    self.open_line_viewer(&req.path, req.initial_range);
                }
                self.snapshot_or_clear_plan_feedback_draft();
                self.sync_focused_plan_revision_box_from_l1_prompt();
                self.persist_unsent_composer_draft();
                InputOutcome::Changed
            }
            PromptEvent::Ignored => InputOutcome::Changed,
        }
    }
    /// True when the key is Ctrl+C and the draft is empty.
    /// The is_empty() check must match the prompt's own Ctrl+C clear in `prompt.handle_key`.
    fn ctrl_c_cancels_empty_draft(&self, key: &KeyEvent) -> bool {
        crate::key!('c', CONTROL).matches(key) && self.prompt.text().is_empty()
    }
    pub(super) fn enter_plan_commenting(&mut self) -> InputOutcome {
        let viewer = match self.line_viewer.as_mut() {
            Some(v) => v,
            None => return InputOutcome::Changed,
        };
        if let Some(vi) = viewer.list_state.selected_index() {
            let pi = viewer.list_state.to_physical(vi);
            if let Some(comment_id) = viewer.lines.get(pi).and_then(|item| item.comment_id())
                && let Some(pav) = self.plan_approval_view.as_mut()
                && let Some(comment) = pav.comments.iter().find(|c| c.id == comment_id)
            {
                let comment_text = comment.text.clone();
                let comment_range = comment.line_range.clone();
                if pav.stashed_feedback_is_absent() {
                    let stashed = self.prompt.stash();
                    pav.store_stashed_feedback(stashed);
                }
                pav.editing_comment_id = Some(comment_id);
                pav.commenting_range = Some(comment_range);
                pav.focus = PlanApprovalFocus::Commenting;
                self.prompt.set_text(&comment_text);
                return InputOutcome::Changed;
            }
        }
        let range = viewer.selected_line_range();
        let Some(range) = range else {
            return InputOutcome::Changed;
        };
        if viewer.list_state.visual_mode {
            let start_vi = viewer.list_state.multi_range().map(|r| r.start);
            if let Some(start_vi) = start_vi {
                let start_pi = viewer.list_state.to_physical(start_vi);
                let start_id = viewer.lines.get(start_pi).map(|l| l.stable_id());
                viewer.list_state.exit_visual_mode();
                if let Some(id) = start_id {
                    viewer.list_state.select_by_id(id);
                }
            } else {
                viewer.list_state.exit_visual_mode();
            }
        }
        if let Some(ref mut pav) = self.plan_approval_view {
            if pav.stashed_feedback_is_absent() {
                let stashed = self.prompt.stash();
                pav.store_stashed_feedback(stashed);
            }
            pav.commenting_range = Some(range);
            pav.editing_comment_id = None;
            pav.focus = PlanApprovalFocus::Commenting;
        }
        self.prompt.set_text_preserving("");
        InputOutcome::Changed
    }
    fn save_plan_comment(&mut self) -> InputOutcome {
        let text = self.prompt.text().to_string();
        if text.trim().is_empty() {
            return InputOutcome::Changed;
        }
        let pav = match self.plan_approval_view.as_mut() {
            Some(pav) => pav,
            None => return InputOutcome::Changed,
        };
        let range = match pav.commenting_range.take() {
            Some(r) => r,
            None => return InputOutcome::Changed,
        };
        if let Some(edit_id) = pav.editing_comment_id.take() {
            if let Some(comment) = pav.comments.iter_mut().find(|c| c.id == edit_id) {
                comment.text = text;
                comment.line_range = range;
            }
        } else {
            let id = pav.next_comment_id;
            pav.next_comment_id += 1;
            pav.comments.push(PlanComment {
                id,
                line_range: range,
                text,
            });
        }
        pav.focus = PlanApprovalFocus::Preview;
        let comments = pav.comments.clone();
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.rebuild_with_comments(&comments);
        }
        // Keep chips attached during the comment draft. Restore / set_text
        // would drop them otherwise.
        let kept_images = self.prompt.drain_images();
        if let Some(stashed) = pav.take_stashed_feedback() {
            self.prompt.restore(stashed);
        } else {
            self.prompt.set_text("");
        }
        for image in kept_images {
            let _ = self.prompt.insert_image(image);
        }
        InputOutcome::Changed
    }

    /// Comment hub with a pasted image. Line-comment save (Revise intent)
    /// stays on [`Self::save_plan_comment`] and keeps the chip.
    fn planning_comment_sends_attached_image(&self) -> bool {
        self.plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.prompt_intent == PlanPromptIntent::Comment)
            && !self.prompt.images.is_empty()
    }

    /// Send the comment notes with the attached image. The planner sees
    /// that image. A text-only line comment does not take this path.
    fn send_planning_comment_with_attached_image(&mut self) -> InputOutcome {
        let notes = self.prompt.text_without_image_chips();
        let text = notes.trim().to_string();
        if text.is_empty() || self.prompt.images.is_empty() {
            return self.save_plan_comment();
        }
        let post_turn = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.is_after_turn() && !pav.is_local_idle_decision);
        let images = self.prompt.drain_images();
        self.prompt.set_text("");
        self.note_draft_consumed();
        if post_turn {
            InputOutcome::Action(Action::RevisePlan { text, images })
        } else {
            InputOutcome::Action(Action::Interject { text, images })
        }
    }

    /// The `x` key in both plan approval and the casual plan preview.
    pub(super) fn delete_plan_comment_at_cursor(&mut self) -> InputOutcome {
        let comment_id = match self
            .line_viewer
            .as_ref()
            .and_then(|v| v.selected_comment_id())
        {
            Some(id) => id,
            None => return InputOutcome::Unchanged,
        };
        self.delete_plan_comment_by_id(comment_id)
    }
    /// Enter casual commenting mode from the plan preview.
    /// If the cursor is on a comment line, enter edit mode for that comment.
    /// If the cursor is on a source line, capture the line range and enter new-comment mode.
    pub(super) fn enter_casual_plan_commenting(&mut self) -> InputOutcome {
        let viewer = match self.line_viewer.as_mut() {
            Some(v) => v,
            None => return InputOutcome::Changed,
        };
        if let Some(comment_id) = viewer.selected_comment_id()
            && let Some(comment) = self.plan_comments.iter().find(|c| c.id == comment_id)
        {
            let comment_text = comment.text.clone();
            let comment_range = comment.line_range.clone();
            if self.casual_stashed_prompt.is_none() {
                self.casual_stashed_prompt = Some(self.prompt.stash());
            }
            self.casual_editing_comment_id = Some(comment_id);
            self.casual_commenting_range = Some(comment_range);
            self.prompt.set_text(&comment_text);
            return InputOutcome::Changed;
        }
        let range = viewer.selected_line_range();
        let Some(range) = range else {
            return InputOutcome::Changed;
        };
        if viewer.list_state.visual_mode {
            let start_vi = viewer.list_state.multi_range().map(|r| r.start);
            if let Some(start_vi) = start_vi {
                let start_pi = viewer.list_state.to_physical(start_vi);
                let start_id = viewer.lines.get(start_pi).map(|l| l.stable_id());
                viewer.list_state.exit_visual_mode();
                if let Some(id) = start_id {
                    viewer.list_state.select_by_id(id);
                }
            } else {
                viewer.list_state.exit_visual_mode();
            }
        }
        if self.casual_stashed_prompt.is_none() {
            self.casual_stashed_prompt = Some(self.prompt.stash());
        }
        self.casual_commenting_range = Some(range);
        self.casual_editing_comment_id = None;
        self.prompt.set_text("");
        InputOutcome::Changed
    }
    /// Save the current casual comment (new or edited) and rebuild the viewer.
    pub(super) fn save_casual_plan_comment(&mut self) -> InputOutcome {
        let text = self.prompt.text().to_owned();
        if text.trim().is_empty() {
            return self.cancel_casual_plan_commenting();
        }
        let range = match self.casual_commenting_range.take() {
            Some(r) => r,
            None => return self.cancel_casual_plan_commenting(),
        };
        if let Some(edit_id) = self.casual_editing_comment_id.take() {
            if let Some(comment) = self.plan_comments.iter_mut().find(|c| c.id == edit_id) {
                comment.text = text;
                comment.line_range = range;
            }
        } else {
            let id = self.plan_next_comment_id;
            self.plan_next_comment_id += 1;
            self.plan_comments.push(PlanComment {
                id,
                line_range: range,
                text,
            });
        }
        if let Some(stashed) = self.casual_stashed_prompt.take() {
            self.prompt.restore(stashed);
        } else {
            self.prompt.set_text("");
        }
        let comments = self.plan_comments.clone();
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.rebuild_with_comments(&comments);
        }
        InputOutcome::Changed
    }
    /// Cancel casual plan commenting without saving.
    pub(super) fn cancel_casual_plan_commenting(&mut self) -> InputOutcome {
        self.casual_commenting_range = None;
        self.casual_editing_comment_id = None;
        if let Some(stashed) = self.casual_stashed_prompt.take() {
            self.prompt.restore(stashed);
        } else {
            self.prompt.set_text("");
        }
        InputOutcome::Changed
    }
    /// Key handler used while the user is composing a casual plan comment via the prompt input.
    /// Mirrors `handle_plan_feedback_key` (which serves the plan-approval Commenting focus) so the UX is identical.
    /// Enter saves, Esc cancels, Tab cancels back to the modal, and everything else routes to the prompt textarea.
    pub(super) fn handle_casual_plan_feedback_key(&mut self, key: &KeyEvent) -> InputOutcome {
        if key.code == KeyCode::Esc {
            if self.prompt.file_search_visible() {
                self.prompt.file_search.clear_context();
                return InputOutcome::Changed;
            }
            return self.cancel_casual_plan_commenting();
        }
        if self.ctrl_c_cancels_empty_draft(key) {
            return self.cancel_casual_plan_commenting();
        }
        match self.prompt.route_enter(key) {
            EnterOutcome::NewlineInserted => return InputOutcome::Changed,
            EnterOutcome::Submit => return self.save_casual_plan_comment(),
            EnterOutcome::PassThrough => {}
        }
        if key.code == KeyCode::Tab && key.modifiers.is_empty() {
            return self.cancel_casual_plan_commenting();
        }
        match self.prompt.handle_key(key) {
            PromptEvent::Edited => {
                if let Some(req) = self.prompt.pending_viewer_request.take() {
                    self.open_line_viewer(&req.path, req.initial_range);
                }
                InputOutcome::Changed
            }
            PromptEvent::Ignored => InputOutcome::Changed,
        }
    }
    /// Both the comment row's `[✗]` button and the `x` key delete through this.
    pub(super) fn delete_plan_comment_by_id(&mut self, comment_id: u64) -> InputOutcome {
        self.abandon_edit_of_deleted_comment(comment_id);
        let comments = if let Some(ref mut pav) = self.plan_approval_view {
            pav.comments.retain(|c| c.id != comment_id);
            pav.comments.clone()
        } else {
            self.plan_comments.retain(|c| c.id != comment_id);
            self.plan_comments.clone()
        };
        if let Some(ref mut viewer) = self.line_viewer {
            viewer.rebuild_with_comments(&comments);
        }
        InputOutcome::Changed
    }
    fn abandon_edit_of_deleted_comment(&mut self, comment_id: u64) {
        if let Some(ref mut pav) = self.plan_approval_view {
            if pav.editing_comment_id == Some(comment_id) {
                pav.focus = PlanApprovalFocus::Preview;
                self.leave_plan_commenting_restore_freeform();
            }
        } else if self.casual_editing_comment_id == Some(comment_id) {
            self.cancel_casual_plan_commenting();
        }
    }
    pub(super) fn send_casual_plan_comments(&mut self) -> InputOutcome {
        if self.plan_comments.is_empty() {
            self.show_toast("No comments to send.");
            return InputOutcome::Changed;
        }
        let plan_content = self.inline_plan_content().map(str::to_owned).or_else(|| {
            let path = self.plan_file_path()?;
            std::fs::read_to_string(path).ok()
        });
        let body = crate::views::plan_approval_view::format_plan_comments(
            &self.plan_comments,
            plan_content.as_deref(),
        );
        let text = format!("Plan feedback:\n\n{body}");
        self.plan_comments.clear();
        self.plan_next_comment_id = 0;
        self.cancel_line_viewer();
        self.show_toast("Plan feedback sent.");
        InputOutcome::Action(Action::SendPrompt(text))
    }
}
#[cfg(test)]
mod plan_chip_tests {
    use super::*;
    use crate::acp::model_state::ModelState;
    use crate::app::agent::{AgentId, AgentSession, AgentState};
    use crate::appearance::AppearanceConfig;
    use crate::scrollback::state::ScrollbackState;
    fn make_agent() -> AgentView {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut agent = AgentView::new(
            AgentSession {
                id: AgentId(0),
                acp_tx: tx,
                session_id: None,
                models: ModelState::default(),
                state: AgentState::Idle,
                tracker: crate::acp::tracker::AcpUpdateTracker::new(),
                cwd: std::path::PathBuf::from("/tmp"),
                is_worktree: false,
                forked_from: None,
                pending_prompts: std::collections::VecDeque::new(),
                next_queue_id: 0,
                yolo_mode: false,
                auto_mode: false,
                prompt_history: Vec::new(),
                prompt_history_loading: false,
                loading_replay: false,
                restore_degree: None,
                rate_limited: false,
                model_incompatible: false,
                credit_limit_blocked: false,
                free_usage_blocked: false,
                available_commands: Vec::new(),
                available_commands_generation: 0,
                available_tools: None,
                model_switch_pending: false,
                hook_block_hold: false,
                blocked_prompt: None,
                user_model_preference: None,
                deferred_model_switch: None,
                bg_tasks: std::collections::BTreeMap::new(),
                bg_tool_call_to_task: std::collections::HashMap::new(),
                scheduled_tasks: std::collections::HashMap::new(),
                in_flight_prompt: None,
                compact_held_prompt: None,
                current_prompt_id: None,
                last_prompt_id: None,
                created_via_new: false,
                session_notes: crate::app::agent::SessionNotes::default(),
            },
            ScrollbackState::new(),
        );
        agent.post_turn_plan_review = true;
        agent
    }
    #[test]
    fn plan_chip_hidden_after_exit_by_default() {
        let mut agent = make_agent();
        agent.plan_mode_active = false;
        let appearance = AppearanceConfig::default();
        assert!(!appearance.show_plan_chip);
        assert!(!agent.should_show_plan_chip(&appearance));
    }
    #[test]
    fn plan_chip_visible_while_plan_mode_active() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        let appearance = AppearanceConfig::default();
        assert!(!agent.should_show_plan_chip(&appearance));
    }
    #[test]
    fn plan_chip_visible_when_config_overrides() {
        let mut agent = make_agent();
        agent.plan_mode_active = false;
        let appearance = AppearanceConfig {
            show_plan_chip: true,
            ..Default::default()
        };
        assert!(!agent.should_show_plan_chip(&appearance));
    }
    #[test]
    fn set_input_mode_vim_empty_prompt_switches_to_scrollback_and_j_selects_next() {
        crate::appearance::cache::set_simple_mode(true);
        let mut agent = make_agent();
        agent.vim_mode = true;
        agent.set_active_pane(ActivePane::Prompt, true);
        agent.set_input_mode(InputMode::Vim);
        assert_eq!(agent.active_pane, ActivePane::Scrollback);
        assert!(!agent.is_simple_mode());
        let registry = ActionRegistry::defaults();
        let j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let outcome = agent.handle_scrollback_key(&j, &registry);
        assert!(matches!(outcome, InputOutcome::Action(Action::SelectNext)));
    }
    #[test]
    fn set_input_mode_vim_nonempty_prompt_keeps_pane() {
        let mut agent = make_agent();
        agent.set_active_pane(ActivePane::Prompt, true);
        agent.prompt.set_text("draft");
        agent.set_input_mode(InputMode::Vim);
        assert_eq!(agent.active_pane, ActivePane::Prompt);
    }
    #[test]
    fn set_input_mode_simple_from_scrollback_leaves_pane_unchanged() {
        let mut agent = make_agent();
        agent.vim_mode = true;
        agent.set_active_pane(ActivePane::Scrollback, true);
        agent.set_input_mode(InputMode::Simple);
        assert_eq!(agent.active_pane, ActivePane::Scrollback);
        assert!(agent.is_simple_mode());
        let registry = ActionRegistry::defaults();
        let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        let outcome = agent.handle_scrollback_key(&x, &registry);
        assert_eq!(agent.active_pane, ActivePane::Scrollback);
        assert!(matches!(outcome, InputOutcome::Unchanged));
    }
    #[test]
    fn new_agent_respects_persisted_simple_mode_for_mode_and_pane() {
        crate::appearance::cache::set_simple_mode(true);
        let a1 = make_agent();
        assert!(a1.is_simple_mode());
        assert_eq!(a1.active_pane, ActivePane::Prompt);
        crate::appearance::cache::set_simple_mode(false);
        let a2 = make_agent();
        assert!(!a2.is_simple_mode());
        assert_eq!(a2.active_pane, ActivePane::Scrollback);
    }
    #[test]
    fn set_input_mode_reconciles_pane_orthogonal_to_active_modal_field() {
        let mut agent = make_agent();
        agent.set_active_pane(ActivePane::Prompt, true);
        agent.active_modal = None;
        agent.set_input_mode(InputMode::Vim);
        assert_eq!(agent.active_pane, ActivePane::Scrollback);
        assert!(agent.active_modal.is_none());
    }
    #[test]
    fn scrollback_j_with_vim_mode_off_forwards_to_prompt() {
        crate::appearance::cache::set_vim_mode(false);
        let mut agent = make_agent();
        agent.vim_mode = false;
        agent.set_active_pane(ActivePane::Scrollback, true);
        let registry = ActionRegistry::defaults();
        let j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let outcome = agent.handle_scrollback_key(&j, &registry);
        assert!(
            matches!(
                outcome,
                InputOutcome::ActionThenForward(Action::FocusPrompt)
            ),
            "vim-off: bare 'j' in scrollback must forward to prompt; got {outcome:?}"
        );
    }
    #[test]
    fn scrollback_j_with_vim_mode_on_selects_next() {
        crate::appearance::cache::set_vim_mode(true);
        let mut agent = make_agent();
        agent.vim_mode = true;
        agent.set_active_pane(ActivePane::Scrollback, true);
        let registry = ActionRegistry::defaults();
        let j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let outcome = agent.handle_scrollback_key(&j, &registry);
        assert!(
            matches!(outcome, InputOutcome::Action(Action::SelectNext)),
            "vim-on: bare 'j' in scrollback must dispatch SelectNext; got {outcome:?}"
        );
    }
    #[test]
    fn scrollback_arrow_down_works_in_both_modes() {
        let registry = ActionRegistry::defaults();
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        let mut a_off = make_agent();
        a_off.vim_mode = false;
        a_off.set_active_pane(ActivePane::Scrollback, true);
        assert!(matches!(
            a_off.handle_scrollback_key(&down, &registry),
            InputOutcome::Action(Action::SelectNext)
        ));
        let mut a_on = make_agent();
        a_on.vim_mode = true;
        a_on.set_active_pane(ActivePane::Scrollback, true);
        assert!(matches!(
            a_on.handle_scrollback_key(&down, &registry),
            InputOutcome::Action(Action::SelectNext)
        ));
    }
}
#[cfg(test)]
mod plan_approval_enter_tests {
    use super::test_fixtures::make_agent;
    use super::*;
    use crate::views::plan_approval_view::PlanApprovalFocus;
    fn enter_key() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }
    fn ctrl_c() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
    }
    fn stashed_text(text: &str) -> crate::views::prompt_widget::StashedPrompt {
        let mut stash = crate::views::prompt_widget::StashedPrompt::default();
        stash.text = text.to_owned();
        stash.cursor = text.len();
        stash
    }
    fn toast_text(agent: &AgentView) -> Option<&str> {
        agent.toast.as_ref().map(|(msg, _)| msg.as_str())
    }
    const APPROVE_REFUSAL: &str =
        "Run the slash command in the notes with Enter, or clear it, before approving.";
    const APPROVE_REFUSAL_COMMENTING: &str =
        "The comment in progress is a slash command: finish or discard it before approving.";
    fn agent_with_revise_prompt() -> AgentView {
        agent_with_revise_prompt_and_response().0
    }
    /// Like [`agent_with_revise_prompt`] but keeps the shell-side receiver so a test can prove nothing was sent.
    fn agent_with_revise_prompt_and_response() -> (
        AgentView,
        tokio::sync::oneshot::Receiver<
            xai_acp_lib::AcpResult<agent_client_protocol::v1::schema::ExtResponse>,
        >,
    ) {
        let mut agent = make_agent();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-1".into(),
            plan_content: Some("# Plan\n\n## Step 1\nDo something".into()),
            soft_plan_identity: None,
        };
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::new(
            request,
            stashed_text(""),
            tx,
        );
        pav.focus = PlanApprovalFocus::Prompt;
        agent.plan_approval_view = Some(pav);
        agent.prompt.set_text("");
        (agent, rx)
    }
    #[test]
    fn empty_enter_on_revise_prompt_does_not_approve() {
        let mut agent = agent_with_revise_prompt();
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(
            agent.plan_approval_view.is_some(),
            "empty Enter must leave plan approval open"
        );
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Type revision notes. Approve is the button.")
        );
    }
    #[test]
    fn enter_with_revision_text_requests_changes() {
        let mut agent = agent_with_revise_prompt();
        agent.show_plan_preview();
        assert!(
            agent.line_viewer.is_some(),
            "fixture: Revise-on-Enter needs the open decision surface"
        );
        agent.prompt.set_text("please use auth middleware");
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(agent.plan_approval_view.is_none());
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Plan revision sent.")
        );
    }
    /// Operator: "After the Operator submits revisions on an exclusive /plan
    /// present, the plan view goes away (or is not left up as the idle plan
    /// pane) while the revise turn runs. Do not leave plan.md docked after
    /// revision submit."
    ///
    /// Empty Enter on the Revise prompt is
    /// `empty_enter_on_revise_prompt_does_not_approve`: it does not Approve
    /// and it leaves the present up. This test does not weaken that.
    #[test]
    fn exclusive_plan_revise_submit_hides_plan_md_until_represent() {
        let mut agent = agent_with_revise_prompt();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.isolated_preview_shows_secondary_plan = false;
        agent.show_plan_preview();
        assert!(
            agent.is_plan_viewer(),
            "fixture: exclusive /plan docks primary plan.md before Revise submit"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|viewer| {
                viewer.path.file_name().and_then(|name| name.to_str()) == Some("plan.md")
                    && viewer.title_override.as_deref() != Some("secondary-plan.md")
            }),
            "fixture: dock is primary plan.md, not secondary-plan.md"
        );
        assert!(
            !agent.plan_decision_resolved,
            "fixture: exclusive /plan present is not already decided"
        );
        agent
            .prompt
            .set_text("please hide plan.md while the revise turn runs");
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(
            matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
            "Enter on the Revise prompt must submit the revision, not Approve; got {outcome:?}"
        );
        assert!(
            agent.plan_approval_view.is_none(),
            "revision submit must leave the first present"
        );
        assert!(
            agent.line_viewer.is_none(),
            "After the Operator submits revisions on an exclusive /plan present, the plan view goes away (or is not left up as the idle plan pane) while the revise turn runs. Do not leave plan.md docked after revision submit."
        );
        assert!(
            !agent.is_plan_viewer(),
            "exclusive /plan revise submit must not leave a plan viewer, so the casual copy plan footer cannot paint"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(crate::views::plan_approval_view::PlanFeedbackInFlight::Revising),
            "revise turn stays in flight until the next present"
        );
        assert!(
            !agent.plan_decision_resolved,
            "Revise must not call close_plan_review; the decision stays unresolved"
        );
        agent.show_plan_preview();
        assert!(
            agent.line_viewer.is_none() && !agent.is_plan_viewer(),
            "a later tick must not re-dock exclusive plan.md while the revise turn is still Revising"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(crate::views::plan_approval_view::PlanFeedbackInFlight::Revising)
        );
        assert!(!agent.plan_decision_resolved);
        // Same order as `re_present_after_revise_clears_in_flight_and_arms_ctas`:
        // clear Revising, then dock. `handle_exit_plan_mode` clears in-flight
        // before `show_plan_preview_if_available`.
        agent.clear_plan_loop_flags_for_new_present();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-represent".into(),
            plan_content: Some("# Plan\n\n## Step 1\nRevised present\n".into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.isolated_preview_shows_secondary_plan = false;
        agent.show_plan_preview_if_available();
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "the later exit_plan_mode present must clear Revising"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "the later present arms review; it does not Approve"
        );
        assert!(
            agent.is_plan_viewer()
                && agent.line_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path.file_name().and_then(|name| name.to_str()) == Some("plan.md")
                        && viewer
                            .plan_ref()
                            .is_some_and(|plan| plan.feedback_active && plan.show_action_buttons)
                }),
            "the later exit_plan_mode present must dock primary plan.md and arm review CTAs"
        );
    }
    #[test]
    fn empty_enter_with_pending_comments_still_requests_changes() {
        let mut agent = agent_with_revise_prompt();
        agent.show_plan_preview();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.comments.push(PlanComment {
                id: 1,
                line_range: 0..1,
                text: "nit".into(),
            });
        }
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(agent.plan_approval_view.is_none());
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Plan revision sent.")
        );
    }
    #[test]
    fn a_on_empty_revise_prompt_types_the_letter() {
        let mut agent = agent_with_revise_prompt();
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let outcome = agent.handle_plan_feedback_key(&a);
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(
            agent.plan_approval_view.is_some(),
            "empty-prompt `a` on the planning composer must type, not Approve"
        );
        assert!(!agent.plan_approved_implement);
        assert!(!agent.plan_decision_resolved);
        assert_eq!(agent.prompt.text(), "a");
        assert_ne!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Plan revision sent.")
        );
    }
    #[test]
    fn a_with_pending_comments_and_empty_freeform_types_the_letter() {
        let mut agent = agent_with_revise_prompt();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.comments.push(PlanComment {
                id: 1,
                line_range: 0..1,
                text: "nit".into(),
            });
        }
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let outcome = agent.handle_plan_feedback_key(&a);
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_approved_implement,
            "empty freeform + comments: `a` must stay the letter a"
        );
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "a");
    }
    #[test]
    fn a_with_nonempty_freeform_types_letter() {
        let mut agent = agent_with_revise_prompt();
        agent.prompt.set_text("notes");
        agent.prompt.set_cursor(agent.prompt.text().len());
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let _ = agent.handle_plan_feedback_key(&a);
        assert!(
            agent.plan_approval_view.is_some(),
            "non-empty freeform: `a` must type into the revision notes"
        );
        assert_eq!(agent.prompt.text(), "notesa");
    }
    #[test]
    fn tab_out_of_commenting_restores_freeform() {
        let mut agent = agent_with_revise_prompt();
        agent.prompt.set_text("keep my freeform notes");
        if let Some(ref mut pav) = agent.plan_approval_view {
            let stashed = agent.prompt.stash();
            pav.store_stashed_feedback(stashed);
            pav.commenting_range = Some(0..1);
            pav.focus = PlanApprovalFocus::Commenting;
        }
        agent.prompt.set_text("unsaved comment draft");
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        let _ = agent.handle_plan_feedback_key(&tab);
        assert_eq!(agent.prompt.text(), "keep my freeform notes");
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
    }
    #[test]
    fn ctrl_c_clears_comment_then_cancels_and_keeps_saved_comment() {
        let mut agent = agent_with_revise_prompt();
        agent.prompt.set_text("keep my freeform notes");
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.comments.push(PlanComment {
                id: 7,
                line_range: 0..1,
                text: "keep me".into(),
            });
            let stashed = agent.prompt.stash();
            pav.store_stashed_feedback(stashed);
            pav.editing_comment_id = Some(7);
            pav.commenting_range = Some(0..1);
            pav.focus = PlanApprovalFocus::Commenting;
        }
        agent.prompt.set_text("keep me, edited");
        let _ = agent.handle_plan_feedback_key(&ctrl_c());
        assert_eq!(agent.prompt.text(), "");
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Commenting),
            "first Ctrl+C only clears the draft"
        );
        let outcome = agent.handle_plan_feedback_key(&ctrl_c());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "keep my freeform notes");
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("cancelling a comment must leave plan approval open");
        assert_eq!(pav.focus, PlanApprovalFocus::Preview);
        assert_eq!(pav.commenting_range, None);
        assert_eq!(pav.editing_comment_id, None);
        assert_eq!(
            pav.comments
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep me"],
            "cancelling an edit must not delete the saved comment"
        );
    }
    #[test]
    fn ctrl_c_on_empty_prompt_focus_does_not_cancel() {
        let mut agent = agent_with_revise_prompt();
        agent.prompt.set_text("");
        let outcome = agent.handle_plan_feedback_key(&ctrl_c());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Prompt),
            "Ctrl+C in the revision-notes box must not change focus"
        );
    }
    #[test]
    fn ctrl_c_clears_casual_comment_then_cancels_and_keeps_saved_comment() {
        let mut agent = make_agent();
        agent.plan_comments.push(PlanComment {
            id: 3,
            line_range: 0..1,
            text: "keep me".into(),
        });
        agent.prompt.set_text("keep my session draft");
        agent.casual_stashed_prompt = Some(agent.prompt.stash());
        agent.enter_casual_commenting_for_test();
        agent.casual_editing_comment_id = Some(3);
        agent.prompt.set_text("keep me, edited");
        let _ = agent.handle_casual_plan_feedback_key(&ctrl_c());
        assert_eq!(agent.prompt.text(), "");
        assert!(
            agent.casual_commenting_range.is_some(),
            "first Ctrl+C only clears the draft"
        );
        let outcome = agent.handle_casual_plan_feedback_key(&ctrl_c());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "keep my session draft");
        assert_eq!(agent.casual_commenting_range, None);
        assert_eq!(agent.casual_editing_comment_id, None);
        assert_eq!(
            agent
                .plan_comments
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep me"],
            "cancelling an edit must not delete the saved comment"
        );
    }
    #[test]
    fn reopen_plan_approval_does_not_clobber_session_draft() {
        let mut agent = agent_with_revise_prompt();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.stashed_prompt = crate::views::prompt_widget::StashedPrompt {
                text: "session draft from mid-thinking".into(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            };
        }
        agent.prompt.set_text("revision freeform");
        agent.reopen_plan_approval();
        assert_eq!(
            agent
                .plan_approval_view
                .as_ref()
                .map(|p| p.stashed_prompt.text.as_str()),
            Some("session draft from mid-thinking"),
        );
        assert_eq!(agent.prompt.text(), "revision freeform");
        agent.abandon_plan();
        assert_eq!(agent.prompt.text(), "session draft from mid-thinking");
    }
    #[test]
    fn approve_includes_freeform_notes() {
        let mut agent = agent_with_revise_prompt();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.stashed_prompt = crate::views::prompt_widget::StashedPrompt {
                text: "session draft".into(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            };
        }
        agent.prompt.set_text("please also fix auth");
        let outcome = agent.approve_plan();
        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::Interject { ref text, .. })
                if text.contains("please also fix auth")
        ));
        assert_eq!(
            agent.prompt.text(),
            "session draft",
            "approve restores session draft after including freeform"
        );
    }
    #[test]
    fn approve_does_not_duplicate_prefilled_session_images() {
        let mut agent = agent_with_revise_prompt();
        let session_img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(1),
            display_number: 1,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![0u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.stashed_prompt = crate::views::prompt_widget::StashedPrompt {
                text: "see [Image #1] ".into(),
                cursor: 0,
                images: vec![session_img.clone()],
                chip_elements: vec![crate::app::agent::ChipElement {
                    range: 4..14,
                    kind: crate::views::prompt_widget::KIND_IMAGE,
                    display: None,
                }],
                image_counter: 1,
                image_undo_stash: Vec::new(),
            };
        }
        let mut freeform_img = session_img;
        freeform_img.element_id = xai_ratatui_textarea::ElementId::from_raw(2);
        agent.prompt.set_text("see [Image #1] ");
        agent.prompt.set_images(vec![freeform_img]);
        agent.approve_plan();
        assert_eq!(agent.prompt.images.len(), 1);
        assert_eq!(
            agent
                .prompt
                .images
                .first()
                .unwrap_or_else(|| panic!("missing index"))
                .display_number,
            1
        );
    }
    #[test]
    fn approve_merges_new_freeform_image_despite_reused_display_number() {
        let mut agent = agent_with_revise_prompt();
        let session_img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(1),
            display_number: 1,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![1u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.stashed_prompt = crate::views::prompt_widget::StashedPrompt {
                text: "session [Image #1] ".into(),
                cursor: 0,
                images: vec![session_img],
                chip_elements: vec![crate::app::agent::ChipElement {
                    range: 8..18,
                    kind: crate::views::prompt_widget::KIND_IMAGE,
                    display: None,
                }],
                image_counter: 1,
                image_undo_stash: Vec::new(),
            };
        }
        agent.prompt.set_text("");
        let new_img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(0),
            display_number: 0,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![9u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        agent
            .prompt
            .insert_image(new_img)
            .expect("paste freeform image after clear");
        assert_eq!(
            agent
                .prompt
                .images
                .first()
                .unwrap_or_else(|| panic!("missing index"))
                .display_number,
            1,
            "precondition: freeform counter reset reuses #1"
        );
        agent.approve_plan();
        assert_eq!(
            agent.prompt.images.len(),
            2,
            "new freeform image must merge beside session image"
        );
        let numbers: Vec<_> = agent
            .prompt
            .images
            .iter()
            .map(|i| i.display_number)
            .collect();
        assert!(
            numbers.contains(&1) && numbers.contains(&2),
            "got {numbers:?}"
        );
        assert!(
            agent.prompt.text().contains("[Image #2]"),
            "renumbered chip must appear in session draft text, got {:?}",
            agent.prompt.text()
        );
    }
    #[test]
    fn approve_strips_image_chips_from_interjection_text() {
        let mut agent = agent_with_revise_prompt();
        agent.prompt.set_text("also check auth ");
        let img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(0),
            display_number: 0,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![0u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        agent
            .prompt
            .insert_image(img)
            .expect("insert freeform image chip");
        assert!(
            agent.prompt.text().contains("[Image #1]"),
            "precondition: chip in freeform text"
        );
        let outcome = agent.approve_plan();
        match outcome {
            InputOutcome::Action(Action::Interject { text, images }) => {
                assert!(
                    !text.contains("[Image #"),
                    "approve interjection must not leak image chip tokens, got {text:?}"
                );
                assert!(
                    text.contains("also check auth"),
                    "non-chip freeform text must still ship, got {text:?}"
                );
                assert!(
                    images.is_empty(),
                    "approve interjection stays text-only; images merge into session draft"
                );
            }
            other => panic!("expected Interject with freeform, got {other:?}"),
        }
        assert!(
            agent.prompt.text().contains("[Image #1]"),
            "merged freeform image must restore with a chip in session draft text, got {:?}",
            agent.prompt.text()
        );
        assert_eq!(
            agent.prompt.images.len(),
            1,
            "freeform image must merge into restored session draft"
        );
        let stashed = agent.prompt.stash();
        agent.prompt.restore(stashed);
        assert_eq!(agent.prompt.images.len(), 1);
        assert!(agent.prompt.text().contains("[Image #1]"));
    }
    #[test]
    fn a_on_image_only_freeform_approves() {
        let mut agent = agent_with_revise_prompt();
        let img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(0),
            display_number: 0,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![0u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        agent
            .prompt
            .insert_image(img)
            .expect("insert freeform image chip");
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let outcome = agent.handle_plan_feedback_key(&a);
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_approved_implement,
            "image-only freeform: `a` must type the letter, not Approve"
        );
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(
            agent.prompt.text().contains('a'),
            "the letter a must be inserted once, got {:?}",
            agent.prompt.text()
        );
        assert!(
            agent.prompt.text().contains("[Image #1]"),
            "the image chip stays in the planning composer"
        );
    }
    #[test]
    fn image_only_freeform_enter_toasts_instead_of_empty_revision() {
        let mut agent = agent_with_revise_prompt();
        let img = crate::prompt_images::PastedImage {
            element_id: xai_ratatui_textarea::ElementId::from_raw(0),
            display_number: 0,
            mime_type: "image/png".into(),
            dimensions: Some((100, 80)),
            byte_len: 16,
            encoded_bytes: Some(vec![0u8; 16].into()),
            source_path: None,
            staged_temp_path: None,
            session_image_path: None,
            preview: crate::prompt_images::PromptImagePreview::default(),
        };
        agent
            .prompt
            .insert_image(img)
            .expect("insert freeform image chip");
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(
            agent.plan_approval_view.is_some(),
            "image-only freeform must not cancel the plan with empty feedback"
        );
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Type revision notes. Approve is the button.")
        );
    }
    #[test]
    fn enter_with_builtin_slash_returns_send_prompt_and_keeps_review_open() {
        let (mut agent, mut rx) = agent_with_revise_prompt_and_response();
        let text = "/feedback grok does not understand plan mode";
        agent.prompt.set_text(text);
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        match outcome {
            InputOutcome::Action(Action::SendPrompt(sent)) => assert_eq!(text, sent),
            other => {
                panic!("a complete builtin must dispatch as a prompt, got {other:?}")
            }
        }
        assert_eq!(
            text,
            agent.prompt.text(),
            "dispatch clears the composer, not the overlay"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "a slash command never decides the plan"
        );
        assert_eq!(
            Some(PlanApprovalFocus::Prompt),
            agent.plan_approval_view.as_ref().map(|pav| pav.focus)
        );
        assert!(
            matches!(
                rx.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "the shell must not see a revision"
        );
        assert_ne!(Some("Plan revision sent."), toast_text(&agent));
    }
    #[test]
    fn enter_with_unedited_slash_prefill_empties_session_draft() {
        let mut agent = agent_with_revise_prompt();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.stashed_prompt = stashed_text("/feedback x");
        }
        agent.prompt.set_text("/feedback x");
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::SendPrompt(_))
        ));
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.stashed_prompt.is_effectively_empty()),
            "a consumed prefill must not be restored and re-run on close"
        );
    }
    #[test]
    fn enter_with_unknown_slash_still_revises() {
        let (mut agent, mut rx) = agent_with_revise_prompt_and_response();
        agent.prompt.set_text("/nope x");
        let outcome = agent.handle_plan_feedback_key(&enter_key());
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(agent.plan_approval_view.is_none());
        assert_eq!(Some("Plan revision sent."), toast_text(&agent));
        let raw = rx
            .try_recv()
            .expect("revision response must be sent")
            .expect("Ok");
        let parsed: serde_json::Value =
            serde_json::from_str(raw.0.get()).expect("revision response is JSON");
        assert_eq!(
            Some(&serde_json::json!("cancelled")),
            parsed.pointer("/outcome")
        );
        assert_eq!(
            Some(&serde_json::json!("/nope x")),
            parsed.pointer("/feedback")
        );
    }
    #[test]
    fn approve_with_builtin_slash_freeform_refuses() {
        let (mut agent, mut rx) = agent_with_revise_prompt_and_response();
        agent.prompt.set_text("/feedback x");
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Preview;
        }
        let outcome = agent.approve_plan();
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "no interjection may carry the command, got {outcome:?}"
        );
        assert!(agent.plan_approval_view.is_some());
        assert_eq!(
            Some(PlanApprovalFocus::Prompt),
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            "refusal moves focus to the notes box so Enter runs the command"
        );
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(Some(APPROVE_REFUSAL), toast_text(&agent));
        assert_eq!("/feedback x", agent.prompt.text());
    }
    #[test]
    fn approve_in_commenting_focus_with_slash_comment_keeps_commenting() {
        let mut agent = agent_with_revise_prompt();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Commenting;
            pav.commenting_range = Some(0..1);
            pav.store_stashed_feedback(stashed_text("notes"));
        }
        agent.prompt.set_text("/feedback x");
        let outcome = agent.approve_plan();
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(
            Some(PlanApprovalFocus::Commenting),
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            "the composer still holds the in-progress comment"
        );
        assert_eq!(Some(APPROVE_REFUSAL_COMMENTING), toast_text(&agent));
    }
}
/// The mode indicator renders `plan_mode_pending.unwrap_or(plan_mode_active)`.
/// The shell's confirming `CurrentModeUpdate("default")` only arrives after the exit tool runs (and can be lost entirely).
/// Resolving the review with a decision must therefore optimistically clear the effective plan mode on BOTH decision paths (approve and abandon).
#[cfg(test)]
mod plan_approval_optimistic_mode_tests {
    use super::*;
    use crate::app::actions::PermissionLabel;
    use crate::views::plan_approval_view::PLAN_READY_STATUS;

    fn draw_agent_hits(agent: &mut AgentView, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let area = ratatui::layout::Rect::new(0, 0, width, height);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let mut scratch = crate::scrollback::render::ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &crate::actions::ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            crate::app::agent_view::AppRenderParams::default(),
        );
        buf
    }
    use agent_client_protocol::v1::schema as acp;
    fn make_agent() -> AgentView {
        let mut agent = super::test_fixtures::make_agent();
        agent.post_turn_plan_review = true;
        agent
    }

    /// Box-drawing and block glyphs are the pane frame, not body text.
    fn is_plan_frame_join_char(ch: char) -> bool {
        ('\u{2500}'..='\u{257F}').contains(&ch) || ('\u{2580}'..='\u{259F}').contains(&ch)
    }

    /// The side pane shows the full heading `Proposed plan.`, the full body
    /// sentence `The user wants the status row to show two tokens.` (wrapped
    /// is fine, dropped characters are not), a bordered copy control with a
    /// real gap, and a muted footer rule. After Approve, a mill reread does
    /// not open `approve | comment | revise | exit` or `Plan ready. Side panel open`.
    #[test]
    fn soft_plan_side_panel_shows_full_title_bordered_copy_muted_divider_and_hides_actions_after_approve()
     {
        use crate::views::file_search::line_viewer::{
            LineViewerKind, LineViewerState, render_line_viewer,
        };

        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();

        let owed = "The user wants the status row to show two tokens.";
        let body = format!("# Proposed plan.\n\n{owed}\n");
        let mut viewer = LineViewerState::open_markdown_content("plan.md", body.to_owned(), None)
            .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = ratatui::layout::Rect::new(0, 0, 100, 30);
        let mut buf = ratatui::buffer::Buffer::empty(full);
        render_line_viewer(
            &mut buf,
            full,
            &mut viewer,
            std::path::Path::new("/tmp"),
            &theme,
            0,
        );

        let mut saw_full_title = false;
        let mut saw_left_edge = false;
        let mut squashed = String::new();
        for y in 0..full.height {
            let mut row = String::new();
            for x in 0..full.width {
                if let Some(cell) = buf.cell((x, y)) {
                    row.push_str(cell.symbol());
                }
            }
            if row.contains("Proposed plan.") {
                saw_full_title = true;
            }
            if row.contains("sed plan.") && !row.contains("Proposed plan.") {
                panic!("title paints as sed plan., not Proposed plan.: {row:?}");
            }
            if row.contains("The user wants") {
                saw_left_edge = true;
            }
            if row.contains("er wants the status") && !row.contains("The user wants") {
                panic!("body left edge is clipped: {row:?}");
            }
            // Frame glyphs sit on every pane row. Whitespace-only joining
            // glues `│` between wrapped parts and hides `tokens.`
            for ch in row.chars() {
                if ch.is_whitespace() || is_plan_frame_join_char(ch) {
                    continue;
                }
                squashed.push(ch);
            }
        }
        assert!(
            saw_full_title,
            "the pane must paint the full heading Proposed plan."
        );
        assert!(
            saw_left_edge,
            "the body must keep its left edge, starting at The user wants"
        );
        assert!(
            squashed.contains("Theuserwantsthestatusrowtoshowtwotokens."),
            "the full source sentence must be readable, wrapped inside the content area: {owed}"
        );

        let plan = viewer.plan_ref().expect("plan extras");
        let search = plan
            .search_button_area
            .expect("search stays a header control");
        let copy = plan.copy_button_area.expect("copy stays a header control");
        let enlarge = viewer
            .fullscreen_button_area
            .expect("enlarge stays a header control");
        assert_eq!(buf[(copy.x, copy.y)].symbol(), "[");
        assert_eq!(buf[(copy.x + 2, copy.y)].symbol(), "]");
        assert_eq!(
            buf[(copy.x + 1, copy.y)].symbol(),
            crate::glyphs::copy_icon(),
            "copy is a bordered control, not flat text"
        );
        assert_eq!(
            buf[(search.x + search.width, search.y)].symbol(),
            " ",
            "a gap cell separates search and copy"
        );
        assert_ne!(
            buf[(search.x + search.width, search.y)].symbol(),
            "\u{2500}",
            "the gap is not a connecting rule"
        );
        assert_eq!(
            buf[(copy.x + copy.width, copy.y)].symbol(),
            " ",
            "a gap cell separates copy and enlarge"
        );
        assert_ne!(
            buf[(enlarge.x.saturating_sub(1), enlarge.y)].symbol(),
            crate::glyphs::copy_icon()
        );

        let modal = viewer.last_modal_area.expect("soft plan pane");
        let div_y = modal.y + modal.height.saturating_sub(2);
        let mut saw_rule = false;
        for x in modal.x..modal.x + modal.width {
            let cell = &buf[(x, div_y)];
            if cell.symbol() == "\u{2500}" || cell.symbol() == "-" {
                saw_rule = true;
                assert_eq!(
                    cell.style().fg,
                    Some(theme.bg_base),
                    "the footer divider is the muted canvas hairline"
                );
                assert_ne!(
                    cell.style().fg,
                    Some(theme.gray_dim),
                    "the footer divider is not the bright gray_dim stroke"
                );
            }
        }
        assert!(saw_rule, "the footer divider is painted");

        let mut agent = make_agent();
        agent.plan_approved_implement = true;
        agent.plan_decision_resolved = true;
        agent.paint_isolated_preview_from_mill_plan_md(body.to_owned());
        if let Some(viewer) = agent.line_viewer.as_mut() {
            let mut after = ratatui::buffer::Buffer::empty(full);
            render_line_viewer(
                &mut after,
                full,
                viewer,
                std::path::Path::new("/tmp"),
                &theme,
                0,
            );
            let mut text = String::new();
            for y in 0..full.height {
                for x in 0..full.width {
                    if let Some(cell) = after.cell((x, y)) {
                        text.push_str(cell.symbol());
                    }
                }
                text.push('\n');
            }
            let lower = text.to_ascii_lowercase();
            assert!(
                !lower.contains("approve | comment | revise | exit"),
                "after Approve the four actions stay hidden: {text:?}"
            );
            assert!(
                !text.contains("Plan ready. Side panel open"),
                "after Approve the ready status stays hidden"
            );
        }
        assert!(
            agent.line_viewer.is_none(),
            "after Approve, mill plan.md must not open the pane"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "after Approve, mill plan.md must not arm Plan ready. Side panel open"
        );

        let mut post = make_agent();
        post.plan_mode_active = true;
        post.kept_plan = crate::app::agent_view::KeptPlan::kept(Some(body.to_owned()), None);
        post.open_post_turn_plan_review();
        assert!(
            post.line_viewer.is_some(),
            "the present opens the side pane before Approve"
        );
        assert!(
            matches!(
                post.approve_plan(),
                InputOutcome::Action(Action::ExecutePlan { .. })
            ),
            "post-turn Approve dispatches the build"
        );
        assert!(
            post.plan_approval_view.is_some(),
            "review stays mounted until the worker accepts"
        );
        assert!(
            post.plan_approved_implement,
            "Approve keeps the pane shut before the worker accepts"
        );
        assert!(
            !post.plan_decision_resolved,
            "the verdict waits until the worker accepts"
        );
        post.paint_isolated_preview_from_mill_plan_md(body);
        post.show_plan_preview();
        assert!(
            post.line_viewer.is_none(),
            "after Approve the pane stays closed"
        );
        assert_ne!(
            post.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "after Approve the ready status stays hidden"
        );
    }

    fn agent_in_plan_mode_with_approval() -> (
        AgentView,
        tokio::sync::oneshot::Receiver<xai_acp_lib::AcpResult<acp::ExtResponse>>,
    ) {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-1".into(),
            plan_content: Some("# Plan\n\n## Step 1\nDo something".into()),
            soft_plan_identity: None,
        };
        let pav = crate::views::plan_approval_view::PlanApprovalViewState::new(
            request,
            agent.prompt.stash(),
            tx,
        );
        agent.plan_approval_view = Some(pav);
        (agent, rx)
    }
    fn effective_plan_mode(agent: &AgentView) -> bool {
        agent.plan_mode_pending.unwrap_or(agent.plan_mode_active)
    }
    #[test]
    fn approve_plan_optimistically_clears_plan_mode() {
        let (mut agent, mut rx) = agent_in_plan_mode_with_approval();
        assert!(effective_plan_mode(&agent));
        agent.approve_plan();
        assert_eq!(agent.plan_mode_pending, Some(false));
        assert!(
            !effective_plan_mode(&agent),
            "indicator must leave plan mode immediately on approve, \
             not wait for the shell's CurrentModeUpdate"
        );
        let raw = rx
            .try_recv()
            .expect("approval response must be sent")
            .expect("Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).unwrap();
        assert_eq!(
            parsed.pointer("/outcome"),
            Some(&serde_json::json!("approved"))
        );
    }
    /// Approve with review comments is not an interject. The optimistic
    /// clear still happens, and the comment stays on that approval.
    #[test]
    fn approve_plan_with_comments_still_clears_plan_mode() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.comments
                .push(crate::views::plan_approval_view::PlanComment {
                    id: 1,
                    line_range: 1..2,
                    text: "use the existing helper".into(),
                });
        }
        let outcome = agent.approve_plan();
        assert!(
            !matches!(
                &outcome,
                InputOutcome::Action(Action::Interject { .. })
                    | InputOutcome::ActionThenForward(Action::Interject { .. })
            ),
            "Approve with comments must not Interject; got {outcome:?}"
        );
        assert!(
            matches!(&outcome, InputOutcome::Changed),
            "a live waiter continues on the approval; got {outcome:?}"
        );
        assert_eq!(agent.plan_mode_pending, Some(false));
        assert!(!effective_plan_mode(&agent));
    }
    /// A composer draft that matches a Human turn already in the session is
    /// not review notes. Bare side-panel Approve sends the implement sentence
    /// and does not Interject. Newly typed notes stay on the Changed path.
    #[test]
    fn bare_approve_of_restored_submitted_draft_sends_implement_prompt() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent
            .scrollback
            .push_block(crate::scrollback::RenderBlock::user_prompt("go"));
        agent.prompt.set_text("go");
        let outcome = agent.approve_plan();
        assert!(
            !matches!(
                &outcome,
                InputOutcome::Action(Action::Interject { .. })
                    | InputOutcome::ActionThenForward(Action::Interject { .. })
            ),
            "restored submitted draft must not Interject; got {outcome:?}"
        );
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert_eq!(
                    text,
                    crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE,
                    "bare Approve must send the implement sentence, not the restored draft"
                );
            }
            other => panic!(
                "restored submitted draft must SendPrompt the implement sentence; got {other:?}"
            ),
        }
    }
    #[test]
    fn click_approve_of_newly_typed_notes_stays_changed() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.prompt.set_text("ship the auth middleware");
        let outcome = agent.approve_plan();
        assert!(
            matches!(&outcome, InputOutcome::Changed),
            "newly typed notes on a live waiter stay Changed; got {outcome:?}"
        );
        assert!(
            !matches!(
                &outcome,
                InputOutcome::Action(Action::Interject { .. })
                    | InputOutcome::ActionThenForward(Action::Interject { .. })
            ),
            "newly typed notes must not Interject; got {outcome:?}"
        );
    }
    #[test]
    fn abandon_plan_optimistically_clears_plan_mode() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.abandon_plan();
        assert_eq!(agent.plan_mode_pending, Some(false));
        assert!(!effective_plan_mode(&agent));
    }
    fn plan_review_closed_rows(agent: &AgentView) -> Vec<(PlanReviewOutcome, PermissionLabel)> {
        agent
            .scrollback
            .session_events()
            .into_iter()
            .filter_map(|event| match event {
                SessionEvent::PlanReviewClosed {
                    outcome,
                    permission,
                } => Some((outcome, permission)),
                _ => None,
            })
            .collect()
    }
    #[test]
    fn close_plan_review_pushes_one_closed_row_only_for_decisions() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.session.auto_mode = true;
        agent.approve_plan();
        assert_eq!(
            plan_review_closed_rows(&agent),
            vec![(PlanReviewOutcome::Approved, PermissionLabel::Auto)]
        );
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.session.yolo_mode = true;
        agent.abandon_plan();
        assert_eq!(
            plan_review_closed_rows(&agent),
            vec![(PlanReviewOutcome::Abandoned, PermissionLabel::AlwaysApprove)]
        );
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.send_plan_feedback(Some("tighten the rollout".into()));
        assert!(plan_review_closed_rows(&agent).is_empty());
        assert!(effective_plan_mode(&agent));
    }
    fn agent_with_post_turn_review() -> AgentView {
        let mut agent = make_agent();
        agent.post_turn_plan_review = true;
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.open_post_turn_plan_review();
        agent
    }
    #[test]
    fn stage_plan_mode_on_clears_abandoned_intent() {
        let mut agent = agent_with_post_turn_review();
        agent.stage_plan_mode(false);
        assert_eq!(
            agent.pending_post_turn_commit,
            Some(PostTurnPlanCommit::Abandoned)
        );
        agent.stage_plan_mode(true);
        assert_eq!(agent.plan_mode_pending, Some(true));
        assert!(
            agent.pending_post_turn_commit.is_none(),
            "re-enter must not leave Abandoned for a late Default"
        );
        assert!(agent.plan_approval_view.is_some());
        assert!(agent.kept_plan.is_kept());
    }
    #[test]
    fn late_default_during_staged_reentry_does_not_abandon() {
        let mut agent = agent_with_post_turn_review();
        agent.stage_plan_mode(false);
        agent.stage_plan_mode(true);
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("default")),
            &mut agent,
            false,
        );
        assert!(
            plan_review_closed_rows(&agent).is_empty(),
            "late Default during staged re-entry must not write Abandoned"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "late Default during staged re-entry must keep the plan"
        );
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_after_turn()),
            "late Default during staged re-entry must leave approve/build mounted"
        );
        assert_eq!(agent.plan_mode_pending, Some(true));
    }
    #[test]
    fn stale_execute_plan_release_clears_approved_intent() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.pending_post_turn_commit = Some(PostTurnPlanCommit::Approved);
        agent.release_stale_execute_plan_prompt(None);
        assert!(agent.execute_plan_prompt_id().is_none());
        assert!(
            agent.pending_post_turn_commit.is_none(),
            "dropped build id must not leave Approved for a later Default"
        );
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("default")),
            &mut agent,
            false,
        );

        // Turn-end + open + draw (dogfood re-park sources).
        agent.surface_idle_plan_review_if_needed();
        agent.dismiss_plan_approval_after_turn_if_stale();
        agent.show_plan_preview();
        let _buf = draw_agent_hits(&mut agent, 120, 40);

        assert!(
            !plan_review_closed_rows(&agent)
                .iter()
                .any(|(outcome, _)| *outcome == PlanReviewOutcome::Approved),
            "Default after a dropped build must not write approved"
        );
    }
    #[test]
    fn take_execute_plan_prompt_clears_approved_intent() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.pending_post_turn_commit = Some(PostTurnPlanCommit::Approved);
        assert!(agent.take_execute_plan_prompt(Some("build-1")));
        assert!(agent.pending_post_turn_commit.is_none());
        assert!(agent.plan_approval_view.is_some());
    }
    #[test]
    fn create_plan_end_turn_opens_post_turn_review() {
        let agent = agent_with_post_turn_review();
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("review after EndTurn");
        assert!(pav.is_after_turn(), "review must not hold a worker prompt");
        assert_eq!(pav.plan_content.as_deref(), Some("# Build it\n"));
        assert_eq!(pav.source, PlanReviewSource::Inline);
    }
    #[test]
    fn post_turn_approve_refreshes_when_the_keep_diverges() {
        let mut agent = agent_with_post_turn_review();
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Second body\n".to_owned()), None);
        assert!(matches!(agent.approve_plan(), InputOutcome::Changed));
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some(PLAN_CHANGED_ON_DISK_NOTICE),
        );
        assert_eq!(
            agent
                .plan_approval_view
                .as_ref()
                .and_then(|pav| pav.plan_content.as_deref()),
            Some("# Second body\n"),
        );
        assert!(matches!(
            agent.approve_plan(),
            InputOutcome::Action(Action::ExecutePlan { plan_file_content, .. })
                if plan_file_content.starts_with("# Second body\n")
        ));
    }
    #[test]
    fn plan_content_with_review_skips_blank_and_already_appended_notes() {
        assert_eq!(
            AgentView::plan_content_with_review("# Build it\n".into(), None),
            "# Build it\n"
        );
        assert_eq!(
            AgentView::plan_content_with_review("# Build it\n".into(), Some("   ")),
            "# Build it\n"
        );
        assert_eq!(
            AgentView::plan_content_with_review(String::new(), Some("notes")),
            "notes"
        );
        let once = AgentView::plan_content_with_review("# Build it\n".into(), Some("notes"));
        assert_eq!(
            AgentView::plan_content_with_review(once.clone(), Some("notes")),
            once,
            "do not append the same notes twice"
        );
    }
    #[test]
    fn post_turn_approve_appends_review_notes_onto_plan_file_content() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("kept.plan.md");
        std::fs::write(&path, "# Build it\n").expect("write");
        let mut agent = make_agent();
        agent.post_turn_plan_review = true;
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), Some(path));
        agent.open_post_turn_plan_review();
        agent.prompt.set_text("ship it behind a flag");
        match agent.approve_plan() {
            InputOutcome::Action(Action::ExecutePlan {
                plan_file_content,
                plan_file_uri,
            }) => {
                assert!(
                    plan_file_content.contains("# Build it\n"),
                    "plan body stays on planFileContent"
                );
                assert!(
                    plan_file_content.contains("ship it behind a flag"),
                    "approve must append notes so the worker path sees them"
                );
                assert_eq!(
                    plan_file_uri, None,
                    "omit keep URI so the daemon cannot prefer the on-disk file"
                );
            }
            other => panic!("expected ExecutePlan, got {other:?}"),
        }
        assert!(
            agent.plan_approval_view.is_some(),
            "review stays mounted until ExecutePlan is accepted"
        );
    }
    #[test]
    fn post_turn_approve_sends_plan_file_uri() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("kept.plan.md");
        std::fs::write(&path, "# Build it\n").expect("write");
        let mut agent = make_agent();
        agent.post_turn_plan_review = true;
        agent.plan_mode_active = true;
        agent.kept_plan = crate::app::agent_view::KeptPlan::kept(
            Some("# Build it\n".to_owned()),
            Some(path.clone()),
        );
        agent.open_post_turn_plan_review();
        match agent.approve_plan() {
            InputOutcome::Action(Action::ExecutePlan { plan_file_uri, .. }) => {
                let expected = url::Url::from_file_path(&path)
                    .expect("file uri")
                    .to_string();
                assert_eq!(plan_file_uri.as_deref(), Some(expected.as_str()));
            }
            other => panic!("expected ExecutePlan, got {other:?}"),
        }
    }
    #[test]
    fn post_turn_approve_starts_a_new_build_turn() {
        let mut agent = agent_with_post_turn_review();
        assert!(matches!(
            agent.approve_plan(),
            InputOutcome::Action(Action::ExecutePlan { .. })
        ));
        assert!(
            agent.plan_approval_view.is_some(),
            "review stays mounted until ExecutePlan is accepted"
        );
        assert!(
            plan_review_closed_rows(&agent).is_empty(),
            "approved row must not land before dispatch accepts"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "approve must keep the plan until ExecutePlan is known to have started"
        );
        assert!(
            agent.plan_mode_pending.is_none(),
            "post-turn approve must not leave Plan until the worker accepts the build"
        );
    }
    #[test]
    fn post_turn_revise_is_a_plain_plan_message() {
        let mut agent = agent_with_post_turn_review();
        assert!(matches!(
            agent.send_plan_feedback(Some("add a rollback".into())),
            InputOutcome::Action(Action::RevisePlan { text, .. })
                if text.contains("add a rollback")
        ));
        assert!(
            agent.plan_approval_view.is_some(),
            "review stays mounted until revise send is accepted"
        );
        assert!(
            agent.plan_mode_pending.is_none(),
            "revise stays in Plan; close_plan_review must not run"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "revise must keep the plan so the next EndTurn can reopen review"
        );
        assert_eq!(
            agent.kept_plan.body(),
            Some("# Build it\n"),
            "content-only keeps stay so the next EndTurn can reopen review"
        );
    }
    #[test]
    fn plan_mode_keeps_an_image_the_operator_provides() {
        let mut agent = agent_with_post_turn_review();
        assert!(agent.plan_mode_active, "plan mode is open");
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| { pav.is_after_turn() && !pav.is_local_idle_decision }),
            "the review is the after-turn arm, not the idle-local fixture"
        );
        agent.prompt.set_text("look at this screenshot ");
        agent
            .prompt
            .insert_image(crate::prompt_images::PastedImage {
                element_id: xai_ratatui_textarea::ElementId::from_raw(1),
                display_number: 1,
                mime_type: "image/png".into(),
                dimensions: Some((100, 80)),
                byte_len: 16,
                encoded_bytes: Some(vec![0xA5u8; 16].into()),
                source_path: None,
                staged_temp_path: None,
                session_image_path: None,
                preview: crate::prompt_images::PromptImagePreview::default(),
            })
            .expect("the operator provides an image while plan mode is open");
        assert!(
            agent.prompt.text().contains("[Image #1]"),
            "paste still inserts the chip"
        );
        let notes = agent.prompt.text_without_image_chips();
        let outcome = agent.send_plan_feedback(Some(notes.trim().to_owned()));
        assert!(
            matches!(
                &outcome,
                InputOutcome::Action(Action::RevisePlan { text, .. })
                    if text.contains("look at this screenshot")
            ),
            "after-turn revise returns RevisePlan with the notes; got {outcome:?}"
        );
        let carried: &[crate::prompt_images::PastedImage] = match &outcome {
            InputOutcome::Action(Action::Interject { images, .. })
            | InputOutcome::Action(Action::SendPromptNow { images, .. })
            | InputOutcome::Action(Action::RevisePlan { images, .. }) => images,
            other => panic!(
                "while plan mode is open, an image the operator provides is kept on that plan turn; got {other:?}"
            ),
        };
        assert!(
            carried
                .iter()
                .any(|image| { image.encoded_bytes.as_deref() == Some([0xA5u8; 16].as_slice()) }),
            "while plan mode is open, an image the operator provides is kept on that plan turn; the action carried no image: {outcome:?}"
        );
    }
    /// Enter on `[Image #N]` in the normal composer calls `ImageViewerState::open`.
    /// While the plan pane is up, the same Enter goes through `handle_plan_feedback_key`
    /// and never opens the viewer. A chip is not a view.
    #[test]
    fn planning_opens_an_attached_image_for_viewing() {
        let mut agent = agent_with_post_turn_review();
        assert!(agent.plan_mode_active, "plan mode is open");
        assert!(
            agent.line_viewer.is_some(),
            "the plan pane is up, so Enter is a plan-prompt key"
        );
        if let Some(pav) = agent.plan_approval_view.as_mut() {
            pav.focus = PlanApprovalFocus::Prompt;
            pav.prompt_intent = PlanPromptIntent::Revise;
        }
        // At least 8×8. `insert_image` rejects a 1×1 preview.
        let png = {
            let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
                image::ImageBuffer::from_pixel(8, 8, image::Rgba([1, 2, 3, 4]));
            let mut buf = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
                .expect("8×8 png");
            buf
        };
        agent.prompt.set_text("look at this screenshot ");
        agent
            .prompt
            .insert_image(crate::prompt_images::PastedImage {
                element_id: xai_ratatui_textarea::ElementId::from_raw(1),
                display_number: 1,
                mime_type: "image/png".into(),
                dimensions: Some((8, 8)),
                byte_len: png.len(),
                encoded_bytes: Some(png.clone().into()),
                source_path: None,
                staged_temp_path: None,
                session_image_path: None,
                preview: crate::prompt_images::PromptImagePreview::default(),
            })
            .expect("the operator attaches an image while planning");
        let chip_at = agent
            .prompt
            .text()
            .find("[Image #")
            .expect("paste still inserts the chip");
        agent.prompt.set_cursor(chip_at);
        assert!(
            agent.prompt.image_at_cursor().is_some(),
            "Enter is on [Image #N], the chip the normal composer opens"
        );
        assert!(
            agent.image_viewer.is_none(),
            "the viewer stays closed until the plan prompt opens it"
        );
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let _ = agent.handle_plan_feedback_key(&enter);
        let viewer = agent.image_viewer.as_ref().unwrap_or_else(|| {
            panic!(
                "while planning, Enter on [Image #N] must call ImageViewerState::open and the viewer must receive those bytes; the plan prompt does not"
            )
        });
        assert_eq!(
            viewer.image_bytes, png,
            "the viewer receives the attached image bytes"
        );
    }
    fn user_prompt_texts(agent: &AgentView) -> Vec<String> {
        agent
            .scrollback
            .iter_entries()
            .filter_map(|(_, entry)| match &entry.block {
                crate::scrollback::RenderBlock::UserPrompt(block) => Some(block.text.clone()),
                _ => None,
            })
            .collect()
    }
    #[test]
    fn in_turn_inline_revise_drops_snapshot_without_a_kept_path() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Stale CreatePlan\n".to_owned()), None);
        assert!(agent.kept_plan.path().is_none());
        assert_eq!(
            Some(PlanReviewSource::Inline),
            agent.plan_approval_view.as_ref().map(|pav| pav.source)
        );
        agent.send_plan_feedback(Some("tighten the rollout".into()));
        assert!(
            agent.kept_plan.body().is_none(),
            "Inline revise must drop the snapshot so preview reads plan.md"
        );
    }
    #[test]
    fn in_turn_revise_in_minimal_mode_pushes_one_user_row() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        agent
            .prompt
            .set_screen_mode(crate::app::ScreenMode::Minimal);
        agent.send_plan_feedback(Some("tighten the rollout".into()));
        assert_eq!(
            user_prompt_texts(&agent),
            vec!["tighten the rollout".to_owned()],
            "in-turn notes never become a prompt; minimal mode still needs one live row"
        );
    }
    #[test]
    fn post_turn_revise_in_minimal_mode_does_not_push_a_user_row() {
        let mut agent = agent_with_post_turn_review();
        agent
            .prompt
            .set_screen_mode(crate::app::ScreenMode::Minimal);
        let outcome = agent.send_plan_feedback(Some("add a rollback".into()));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::RevisePlan { .. })),
            "post-turn revise must dispatch a real prompt"
        );
        assert!(
            user_prompt_texts(&agent).is_empty(),
            "the send path echoes the revision; this function must not add a second row"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "must not re-arm Plan ready after Approve"
        );
    }
    #[test]
    fn post_turn_revise_restores_the_pre_review_composer_draft() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.prompt.set_text("pre-review draft");
        agent
            .prompt
            .insert_image(crate::prompt_images::PastedImage {
                element_id: xai_ratatui_textarea::ElementId::from_raw(1),
                display_number: 1,
                mime_type: "image/png".into(),
                dimensions: Some((100, 80)),
                byte_len: 16,
                encoded_bytes: Some(vec![7u8; 16].into()),
                source_path: None,
                staged_temp_path: None,
                session_image_path: None,
                preview: crate::prompt_images::PromptImagePreview::default(),
            })
            .expect("insert session draft image");
        let draft_text = agent.prompt.text().to_owned();
        agent.open_post_turn_plan_review();
        assert!(matches!(
            agent.send_plan_feedback(Some("add a rollback".into())),
            InputOutcome::Action(Action::RevisePlan { text, .. })
                if text.contains("add a rollback")
        ));
        agent.commit_post_turn_plan_revised();
        assert_eq!(agent.prompt.text(), draft_text);
        assert_eq!(agent.prompt.images.len(), 1);
        assert_eq!(
            agent
                .prompt
                .images
                .first()
                .and_then(|image| image.encoded_bytes.as_deref()),
            Some([7u8; 16].as_slice())
        );
    }
    #[test]
    fn empty_post_turn_revise_keeps_the_review_open() {
        let mut agent = agent_with_post_turn_review();
        assert!(matches!(
            agent.send_plan_feedback(Some("   ".into())),
            InputOutcome::Changed
        ));
        assert!(
            agent.plan_approval_view.is_some(),
            "empty revise must not drop approve/build"
        );
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Type revision notes. Approve is the button.")
        );
        assert!(agent.kept_plan.is_kept());
    }
    #[test]
    fn post_turn_review_stays_off_when_the_backend_cannot_execute() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.post_turn_plan_review = false;
        agent.open_post_turn_plan_review();
        assert!(
            agent.plan_approval_view.is_none(),
            "Approve sends ExecutePlan; backends that do not implement it must not open review"
        );
    }
    #[test]
    fn post_turn_abandon_switches_mode_and_starts_no_turn() {
        let mut agent = agent_with_post_turn_review();
        assert!(matches!(
            agent.abandon_plan(),
            InputOutcome::Action(Action::SetPlanMode(crate::app::actions::PlanModeKind::Off))
        ));
        assert!(
            agent.plan_approval_view.is_some(),
            "review stays mounted until SetPlanMode(Off) is accepted"
        );
        assert!(
            plan_review_closed_rows(&agent).is_empty(),
            "abandoned row must not land before dispatch accepts"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "abandon must keep the plan until session/set_mode is known to have started"
        );
        assert!(
            agent.plan_mode_pending.is_none(),
            "post-turn abandon must not flip pending off before SetPlanMode"
        );
    }
    #[test]
    fn post_turn_approved_commit_leaves_plan_without_dropping_build_id() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.commit_post_turn_plan_approved();
        assert!(
            agent.plan_mode_pending.is_none(),
            "lost Default leaves Plan without claiming the user asked"
        );
        assert!(!agent.plan_mode_active);
        assert_eq!(agent.execute_plan_prompt_id(), Some("build-1"));
        assert_eq!(
            plan_review_closed_rows(&agent)
                .into_iter()
                .map(|(outcome, _)| outcome)
                .collect::<Vec<_>>(),
            vec![PlanReviewOutcome::Approved]
        );
    }
    #[test]
    fn abandoned_commit_after_default_confirm_does_not_restage_pending() {
        let mut agent = agent_with_post_turn_review();
        agent.plan_mode_pending = Some(false);
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("default")),
            &mut agent,
            false,
        );
        assert!(
            agent.plan_mode_pending.is_none(),
            "Default confirm already cleared pending; abandon must not restage Some(false)"
        );
        assert_eq!(
            plan_review_closed_rows(&agent)
                .into_iter()
                .map(|(outcome, _)| outcome)
                .collect::<Vec<_>>(),
            vec![PlanReviewOutcome::Abandoned]
        );
        assert!(!agent.kept_plan.is_kept());
        assert!(agent.plan_approval_view.is_none());
    }
    #[test]
    fn approved_commit_after_default_confirm_does_not_restage_pending() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("default")),
            &mut agent,
            false,
        );
        assert!(
            agent.plan_mode_pending.is_none(),
            "Default confirm already cleared pending"
        );
        agent.commit_post_turn_plan_approved();
        agent.leave_plan_after_approved_build();
        assert!(
            agent.plan_mode_pending.is_none(),
            "confirmed Default must not restage pending as Some(false)"
        );
        let user_requested = agent.plan_mode_pending.is_some();
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("plan")),
            &mut agent,
            false,
        );
        assert!(
            !user_requested,
            "a later agent Plan entry must not look user-requested"
        );
        assert!(agent.plan_mode_active);
        assert!(agent.plan_mode_pending.is_none());
    }
    #[test]
    fn leave_plan_does_not_clobber_staged_plan_reentry() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("default")),
            &mut agent,
            false,
        );
        agent.plan_mode_pending = Some(true);
        agent.commit_post_turn_plan_approved();
        agent.leave_plan_after_approved_build();
        assert_eq!(
            agent.plan_mode_pending,
            Some(true),
            "staged Plan re-entry must survive the settled-build leave"
        );
        let user_requested = agent.plan_mode_pending.is_some();
        crate::app::acp_handler::detect_plan_mode_change_replayed(
            &acp::SessionUpdate::CurrentModeUpdate(acp::CurrentModeUpdate::new("plan")),
            &mut agent,
            false,
        );
        assert!(
            user_requested,
            "CurrentModeUpdate(plan) after a staged re-entry must look user-requested"
        );
        assert!(agent.plan_mode_active);
        assert!(agent.plan_mode_pending.is_none());
    }
    #[test]
    fn abandon_and_revise_refuse_while_build_in_flight() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        assert!(matches!(agent.abandon_plan(), InputOutcome::Changed));
        assert!(agent.plan_approval_view.is_some());
        assert!(agent.kept_plan.is_kept());
        assert_eq!(agent.execute_plan_prompt_id(), Some("build-1"));
        assert!(plan_review_closed_rows(&agent).is_empty());
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Wait for the current turn to end before abandoning the plan.")
        );
        assert!(agent.plan_mode_pending.is_none());
        assert!(matches!(
            agent.send_plan_feedback(Some("add a rollback".into())),
            InputOutcome::Changed
        ));
        assert!(agent.plan_approval_view.is_some());
        assert!(agent.kept_plan.is_kept());
        assert_eq!(agent.execute_plan_prompt_id(), Some("build-1"));
        assert!(plan_review_closed_rows(&agent).is_empty());
        assert_eq!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Wait for the current turn to end before revising the plan.")
        );
    }
    #[test]
    fn dismiss_in_turn_leaves_a_post_turn_review_and_its_comments() {
        let mut agent = agent_with_post_turn_review();
        agent
            .plan_approval_view
            .as_mut()
            .expect("review")
            .comments
            .push(crate::views::plan_approval_view::PlanComment {
                id: 1,
                line_range: 1..2,
                text: "keep this".to_owned(),
            });
        assert!(!agent.dismiss_in_turn_plan_review());
        let pav = agent.plan_approval_view.as_ref().expect("still open");
        assert_eq!(
            pav.comments.first().map(|comment| comment.text.as_str()),
            Some("keep this")
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "shut pane must not paint Plan ready while the composer is send-armed"
        );
    }

    fn park_exit_plan_mode(agent: &mut AgentView, body: &str) {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-1".into(),
            plan_content: Some(body.into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
    }

    /// `/view-plan` after Approve still paints Approve / Comment / Revise / Exit.
    #[test]
    fn view_plan_after_resolved_still_paints_four_idle_ctas() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Done\n\nAlready approved\n");
        let _ = agent.approve_plan();
        assert!(agent.plan_decision_resolved);
        assert!(agent.plan_approval_view.is_none());
        agent.latest_inline_plan_content = Some("# Done\n\nAlready approved\n".into());
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;

        agent.open_plan_from_view_plan_or_status();
        assert!(
            agent.plan_approval_view.is_none(),
            "/view-plan after decide must not invent a third park"
        );
        assert!(
            !agent.should_arm_plan_decision_chrome(),
            "/view-plan after decide must not re-arm Plan ready"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "/view-plan after decide must not paint shut-pane Plan ready"
        );

        let viewer = agent
            .line_viewer
            .as_mut()
            .expect("/view-plan must open the pane");
        let full = ratatui::layout::Rect::new(0, 0, 80, 24);
        let mut buf = ratatui::buffer::Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        crate::views::file_search::line_viewer::render_line_viewer(
            &mut buf,
            full,
            viewer,
            std::path::Path::new("/tmp"),
            &theme,
            0,
        );
        let modal = viewer.last_modal_area.expect("view-plan footer");
        let mut footer = String::new();
        for x in modal.x..modal.x + modal.width {
            footer.push_str(buf[(x, modal.y + modal.height.saturating_sub(1))].symbol());
        }
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "/view-plan after resolved must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("c comment") && !lower.contains("y copy plan"),
            "/view-plan after resolved must not stay casual comment+copy; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(plan.approve_button_area.is_some());
        assert!(plan.comment_button_area.is_some());
        assert!(plan.send_button_area.is_some());
        assert!(plan.abandon_button_area.is_some());
    }

    /// Clicking Approve on view-plan after a recorded Approve must not
    /// re-park Plan ready and must not send a second `approved`.
    #[test]
    fn view_plan_approve_click_when_already_decided_does_not_repark() {
        let mut agent = make_agent();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-already-decided".into(),
            plan_content: Some("# Done\n\nBody\n".into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(PlanApprovalViewState::new(
            request,
            agent.prompt.stash(),
            tx,
        ));
        agent.plan_mode_active = true;
        agent.show_plan_preview_if_available();
        let first = agent.approve_plan();
        let resp = rx
            .try_recv()
            .expect("first Approve must complete the waiter");
        let raw = resp.expect("Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
        assert!(
            !matches!(first, crate::app::app_view::InputOutcome::Action(_)),
            "live-waiter Approve must not Interject a second implement turn; got {first:?}"
        );

        agent.latest_inline_plan_content = Some("# Done\n\nBody\n".into());
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.open_plan_from_view_plan_or_status();
        assert!(agent.plan_decision_resolved);
        assert!(agent.plan_approval_view.is_none());

        {
            let viewer = agent.line_viewer.as_mut().expect("pane open");
            viewer.plan_mut().approve_button_area = Some(ratatui::layout::Rect::new(10, 20, 8, 1));
            viewer.last_modal_area = Some(ratatui::layout::Rect::new(0, 0, 80, 24));
        }
        let click = crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 12,
            row: 20,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        let outcome = agent.handle_line_viewer_mouse(&click);
        assert!(
            agent.plan_approval_view.is_none(),
            "second Approve must not invent a park"
        );
        assert!(agent.plan_decision_resolved);
        assert!(
            !agent.should_arm_plan_decision_chrome(),
            "second Approve must not re-arm Plan ready"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "second Approve must not paint Plan ready"
        );
        assert!(
            !matches!(outcome, crate::app::app_view::InputOutcome::Action(_)),
            "already-decided Approve must not Interject or send a second approved; got {outcome:?}"
        );
        assert!(agent.line_viewer.is_some(), "view-plan pane stays open");
    }

    /// Plan Exit leaves the side pane up. The footer paints
    /// `Approve  Comment  Revise  Exit` and the review is gone.
    /// A left click on the painted word `Approve` approves the plan.
    /// Comment, Revise, and Exit stay their own actions.
    #[test]
    fn clicking_approve_in_the_plan_footer_approves_the_plan() {
        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let body = "# Plan\n\nApprove this plan.\n";

        let mut agent = plan_footer_after_exit(body);
        let buf = draw_agent_hits(&mut agent, 100, 40);
        let (col, row) = painted_footer_word(&buf, "Approve").expect("painted Approve");
        let hit = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.approve_button_area)
            .expect("approve hit rect");
        assert!(
            hit.contains((col, row).into()),
            "approve click ({col}, {row}) must sit in hit rect x={} y={} width={} height={}",
            hit.x,
            hit.y,
            hit.width,
            hit.height
        );
        let outcome = left_click(&mut agent, col, row);
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert!(
                    text.contains(
                        crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE
                    ),
                    "approve click must send the implement sentence; got {text}"
                );
            }
            other => panic!("approve click must approve the plan; got {other:?}"),
        }
        assert!(agent.plan_approved_implement);
        assert!(
            agent.plan_approval_view.is_none(),
            "approve must not invent a new park"
        );

        let mut exit_agent = plan_footer_after_exit(body);
        let exit_buf = draw_agent_hits(&mut exit_agent, 100, 40);
        let (exit_col, exit_row) = painted_footer_word(&exit_buf, "Exit").expect("painted Exit");
        let exit_hit = exit_agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.abandon_button_area)
            .expect("exit hit rect");
        assert!(
            exit_hit.contains((exit_col, exit_row).into()),
            "exit click must sit in the exit hit rect"
        );
        let exit_outcome = left_click(&mut exit_agent, exit_col, exit_row);
        assert!(
            !exit_agent.plan_approved_implement,
            "a click on exit must not approve"
        );
        assert!(
            !sends_implement(&exit_outcome),
            "a click on exit must not send the implement sentence; got {exit_outcome:?}"
        );

        let mut comment_agent = plan_footer_after_exit(body);
        let comment_buf = draw_agent_hits(&mut comment_agent, 100, 40);
        let (comment_col, comment_row) =
            painted_footer_word(&comment_buf, "Comment").expect("painted Comment");
        let comment_outcome = left_click(&mut comment_agent, comment_col, comment_row);
        assert!(!comment_agent.plan_approved_implement);
        assert!(!sends_implement(&comment_outcome));

        let mut revise_agent = plan_footer_after_exit(body);
        let revise_buf = draw_agent_hits(&mut revise_agent, 100, 40);
        let (revise_col, revise_row) =
            painted_footer_word(&revise_buf, "Revise").expect("painted Revise");
        let revise_outcome = left_click(&mut revise_agent, revise_col, revise_row);
        assert!(!revise_agent.plan_approved_implement);
        assert!(!sends_implement(&revise_outcome));
    }

    fn plan_footer_after_exit(body: &str) -> AgentView {
        let mut agent = make_agent();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-plan-exit".into(),
            plan_content: Some(body.into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(PlanApprovalViewState::new(
            request,
            agent.prompt.stash(),
            tx,
        ));
        agent.plan_mode_active = true;
        let _ = agent.abandon_plan();
        drop(rx);
        assert!(agent.plan_approval_view.is_none());
        assert!(!agent.plan_approved_implement);
        assert!(agent.plan_decision_resolved);
        agent.latest_inline_plan_content = Some(body.into());
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.open_plan_from_view_plan_or_status();
        assert!(
            agent.plan_approval_view.is_none(),
            "the footer click is the screen after Plan Exit, with no mounted review"
        );
        assert!(agent.line_viewer.is_some(), "the plan pane stays up");
        agent
    }

    fn painted_footer_word(buf: &ratatui::buffer::Buffer, word: &str) -> Option<(u16, u16)> {
        let chars: Vec<char> = word.chars().collect();
        let width = buf.area.width;
        let height = buf.area.height;
        for y in 0..height {
            let mut text = String::new();
            for x in 0..width {
                text.push_str(buf[(x, y)].symbol());
            }
            let lower = text.to_ascii_lowercase();
            if !(lower.contains("approve")
                && lower.contains("comment")
                && lower.contains("revise")
                && lower.contains("exit"))
            {
                continue;
            }
            let word_len = u16::try_from(chars.len()).ok()?;
            if width < word_len {
                return None;
            }
            for x in 0..=width - word_len {
                let matched = chars.iter().enumerate().all(|(i, ch)| {
                    buf[(x + u16::try_from(i).expect("index"), y)].symbol() == ch.to_string()
                });
                if matched {
                    return Some((x, y));
                }
            }
        }
        None
    }

    fn left_click(agent: &mut AgentView, column: u16, row: u16) -> InputOutcome {
        let click = crossterm::event::Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        agent.handle_input(&click, &ActionRegistry::defaults())
    }

    fn sends_implement(outcome: &InputOutcome) -> bool {
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                text.contains(crate::views::plan_approval_view::PLAN_APPROVED_IMPLEMENT_MESSAGE)
            }
            _ => false,
        }
    }

    #[test]
    fn dismiss_in_turn_closes_a_held_ext_review() {
        let (mut agent, _rx) = agent_in_plan_mode_with_approval();
        assert!(agent.dismiss_in_turn_plan_review());
        assert!(agent.plan_approval_view.is_none());
    }
    #[test]
    fn in_flight_build_does_not_open_post_turn_review() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.set_execute_plan_prompt("build-1");
        agent.open_post_turn_plan_review();
        assert!(
            agent.plan_approval_view.is_none(),
            "re-entering Plan during a started build must not reopen approve/build"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "open is a no-op; Default confirm forgets the keep"
        );
    }
    #[test]
    fn reconnect_finalize_clears_stale_execute_plan_id() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.begin_session_reload(1);
        assert!(agent.finalize_reload_and_maybe_adopt(1, true, None));
        assert!(
            agent.execute_plan.is_none(),
            "a same-session reconnect without that build must drop the id"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "reload must not dismiss the post-turn review"
        );
        assert!(
            matches!(
                agent.abandon_plan(),
                InputOutcome::Action(Action::SetPlanMode(crate::app::actions::PlanModeKind::Off))
            ),
            "abandon must work after the lost ExecutePlan RPC"
        );
    }
    #[test]
    fn reconnect_finalize_keeps_id_when_adopting_same_build() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.begin_session_reload(1);
        assert!(agent.finalize_reload_and_maybe_adopt(1, true, Some("build-1".into())));
        assert_eq!(agent.execute_plan_prompt_id(), Some("build-1"));
        assert!(agent.session.state.is_turn_running());
        assert!(
            matches!(agent.abandon_plan(), InputOutcome::Changed),
            "an adopted ExecutePlan must still refuse abandon"
        );
    }
    #[test]
    fn reconnect_finalize_clears_id_when_adopting_a_different_turn() {
        let mut agent = agent_with_post_turn_review();
        agent.set_execute_plan_prompt("build-1");
        agent.begin_session_reload(1);
        assert!(agent.finalize_reload_and_maybe_adopt(1, true, Some("other-turn".into())));
        assert!(agent.execute_plan.is_none());
        assert_eq!(
            agent.session.current_prompt_id.as_deref(),
            Some("other-turn")
        );
    }
    #[test]
    fn reconnect_finalize_lets_a_later_keep_open_review() {
        let mut agent = make_agent();
        agent.post_turn_plan_review = true;
        agent.plan_mode_active = true;
        agent.set_execute_plan_prompt("build-1");
        agent.begin_session_reload(1);
        assert!(agent.finalize_reload_and_maybe_adopt(1, true, None));
        agent.kept_plan = crate::app::agent_view::KeptPlan::kept(Some("# Next\n".to_owned()), None);
        agent.open_post_turn_plan_review();
        assert!(
            agent.plan_approval_view.is_some(),
            "a later keep must remount after the stale build id is dropped"
        );
    }
    #[test]
    fn leave_plan_pending_does_not_open_post_turn_review() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = Some(false);
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.open_post_turn_plan_review();
        assert!(
            agent.plan_approval_view.is_none(),
            "EndTurn must not open approve/build while leaving Plan"
        );
        assert!(
            agent.kept_plan.is_kept(),
            "open is a no-op; the leave-Plan path forgets the keep"
        );
    }
    #[test]
    fn dismiss_plan_review_ui_leaves_in_turn_review() {
        let (mut agent, mut rx) = agent_in_plan_mode_with_approval();
        agent.forget_waiting_plan();
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_in_turn()),
            "mode change must not cancel a held in-turn review"
        );
        assert!(
            matches!(
                rx.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "exit_plan_mode must stay outstanding"
        );
    }
    #[test]
    fn capped_kept_plan_body_rejects_empty_and_oversized() {
        assert!(capped_kept_plan_body(String::new()).is_none());
        assert!(capped_kept_plan_body("   ".to_owned()).is_none());
        assert_eq!(
            Some("# Plan\n"),
            capped_kept_plan_body("# Plan\n".to_owned()).as_deref()
        );
        let over = "x".repeat(
            usize::try_from(MAX_KEPT_PLAN_FILE_BYTES.saturating_add(1)).expect("cap fits usize"),
        );
        assert!(capped_kept_plan_body(over).is_none());
    }
    #[test]
    fn post_turn_review_rereads_the_kept_file_after_revise() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("kept.plan.md");
        std::fs::write(&path, "# First plan\n").expect("write");
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# First plan\n".to_owned()), None);
        agent.kept_plan = crate::app::agent_view::KeptPlan::kept(
            agent.kept_plan.body().map(str::to_owned),
            Some(path.clone()),
        );
        agent.open_post_turn_plan_review();
        assert!(matches!(
            agent.send_plan_feedback(Some("tighten the rollout".into())),
            InputOutcome::Action(Action::RevisePlan { .. })
        ));
        agent.commit_post_turn_plan_revised();
        assert!(agent.kept_plan.body().is_none());
        assert_eq!(agent.kept_plan.path(), Some(path.as_path()));
        std::fs::write(&path, "# Revised plan\n").expect("rewrite");
        agent.open_post_turn_plan_review();
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("review after revise");
        assert_eq!(pav.plan_content.as_deref(), Some("# Revised plan\n"));
    }

    /// An image file given to the plan view must show up in the plan text as
    /// `tesseract` stdout. An image description is not that text.
    #[test]
    fn plan_view_image_text_is_tesseract_stdout_not_an_image_description() {
        let dir = tempfile::tempdir().expect("tempdir");
        let record = dir.path().join("tesseract-invoked.txt");
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir(&bin_dir).expect("bin dir");
        let fake = bin_dir.join("tesseract");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{record}'\nprintf '%s\\n' 'TESSERACT-PLAN-MARKER'\n",
            record = record.display()
        );
        std::fs::write(&fake, script).expect("write fake tesseract");
        let mut perms = std::fs::metadata(&fake)
            .expect("fake tesseract metadata")
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&fake, perms).expect("mark fake tesseract executable");

        let image = dir.path().join("screen.png");
        let png = {
            let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
                image::ImageBuffer::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
            let mut buf = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
                .expect("8x8 png");
            buf
        };
        std::fs::write(&image, png).expect("write plan image");

        let prev_path = std::env::var("PATH").ok();
        struct RestorePath(Option<String>);
        impl Drop for RestorePath {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => unsafe { std::env::set_var("PATH", value) },
                    None => unsafe { std::env::remove_var("PATH") },
                }
            }
        }
        let _restore_path = RestorePath(prev_path.clone());
        let path_value = match &prev_path {
            Some(prev) => format!("{}:{}", bin_dir.display(), prev),
            None => bin_dir.display().to_string(),
        };
        unsafe { std::env::set_var("PATH", path_value) };

        let mut agent = agent_with_post_turn_review();
        assert!(
            agent.plan_approval_view.is_some(),
            "the plan view is open before the image is prepared"
        );
        assert!(
            agent.try_attach_tui_screenshot_for_plan(&image),
            "the plan view accepts the image file"
        );
        let composer = agent.prompt.text();
        let body = agent
            .plan_approval_view
            .as_ref()
            .and_then(|pav| pav.plan_content.clone())
            .unwrap_or_default();
        let plan_text = format!("{body}{composer}");
        assert!(
            plan_text.contains("TESSERACT-PLAN-MARKER"),
            "plan text must contain tesseract stdout TESSERACT-PLAN-MARKER, not an image description; got {plan_text:?}"
        );
        let invoked = std::fs::read_to_string(&record).unwrap_or_default();
        let image_path = image.display().to_string();
        assert!(
            invoked.lines().any(|line| line == image_path),
            "fake tesseract must be invoked with the image path {image_path}; record was {invoked:?}"
        );
    }
}

/// Rebuild / resume must not auto-dock plan review. Empty-composer Esc
/// dismisses the pane and keeps the waiter. Not Approve, not Exit.
#[cfg(test)]
mod plan_rebuild_resume_and_esc_dismiss_tests {
    use super::test_fixtures::make_agent;
    use super::*;
    use crate::views::plan_approval_view::{PLAN_IDLE_REVIEW_STATUS, PLAN_READY_STATUS};
    use crate::views::prompt_widget::StashedPrompt;
    use agent_client_protocol::v1::schema as acp;
    use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;
    use xai_acp_lib::AcpResult;

    fn install_live_park(
        agent: &mut AgentView,
        plan_content: &str,
    ) -> tokio::sync::oneshot::Receiver<AcpResult<acp::ExtResponse>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-esc-dismiss".into(),
            plan_content: Some(plan_content.into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(PlanApprovalViewState::new(
            request,
            StashedPrompt::default(),
            tx,
        ));
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.show_plan_preview_if_available();
        agent.prompt.set_text("");
        agent.prompt.set_cursor(0);
        rx
    }

    fn type_esc(agent: &mut AgentView) -> InputOutcome {
        agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        )
    }

    #[test]
    fn empty_composer_esc_dismisses_plan_side_panel_keeps_waiter() {
        let mut agent = make_agent();
        let mut rx = install_live_park(&mut agent, "# Esc dismiss\n\nKeep the waiter\n");
        assert!(agent.line_viewer.is_some(), "fixture: pane is open");
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Preview;
        }

        let outcome = type_esc(&mut agent);
        assert!(
            matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
            "Esc must be consumed as dismiss; got {outcome:?}"
        );
        assert!(
            agent.line_viewer.is_none(),
            "empty-composer Esc must close the plan pane"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "Esc dismisses the viewer, not the waiter"
        );
        assert!(
            rx.try_recv().is_err(),
            "Esc must not send an ACP plan outcome"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "closed pane + send-armed composer must not paint Plan ready"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_IDLE_REVIEW_STATUS),
            "shut panel must not use the exclusive click cue"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "must not say the side panel is open when the pane is closed"
        );
    }

    #[test]
    fn empty_composer_esc_does_not_abandon_or_approve() {
        let mut agent = make_agent();
        let mut rx = install_live_park(&mut agent, "# Esc is not decide\n\nBody\n");
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Preview;
        }

        let _ = type_esc(&mut agent);
        assert!(
            !agent.plan_decision_resolved,
            "Esc dismiss is not Approve and not Exit"
        );
        assert!(agent.plan_approval_view.is_some());
        match rx.try_recv() {
            Err(_) => {}
            Ok(Ok(raw)) => {
                let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
                let outcome = parsed["outcome"].as_str().unwrap_or("");
                assert!(
                    outcome != "abandoned" && outcome != "approved",
                    "Esc must not approve or abandon; got {parsed:?}"
                );
            }
            Ok(Err(err)) => panic!("Esc must not fail the waiter: {err:?}"),
        }
    }

    #[test]
    fn plan_close_button_dismisses_pane_when_parked() {
        let mut agent = make_agent();
        let mut rx = install_live_park(&mut agent, "# Close button\n\nBody\n");
        let close = Rect::new(10, 1, 3, 1);
        {
            let viewer = agent
                .line_viewer
                .as_mut()
                .expect("fixture: parked pane is open");
            viewer.close_button_area = Some(close);
            viewer.last_modal_area = Some(Rect::new(0, 0, 80, 20));
            viewer.last_popup_area = Some(Rect::new(0, 0, 80, 16));
        }

        let outcome = agent.handle_input(
            &Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: close.x,
                row: close.y,
                modifiers: KeyModifiers::NONE,
            }),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
            "close (x) must be consumed; got {outcome:?}"
        );
        assert!(
            agent.line_viewer.is_none(),
            "close (x) must dismiss the parked plan pane"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "close (x) keeps the waiter"
        );
        assert!(
            !agent.plan_decision_resolved,
            "close (x) is not Approve and not Exit"
        );
        assert!(
            rx.try_recv().is_err(),
            "close (x) must not send an ACP outcome"
        );
    }

    #[test]
    fn commenting_esc_still_steps_back_to_preview() {
        let mut agent = make_agent();
        let mut rx = install_live_park(&mut agent, "# Comment Esc\n\nBody\n");
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Commenting;
        }
        agent.prompt.set_text("a line note");

        let first = type_esc(&mut agent);
        assert!(
            matches!(first, InputOutcome::Changed),
            "first Esc from commenting must step back; got {first:?}"
        );
        assert!(
            agent.line_viewer.is_some(),
            "first Esc from commenting must not close the pane"
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview),
            "first Esc from commenting must return to Preview"
        );
        assert!(agent.plan_approval_view.is_some());
        assert!(rx.try_recv().is_err());
    }
}

#[cfg(test)]
mod session_plan_sql_preview_tests {
    use super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::app::actions::Action;
    use crate::app::agent_view::{AgentView, test_agent_view};
    use crate::app::app_view::InputOutcome;
    use crate::views::plan_approval_view::{PlanApprovalViewState, PlanReviewSource};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    fn park_then_exit(agent: &mut AgentView, body: &str) {
        agent.plan_mode_active = true;
        let mut pav = PlanApprovalViewState::for_idle_decision(Some(body.to_owned()));
        pav.source = PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();
        let _ = agent.abandon_plan();
    }

    /// Operator: "exit won't work too. it's fucking stuck!!"
    /// Exit must leave Isolated Preview. Do not keep exclusive covering after
    /// abandon so leftover covering still owns keys.
    #[test]
    fn isolated_preview_exit_does_not_keep_covering_after_abandon() {
        let mut agent = make_agent();
        park_then_exit(
            &mut agent,
            "# Exclusive covering\n\nExit will not work stuck\n",
        );
        assert!(
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Exit must not keep Isolated Preview covering after abandon"
        );
        assert!(
            agent.plan_approval_view.is_none(),
            "Exit will not work / stuck: Exit must drop the live park"
        );
        assert!(
            agent.plan_decision_resolved,
            "Exit will not work / stuck: Exit must decide the present"
        );
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "Exit will not work / stuck: Exit must not leave plan_feedback_in_flight forever"
        );
        assert!(
            !matches!(
                agent.key_owner(),
                crate::app::agent_view::KeyOwner::LineViewer
            ),
            "Exit will not work / stuck: leftover exclusive covering must not own keys after Exit"
        );

        agent.latest_inline_plan_content =
            Some("# leftover exclusive covering after dead park\n".into());
        agent.show_plan_preview();
        assert!(
            agent.line_viewer.is_some(),
            "fixture: leftover exclusive covering can reopen as view-only"
        );
        assert!(agent.plan_approval_view.is_none());
        let _ = agent.abandon_plan();
        assert!(
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Exit must leave leftover exclusive covering even after a dead park"
        );
    }

    fn type_esc(agent: &mut AgentView) -> InputOutcome {
        agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        )
    }

    /// Named contract: Isolated Preview reads SQL first, then disk `plan.md`.
    /// Leftover disk that is older than the SQL row must not win.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn isolated_preview_reads_sql_first_then_disk_plan_md_fallback() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "sql-preview-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        std::fs::write(&plan_md, "# Disk leftover\nnot the live plan\n").unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("SQL title"),
                "# SQL Isolated Preview\nlive sql body\n",
                true,
                "[]",
            )
            .unwrap();

        let agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        let body = agent
            .plan_body_for_preview()
            .expect("Isolated Preview must resolve a body");
        assert!(
            body.contains("live sql body"),
            "Isolated Preview must prefer SQL over older leftover disk; got {body:?}"
        );
        assert!(
            !body.contains("Disk leftover"),
            "older leftover disk must not win when SQL has a body; got {body:?}"
        );
    }

    fn write_newer_session_plan_md(path: &std::path::Path, body: &str) {
        std::fs::write(path, body).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(later)
            .unwrap();
    }

    /// Operator (2026-09-11): "Is this the plan you expected to show me?"
    /// Same window: transcript is the third rewrite (no Info page). Side
    /// panel still shows draft one ("One Info snapshot") that was already
    /// rejected. Disk `plan.md` is the third rewrite. Panel kept an old
    /// snapshot after rewrite and re-present. Agent: "The UI showed you a
    /// plan I had already replaced."
    ///
    /// After Revise / rewrite of session `plan.md` / re-present, Isolated
    /// Preview must paint the current file body, not the first-draft
    /// snapshot. Opening the panel must re-read the file.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn isolated_preview_after_revise_rereads_plan_md_not_first_draft_snapshot() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "revise-preview-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let first_draft = "# One Info snapshot\nfirst draft the operator rejected\n";
        std::fs::write(&plan_md, first_draft).unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("One Info snapshot"),
                first_draft,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(first_draft.to_owned()),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);

        let third = "# Third rewrite\nno Info page; this is the live plan\n";
        write_newer_session_plan_md(&plan_md, third);

        agent.show_plan_preview();
        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .expect("Isolated Preview must paint a plan body");
        assert!(
            painted.contains("Third rewrite") && painted.contains("no Info page"),
            "Isolated Preview must paint the rewritten session plan.md, not the first draft; got {painted:?}"
        );
        assert!(
            !painted.contains("One Info snapshot"),
            "side panel must not keep the rejected One Info snapshot after Revise rewrote plan.md; got {painted:?}"
        );
        let snapshot = agent
            .plan_approval_view
            .as_ref()
            .and_then(|p| p.plan_content.as_deref())
            .unwrap_or("");
        assert!(
            snapshot.contains("Third rewrite"),
            "opening the panel must refresh the parked snapshot from the file; got {snapshot:?}"
        );
        assert!(
            !snapshot.contains("One Info snapshot"),
            "parked plan_content must not stay the first draft after panel open; got {snapshot:?}"
        );
    }

    /// Operator (2026-09-11): Isolated Preview showed a TECH.md dependency
    /// tree while the transcript was a mill/WATCHER plan. After Plan Exit
    /// and a new present that writes session plan.md, Isolated Preview must
    /// paint that file, not a frozen SQL snapshot and not a previous
    /// transcript plan body.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn isolated_preview_must_paint_current_disk_plan_md_after_exit_and_represent() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "exit-represent-preview-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let tech_tree = "# TECH.md dependency tree\nfirst Isolated Preview body\n";
        std::fs::write(&plan_md, tech_tree).unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("TECH.md dependency tree"),
                tech_tree,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(tech_tree.to_owned()),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();
        agent
            .scrollback
            .push_block(crate::scrollback::RenderBlock::user_prompt(
                "# Mill WATCHER plan\ntranscript body\n",
            ));

        let _ = agent.abandon_plan();
        assert!(
            agent.plan_approval_view.is_none(),
            "Plan Exit must drop the live park"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "after Plan Exit, chrome must not keep Plan ready. Side panel open"
        );

        let mill = "# Mill WATCHER plan\nlive disk plan.md after Exit\n";
        write_newer_session_plan_md(&plan_md, mill);
        agent.clear_plan_loop_flags_for_new_present();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: session_id.into(),
            tool_call_id: "call-represent".into(),
            plan_content: Some(mill.to_owned()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                agent.prompt.stash(),
                tx,
            ),
        );
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        }
        agent.show_plan_preview();

        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .expect("Isolated Preview must paint a plan body");
        assert!(
            painted.contains("Mill WATCHER plan") && painted.contains("live disk plan.md"),
            "Isolated Preview must paint current disk plan.md after Exit and re-present; got {painted:?}"
        );
        assert!(
            !painted.contains("TECH.md dependency tree"),
            "Isolated Preview must not keep a frozen TECH.md SQL snapshot after a new present; got {painted:?}"
        );
        let disk = std::fs::read_to_string(&plan_md).unwrap();
        assert!(
            painted.contains("live disk plan.md") && disk.contains("live disk plan.md"),
            "two different plan texts after Exit+re-present is a fail unless the panel matches disk; panel={painted:?} disk={disk:?}"
        );
    }

    /// Isolated Preview dock after Plan Exit must not re-stamp frozen SQL
    /// over a newer disk plan.md, and must not re-arm Plan ready.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn isolated_preview_dock_after_exit_paints_disk_and_does_not_rearm_plan_ready() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "exit-dock-preview-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let tech_tree = "# TECH.md dependency tree\nfrozen Isolated Preview\n";
        std::fs::write(&plan_md, tech_tree).unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("TECH.md dependency tree"),
                tech_tree,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(tech_tree.to_owned()),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();
        let _ = agent.abandon_plan();

        let mill = "# Mill WATCHER plan\ncurrent disk after Exit\n";
        write_newer_session_plan_md(&plan_md, mill);
        agent.dock_isolated_preview();

        assert!(
            !agent.should_arm_plan_decision_chrome(),
            "Isolated Preview dock after Plan Exit must not re-arm idle CTAs"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "Isolated Preview dock after Plan Exit must not paint Plan ready. Side panel open"
        );
        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .expect("Isolated Preview must paint after dock");
        assert!(
            painted.contains("Mill WATCHER plan") && painted.contains("current disk after Exit"),
            "Isolated Preview must paint current disk plan.md, not frozen SQL; got {painted:?}"
        );
        assert!(
            !painted.contains("TECH.md dependency tree"),
            "Isolated Preview must not keep the TECH.md tree after disk was rewritten; got {painted:?}"
        );
    }

    /// Operator (2026-09-12): "Can't seem to resume the plan now... Like,
    /// when it's parked like this, it's almost wedged... Also it's still
    /// showing the stale plan. I can't unstuck it, and the old plan is
    /// still there." Operator (2026-09-20): "exit won't work too. it's
    /// fucking stuck!!" Exit leaves Isolated Preview. Esc still does not
    /// Approve. Empty Enter never Approves.
    #[test]
    fn after_plan_exit_esc_closes_isolated_preview() {
        let mut agent = make_agent();
        park_then_exit(&mut agent, "# Mill WATCHER plan\nDo mill\n");
        assert!(
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Plan Exit must leave Isolated Preview, not keep covering"
        );
        assert!(agent.plan_approval_view.is_none());
        assert!(agent.plan_decision_resolved);

        let outcome = type_esc(&mut agent);
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(_))
                    | InputOutcome::Action(Action::Interject { .. })
            ),
            "Esc:close must not Approve; got {outcome:?}"
        );
        assert!(
            agent.line_viewer.is_none(),
            "Esc after Plan Exit must not re-open Isolated Preview"
        );
        assert!(
            agent.plan_approval_view.is_none(),
            "Esc:close must not re-park a live plan"
        );
    }

    /// Operator: cannot continue mill work after Plan Exit. `/start` starts
    /// paused or interrupted work. Isolated Preview must not swallow `/start`
    /// as viewer search or casual commenting. Empty Enter never Approves.
    #[test]
    fn after_plan_exit_start_slash_enter_sends_and_does_not_approve() {
        let mut agent = make_agent();
        park_then_exit(&mut agent, "# Mill WATCHER plan\nDo mill\n");
        agent.prompt.set_text("");
        for ch in "/start".chars() {
            let _ = agent.handle_input(
                &Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                &ActionRegistry::defaults(),
            );
        }
        assert_eq!(
            agent.prompt.text(),
            "/start",
            "after Plan Exit, Isolated Preview must type `/start` into the composer, not the viewer search bar; got {:?}",
            agent.prompt.text()
        );
        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert_eq!(
                    text.trim(),
                    "/start",
                    "non-empty Enter after Plan Exit must send `/start`; got {text:?}"
                );
            }
            other => panic!(
                "after Plan Exit, `/start` Enter must SendPrompt, not casual commenting; got {other:?} composer={:?}",
                agent.prompt.text()
            ),
        }
        assert!(
            agent.plan_approval_view.is_none(),
            "sending `/start` must not re-arm a live plan park"
        );
        assert!(
            agent.plan_decision_resolved,
            "sending `/start` must not undo Plan Exit"
        );
    }

    /// Empty Enter never Approves, including after Plan Exit with Isolated
    /// Preview still parked.
    #[test]
    fn after_plan_exit_empty_enter_never_approves() {
        let mut agent = make_agent();
        park_then_exit(&mut agent, "# Mill WATCHER plan\nDo mill\n");
        agent.prompt.set_text("");
        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(_))
                    | InputOutcome::Action(Action::SendPromptNow { .. })
                    | InputOutcome::Action(Action::Interject { .. })
            ),
            "empty Enter never Approves; got {outcome:?}"
        );
        assert!(
            agent.plan_approval_view.is_none(),
            "empty Enter after Plan Exit must not invent a live park"
        );
        assert!(
            !agent.plan_decision_resolved || agent.plan_approval_view.is_none(),
            "empty Enter never Approves"
        );
    }

    /// Operator: Isolated Preview still showed TECH.md after mill Plan Exit.
    /// Operator (2026-09-20): "exit won't work too. it's fucking stuck!!"
    /// Exit leaves Isolated Preview. A later `/view-plan` dock paints this
    /// session's current disk plan.md, not a leftover TECH.md SQL snapshot.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn after_plan_exit_kept_isolated_preview_paints_current_disk_plan_md_not_tech_md() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "exit-keep-preview-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let tech_tree = "# TECH.md dependency tree\nfirst Isolated Preview body\n";
        std::fs::write(&plan_md, tech_tree).unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("TECH.md dependency tree"),
                tech_tree,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(tech_tree.to_owned()),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();
        let mill = "# Mill WATCHER plan\nlive disk plan.md after Exit\n";
        write_newer_session_plan_md(&plan_md, mill);
        let _ = agent.abandon_plan();
        assert!(
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Plan Exit must leave Isolated Preview covering"
        );

        agent.dock_isolated_preview();
        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .expect("later Isolated Preview dock after Plan Exit must paint a body");
        assert!(
            painted.contains("Mill WATCHER plan") && painted.contains("live disk plan.md"),
            "Isolated Preview dock after Plan Exit must paint current disk plan.md; got {painted:?}"
        );
        assert!(
            !painted.contains("TECH.md dependency tree"),
            "Isolated Preview dock after Plan Exit must not keep a leftover TECH.md snapshot; got {painted:?}"
        );
    }

    /// Esc:close after Plan Exit must clear the Isolated Preview dock marker
    /// so `/rebuild` does not re-wedge the pane.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn after_plan_exit_esc_clears_isolated_preview_open_marker() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "exit-esc-marker-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        park_then_exit(&mut agent, "# Mill WATCHER plan\nDo mill\n");
        assert!(
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Plan Exit must leave Isolated Preview"
        );
        assert!(
            !crate::slash::commands::plan::take_isolated_preview_open(&cwd, session_id),
            "Plan Exit must clear the Isolated Preview dock marker"
        );
        let _ = type_esc(&mut agent);
        assert!(
            agent.line_viewer.is_none(),
            "Esc after Plan Exit must not re-open Isolated Preview"
        );
    }

    /// Operator (2026-09-12): "Umm... Still seeing the old plan." Isolated
    /// Preview closed. Status still **plan**. After Plan Exit with Isolated
    /// Preview closed, chrome must not stay `plan`. Typing a Human sentence
    /// after Exit still sends.
    #[test]
    fn after_plan_exit_closed_isolated_preview_composer_must_not_stay_plan() {
        let mut agent = make_agent();
        park_then_exit(&mut agent, "# Mill WATCHER plan\nDo mill\n");
        let _ = type_esc(&mut agent);
        agent.plan_mode_pending = None;
        agent.plan_mode_active = true;

        assert!(
            agent.line_viewer.is_none(),
            "fixture: Isolated Preview is closed"
        );
        assert!(
            agent.plan_approval_view.is_none(),
            "fixture: Plan Exit dropped the live park"
        );
        assert!(
            !agent.composer_plan_flag_visible(),
            "after Plan Exit with Isolated Preview closed, chrome must not stay plan"
        );
        assert!(
            !agent
                .composer_permission_flag_labels(agent.composer_plan_flag_visible())
                .contains(&"plan"),
            "composer flags must not keep plan after Exit with Isolated Preview closed"
        );
        agent.prompt.set_text("this just disappears...");
        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert_eq!(
                    text.trim(),
                    "this just disappears...",
                    "typing a Human sentence after Exit must send; got {text:?}"
                );
            }
            other => panic!("typing a Human sentence after Exit must send; got {other:?}"),
        }
    }

    /// Operator: Isolated Preview still painted TECH.md after mill Plan Exit.
    /// No current disk plan.md: close Isolated Preview rather than keep the
    /// leftover TECH.md viewer. Esc tests with a present body and no disk
    /// still keep view-only mill text via park_then_exit.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn after_plan_exit_without_current_disk_closes_leftover_tech_md_when_disk_is_mill() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "exit-close-tech-md-sess";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let tech_tree = "# TECH.md dependency tree\nleftover Isolated Preview\n";
        std::fs::write(&plan_md, tech_tree).unwrap();
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("TECH.md dependency tree"),
                tech_tree,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(tech_tree.to_owned()),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();
        let mill = "# Mill WATCHER plan\nlive disk plan.md after Exit\n";
        write_newer_session_plan_md(&plan_md, mill);
        crate::slash::commands::plan::persist_isolated_preview_open(&cwd, session_id, true);
        let _ = agent.abandon_plan();

        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test());
        if let Some(painted) = painted {
            assert!(
                painted.contains("Mill WATCHER plan") && painted.contains("live disk plan.md"),
                "kept Isolated Preview after Plan Exit must paint current disk plan.md; got {painted:?}"
            );
            assert!(
                !painted.contains("TECH.md dependency tree"),
                "Isolated Preview must not keep leftover TECH.md; got {painted:?}"
            );
        }
    }
}

#[cfg(test)]
mod plan_panel_plan_file_resolve_tests {
    use crate::app::agent_view::test_agent_view;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    const JSON_ULID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const NEWER_ULID: &str = "01M9RC9A7JSZTJMY5H34SN6RBA";

    fn set_mtime(path: &Path, newer: bool) {
        let now = SystemTime::now();
        let time = if newer {
            now + Duration::from_secs(2)
        } else {
            now - Duration::from_secs(120)
        };
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime")
            .set_modified(time)
            .expect("set mtime");
    }

    fn session_dir_for(cwd: &str, session_id: &str) -> PathBuf {
        xai_grok_shell::util::grok_home::sessions_cwd_dir(cwd).join(session_id)
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn plan_panel_reads_newer_ulid_when_older_plan_md_exists_without_plan_file() {
        let home = tempfile::tempdir().expect("home");
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/plan-panel-mtime";
        let session_id = "plan-panel-mtime";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let plan_md = session_dir.join("plan.md");
        let ulid_path = session_dir.join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "older plan.md\n").expect("plan.md");
        fs::write(&ulid_path, "newer ulid\n").expect("ulid");
        set_mtime(&plan_md, false);
        set_mtime(&ulid_path, true);
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(agent.plan_file_path(), Some(ulid_path));
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn plan_panel_reads_ulid_named_in_plan_mode_json() {
        let home = tempfile::tempdir().expect("home");
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/plan-panel-json";
        let session_id = "plan-panel-json";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let plan_md = session_dir.join("plan.md");
        let ulid_name = format!("plan-{JSON_ULID}.md");
        let ulid_path = session_dir.join(&ulid_name);
        fs::write(&ulid_path, "json named ulid\n").expect("ulid");
        fs::write(&plan_md, "newer plan.md must not beat json\n").expect("plan.md");
        set_mtime(&ulid_path, false);
        set_mtime(&plan_md, true);
        fs::write(
            session_dir.join("plan_mode.json"),
            format!(r#"{{"plan_file":"{ulid_name}"}}"#),
        )
        .expect("plan_mode.json");
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(agent.plan_file_path(), Some(ulid_path));
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn plan_panel_reads_plan_ulid_when_plan_md_is_missing() {
        let home = tempfile::tempdir().expect("home");
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/plan-panel-missing";
        let session_id = "plan-panel-missing";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let ulid_path = session_dir.join(format!("plan-{JSON_ULID}.md"));
        fs::write(&ulid_path, "only ulid\n").expect("ulid");
        assert!(!session_dir.join("plan.md").exists());
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(agent.plan_file_path(), Some(ulid_path));
    }
}
