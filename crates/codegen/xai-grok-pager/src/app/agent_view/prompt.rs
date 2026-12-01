//! Prompt-pane key handling: `handle_prompt_key`, the Esc policy, history search, and the combined prompt history.

#[cfg(test)]
use super::test_fixtures;
use super::{
    AgentDeferredSend, AgentPane, AgentView, PromptInputMode, PromptMode, is_bang_key, is_hash_key,
    remember_mode_enabled, resolve_action,
};
use crate::actions::{ActionId, ActionRegistry, When};
use crate::app::actions::Action;
use crate::app::app_view::InputOutcome;
use crate::key;
use crate::scrollback::block::RenderBlock;
use crate::views::prompt_widget::{PromptEvent, PromptWidget};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// True when the caret is at the end of the last logical line (buffer end).
/// Visual wrap does not insert a newline, so a wrapped last line is still
/// this position. Mid-line Enter in a multiline draft is a different path.
fn composer_cursor_at_end_of_last_line(prompt: &PromptWidget) -> bool {
    prompt.cursor() == prompt.text().len()
}

impl AgentView {
    /// Shift-Enter, the four bare arrows, Ctrl-Left, Ctrl-Right,
    /// Ctrl-Backspace, Ctrl-A, Ctrl-E, Y, and Shift+Y on a plan prompt
    /// use the same composer path as the main composer. Ctrl-A and Ctrl-E
    /// are line start and line end on that path. Y is text in that prompt.
    /// It is not the plan-pane copy command. Lowercase y on an empty plan
    /// preview still copies the plan. Bare Left and Right stay one cell.
    /// Control on those two keys is word motion. Up and Down stay bare,
    /// so a modified vertical arrow still belongs to the plan list.
    pub(super) fn plan_prompt_key_reaches_main_composer(key: &KeyEvent) -> bool {
        // Char('Y'), Shift+Y, and Shift on an already-uppercase Y all insert Y.
        let bare_or_shift = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
        if bare_or_shift
            && match key.code {
                KeyCode::Char('Y') => true,
                KeyCode::Char('y') => key.modifiers == KeyModifiers::SHIFT,
                _ => false,
            }
        {
            return true;
        }
        if crate::input::is_mod_enter(key) {
            return true;
        }
        let bare_arrow = matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
        ) && key.modifiers.is_empty();
        if bare_arrow {
            return true;
        }
        let word_arrow = matches!(key.code, KeyCode::Left | KeyCode::Right)
            && key.modifiers == KeyModifiers::CONTROL;
        if word_arrow {
            return true;
        }
        let line_home_or_end =
            matches!(key.code, KeyCode::Char('a' | 'e')) && key.modifiers == KeyModifiers::CONTROL;
        if line_home_or_end {
            return true;
        }
        key.code == KeyCode::Backspace && key.modifiers == KeyModifiers::CONTROL
    }

    /// When Ctrl+Enter must interject (`x.ai/interject`) instead of inserting
    /// a newline. Appropriate: a sampler turn is running, the Human box has
    /// text or images, and the target can take it (L1 or L2 overlay). Not
    /// appropriate: idle, empty composer, L3 specialist overlay. Cancel-and-send
    /// is a different chord.
    pub(crate) fn interjection_is_appropriate(&self) -> bool {
        let has_payload = !self.prompt.text().trim().is_empty() || !self.prompt.images.is_empty();
        if !has_payload {
            return false;
        }
        if !self.session.state.is_turn_running() {
            return false;
        }
        if let Some(child_sid) = self.active_subagent.as_deref()
            && self.subagent_views.contains_key(child_sid)
            && !crate::app::subagent::overlay_child_is_l2_coordinator(
                &self.subagent_sessions,
                child_sid,
            )
        {
            return false;
        }
        true
    }

    /// Cancel-and-send from the composer. The unbound-placeholder notice
    /// rides the action. This handler has no `AppView` to toast from.
    pub(crate) fn send_now_action_from_composer(&mut self) -> Action {
        let image_notice = self.unbound_image_placeholder_notice();
        let text = self.prompt.text().trim().to_string();
        let images = self.prompt.drain_images();
        self.prompt.set_text("");
        self.note_draft_consumed();
        Action::SendPromptNow {
            text,
            images,
            image_notice,
        }
    }

    pub fn prompt_history_loading(&self) -> bool {
        self.session.prompt_history_loading && self.prompt.text().is_empty()
    }

    /// Unsent drafts first (the stash, then drafts it replaced), then `session.prompt_history` in order.
    /// `session.prompt_history` in order, and nothing else.
    /// A stashed draft is not history: `Ctrl+S` is how you get it back, and listing it here shows it before you ever sent it.
    pub fn combined_prompt_history(&self) -> Vec<crate::views::history_search::HistoryEntry> {
        use crate::views::history_search::HistoryEntry;

        fn push(out: &mut Vec<HistoryEntry>, text: String) {
            if !text.trim().is_empty() {
                out.push(HistoryEntry { text });
            }
        }

        let mut history = Vec::new();

        for prompt in &self.session.prompt_history {
            push(&mut history, prompt.clone());
        }

        history
    }

    /// Append the replayed transcript's `UserPrompt` blocks to `session.prompt_history`, newest first.
    /// The browse reads that list alone, and the `x.ai/prompt_history` fetch delivers an empty list when it fails.
    /// This is therefore what makes a restored session's prompts recallable.
    pub(in crate::app) fn seed_prompt_history_from_scrollback(&mut self) {
        let recorded: std::collections::HashSet<String> = self
            .session
            .prompt_history
            .iter()
            .map(|prompt| prompt.trim().to_owned())
            .collect();

        let restored: Vec<String> = (0..self.scrollback.len())
            .rev()
            .filter_map(|i| match &self.scrollback.entry(i)?.block {
                RenderBlock::UserPrompt(block) => Some(block.text.clone()),
                _ => None,
            })
            .filter(|text| !text.trim().is_empty() && !recorded.contains(text.trim()))
            .collect();

        self.session.prompt_history.extend(restored);
        self.session
            .prompt_history
            .truncate(crate::app::agent::PROMPT_HISTORY_CAP);
    }

    /// Prompt-focused key handling.
    /// Test-only wrapper around the private `handle_prompt_key` using a **non-VS Code** pinned registry.
    /// That way host `TERM_PROGRAM` cannot change InterjectPrompt / OpenExtensions chords under test.
    #[cfg(test)]
    pub(crate) fn handle_prompt_key_for_test(&mut self, key: &KeyEvent) -> InputOutcome {
        let registry = ActionRegistry::non_vscode_for_test();
        self.handle_prompt_key(key, &registry, false)
    }

    /// Like [`Self::handle_prompt_key_for_test`] with an explicit registry (e.g. [`ActionRegistry::vscode_family_for_test`]).
    #[cfg(test)]
    pub(crate) fn handle_prompt_key_with_registry_for_test(
        &mut self,
        key: &KeyEvent,
        registry: &ActionRegistry,
    ) -> InputOutcome {
        self.handle_prompt_key(key, registry, false)
    }

    // `pub(super)`: also called by `AppView::minimal_key_intercept` to route Apple Terminal's Ctrl+O interject chord straight to the prompt path
    // Minimal's prompt is conceptually always focused, but `active_pane` can be Scrollback
    // Scrollback's `When::AgentScreen` promotion would misroute the chord to `ToggleYolo`
    pub(in crate::app) fn handle_prompt_key(
        &mut self,
        key: &KeyEvent,
        registry: &ActionRegistry,
        prompt_paging: bool,
    ) -> InputOutcome {
        // Taken first so only a stash made after this key leaves the next Ctrl+Z armed
        let stash_undo_armed = self
            .prompt_stash
            .as_mut()
            .is_some_and(|entry| std::mem::take(&mut entry.undo_armed));

        // Dismiss transient toasts on any keypress so error messages don't linger while the user is already typing
        // Sticky status banners (`sticky_toast`) are unaffected; ephemeral tips intentionally survive typing (cleared by TTL, submit, or clear)
        self.toast = None;

        // Any key reaching the prompt is the user interacting with it, so hand focus back from the /btw panel (its scroll keys are consumed earlier)
        self.btw_focused = false;

        // ── History panel intercept (modal) ─────────────────────────────
        // Must run before the file-search / slash intercepts: a populated entry can end on an `@` token (or start with `/`)
        // The dropdown state derived from that text would otherwise steal the arrows mid-browse
        if self.prompt.history_search.is_active() {
            // Tear down the history overlay before opening the cheatsheet: it renders unconditionally and would bleed around the popup
            // Esc would otherwise silently resume the browse instead of closing help
            if registry.matches_id(ActionId::ShortcutsHelp, key) {
                self.close_history_restoring_saved();
                return self.handle_agent_action_with_registry(ActionId::ShortcutsHelp, registry);
            }
            return self.handle_history_search_key(key);
        }

        // Tab-family chords drop the prompt highlight no matter which layer consumes them (dropdown accepts, registry actions, widget decline)
        let mut dropped_highlight = false;
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            dropped_highlight = self.prompt.textarea.selection_range().is_some();
            self.prompt.textarea.clear_selection();
        }

        // ── File search intercept ───────────────────────────────────────
        // When the @-completion dropdown is visible, the widget handles Tab (accept), Enter (accept), Esc (dismiss), and the arrow keys
        // They must run BEFORE the action registry: otherwise Tab would jump to scrollback and Enter would send the prompt
        if self.prompt.file_search_visible() {
            match self.prompt.handle_key(key) {
                PromptEvent::Edited => {
                    // Check if the prompt wants to open a line viewer.
                    if let Some(req) = self.prompt.pending_viewer_request.take() {
                        self.open_line_viewer(&req.path, req.initial_range);
                    }
                    self.prompt.refresh_slash(&self.session.models);
                    if let Some(action) = self.take_prompt_tip_signal() {
                        return InputOutcome::Action(action);
                    }
                    return InputOutcome::Changed;
                }
                PromptEvent::Ignored => {} // fall through to normal routing
            }
        }

        // Slash dropdown intercept
        // Completion changes text only; it does NOT execute commands
        // This flag bypasses the multiline-mode swap of Enter to newline so the command is actually sent
        let mut slash_accepted_send = false;
        if key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && !self.prompt.slash_open()
            && crate::slash::is_command_complete(
                self.prompt.text(),
                self.prompt.slash_controller.registry(),
            )
        {
            slash_accepted_send = true;
        }
        if self.prompt.slash_open() && !self.prompt.file_search_visible() {
            if prompt_paging && registry.matches_id(ActionId::PageUp, key) {
                self.prompt
                    .slash_scroll_selection(-(crate::slash::MAX_VISIBLE_SUGGESTIONS as isize));
                self.prompt.slash_preview_current_selection();
                return InputOutcome::Changed;
            }
            if prompt_paging && registry.matches_id(ActionId::PageDown, key) {
                self.prompt
                    .slash_scroll_selection(crate::slash::MAX_VISIBLE_SUGGESTIONS as isize);
                self.prompt.slash_preview_current_selection();
                return InputOutcome::Changed;
            }
            match key.code {
                // Up / Ctrl-P: move selection up.
                KeyCode::Up => {
                    self.prompt.slash_move_selection(-1);
                    self.prompt.slash_preview_current_selection();
                    return InputOutcome::Changed;
                }
                // Down / Ctrl-N: move selection down.
                KeyCode::Down => {
                    self.prompt.slash_move_selection(1);
                    self.prompt.slash_preview_current_selection();
                    return InputOutcome::Changed;
                }
                KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                    self.prompt.slash_move_selection(-1);
                    self.prompt.slash_preview_current_selection();
                    return InputOutcome::Changed;
                }
                KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => {
                    self.prompt.slash_move_selection(1);
                    self.prompt.slash_preview_current_selection();
                    return InputOutcome::Changed;
                }
                // Tab: unique `/model` / `/m` row switches NOW. Otherwise
                // accept completion (text only, no execute).
                KeyCode::Tab => {
                    if let Some(outcome) = self.try_apply_unique_model_slash_row() {
                        return outcome;
                    }
                    self.prompt.slash_commit_preview();
                    self.prompt.accept_slash_completion(&self.session.models);
                    return InputOutcome::Changed;
                }
                // Esc: close dropdown, revert any live preview.
                KeyCode::Esc => {
                    self.prompt.slash_cancel_preview();
                    self.prompt.slash_close();
                    return InputOutcome::Changed;
                }
                // Enter: accept completion, then send (terminal row) or stay open (a row whose insert_text ends with a space chains)
                KeyCode::Enter if key.modifiers.is_empty() => {
                    // Isolated Preview idle leftover slash-palette `/`
                    // plus Operator notes: Enter Approves with those
                    // notes. The leftover snapshot still thinks the
                    // composer is `/`, so accept would insert `/quit`
                    // over the first letter of `keep` (`/quiteep`).
                    // Unique `/model` still switches: that typed slash
                    // is not idle notes.
                    if let Some(outcome) = self.send_marked_comment_cta_enter() {
                        return outcome;
                    }
                    if self.isolated_preview_idle_enter_approves_with_notes() {
                        self.snapshot_or_clear_plan_feedback_draft();
                        self.prompt.slash_close();
                        return self.approve_plan_from_enter();
                    }
                    if self.isolated_preview_typed_open_enter_is_human_turn() {
                        return self.record_open_preview_typed_enter_human_turn();
                    }
                    if let Some(outcome) = self.try_apply_unique_model_slash_row() {
                        return outcome;
                    }
                    // Mention is not invoke. A sentence that contains `/plan`
                    // (or another skill slash) submits as ordinary Operator
                    // text. Do not accept completion. Do not run the skill.
                    let typed_owned = self.prompt.text().trim().to_string();
                    if crate::slash::mid_text_hoist::typed_text_is_slash_mention(&typed_owned) {
                        self.prompt.slash_close();
                        slash_accepted_send = true;
                    } else {
                        // A current menu sends the highlight when it is a different
                        // command (`/log` highlighted `/login`). A finished
                        // command sends as typed when the highlight is that
                        // command, or when the snapshot is stale (query still
                        // empty, highlight `/quit`, typed `/view-plan`). Unknown
                        // prefixes still accept the highlight.
                        let typed_complete = {
                            let registry = self.prompt.slash_controller.registry();
                            crate::slash::parse_invocation(&typed_owned).is_some_and(|invocation| {
                                invocation.args.is_empty()
                                    && registry.get_for_dispatch(invocation.token).is_some()
                                    && crate::slash::is_command_complete(&typed_owned, registry)
                            })
                        };
                        let snap = self.prompt.slash_snapshot();
                        let menu_matches_typed = crate::slash::parse_invocation(&typed_owned)
                            .is_some_and(|invocation| {
                                snap.query.eq_ignore_ascii_case(invocation.token)
                            });
                        let highlight_is_typed = crate::slash::is_typed_slash_selected(
                            &snap,
                            self.prompt.text(),
                            self.prompt.slash_controller.registry(),
                        );
                        let exact_command =
                            highlight_is_typed || (typed_complete && !menu_matches_typed);
                        if exact_command {
                            self.prompt.slash_commit_preview();
                            self.prompt.slash_close();
                            slash_accepted_send = true;
                        } else {
                            let chains = snap
                                .selection()
                                .is_some_and(|row| row.insert_text.ends_with(' '));
                            self.prompt.slash_commit_preview();
                            self.prompt.accept_slash_completion(&self.session.models);
                            if chains {
                                return InputOutcome::Changed;
                            }
                            self.prompt.slash_close();
                            slash_accepted_send = true;
                        }
                    }
                }
                // Everything else: fall through to normal text editing (which calls refresh_slash via PromptEvent::Edited)
                _ => {}
            }
        }

        // Mid-text inline ghost: Tab accepts the ghost completion when no dropdown is open
        // Must come before the action registry so Tab doesn't jump focus
        if !self.prompt.slash_open() && !self.prompt.file_search_visible() && key!(Tab).matches(key)
        {
            let snap = self.prompt.slash_state.snapshot();
            if let Some(ref ghost) = snap.inline_ghost {
                let range = ghost.token_range.clone();
                let text_len = self.prompt.textarea.text().len();
                let valid = range.end <= text_len
                    && self.prompt.textarea.text().is_char_boundary(range.start)
                    && self.prompt.textarea.text().is_char_boundary(range.end);
                if valid {
                    let insert = format!("/{}", ghost.full_name);
                    self.prompt.textarea.replace_range(range, &insert);
                    self.prompt.refresh_slash(&self.session.models);
                    return InputOutcome::Changed;
                }
            }
        }

        // ── Completion dropdown intercept ────────────────────────────────
        // Priority 4-5 in the Tab chain: when the completion dropdown is open, handle navigation/accept/dismiss
        // When closed, Tab in bash mode is terminal-like completion (always on, no env gate)
        if !self.prompt.slash_open() && !self.prompt.file_search_visible() {
            if self.prompt.completion_dropdown_open() {
                if prompt_paging && registry.matches_id(ActionId::PageUp, key) {
                    self.prompt.completion_dropdown_scroll(
                        -(crate::views::completion_dropdown::MAX_VISIBLE_ROWS as isize),
                    );
                    return InputOutcome::Changed;
                }
                if prompt_paging && registry.matches_id(ActionId::PageDown, key) {
                    self.prompt.completion_dropdown_scroll(
                        crate::views::completion_dropdown::MAX_VISIBLE_ROWS as isize,
                    );
                    return InputOutcome::Changed;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('p')
                        if key.code == KeyCode::Up || key.modifiers == KeyModifiers::CONTROL =>
                    {
                        self.prompt.completion_dropdown_move(-1);
                        return InputOutcome::Changed;
                    }
                    KeyCode::Down | KeyCode::Char('n')
                        if key.code == KeyCode::Down || key.modifiers == KeyModifiers::CONTROL =>
                    {
                        self.prompt.completion_dropdown_move(1);
                        return InputOutcome::Changed;
                    }
                    KeyCode::Tab if key.modifiers == KeyModifiers::SHIFT => {
                        self.prompt.completion_dropdown_move(-1);
                        return InputOutcome::Changed;
                    }
                    KeyCode::Tab => {
                        if self.accept_completion_dropdown_item() {
                            return InputOutcome::Changed;
                        }
                        // Empty items (race): close and fall through.
                        self.prompt.completion_dropdown_close();
                    }
                    KeyCode::Enter if key.modifiers.is_empty() => {
                        if self.accept_completion_dropdown_item() {
                            return InputOutcome::Changed;
                        }
                        // Empty items (race): close and fall through to send.
                        self.prompt.completion_dropdown_close();
                    }
                    KeyCode::Esc => {
                        // Consumed Esc: cancel the Esc-then-d flight-recorder combo (same convention as `try_handle_esc_policy`)
                        self.esc_pressed_at = None;
                        self.prompt.completion_dropdown_close();
                        return InputOutcome::Changed;
                    }
                    _ => {}
                }
            } else if cfg!(not(windows))
                && key!(Tab).matches(key)
                && self.prompt_input_mode == PromptInputMode::Bash
                && !self.prompt.text().is_empty()
            {
                // Priority 5: terminal-like Tab in bash mode, always on Windows keeps the legacy focus-cycling Tab instead
                // The completion stack's tokenizer/quoting is POSIX-only (see the shell crate's `shell_token`)
                // So on Windows the keystroke must not be eaten by a completion path that emits misparsed lines
                use crate::views::suggestion_controller::TabAction;
                match self
                    .prompt
                    .suggestions
                    .tab_decision(self.prompt.text(), self.prompt.cursor())
                {
                    TabAction::Nothing => self.request_shell_tab_completion(true),
                    action => self.execute_tab_action(action),
                }
                return InputOutcome::Changed;
            }
        }

        if prompt_paging && self.prompt_mode == PromptMode::Normal {
            let page_action = [ActionId::PageUp, ActionId::PageDown]
                .into_iter()
                .find(|id| registry.matches_id(*id, key));
            if let Some(outcome) = resolve_action(page_action) {
                return outcome;
            }
        }

        // Predicted next prompt ghost (tab autocomplete)
        // The ghost only renders with the cursor at end-of-text, where Right is otherwise a no-op (the fish/zsh autosuggestion convention)
        // Must come before the action registry so Tab doesn't jump focus to the scrollback
        self.refresh_prompt_suggestion_gate();
        // Latch the `shown` impression for a ghost that became visible after load (divergent draft cleared, gate re-opened)
        // Runs before the Tab/Esc intercepts below so `shown` is logged before this same key can log `accepted`/`dismissed`
        self.log_prompt_suggestion_shown_if_visible();
        if !self.prompt.slash_open()
            && !self.prompt.file_search_visible()
            && !self.prompt.completion_dropdown_open()
            && self.prompt.prompt_suggestion_visible()
        {
            if key!(Tab).matches(key) || key!(Right).matches(key) {
                if self.prompt.accept_prompt_suggestion() {
                    // Post-accept, the prompt text is the full suggestion (the ghost only shows when the text is a prefix of it)
                    let (chars, words) =
                        crate::views::prompt_suggestion::suggestion_size(self.prompt.text());
                    let session_id = self.session.session_id.as_ref().map(|s| s.0.to_string());
                    xai_grok_telemetry::session_ctx::log_event(
                        xai_grok_telemetry::events::PromptSuggestion {
                            action: xai_grok_telemetry::events::PromptSuggestionAction::Accepted,
                            chars,
                            words,
                            model: None,
                            latency_ms: None,
                            request_id: None,
                            session_id,
                        },
                    );
                    self.prompt.refresh_slash(&self.session.models);
                    return InputOutcome::Changed;
                }
            } else if key.code == KeyCode::Esc
                && key.modifiers.is_empty()
                && self.prompt.text().is_empty()
            {
                // On an empty prompt the visible ghost is the full suggestion
                let (chars, words) = crate::views::prompt_suggestion::suggestion_size(
                    self.prompt.prompt_suggestion_ghost().unwrap_or_default(),
                );
                let session_id = self.session.session_id.as_ref().map(|s| s.0.to_string());
                self.prompt.prompt_suggestion.dismiss();
                xai_grok_telemetry::session_ctx::log_event(
                    xai_grok_telemetry::events::PromptSuggestion {
                        action: xai_grok_telemetry::events::PromptSuggestionAction::Dismissed,
                        chars,
                        words,
                        model: None,
                        latency_ms: None,
                        request_id: None,
                        session_id,
                    },
                );
                return InputOutcome::Changed;
            }
        }

        // 0. Editing-mode intercepts (see `queue_edit.rs`).
        //    `None` falls through to the widget (Shift-Enter / Alt-Enter newline, typing)
        if let Some(outcome) = self.handle_editing_queued_key(key) {
            return outcome;
        }

        // 0b. (History-panel intercept lives at the top of this fn.)

        // 0c. Up on an empty prompt: the queue claims it, the prompt history panel takes it when the queue is empty. Two entry points, one panel:
        // Up/Down step with live-populate, Down at the newest closes, typing detaches to edit. Down never opens the panel.
        // Browse activation is Normal-input-mode only (recalling a chat prompt into a Bash/Remember composer would submit it under that mode).
        if self.prompt_mode == PromptMode::Normal
            && self.prompt.text().is_empty()
            && !self.prompt.file_search_visible()
            && key!(Up).matches(key)
            && self.prompt_input_mode == PromptInputMode::Normal
        {
            // The queue holds the text just written, newer than any history entry.
            if let Some(outcome) = self.try_focus_queue_from_prompt() {
                return outcome;
            }

            self.open_history_browse_at_newest();
            // Consumed even with empty history (Up on an empty composer has no cursor motion to fall back to).
            return InputOutcome::Changed;
        }

        // 0d. Bash mode activation: `!` on empty prompt enters bash mode.
        if self.prompt_input_mode == PromptInputMode::Normal
            && is_bang_key(key)
            && self.prompt.text().is_empty()
            && !self.prompt.file_search_visible()
            && !self.prompt.history_search.is_active()
        {
            self.prompt_input_mode = PromptInputMode::Bash;
            return InputOutcome::Changed;
        }

        // 0d2. Remember mode activation: `#` on empty prompt enters remember mode.
        //     Gated by `[features] remember_mode = true` in config.toml (default: off).
        if self.prompt_input_mode == PromptInputMode::Normal
            && is_hash_key(key)
            && self.prompt.text().is_empty()
            && !self.prompt.file_search_visible()
            && !self.prompt.history_search.is_active()
            && remember_mode_enabled()
        {
            self.prompt_input_mode = PromptInputMode::Remember;
            return InputOutcome::Changed;
        }

        // 0e. Exit special input mode on empty prompt using per-mode exit keys (Bash/Remember: Backspace/Esc/Ctrl+W/U/C).
        //     With non-empty text, Esc falls through to Esc policy (cancel / mid-turn swallow / clear / rewind). Mode is preserved for re-focus.
        if self.prompt_input_mode.is_exit_key(key) && self.prompt.text().is_empty() {
            self.prompt_input_mode = PromptInputMode::Normal;
            return InputOutcome::Changed;
        }

        // 1. Element interaction: Enter on a file-ref chip inlines it.
        //    Plain Enter on a paste chip falls through to send. Calling
        //    try_element_interaction here would clear the chip before
        //    dispatch proves the send landed. Enter on an image chip opens
        //    the preview (handled by caller). Must check before registry
        //    lookup since Enter is also SendPrompt.
        let paste_chip_enter = key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && self.prompt.paste_element_at_cursor().is_some();
        if !paste_chip_enter && let Some(interaction) = self.prompt.try_element_interaction(key) {
            use crate::views::prompt_widget::ElementInteraction;
            match interaction {
                ElementInteraction::Inlined => {
                    self.prompt.refresh_slash(&self.session.models);
                    return InputOutcome::Changed;
                }
                ElementInteraction::ImagePreview => {
                    if !self.guard_image_support() {
                        return InputOutcome::Changed;
                    }
                    if let Some(img) = self.prompt.image_at_cursor() {
                        if let Some(viewer) = crate::prompt_images::ImageViewerState::open(img) {
                            self.image_viewer = Some(viewer);
                        } else {
                            self.show_toast("Couldn't load image preview");
                        }
                    }
                    return InputOutcome::Changed;
                }
            }
        }

        // Shift+Tab (cycle session mode) is not special-cased here: the `CycleMode` ActionDef carries all encodings
        // The registry lookup below resolves it (same as `DashboardCycleMode`)

        // 2. Multiline mode: Shift+Enter (or Alt+Enter) sends.
        //    This must come BEFORE the action registry lookup so that Shift+Enter triggers send instead of inserting a newline
        //    Apple Terminal: bare Enter may actually be Cmd/Opt+Enter.
        //    `[ui] composer_multiline = false`: Shift+Enter also sends
        //    (never a second line).
        // Grok OSS: Shift+Enter is newline so they can write a multiline
        // prompt without submitting. Session Multiline used to send on
        // that chord. Bare Enter at the end of the last line still
        // submits (idle send / mid-turn interject). Do not steal #85.
        if crate::input::is_mod_enter(key) {
            if !crate::appearance::cache::load_composer_multiline() {
                if let Some(text) = self.prompt.try_send() {
                    let action = self.prompt_input_mode.send_action(text);
                    self.prompt_input_mode = PromptInputMode::Normal;
                    return InputOutcome::Action(action);
                }
                return InputOutcome::Changed;
            }
            self.prompt.textarea.insert_str("\n");
            return InputOutcome::Changed;
        }

        // Ctrl+Enter is newline (Shift+Enter analog) only when interject is
        // not appropriate. Mid-turn with text to a turn that can take
        // x.ai/interject: Ctrl+Enter interjects. Idle, empty, or L3 overlay:
        // newline. Cancel-and-send is SendPromptNow (parked wait / queued
        // /goal), not this chord. Handle before InterjectPrompt.
        if key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::CONTROL) {
            if self.interjection_is_appropriate() {
                if let Some(outcome) = self.interject_editing_queued_intercept() {
                    return outcome;
                }
                if self.paste_probe_in_flight > 0 {
                    self.deferred_send = Some(AgentDeferredSend::Interject);
                    return InputOutcome::Changed;
                }
                // Unbound `[Image #N]` placeholders ride Send now so the
                // notice is on the action and dispatch can join a read
                // failure into the same toast. A body with no unbound
                // placeholder still interjects.
                self.prompt.rebind_image_placeholders();
                if !self.prompt.unbound_image_placeholders().is_empty() {
                    return InputOutcome::Action(self.send_now_action_from_composer());
                }
                // A running turn with a body in the Operator box interjects.
                // Do not cancel-and-send that body. Empty stays a newline
                // above, because interjection_is_appropriate is false then.
                let text = self.prompt.text().trim().to_string();
                let images = self.prompt.drain_images();
                self.prompt.set_text("");
                self.note_draft_consumed();
                return InputOutcome::Action(Action::Interject { text, images });
            }
            self.prompt.textarea.insert_str("\n");
            return InputOutcome::Changed;
        }

        // 3. Check ActionRegistry for prompt-scoped actions.
        //    SendPrompt is routed here; the widget's try_send() applies guards
        if let Some(action_id) = registry.lookup(key, When::PromptFocused) {
            match action_id {
                ActionId::SendPrompt => {
                    // Isolated Preview idle after present: a non-empty
                    // Operator box plus Enter Approves with those notes.
                    // Vanished Isolated Preview (pane shut, live waiter)
                    // still Approves. Must not only expand a paste chip.
                    // Empty Enter never Approves.
                    if let Some(outcome) = self.send_marked_comment_cta_enter() {
                        return outcome;
                    }
                    if self.isolated_preview_idle_enter_approves_with_notes() {
                        self.snapshot_or_clear_plan_feedback_draft();
                        self.prompt.slash_close();
                        return self.approve_plan_from_enter();
                    }
                    if self.isolated_preview_typed_open_enter_is_human_turn() {
                        return self.record_open_preview_typed_enter_human_turn();
                    }
                    // Apple Terminal: Shift+Enter arrives as bare Enter (no
                    // Kitty protocol). Poll CoreGraphics for the real modifier
                    // state. If Shift, Option, or Cmd is held, insert a newline
                    // instead of sending.
                    if key.code == KeyCode::Enter
                        && self.prompt_input_mode != PromptInputMode::Bash
                        && !slash_accepted_send
                        && crate::appearance::cache::load_composer_multiline()
                        && crate::input::is_apple_terminal_newline_modifier_held()
                    {
                        self.prompt.insert_replacing_selection("\n");
                        return InputOutcome::Changed;
                    }

                    // Multiline mode: bare Enter inserts a newline instead of sending.
                    // slash_accepted_send: slash dropdown Enter accepted a no-arg command and fell through; must send, not insert a newline
                    // Inserting a blank line on an empty prompt is never useful here; same path as normal mode
                    if self.multiline_mode
                        && crate::appearance::cache::load_composer_multiline()
                        && self.prompt_input_mode != PromptInputMode::Bash
                        && !slash_accepted_send
                    {
                        if matches!(self.prompt_mode, PromptMode::Normal)
                            && self.prompt.text().trim().is_empty()
                            && let Some(outcome) = self.try_send_now_queued_from_prompt()
                        {
                            return outcome;
                        }
                        // Bare Enter at the end of the last line submits.
                        // Mid-line Enter still inserts a newline. Shift+Enter
                        // already returned above.
                        let submit_at_end = composer_cursor_at_end_of_last_line(&self.prompt)
                            && !self.prompt.text().trim().is_empty();
                        if !submit_at_end {
                            self.prompt.insert_replacing_selection("\n");
                            return InputOutcome::Changed;
                        }
                    }
                    if let Some(text) = self.prompt.try_send() {
                        // Plan mode sends the attached image with the notes.
                        // SendPrompt is text only, so the planner would not see the chip.
                        if self.plan_mode_active && !self.prompt.images.is_empty() {
                            self.prompt_input_mode = PromptInputMode::Normal;
                            if self.interjection_is_appropriate() {
                                let images = self.prompt.drain_images();
                                self.prompt.set_text("");
                                self.note_draft_consumed();
                                return InputOutcome::Action(Action::Interject {
                                    text: text.trim().to_string(),
                                    images,
                                });
                            }
                            return InputOutcome::Action(self.send_now_action_from_composer());
                        }
                        // Remember mode with slash_accepted_send: treat as normal SendPrompt (the slash path accepted a no-arg command)
                        let action_mode = if self.prompt_input_mode == PromptInputMode::Remember
                            && slash_accepted_send
                        {
                            PromptInputMode::Normal
                        } else {
                            self.prompt_input_mode
                        };
                        let action = action_mode.send_action(text);
                        self.prompt_input_mode = PromptInputMode::Normal;
                        return InputOutcome::Action(action);
                    }
                    // Mid-turn with a queued follow-up: bare Enter force-sends the top queue row so users discover send-now without a chord
                    // Skip while editing a queued row (edit-mode Enter is handled earlier for non-empty; empty must stay a no-op)
                    // That Enter must only insert the newline, not fire a queued follow-up
                    if matches!(self.prompt_mode, PromptMode::Normal)
                        && self.prompt.text().trim().is_empty()
                        && let Some(outcome) = self.try_send_now_queued_from_prompt()
                    {
                        return outcome;
                    }
                    // try_send() returned None (empty, or backslash continuation); the continuation mutates the widget, so redraw
                    return InputOutcome::Changed;
                }
                ActionId::InterjectPrompt => {
                    crate::actions::log_shortcut_used(
                        key,
                        ActionId::InterjectPrompt,
                        When::PromptFocused.telemetry_name(),
                    );
                    // Editing-queued intercept lives in `queue_edit.rs`.
                    if let Some(outcome) = self.interject_editing_queued_intercept() {
                        return outcome;
                    }
                    // Mid-turn send-now (cancel-and-send):
                    // Non-empty composer: cancel the running turn and send that text as the next prompt
                    // Empty composer with a visible follow-up in the queue: same as bare Enter, send the top row now
                    let text = self.prompt.text().trim().to_string();
                    let can_send_now = self.can_send_now();
                    if !text.is_empty() {
                        if can_send_now {
                            // Paste-then-immediate-send: an image probe is still off-thread
                            // Stash (draft untouched) and re-issue on completion so the not-yet-attached chip isn't dropped
                            if self.paste_probe_in_flight > 0 {
                                self.deferred_send = Some(AgentDeferredSend::Interject);
                                return InputOutcome::Changed;
                            }
                            // The Operator box still holds this body, so the
                            // running turn interjects. Drain images before
                            // set_text wipes the chip elements. An empty
                            // composer still send-nows the queued row below.
                            let images = self.prompt.drain_images();
                            self.prompt.set_text("");
                            self.note_draft_consumed();
                            return InputOutcome::Action(Action::Interject { text, images });
                        }
                    } else if let Some(outcome) = self.try_send_now_queued_from_prompt() {
                        return outcome;
                    }
                    if registry.matches_id(ActionId::ToggleYolo, key) {
                        return self
                            .handle_agent_action_with_registry(ActionId::ToggleYolo, registry);
                    }
                    return InputOutcome::Changed;
                }
                ActionId::ToggleMultiline => {
                    return InputOutcome::Action(Action::SetMultilineMode(!self.multiline_mode));
                }
                ActionId::StashPrompt => {
                    let outcome = self.handle_stash_prompt_key();
                    // A declined chord falls through like an unclaimed key.
                    if !matches!(outcome, InputOutcome::Unchanged) {
                        crate::actions::log_shortcut_used(
                            key,
                            ActionId::StashPrompt,
                            When::PromptFocused.telemetry_name(),
                        );
                        return outcome;
                    }
                }
                other => {
                    if let Some(outcome) = resolve_action(Some(other)) {
                        return outcome;
                    }
                }
            }
        }

        // 2c. Ctrl+V / Cmd+V: read the pbpaste text once and route through the deferred paste pipeline.
        //     A file path wins synchronously; the clipboard image/file-url probe defers off the event loop
        //     Reading once (vs the widget re-reading for text insertion) avoids the old double `pbpaste` subprocess on macOS
        if crate::input::key::is_paste_key(key) {
            let clipboard_text = crate::app::actions::ClipboardTextRead::from_result(
                crate::clipboard::system_clipboard_read_text(),
            );
            if crate::input::key::is_paste_key(key)
                || clipboard_text
                    .as_deref()
                    .is_none_or(|text| text.trim().is_empty())
            {
                return self.handle_paste_key_deferred(clipboard_text);
            }
        }
        // Ctrl+Shift+V with real text stays an inline paste. Image-only
        // (empty clipboard text) must take the same deferred probe as Ctrl+V.
        if crate::input::key::is_inline_paste_key(key) {
            let clipboard_text = crate::app::actions::ClipboardTextRead::from_result(
                crate::clipboard::system_clipboard_read_text(),
            );
            if clipboard_text
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
            {
                return self.handle_paste_key_deferred(clipboard_text);
            }
        }

        // Otherwise keys like Ctrl+\ / Ctrl+/ (or, historically, Alt-Left / Alt-Right as word-jump cursor moves) would be eaten by the textarea
        // The promotion is for non-text bindings only (Ctrl/Alt arrows, Ctrl+P, function keys, etc.)
        // We must explicitly skip `KeyCode::Char(_)` events whose modifiers are NONE or SHIFT-only
        let is_text_char = crate::input::key::is_text_input_key(key);
        // Ctrl+R is consumed here for the session picker, so the textarea never sees it.
        if !is_text_char && let Some(action_id) = registry.lookup(key, When::AgentScreen) {
            // Ctrl+C is a two-step "clear, then cancel" gesture when the prompt has a draft
            // The first press clears the textarea; the second (now on an empty prompt) cancels the running turn
            // Skipping the agent-screen promotion here lets Ctrl+C fall through to the widget's clear path
            let cancel_with_draft =
                matches!(action_id, ActionId::CancelTurn) && !self.prompt.text().is_empty();
            if !cancel_with_draft {
                let outcome = self.handle_agent_action_with_registry(action_id, registry);
                // Only consume the key if the agent action actually did something
                // When idle, runtime-guarded actions like CancelTurn return Unchanged so the key can fall through to the prompt widget
                // Ctrl+C, for example, then clears prompt text when no turn is running
                if !matches!(outcome, InputOutcome::Unchanged) {
                    return outcome;
                }
            }
        }

        // 3. Let the widget handle text editing (chars, paste, cursor, undo, newline).
        // (Skip if already handled by file search intercept above.)
        if !self.prompt.file_search_visible() {
            if stash_undo_armed && let Some(outcome) = self.pop_stash_on_undo_key(key) {
                return outcome;
            }
            // The undo tip advertises ctrl+z; an undo keypress while it is on screen is the user acting on it
            // Captured before the widget runs so a bare ctrl+z (no tip up, or the tip disabled) emits nothing
            let undo_tip_accepted = crate::input::key::is_undo_key(key)
                && self.ephemeral_tip.current_key()
                    == Some(crate::tips::clear_detector::UNDO_TIP_KEY);
            match self.prompt.handle_key(key) {
                PromptEvent::Edited => {
                    self.snapshot_or_clear_plan_feedback_draft();
                    self.sync_focused_plan_revision_box_from_l1_prompt();
                    self.persist_unsent_composer_draft();
                    if undo_tip_accepted {
                        xai_grok_telemetry::session_ctx::log_event(
                            xai_grok_telemetry::events::ContextualTip {
                                tip: xai_grok_telemetry::events::ContextualTipKind::Undo,
                                action: xai_grok_telemetry::events::ContextualTipAction::Accepted,
                            },
                        );
                        // Retire the hint on the restore that consumed it (its "Input cleared" copy is now stale)
                        // That mirrors the clipboard tip's clear-on-paste so one restore counts exactly one acceptance
                        self.ephemeral_tip
                            .clear(crate::tips::clear_detector::UNDO_TIP_KEY);
                    }
                    // Check if the widget wants to open a line viewer (Ctrl-L or : on element).
                    if let Some(req) = self.prompt.pending_viewer_request.take() {
                        self.open_line_viewer(&req.path, req.initial_range);
                    }
                    self.prompt.refresh_slash(&self.session.models);
                    self.refresh_prompt_suggestion_gate();
                    self.refresh_stored_prompt_suggestion();
                    if let Some(eff) = self.notify_suggestion_text_changed() {
                        self.pending_effects.push(eff);
                    }
                    if let Some(eff) = self.notify_plugin_cta_text_changed() {
                        self.pending_effects.push(eff);
                    }
                    if let Some(action) = self.take_prompt_tip_signal() {
                        return InputOutcome::Action(action);
                    }
                    return InputOutcome::Changed;
                }
                PromptEvent::Ignored => {}
            }
        }

        // Structural keys declined by the widget.
        // Tab leaves the prompt only when this registry exposes the scrollback pane
        // Minimal omits FocusScrollback, so an otherwise-unclaimed Tab stays with its logical composer
        match key.code {
            KeyCode::Tab if registry.find(ActionId::FocusScrollback).is_some() => {
                InputOutcome::Action(Action::FocusScrollback)
            }
            // A dropped highlight must repaint even when nothing claims the key.
            _ if dropped_highlight => InputOutcome::Changed,
            _ => InputOutcome::Unchanged,
        }
    }

    /// Browse mode fills the composer with the newest entry as it opens.
    fn open_history_browse_at_newest(&mut self) {
        // Every row goes to the off-thread fuzzy matcher.
        let built_at = std::time::Instant::now();
        let history = self.combined_prompt_history();
        let _span = tracing::info_span!(
            "history.browse_open",
            history.rows = history.len(),
            history.recall_entries = self.session.prompt_history.len(),
            history.build_micros = built_at.elapsed().as_micros() as u64,
        )
        .entered();

        // Read before any populate, or the panel saves the entry it just filled in as the composer to restore on Esc.
        let current_text = self.prompt.text().to_string();
        if !history.is_empty() {
            // Activation fails when the matcher thread can't start, and the panel can never populate then.
            // Filling the composer would only be undone by the next Down/Enter.
            let opened = self
                .prompt
                .history_search
                .activate_browse(&history, &current_text);
            // The daemon fills the panel later, so take the newest entry from the history already in hand.
            if opened && let Some(entry) = history.first() {
                let newest = entry.text.clone();
                self.populate_prompt_from_history(&newest);
            }
        }
    }

    /// Must exceed `PendingAction::ESC_DOUBLE_PRESS_TTL` (800ms): the grace exists to absorb the double-press gesture itself.
    /// The invariant is pinned by `esc_cancel_rewind_grace_outlives_double_press_ttl`.
    /// The pty-only `GROK_ESC_DOUBLE_PRESS_MS` override can exceed this; no pty case mashes Esc across a turn end.
    pub(crate) const ESC_CANCEL_REWIND_GRACE: std::time::Duration =
        std::time::Duration::from_millis(1000);

    /// Esc policy (Prompt/Scrollback after overlay steal).
    /// Call only after overlay / dropdown / search / selection declined Esc.
    /// Returns `None` when the key is not a bare Esc press.
    pub(super) fn try_handle_esc_policy(
        &mut self,
        key: &KeyEvent,
        registry: &ActionRegistry,
    ) -> Option<InputOutcome> {
        if key.kind == KeyEventKind::Release
            || key.code != KeyCode::Esc
            || !key.modifiers.is_empty()
        {
            return None;
        }

        // This bare Esc is now owned by the policy
        // Every path below consumes the event (mid-turn hint / arm-clear / arm-rewind / idle swallow)
        // Cancel the Esc-then-d flight-recorder combo here, uniformly
        self.esc_pressed_at = None;

        // A blocking card is still pending, parked behind the scrollback (the only way its Esc reaches this policy)
        // Swallow it like the idle arms below so the card's own Esc semantics stay the only ones advertised
        if !self.no_input_overlay_pending() {
            return Some(InputOutcome::Changed);
        }

        // Already cancelling: swallow. Do not re-hint Ctrl+C and do not arm.
        if self.any_cancel_pending() {
            self.suppress_rewind_arm(std::time::Instant::now());
            return Some(InputOutcome::Changed);
        }
        // Full-screen local turn and `/compact`: hint immediately. Do not arm.
        // A dashboard overlay non-vim prompt arms in AppView before this policy.
        if self.session.state.is_turn_running() || self.session.state.is_compact_running() {
            if let Some(cancel_key) = registry.key_for(ActionId::CancelTurn) {
                let cancel_key = cancel_key.display();
                self.show_cancel_key_hint(&format!("Press {cancel_key} to cancel the turn"));
            }
            self.suppress_rewind_arm(std::time::Instant::now());
            return Some(InputOutcome::Changed);
        }
        // Idle streaming wake: an empty composer hints and arms CancelTurn.
        // The second Esc returns that action without stamping a cancel
        // trigger and without marking the wake cancel sent. A composer that
        // still holds a draft swallows this Esc. AppView drops a ClearPrompt
        // arm from before the wake and then continues into this policy, so
        // arming CancelTurn here would replace the arm the caller just dropped.
        if self.wake_turn_active() && !self.wake_turn_cancelling() {
            if let Some(cancel_key) = registry.key_for(ActionId::CancelTurn) {
                let cancel_key = cancel_key.display();
                self.show_cancel_key_hint(&format!("Press {cancel_key} to cancel the turn"));
            }
            self.suppress_rewind_arm(std::time::Instant::now());
            let has_draft = !self.prompt.text().is_empty() || !self.prompt.images.is_empty();
            if has_draft {
                return Some(InputOutcome::Changed);
            }
            return Some(InputOutcome::ArmPending {
                action: Action::CancelTurn,
                shortcut: crate::input::key::KeyShortcut::from(*key),
                label: Some("cancel"),
                ttl: crate::app::app_view::esc_double_press_ttl(),
            });
        }

        // CLEAR mutates the composer (drops text/image chips), so it fires only while the PROMPT pane owns keys
        // Clearing a draft the reader has scrolled past would be a surprising cross-pane side effect
        // REWIND requires an EMPTY prompt (checked below), so there is no draft to clobber or silently stash and it may arm from EITHER pane
        let has_content = !self.prompt.text().is_empty() || !self.prompt.images.is_empty();

        // Idle, non-empty (text and/or image chips), prompt pane: arm clear (double Esc)
        if has_content && self.active_pane == AgentPane::Prompt {
            return Some(InputOutcome::ArmPending {
                action: Action::ClearPrompt,
                shortcut: crate::input::key::KeyShortcut::from(*key),
                label: Some("clear"),
                ttl: crate::app::app_view::esc_double_press_ttl(),
            });
        }

        // Idle, empty, and at least one user turn to rewind to: arm the rewind picker (silent first press), from either pane
        // So a scrollback of only system/info/error blocks swallows Esc instead of arming a picker the server would answer with "No undoable prompts"
        // The step 0b history-search intercept is prompt-pane-only, so arming would stack the rewind picker on the open search overlay
        if !has_content
            && self.scrollback.turn_count() > 0
            && self.prompt_input_mode == PromptInputMode::Normal
            && self.no_input_overlay_pending()
            && !self.prompt.history_search.is_active()
            && !self.rewind_arm_suppressed(std::time::Instant::now())
        {
            return Some(InputOutcome::ArmPending {
                action: Action::RewindShowPicker,
                shortcut: crate::input::key::KeyShortcut::from(*key),
                label: None,
                ttl: crate::app::app_view::esc_double_press_ttl(),
            });
        }

        // Idle with nothing to arm: swallow Esc (not FocusScrollback, and not a bubble-up to global quit)
        // The cases: a scrollback pane with a draft, an empty prompt with no turns, or the post-cancel grace
        // Also a scrollback Esc under a latent composer mode / pending needs-input overlay / open history search
        Some(InputOutcome::Changed)
    }

    /// Minimal has no toast slot and cannot erase committed lines, so the hint is a scrollback system line there.
    /// Repeated Esc presses must not stack copies of it, even with streamed blocks in between: commit at most one per user turn.
    fn show_cancel_key_hint(&mut self, msg: &str) {
        if !self.is_minimal_mode() {
            self.show_toast(msg);
            return;
        }
        let turn = self.scrollback.turn_count();
        if self.minimal_cancel_hint_turn != Some(turn) {
            self.minimal_cancel_hint_turn = Some(turn);
            self.scrollback.push_block(RenderBlock::system(msg));
        }
    }

    /// Arm the mid-turn Esc grace: push the rewind-ARM suppression deadline out to `now + ESC_CANCEL_REWIND_GRACE`.
    /// A user mashing Esc at a turn that then ends (Ctrl+C cancel or natural completion) lands on an idle, typically empty composer.
    /// Without the grace the next press would immediately arm-and-fire the silent double-Esc rewind picker.
    pub(crate) fn suppress_rewind_arm(&mut self, now: std::time::Instant) {
        self.rewind_suppress_deadline = Some(now + Self::ESC_CANCEL_REWIND_GRACE);
    }

    /// Check-and-retire the post-cancel grace: true while `now` is before the deadline set by [`Self::suppress_rewind_arm`].
    /// An expired deadline is cleared on this consult so no stale `Instant` lingers.
    pub(crate) fn rewind_arm_suppressed(&mut self, now: std::time::Instant) -> bool {
        match self.rewind_suppress_deadline {
            Some(deadline) if now < deadline => true,
            Some(_) => {
                self.rewind_suppress_deadline = None;
                false
            }
            None => false,
        }
    }

    /// Put a history entry into the composer (shared by browse-mode live populate and the accept paths).
    /// `! cmd` entries restore bash mode with the prefix stripped; other entries force Normal.
    /// A Bash flip mid-browse is always the browse's own doing, since browse only activates from Normal input mode.
    fn populate_prompt_from_history(&mut self, text: &str) {
        if let Some(cmd) = text.strip_prefix("! ") {
            self.prompt_input_mode = PromptInputMode::Bash;
            self.prompt.set_text_discarding_images(cmd);
        } else {
            self.prompt_input_mode = PromptInputMode::Normal;
            self.prompt.set_text_discarding_images(text);
        }
        let len = self.prompt.textarea.text().len();
        self.prompt.textarea.set_cursor(len);
        // `set_text` recomputed the `@`-completion context from the populated text
        // The user is browsing history, not completing a path; drop it so the file dropdown neither renders over the panel nor lingers
        self.prompt.file_search.clear_context();
    }

    /// Live-populate the composer from the panel's current selection (browse mode: every selection move lands in the textbox).
    pub(super) fn populate_prompt_from_history_selection(&mut self) {
        if let Some(text) = self
            .prompt
            .history_search
            .selected_text()
            .map(str::to_owned)
        {
            self.populate_prompt_from_history(&text);
        }
    }

    /// Commit a recalled history entry into the composer.
    /// Shared by the keyboard accept and the mouse click, which drifted apart once and left the mouse path holding a duplicate draft.
    pub(in crate::app) fn accept_history_entry(&mut self, text: &str) {
        // Restore bash mode from a `! ` history entry unless Remember is active.
        if self.prompt_input_mode != PromptInputMode::Remember
            && let Some(cmd) = text.strip_prefix("! ")
        {
            self.prompt_input_mode = PromptInputMode::Bash;
            self.prompt.set_text_discarding_images(cmd);
        } else if self.prompt_input_mode == PromptInputMode::Bash {
            self.prompt_input_mode = PromptInputMode::Normal;
            self.prompt.set_text_discarding_images(text);
        } else {
            self.prompt.set_text_discarding_images(text);
        }

        let len = self.prompt.textarea.text().len();
        self.prompt.textarea.set_cursor(len);
        self.reclaim_stash_recalled_into_composer();
        // Drop the recomputed `@`-completion context (same suppression as populate).
        self.prompt.file_search.clear_context();
    }

    /// Close the history panel and restore the pre-open composer (Esc, and browse-mode Down past the newest entry).
    fn close_history_restoring_saved(&mut self) {
        let saved = self.prompt.history_search.saved_text().to_string();
        let was_browse = self.prompt.history_search.is_browse();
        self.prompt.history_search.deactivate();
        self.prompt.set_text(&saved);
        if was_browse {
            // Populate may have flipped the composer to Bash for a `! ` entry; the restored (pre-open, empty) composer is Normal
            self.prompt_input_mode = PromptInputMode::Normal;
        }
    }

    /// Handle a key press while the history panel is active.
    /// All keys are intercepted: navigation (Up/Down), accept (Enter/Tab), cancel (Esc/Ctrl-C).
    /// Editing keys depend on the mode: search mode forwards them to the textarea and re-filters (the composer is the query).
    fn handle_history_search_key(&mut self, key: &KeyEvent) -> InputOutcome {
        let browse = self.prompt.history_search.is_browse();

        // Esc / Ctrl-C: cancel, restore the pre-open composer text.
        if key!(Esc).matches(key) || key!('c', CONTROL).matches(key) {
            self.close_history_restoring_saved();
            return InputOutcome::Changed;
        }

        // Enter / Tab: accept selected result.
        if key!(Enter).matches(key) || key!(Tab).matches(key) {
            if let Some(text) = self
                .prompt
                .history_search
                .selected_text()
                .map(str::to_owned)
            {
                self.prompt.history_search.deactivate();
                self.accept_history_entry(&text);
            } else {
                // No results, just deactivate.
                self.close_history_restoring_saved();
            }
            return InputOutcome::Changed;
        }

        // Navigation (matching file search: Up/Ctrl-P/Ctrl-K, Down/Ctrl-N/Ctrl-J, PageUp/Ctrl-U, PageDown/Ctrl-D)
        // Browse mode live-populates the composer on every selection move
        if key!(Up).matches(key)
            || key!('p', CONTROL).matches(key)
            || key!('k', CONTROL).matches(key)
        {
            if self.prompt.history_search.move_up() && browse {
                self.populate_prompt_from_history_selection();
            }
            return InputOutcome::Changed;
        }
        if key!(Down).matches(key)
            || key!('n', CONTROL).matches(key)
            || key!('j', CONTROL).matches(key)
        {
            if self.prompt.history_search.move_down() {
                if browse {
                    self.populate_prompt_from_history_selection();
                }
            } else {
                // Already at the newest (bottom) entry, the position the panel opens on, so Down backs out of history entirely
                self.close_history_restoring_saved();
            }
            return InputOutcome::Changed;
        }
        if key!(PageUp).matches(key) || key!('u', CONTROL).matches(key) {
            self.prompt.history_search.page_move(-1, 8);
            if browse {
                self.populate_prompt_from_history_selection();
            }
            return InputOutcome::Changed;
        }
        if key!(PageDown).matches(key) || key!('d', CONTROL).matches(key) {
            self.prompt.history_search.page_move(1, 8);
            if browse {
                self.populate_prompt_from_history_selection();
            }
            return InputOutcome::Changed;
        }

        // All other keys, browse mode: an edit detaches; close the panel, keep the populated text, and apply the key as a normal edit
        if browse {
            self.prompt.history_search.deactivate();
            self.reclaim_stash_recalled_into_composer();
            self.prompt.textarea.input(*key);
            // The populated text may be a slash command; refresh completion
            self.prompt.refresh_slash(&self.session.models);
            return InputOutcome::Changed;
        }

        // All other keys, search mode: forward to the textarea for editing, then refresh the query
        // The query runs against the cached history (no scrollback iteration per keystroke)
        self.prompt.textarea.input(*key);
        let query = self.prompt.textarea.text().to_string();
        self.prompt.history_search.update_query(&query);
        InputOutcome::Changed
    }

    /// Unique `/model` or `/m` row: Tab and Enter switch now. Command-phase
    /// `/model` and a multi-row list stay on completion.
    fn try_apply_unique_model_slash_row(&mut self) -> Option<InputOutcome> {
        if !self.prompt.slash_open() {
            return None;
        }
        let snap = self.prompt.slash_snapshot();
        if snap.cursor_in_command || snap.matches.len() != 1 {
            return None;
        }
        let typed = self.prompt.text().trim().to_string();
        let invocation = crate::slash::parse_invocation(&typed)?;
        if invocation.token != "model" && invocation.token != "m" {
            return None;
        }
        let switched = match crate::slash::commands::model::ModelCommand::action_for_args(
            &self.session.models,
            invocation.args,
        ) {
            crate::slash::command::CommandResult::Action(Action::SetDefaultModel(model_id)) => {
                Some(crate::app::actions::ModelChoice {
                    model_id,
                    effort: None,
                    context_window_selection: None,
                })
            }
            crate::slash::command::CommandResult::Action(Action::SwitchModel(choice)) => {
                Some(choice)
            }
            _ => None,
        }?;
        self.prompt.set_text("");
        self.prompt.slash_close();
        Some(InputOutcome::Action(Action::SwitchModel(switched)))
    }
}

#[cfg(test)]
mod shift_tab_cycle_mode_tests {
    use super::*;
    use crate::app::app_view::InputOutcome;
    use crate::input::key::shift_tab_keys;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Guards the full routed path, not just registry resolution.
    #[test]
    fn shift_tab_emits_cycle_mode_through_prompt_key_routing() {
        for shortcut in shift_tab_keys() {
            let mut agent = super::test_fixtures::make_agent();
            let outcome = agent.handle_prompt_key_for_test(&shortcut.to_key_event());
            assert!(
                matches!(outcome, InputOutcome::Action(Action::CycleMode)),
                "{shortcut:?} must resolve to Action::CycleMode, got {outcome:?}",
            );
        }
    }

    /// `is_mod_enter` must not treat Shift+Tab as send when multiline is on.
    #[test]
    fn multiline_shift_tab_still_cycles_mode_with_non_empty_draft() {
        for shortcut in shift_tab_keys() {
            let mut agent = super::test_fixtures::make_agent();
            agent.multiline_mode = true;
            agent.prompt.set_text("draft text");
            let outcome = agent.handle_prompt_key_for_test(&shortcut.to_key_event());
            assert!(
                matches!(outcome, InputOutcome::Action(Action::CycleMode)),
                "multiline + {shortcut:?} must CycleMode, not send, got {outcome:?}",
            );
            assert_eq!(
                agent.prompt.text(),
                "draft text",
                "draft must not be consumed by Shift+Tab"
            );
        }
    }

    /// Do not steal composer Enter when the composer is focused and has text
    /// (do not break send). A collapsed `[Image #1]` transcript item may be
    /// selected; Enter in the Human box still sends.
    #[test]
    fn composer_enter_with_text_still_sends_when_collapsed_image_is_selected() {
        let mut agent = super::test_fixtures::make_agent();
        agent
            .scrollback
            .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                "Here.\n\n1. [Image #1]\n2. hidden\n3. hidden\n4. hidden",
            ));
        agent.scrollback.prepare_layout(80, 40);
        agent.scrollback.set_selected(Some(0));
        agent.active_pane = super::AgentPane::Prompt;
        agent.prompt.set_text("follow up");
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert_eq!(text, "follow up");
            }
            other => panic!(
                "composer Enter with text must send, not expand the selected collapsed image, got {other:?}"
            ),
        }
        let entry = agent.scrollback.entry(0).expect("user prompt");
        assert_ne!(
            entry.display_mode,
            crate::scrollback::types::DisplayMode::Expanded,
            "send must not expand the selected collapsed transcript item"
        );
    }

    /// `[ui] composer_multiline = false`: Shift+Enter sends, never a second line.
    #[test]
    fn composer_multiline_off_shift_enter_sends_not_newline() {
        crate::appearance::cache::set_composer_multiline(false);
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = false;
        agent.prompt.set_text("hello");
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert_eq!(text, "hello");
            }
            other => panic!("Shift+Enter with composer multiline off must send, got {other:?}"),
        }
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Default: Shift+Enter inserts a newline when session Multiline is off.
    #[test]
    fn composer_multiline_on_shift_enter_inserts_newline() {
        crate::appearance::cache::set_composer_multiline(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = false;
        agent.prompt.set_text("hello");
        agent.prompt.set_cursor(5);
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "Shift+Enter with composer multiline on must insert a newline, got {outcome:?}"
        );
        assert!(
            agent.prompt.text().contains('\n'),
            "got {:?}",
            agent.prompt.text()
        );
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Operator contract: Composer Ctrl+Enter inserts a newline and does not
    /// submit, same as Shift+Enter. Idle composer with text: outcome is
    /// Changed (not SendPrompt / Interject / SendPromptNow); prompt.text()
    /// equals original plus "\n". Bare Enter at the end of the last line
    /// still submits.
    #[test]
    fn ctrl_enter_idle_inserts_newline_not_send() {
        crate::appearance::cache::set_composer_multiline(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = false;
        let body = "hello";
        agent.prompt.set_text(body);
        agent.prompt.set_cursor(body.len());
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "idle Ctrl+Enter must insert a newline (Changed), not send, got {outcome:?}"
        );
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(_))
                    | InputOutcome::Action(Action::Interject { .. })
                    | InputOutcome::Action(Action::SendPromptNow { .. })
            ),
            "idle Ctrl+Enter must not submit, got {outcome:?}"
        );
        assert_eq!(agent.prompt.text(), format!("{body}\n"));
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Operator contract: Ctrl+Enter stays newline when session Multiline is
    /// on. Session Multiline must not make Ctrl+Enter send.
    #[test]
    fn ctrl_enter_with_session_multiline_on_still_inserts_newline() {
        crate::appearance::cache::set_composer_multiline(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = true;
        let body = "line one";
        agent.prompt.set_text(body);
        agent.prompt.set_cursor(body.len());
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "Ctrl+Enter with session Multiline on must still insert a newline, got {outcome:?}"
        );
        assert_eq!(agent.prompt.text(), format!("{body}\n"));
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Operator contract: Ctrl+Enter is always newline even when
    /// `[ui] composer_multiline = false` (that flag makes Shift+Enter send).
    #[test]
    fn ctrl_enter_inserts_newline_when_composer_multiline_off() {
        crate::appearance::cache::set_composer_multiline(false);
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = false;
        let body = "hello";
        agent.prompt.set_text(body);
        agent.prompt.set_cursor(body.len());
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "Ctrl+Enter must insert a newline even when composer_multiline is off, got {outcome:?}"
        );
        assert_eq!(agent.prompt.text(), format!("{body}\n"));
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Operator: "I have a theory that if I hit enter at the end of this
    /// sentence, it won't immediately submit, but if I use arrows, it will
    /// kinda work different... Let's see..."
    ///
    /// Enter at the end of the last composer line must submit immediately
    /// (idle send). It must not insert a silent extra newline that delays
    /// submit. Session Multiline may still insert a newline when the caret
    /// is in the middle of a multiline draft. That is already product law
    /// and is not a third Enter chord. After a successful send the composer
    /// must be empty. Do not steal expand-on-selected-row when the composer
    /// is focused with text.
    ///
    /// Red before product (code reading): `ActionId::SendPrompt` with
    /// session Multiline and `[ui] composer_multiline` always
    /// `insert_str("\n")` and returned `Changed`, even with the caret at
    /// `text.len()`. `PromptWidget::set_text` / `TextArea::set_text` keep
    /// the previous cursor clamped, so tests must place the caret at the
    /// end the way a typer would.
    #[test]
    fn enter_at_end_of_last_composer_line_must_submit_immediately_not_silent_newline() {
        use crate::app::actions::Effect;
        use crate::app::agent::AgentId;
        use crate::app::agent_view::ActivePane;
        use crate::app::app_view::tests::test_app_with_agent;
        use crate::app::dispatch::dispatch;

        crate::appearance::cache::set_composer_multiline(true);
        let body = "I have a theory that if I hit enter at the end of this sentence, it won't immediately submit, but if I use arrows, it will kinda work different... Let's see...";
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.multiline_mode = true;
            agent.set_active_pane(ActivePane::Prompt, true);
            place_typer_at_end_of_last_line(agent, body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!(
                    "Enter at end of last line must send immediately, not insert a silent newline, got {other:?}; composer={:?}",
                    agent.prompt.text()
                ),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == body),
            "idle Enter at end of last line must be SendPrompt of the typed body, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == body)),
            "idle Enter must ask the model, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that sends, the composer must not still hold that same body; got {:?}",
            app.agents[&id].prompt.text()
        );

        let wrapped_last = format!(
            "Short first line.\n{body} {}",
            "wrap ".repeat(24).trim_end()
        );
        let mut app = test_app_with_agent();
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.multiline_mode = true;
            agent.set_active_pane(ActivePane::Prompt, true);
            place_typer_at_end_of_last_line(agent, &wrapped_last);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!(
                    "Enter at end of a wrapped last line must send immediately, got {other:?}; composer={:?}",
                    agent.prompt.text()
                ),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == wrapped_last.as_str()),
            "wrapped last line must send the same body, got {action:?}"
        );
        let _ = dispatch(action, &mut app);
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "composer must be empty after send, got {:?}",
            app.agents[&id].prompt.text()
        );

        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = true;
        agent.prompt.set_text(body);
        agent
            .prompt
            .set_cursor(body.find("sentence").expect("sentence"));
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "mid-line Enter in a multiline draft still inserts a newline, got {outcome:?}"
        );
        assert!(
            agent.prompt.text().contains('\n'),
            "mid-line Enter must insert a newline, got {:?}",
            agent.prompt.text()
        );
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Same owed UX mid-turn: Enter at the end of the last line soft-interjects
    /// immediately. It must not insert a silent extra newline. After success
    /// the composer must be empty.
    #[test]
    fn enter_at_end_of_last_composer_line_mid_turn_must_interject_immediately_not_silent_newline() {
        use crate::app::actions::Effect;
        use crate::app::agent::AgentId;
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;
        use crate::app::app_view::tests::test_app_with_agent;
        use crate::app::dispatch::dispatch;

        crate::appearance::cache::set_composer_multiline(true);
        let body = "I have a theory that if I hit enter at the end of this sentence, it won't immediately submit, but if I use arrows, it will kinda work different... Let's see...";
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.multiline_mode = true;
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            place_typer_at_end_of_last_line(agent, body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!(
                    "mid-turn Enter at end of last line must interject immediately, not insert a silent newline, got {other:?}; composer={:?}",
                    agent.prompt.text()
                ),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == body),
            "bare Enter is soft interject via SendPrompt, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject this turn, got {other:?}"),
        }
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that interjects, the composer must not still hold that same body; got {:?}",
            app.agents[&id].prompt.text()
        );
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// Operator theory: arrows then Enter must not take a different submit
    /// path that duplicates, drops, or delays the same body. Left/Right stay
    /// in the composer (not Up on empty, which opens history). Right at end
    /// must not accept a predicted-next-prompt ghost. After submit the
    /// composer must be empty.
    #[test]
    fn arrow_keys_then_enter_must_submit_the_same_body_not_a_different_path() {
        use crate::app::actions::Effect;
        use crate::app::agent::AgentId;
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;
        use crate::app::app_view::tests::test_app_with_agent;
        use crate::app::dispatch::dispatch;

        crate::appearance::cache::set_composer_multiline(true);
        let body = "I have a theory that if I hit enter at the end of this sentence, it won't immediately submit, but if I use arrows, it will kinda work different... Let's see...";
        let left = KeyEvent::new(KeyCode::Left, KeyModifiers::NONE);
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let idle_action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.multiline_mode = true;
            agent.set_active_pane(ActivePane::Prompt, true);
            place_typer_at_end_of_last_line(agent, body);
            assert!(
                !agent.prompt.prompt_suggestion_visible(),
                "Right must not accept a predicted-next-prompt ghost on this body"
            );
            let _ = agent.handle_prompt_key_for_test(&left);
            assert_eq!(agent.prompt.text(), body);
            assert_eq!(agent.prompt.cursor(), body.len() - 1);
            let _ = agent.handle_prompt_key_for_test(&right);
            assert_eq!(agent.prompt.text(), body);
            assert_eq!(agent.prompt.cursor(), body.len());
            match agent.handle_prompt_key_for_test(&enter) {
                InputOutcome::Action(action) => action,
                other => panic!(
                    "arrows then Enter must still send the same body, got {other:?}; composer={:?}",
                    agent.prompt.text()
                ),
            }
        };
        assert!(
            matches!(&idle_action, Action::SendPrompt(text) if text == body),
            "idle arrows then Enter must be SendPrompt of the same body, got {idle_action:?}"
        );
        let effects = dispatch(idle_action, &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == body)),
            "idle arrows then Enter must ask the model, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "composer must be empty after arrows then send, got {:?}",
            app.agents[&id].prompt.text()
        );

        let mut app = test_app_with_agent();
        let mid_action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.multiline_mode = true;
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            place_typer_at_end_of_last_line(agent, body);
            let _ = agent.handle_prompt_key_for_test(&left);
            let _ = agent.handle_prompt_key_for_test(&right);
            match agent.handle_prompt_key_for_test(&enter) {
                InputOutcome::Action(action) => action,
                other => panic!(
                    "arrows then Enter mid-turn must still interject the same body, got {other:?}; composer={:?}",
                    agent.prompt.text()
                ),
            }
        };
        assert!(
            matches!(&mid_action, Action::SendPrompt(text) if text == body),
            "mid-turn arrows then Enter must be SendPrompt of the same body, got {mid_action:?}"
        );
        let effects = dispatch(mid_action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject this turn, got {other:?}"),
        }
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "composer must be empty after arrows then interject, got {:?}",
            app.agents[&id].prompt.text()
        );
        crate::appearance::cache::set_composer_multiline(true);
    }

    /// `TextArea::set_text` keeps the previous cursor clamped. A fresh
    /// widget starts at 0, so tests must move the caret to `text.len()`
    /// the way a typer at the end of the sentence would.
    fn place_typer_at_end_of_last_line(agent: &mut crate::app::agent_view::AgentView, body: &str) {
        agent.prompt.set_text(body);
        agent.prompt.set_cursor(body.len());
        assert_eq!(
            agent.prompt.cursor(),
            body.len(),
            "typer at end of last line must sit at text.len()"
        );
        assert_eq!(agent.prompt.text(), body);
    }

    #[test]
    fn plain_tab_follows_focus_scrollback_registration() {
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        for mode in [
            crate::app::ScreenMode::Fullscreen,
            crate::app::ScreenMode::Inline,
        ] {
            let mut agent = super::test_fixtures::make_agent();
            let registry = ActionRegistry::defaults_for(mode);
            let outcome = agent.handle_prompt_key_with_registry_for_test(&tab, &registry);
            assert!(
                matches!(outcome, InputOutcome::Action(Action::FocusScrollback)),
                "{mode:?} plain Tab must focus scrollback, got {outcome:?}",
            );
        }

        let mut minimal = super::test_fixtures::make_agent();
        let registry = ActionRegistry::defaults_for(crate::app::ScreenMode::Minimal);
        let outcome = minimal.handle_prompt_key_with_registry_for_test(&tab, &registry);
        assert!(matches!(outcome, InputOutcome::Unchanged));
        assert_eq!(minimal.active_pane, AgentPane::Prompt);
    }

    #[test]
    fn exact_optional_arg_slash_enter_sends_without_accepting_completion() {
        let mut agent = super::test_fixtures::make_agent();
        agent.multiline_mode = true;
        agent.prompt.set_text("/doctor");
        agent.prompt.set_cursor(agent.prompt.text().len());
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(agent.prompt.slash_open());

        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(ref text)) if text == "/doctor"
            ),
            "got {outcome:?}; prompt={:?}",
            agent.prompt.text()
        );
    }

    #[test]
    fn minimal_slash_dropdown_still_consumes_tab() {
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.set_text("/");
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(
            agent.prompt.slash_open(),
            "precondition: slash dropdown open"
        );

        let registry = ActionRegistry::defaults_for(crate::app::ScreenMode::Minimal);
        let outcome = agent.handle_prompt_key_with_registry_for_test(
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &registry,
        );
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.active_pane, super::AgentPane::Prompt);
    }
}

#[cfg(test)]
mod slash_menu_enter_tests {
    use super::*;
    use crate::app::app_view::InputOutcome;
    use agent_client_protocol::v1::schema as acp;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    fn agent_with_slash(text: &str) -> crate::app::agent_view::AgentView {
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.set_text(text);
        agent.prompt.set_cursor(text.len());
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(agent.prompt.slash_open());
        agent
    }

    fn select_display(agent: &mut crate::app::agent_view::AgentView, display: &str) {
        let idx = agent
            .prompt
            .slash_snapshot()
            .matches
            .iter()
            .position(|row| row.display == display)
            .unwrap_or_else(|| panic!("{display} in slash menu"));
        for _ in 0..idx {
            agent.prompt.slash_move_selection(1);
        }
    }

    #[test]
    fn enter_sends_highlighted_command_not_typed_prefix() {
        let mut agent = agent_with_slash("/log");
        select_display(&mut agent, "/login");
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert!(
            matches!(outcome, InputOutcome::Action(Action::SendPrompt(ref text)) if text == "/login"),
            "got {outcome:?}; prompt={:?}",
            agent.prompt.text()
        );
    }

    #[test]
    fn enter_keeps_typed_alias_when_that_command_is_highlighted() {
        let mut agent = agent_with_slash("/log");
        let display = agent
            .prompt
            .slash_snapshot()
            .matches
            .iter()
            .find(|row| row.display == "/log" || row.display == "/transcript")
            .map(|row| row.display.clone())
            .expect("/log or /transcript in slash menu");
        select_display(&mut agent, &display);
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert!(
            matches!(outcome, InputOutcome::Action(Action::SendPrompt(ref text)) if text == "/log"),
            "got {outcome:?}; prompt={:?}",
            agent.prompt.text()
        );
    }

    fn tab() -> KeyEvent {
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
    }

    fn seed_grok_models(agent: &mut crate::app::agent_view::AgentView) {
        use agent_client_protocol::v1::schema as acp;
        let insert = |agent: &mut crate::app::agent_view::AgentView, id: &str, name: &str| {
            let mid = acp::SessionModeId::new(id);
            let serde_json::Value::Object(meta_object) =
                serde_json::json!({ "supportsReasoningEffort": true })
            else {
                panic!("model meta fixture must be a JSON object");
            };
            agent.session.models.available.insert(
                mid.clone(),
                acp::SessionMode::new(mid, name.to_owned()).meta(meta_object),
            );
        };
        insert(agent, "grok-4.6", "Grok 4.6");
        insert(agent, "grok-4.5", "Grok 4.5");
    }

    fn agent_with_model_slash(text: &str) -> crate::app::agent_view::AgentView {
        let mut agent = super::test_fixtures::make_agent();
        seed_grok_models(&mut agent);
        agent.prompt.set_text(text);
        agent.prompt.set_cursor(text.len());
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(
            agent.prompt.slash_open(),
            "slash dropdown must open for {text:?}"
        );
        agent
    }

    fn assert_switch_model(
        outcome: InputOutcome,
        expected_id: &str,
        expected_effort: Option<xai_grok_shell::sampling::types::ReasoningEffort>,
        prompt: &str,
    ) {
        use agent_client_protocol::v1::schema as acp;
        match outcome {
            InputOutcome::Action(Action::SwitchModel(choice)) => {
                assert_eq!(
                    choice.model_id,
                    acp::SessionModeId::new(expected_id),
                    "SwitchModel id; prompt={prompt:?}"
                );
                assert_eq!(
                    choice.effort, expected_effort,
                    "SwitchModel effort; prompt={prompt:?}"
                );
            }
            other => panic!(
                "Operator: last Tab on a unique /model row must SwitchModel now, not {other:?}; prompt={prompt:?}"
            ),
        }
    }

    /// Operator: "The last tab when only the single model is highlighted
    /// should switch it, but it doesn't." Unique `/model` row Tab applies
    /// SwitchModel now. Composer clears. No SendPrompt.
    #[test]
    fn unique_model_slash_tab_switches_now_empty_composer_no_send() {
        let mut agent = agent_with_model_slash("/model Grok 4.6");
        let snap = agent.prompt.slash_snapshot();
        assert_eq!(
            snap.matches.len(),
            1,
            "unique remaining highlight; got {:?}",
            snap.matches.iter().map(|r| &r.display).collect::<Vec<_>>()
        );
        assert!(
            snap.selection()
                .is_some_and(|row| row.insert_text.ends_with(' ')),
            "reasoning unique row insert_text trails a space so Enter used to chain; Tab must still switch NOW"
        );
        let outcome = agent.handle_prompt_key_for_test(&tab());
        assert_switch_model(outcome, "grok-4.6", None, agent.prompt.text());
        assert!(
            agent.prompt.text().is_empty(),
            "composer must clear; got {:?}",
            agent.prompt.text()
        );
        assert!(
            !agent.prompt.slash_open(),
            "slash dropdown must close after SwitchModel"
        );
    }

    /// Operator: "Return does embed it into the prompt but it doesn't work."
    /// Iso 20:16 Return sent `/model Grok 4.6 xhigh` as Operator chat.
    /// Unique-row Enter switches now and must not SendPrompt the slash.
    #[test]
    fn unique_model_slash_enter_switches_now_no_operator_model_chat() {
        let mut agent = agent_with_model_slash("/model Grok 4.6");
        assert_eq!(agent.prompt.slash_snapshot().matches.len(), 1);
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert_switch_model(outcome, "grok-4.6", None, agent.prompt.text());
        assert!(
            agent.prompt.text().is_empty(),
            "composer must clear; got {:?}",
            agent.prompt.text()
        );
        assert!(
            !matches!(
                agent.handle_prompt_key_for_test(&enter()),
                InputOutcome::Action(Action::SendPrompt(ref text)) if text.contains("/model")
            ),
            "Enter on the unique row must not later SendPrompt /model as Operator chat"
        );
    }

    /// Alias `/m` unique row Tab is the same SwitchModel path.
    #[test]
    fn unique_m_slash_tab_switches_now() {
        let mut agent = agent_with_model_slash("/m Grok 4.6");
        assert_eq!(agent.prompt.slash_snapshot().matches.len(), 1);
        let outcome = agent.handle_prompt_key_for_test(&tab());
        assert_switch_model(outcome, "grok-4.6", None, agent.prompt.text());
        assert!(agent.prompt.text().is_empty());
    }

    /// Iso 20:16 complete typed `/model Grok 4.6 xhigh`. Effort dropdown
    /// still lists every level. Tab/Enter SwitchModel with xhigh now.
    #[test]
    fn complete_typed_model_xhigh_tab_switches_now_with_effort() {
        use xai_grok_shell::sampling::types::ReasoningEffort;
        let mut agent = agent_with_model_slash("/model Grok 4.6 xhigh");
        let outcome = agent.handle_prompt_key_for_test(&tab());
        assert_switch_model(
            outcome,
            "grok-4.6",
            Some(ReasoningEffort::Xhigh),
            agent.prompt.text(),
        );
        assert!(
            agent.prompt.text().is_empty(),
            "composer must clear; got {:?}",
            agent.prompt.text()
        );
        assert!(
            !matches!(
                agent.handle_prompt_key_for_test(&enter()),
                InputOutcome::Action(Action::SendPrompt(_))
            ),
            "must not SendPrompt the slash after the switch"
        );
    }

    /// Command-phase unique `/model` is not a model row. Tab still completes
    /// `/model `.
    #[test]
    fn command_phase_unique_model_tab_still_completes() {
        let mut agent = agent_with_model_slash("/model");
        let snap = agent.prompt.slash_snapshot();
        assert!(
            snap.cursor_in_command,
            "command-phase unique /model is not a model row"
        );
        let outcome = agent.handle_prompt_key_for_test(&tab());
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "command-phase Tab must complete, not SwitchModel; got {outcome:?}"
        );
        assert!(
            agent.prompt.text().starts_with("/model"),
            "Tab must keep /model in the composer; got {:?}",
            agent.prompt.text()
        );
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::SwitchModel(_) | Action::SendPrompt(_))
            ),
            "command-phase Tab must not SwitchModel or SendPrompt; got {outcome:?}"
        );
    }

    /// More than one model row: Tab keeps completing/filtering.
    #[test]
    fn multi_row_model_tab_stays_complete_not_switch() {
        let mut agent = agent_with_model_slash("/model Grok");
        let snap = agent.prompt.slash_snapshot();
        assert!(
            snap.matches.len() > 1,
            "Grok 4.6 and Grok 4.5 must both remain; got {:?}",
            snap.matches.iter().map(|r| &r.display).collect::<Vec<_>>()
        );
        let before = agent.prompt.text().to_string();
        let outcome = agent.handle_prompt_key_for_test(&tab());
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "multi-row Tab must complete/filter, not SwitchModel; got {outcome:?}"
        );
        assert!(
            !matches!(outcome, InputOutcome::Action(Action::SwitchModel(_))),
            "multi-row Tab must not SwitchModel"
        );
        assert!(
            agent.prompt.text().starts_with("/model"),
            "composer must stay a slash completion; before={before:?} after={:?}",
            agent.prompt.text()
        );
    }

    fn agent_with_cursor_on_token(text: &str, token: &str) -> crate::app::agent_view::AgentView {
        let mut agent = super::test_fixtures::make_agent();
        let start = text
            .find(token)
            .unwrap_or_else(|| panic!("{token} in {text:?}"));
        let cursor = start + token.len();
        agent.prompt.set_text(text);
        agent.prompt.set_cursor(cursor);
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(
            agent.prompt.slash_open(),
            "precondition: slash dropdown open on {token} in {text:?}"
        );
        agent
    }

    /// Operator 2026-10-21: "sentences where you type things like this: /plan
    /// like if you type a skill in the prompt, that just throws a toast and
    /// blocks submitting the prompt. we should be able to override that
    /// behavior by submitting anyway. that does not mean to use the skill,
    /// it just means the skill is mentioned."
    /// Mention is not invoke. Enter submits the sentence as ordinary text.
    #[test]
    fn mid_text_plan_mention_enter_submits_as_ordinary_text_not_plan_mode() {
        const TYPED: &str = "sentences where you type things like this: /plan like if you type a skill in the prompt";
        let mut agent = agent_with_cursor_on_token(TYPED, "/plan");
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(ref text)) if text == TYPED
            ),
            "mention is not invoke: Enter must submit the sentence, not run /plan, got {outcome:?}; composer={:?}",
            agent.prompt.text()
        );
        assert!(
            !agent.prompt.slash_open(),
            "slash dropdown must not trap submit"
        );
        assert!(
            agent.toast.is_none(),
            "a /plan mention must not toast and block submit, got {:?}",
            agent.toast
        );
    }

    /// Leading `/plan` with no surrounding sentence still sends as the command.
    #[test]
    fn leading_plan_enter_still_sends_the_command() {
        let mut agent = agent_with_slash("/plan");
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(ref text)) if text == "/plan"
            ),
            "lone /plan must still invoke, got {outcome:?}; composer={:?}",
            agent.prompt.text()
        );
    }

    /// A skill slash in a sentence is a mention. Enter submits the prompt.
    #[test]
    fn mid_text_skill_mention_enter_submits_as_ordinary_text() {
        const TYPED: &str = "please /pr-workflow now";
        let mut agent = super::test_fixtures::make_agent();
        let models = agent.session.models.clone();
        agent.prompt.sync_acp_commands(
            &[
                acp::AvailableCommand::new("pr-workflow", "PR workflow skill").meta(
                    serde_json::json!({
                        "path": "/tmp/skills/pr-workflow/SKILL.md",
                        "scope": "local",
                    })
                    .as_object()
                    .cloned(),
                ),
            ],
            None,
            &models,
        );
        let start = TYPED.find("/pr-workflow").expect("/pr-workflow in typed");
        agent.prompt.set_text(TYPED);
        agent.prompt.set_cursor(start + "/pr-workflow".len());
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(
            agent.prompt.slash_open(),
            "precondition: slash dropdown open on the skill mention"
        );
        let outcome = agent.handle_prompt_key_for_test(&enter());
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::SendPrompt(ref text)) if text == TYPED
            ),
            "skill mention is not invoke: Enter must submit the sentence, got {outcome:?}; composer={:?}",
            agent.prompt.text()
        );
    }
}

#[cfg(test)]
mod delivered_super_enter_tests {
    use crate::app::app_view::InputOutcome;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn agent_with_draft() -> super::AgentView {
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.set_text("hello");
        agent.prompt.set_cursor(agent.prompt.text().len());
        agent
    }

    /// Delivered SUPER+Enter misses SendPrompt (bare Enter) and is_mod_enter;
    /// the composer inserts a newline instead of sending.
    #[test]
    fn delivered_super_enter_inserts_newline_and_does_not_send() {
        let mut agent = agent_with_draft();
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "SUPER+Enter must not send, got {outcome:?}"
        );
        assert_eq!(agent.prompt.text(), "hello\n");
    }

    /// Multiline swap is Shift/Alt only. SUPER+Enter must stay a newline, not send.
    #[test]
    fn delivered_super_enter_stays_newline_in_multiline_mode() {
        let mut agent = agent_with_draft();
        agent.multiline_mode = true;
        let outcome =
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SUPER));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "multiline SUPER+Enter must not send, got {outcome:?}"
        );
        assert_eq!(agent.prompt.text(), "hello\n");
    }
}

#[cfg(test)]
mod prompt_page_scroll_tests {
    use super::*;
    use crate::app::agent_view::AgentPane;
    use crate::views::suggestion_controller::{
        CompletionDropdownState, CompletionItemParsed, SuggestionSource,
    };
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    fn prompt_focused_agent() -> AgentView {
        let mut agent = super::test_fixtures::make_agent();
        agent.set_active_pane(AgentPane::Prompt, true);
        agent
    }

    #[test]
    fn modified_page_keys_do_not_page_conversation() {
        let registry = ActionRegistry::non_vscode_for_test();

        for modifiers in [
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
        ] {
            for code in [KeyCode::PageUp, KeyCode::PageDown] {
                let mut agent = prompt_focused_agent();
                let outcome =
                    agent.handle_input_with_prompt_paging(&key(code, modifiers), &registry);
                assert!(
                    !matches!(
                        outcome,
                        InputOutcome::Action(Action::PageUp | Action::PageDown)
                    ),
                    "{modifiers:?}+{code:?} must keep its existing behavior",
                );
            }
        }
    }

    #[test]
    fn active_prompt_dropdowns_own_page_keys() {
        let registry = ActionRegistry::non_vscode_for_test();
        let mut slash = prompt_focused_agent();
        slash.prompt.set_text("/");
        slash.prompt.refresh_slash(&slash.session.models);
        assert!(
            slash.prompt.slash_open(),
            "precondition: slash dropdown open"
        );
        assert!(
            slash.prompt.slash_snapshot().matches.len() > 1,
            "precondition: slash dropdown has multiple rows",
        );

        let outcome = slash.handle_input_with_prompt_paging(
            &key(KeyCode::PageDown, KeyModifiers::NONE),
            &registry,
        );
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(slash.prompt.slash_snapshot().selected > 0);
        let outcome = slash
            .handle_input_with_prompt_paging(&key(KeyCode::PageUp, KeyModifiers::NONE), &registry);
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(slash.prompt.slash_snapshot().selected, 0);

        let mut completion = prompt_focused_agent();
        completion.prompt.suggestions.dropdown = CompletionDropdownState {
            open: true,
            items: (0..8)
                .map(|i| CompletionItemParsed {
                    display: format!("item {i}"),
                    description: String::new(),
                    insert_text: format!("item {i}"),
                    source: SuggestionSource::History,
                    priority: 0,
                    ..Default::default()
                })
                .collect(),
            selected: 0,
            ..Default::default()
        };

        let outcome = completion.handle_input_with_prompt_paging(
            &key(KeyCode::PageDown, KeyModifiers::NONE),
            &registry,
        );
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(completion.prompt.suggestions.dropdown.selected > 0);
        let outcome = completion
            .handle_input_with_prompt_paging(&key(KeyCode::PageUp, KeyModifiers::NONE), &registry);
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(completion.prompt.suggestions.dropdown.selected, 0);
    }
}

#[cfg(test)]
mod combined_prompt_history_tests {
    use super::*;
    use crate::test_util::make_agent_view;

    fn texts(agent: &AgentView) -> Vec<String> {
        agent
            .combined_prompt_history()
            .into_iter()
            .map(|e| e.text)
            .collect()
    }

    /// Every kind of entry sorts against every other.
    #[test]
    fn every_kind_of_entry_sorts_against_every_other() {
        let mut agent = make_agent_view(None, "/tmp");
        agent.session.prompt_history = vec![
            "/session-info".into(),
            "! ls".into(),
            "/pwd".into(),
            "hello".into(),
        ];
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("hello"));

        assert_eq!(texts(&agent), ["/session-info", "! ls", "/pwd", "hello"]);
    }

    /// Rows keep their position when a text repeats.
    #[test]
    fn a_repeat_keeps_both_of_its_places() {
        let mut agent = make_agent_view(None, "/tmp");
        agent.session.prompt_history = vec!["/docs".into(), "fix the bug".into(), "/docs".into()];

        assert_eq!(texts(&agent), ["/docs", "fix the bug", "/docs"]);
    }

    #[test]
    fn skips_empty_trimmed_keys() {
        let mut agent = make_agent_view(None, "/tmp");
        agent.session.prompt_history = vec!["   ".into(), "ok".into(), "".into()];

        assert_eq!(texts(&agent), ["ok"]);
    }
}

#[cfg(test)]
mod history_browse_panel_tests {
    use super::*;
    use crate::app::app_view::InputOutcome;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn agent_with_history(prompts: &[&str]) -> AgentView {
        let mut agent = super::test_fixtures::make_agent();
        agent.session.prompt_history = prompts.iter().map(|s| (*s).to_string()).collect();
        agent
    }

    /// Spin-poll the panel's background matcher until `expect` results are visible (the daemon fills the snapshot asynchronously after open).
    fn poll_results(agent: &mut AgentView, expect: usize) {
        for _ in 0..500 {
            let _ = agent.prompt.history_search.poll();
            if agent.prompt.history_search.result_count() == expect {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("history daemon did not deliver {expect} results");
    }

    /// Open the browse panel (Up) and wait for the matcher.
    fn open_browse(agent: &mut AgentView, expect: usize) {
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        poll_results(agent, expect);
    }

    /// Up on an empty prompt opens the panel with the newest prompt selected AND already filled into the composer.
    #[test]
    fn up_opens_browse_panel_and_populates_newest() {
        let mut agent = agent_with_history(&["say cherry", "say apple"]);
        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(agent.prompt.history_search.is_active());
        assert!(agent.prompt.history_search.is_browse());
        assert_eq!(agent.prompt.text(), "say cherry");
    }

    /// While browsing, Up/Down move the selection and live-populate the composer; Up at the oldest stays put.
    /// composer; Up at the oldest stays put.
    #[test]
    fn selection_moves_live_populate_the_composer() {
        let mut agent = agent_with_history(&["say cherry", "say apple"]);
        open_browse(&mut agent, 2);

        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "say apple");
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "say apple", "no wrap at the oldest");

        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert_eq!(agent.prompt.text(), "say cherry");
        assert!(agent.prompt.history_search.is_active());
    }

    /// Down at the newest entry (the position the panel opens on) closes the panel and restores the empty composer.
    #[test]
    fn down_immediately_after_open_closes_the_panel() {
        let mut agent = agent_with_history(&["say cherry", "say apple"]);
        open_browse(&mut agent, 2);

        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Normal);
    }

    #[test]
    fn down_never_opens_the_panel() {
        let mut agent = agent_with_history(&["say cherry"]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
    }

    /// Typing while browsing detaches: the panel closes and the key lands in the populated text as a normal edit.
    #[test]
    fn typing_detaches_and_edits_the_populated_text() {
        let mut agent = agent_with_history(&["say cherry"]);
        open_browse(&mut agent, 1);

        agent.handle_prompt_key_for_test(&key(KeyCode::Char('!')));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "say cherry!");
    }

    /// `! cmd` entries populate into bash mode (prefix stripped); the composer returns to Normal on other entries and on close.
    #[test]
    fn bash_entries_populate_bash_mode_and_back() {
        let mut agent = agent_with_history(&["! ls -la", "say apple"]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "ls -la");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Bash);
        poll_results(&mut agent, 2);

        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "say apple");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Normal);

        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert_eq!(agent.prompt.text(), "ls -la");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Bash);

        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "", "past newest → empty composer");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Normal);
    }

    /// Esc while browsing restores the pre-open (empty, Normal) composer, even off a bash entry that flipped the input mode.
    #[test]
    fn esc_restores_empty_normal_composer() {
        let mut agent = agent_with_history(&["! ls -la"]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Bash);

        agent.handle_prompt_key_for_test(&key(KeyCode::Esc));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
        assert_eq!(agent.prompt_input_mode, PromptInputMode::Normal);
    }

    /// Ctrl+R opens the session picker; the history panel stays reachable only through /history.
    #[test]
    fn ctrl_r_opens_the_picker_and_not_history() {
        let mut agent = agent_with_history(&["say cherry"]);

        let outcome = agent
            .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));

        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::FetchSessionList)
        ));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
    }

    /// With a redo waiting after Ctrl+Z, Ctrl+R still opens the session picker; the composer redoes on Ctrl+Shift+Z or Alt+Z.
    #[test]
    fn ctrl_r_opens_the_picker_even_with_a_redo_stack() {
        let mut agent = agent_with_history(&[]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Char('d')));
        agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));

        let outcome = agent
            .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));

        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::FetchSessionList)
        ));
        assert_eq!(agent.prompt.text(), "", "redo must not run");
    }

    #[test]
    fn up_with_a_draft_does_not_open() {
        let mut agent = agent_with_history(&["say cherry"]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Char('d')));
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "d");
    }

    #[test]
    fn bash_mode_up_does_not_open() {
        let mut agent = agent_with_history(&["say cherry"]);
        agent.prompt_input_mode = PromptInputMode::Bash;
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
    }

    /// Up with no history consumes the key without opening an empty panel.
    #[test]
    fn up_with_empty_history_is_a_quiet_no_op() {
        let mut agent = agent_with_history(&[]);
        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(!agent.prompt.history_search.is_active());
        assert_eq!(agent.prompt.text(), "");
    }

    /// Regression: ACCEPTING (Enter) an entry ending on an `@path` token must not re-arm the file-completion dropdown after the panel closes.
    /// Same suppression the populate path applies.
    #[test]
    fn accepted_at_token_does_not_rearm_file_dropdown() {
        let mut agent = agent_with_history(&["run a subagent for @crates/codegen"]);
        open_browse(&mut agent, 1);
        agent.handle_prompt_key_for_test(&key(KeyCode::Enter));
        assert!(!agent.prompt.history_search.is_active(), "accept closes");
        assert_eq!(agent.prompt.text(), "run a subagent for @crates/codegen");
        assert!(
            !agent.prompt.file_search_visible(),
            "accept must not leave the @-completion dropdown armed"
        );
    }

    /// Regression: a populated entry ending on an `@path` token must not hand the arrows to the file-search dropdown.
    /// The panel is modal (its intercept runs first) and populate drops the `@` context, so Up/Down keep browsing and Down still closes.
    #[test]
    fn populated_at_token_does_not_steal_arrows() {
        let mut agent = agent_with_history(&["run a subagent for @crates/codegen", "older"]);
        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "run a subagent for @crates/codegen");
        assert!(
            !agent.prompt.file_search_visible(),
            "populate must not leave the @-completion dropdown armed"
        );
        poll_results(&mut agent, 2);

        agent.handle_prompt_key_for_test(&key(KeyCode::Up));
        assert_eq!(agent.prompt.text(), "older", "Up must keep browsing");
        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert_eq!(agent.prompt.text(), "run a subagent for @crates/codegen");
        agent.handle_prompt_key_for_test(&key(KeyCode::Down));
        assert!(
            !agent.prompt.history_search.is_active(),
            "Down at the newest must still close the panel"
        );
        assert_eq!(agent.prompt.text(), "");
    }
}

#[cfg(test)]
mod rewind_grace_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Pure deadline behavior with an injected `now`: suppressed strictly before the deadline, expired (and retired) at it.
    #[test]
    fn suppress_rewind_arm_holds_until_deadline_then_retires() {
        let mut agent = super::test_fixtures::make_agent();
        let t0 = Instant::now();
        assert!(!agent.rewind_arm_suppressed(t0), "no cancel yet — no grace");

        agent.suppress_rewind_arm(t0);
        assert!(agent.rewind_arm_suppressed(t0));
        assert!(agent.rewind_arm_suppressed(
            t0 + AgentView::ESC_CANCEL_REWIND_GRACE - Duration::from_millis(1)
        ));

        assert!(
            !agent.rewind_arm_suppressed(t0 + AgentView::ESC_CANCEL_REWIND_GRACE),
            "the deadline itself is expiry"
        );
        assert!(
            agent.rewind_suppress_deadline.is_none(),
            "the expired deadline is cleared on the consult"
        );
    }

    /// A later Esc-fired cancel (e.g. a cancel-retry mash) pushes the deadline out; the grace is measured from the LAST cancel press.
    #[test]
    fn suppress_rewind_arm_refreshes_on_later_cancel() {
        let mut agent = super::test_fixtures::make_agent();
        let t0 = Instant::now();
        agent.suppress_rewind_arm(t0);
        let t1 = t0 + Duration::from_millis(500);
        agent.suppress_rewind_arm(t1);
        assert!(agent.rewind_arm_suppressed(t0 + AgentView::ESC_CANCEL_REWIND_GRACE));
        assert!(!agent.rewind_arm_suppressed(t1 + AgentView::ESC_CANCEL_REWIND_GRACE));
    }

    /// The grace must outlast one full idle double-press window; see the constant's doc for why.
    #[test]
    fn esc_cancel_rewind_grace_outlives_double_press_ttl() {
        assert!(
            AgentView::ESC_CANCEL_REWIND_GRACE
                > crate::app::app_view::PendingAction::ESC_DOUBLE_PRESS_TTL
        );
    }
}

#[cfg(test)]
mod prompt_suggestion_key_tests {
    use super::*;
    use crate::app::app_view::InputOutcome;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Idle agent with the gate open and a loaded suggestion: the state right after a turn ends with `x.ai/suggestPrompt` resolved.
    /// Pins the settings cache so `resolve_enabled()` never reads the dev machine's config.toml (thread-local, so per-test).
    fn suggestion_agent(text: &str) -> AgentView {
        crate::appearance::cache::set_prompt_suggestions(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.prompt_suggestion.set_suggestion_for_test(text);
        agent.refresh_prompt_suggestion_gate();
        agent
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn tab_accepts_suggestion_into_prompt() {
        let mut agent = suggestion_agent("run the tests");
        assert!(agent.prompt.prompt_suggestion_visible());

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "run the tests");
        assert!(!agent.prompt.prompt_suggestion_visible());
    }

    #[test]
    fn tab_accepts_remainder_after_matching_prefix_typed() {
        let mut agent = suggestion_agent("run the tests");
        agent.prompt.textarea.insert_str("run ");
        assert_eq!(agent.prompt.prompt_suggestion_ghost(), Some("the tests"));

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "run the tests");
    }

    #[test]
    fn tab_falls_through_to_focus_scrollback_without_suggestion() {
        crate::appearance::cache::set_prompt_suggestions(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.refresh_prompt_suggestion_gate();

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::FocusScrollback)),
            "Tab keeps its focus-cycling behavior when no ghost is visible: {outcome:?}"
        );
    }

    /// Tab drops the highlight even though the registry consumes the chord.
    #[test]
    fn tab_with_selection_clears_highlight_and_focuses_scrollback() {
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.textarea.insert_str("alpha beta");
        agent.prompt.textarea.set_selection(0, 5);

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::FocusScrollback)
        ));
        assert_eq!(agent.prompt.textarea.selection_range(), None);
    }

    /// Shift+Tab (CycleMode) drops the highlight on the same press too.
    #[test]
    fn shift_tab_with_selection_clears_highlight_and_cycles_mode() {
        let mut agent = super::test_fixtures::make_agent();
        agent.prompt.textarea.insert_str("alpha beta");
        agent.prompt.textarea.set_selection(0, 5);

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::BackTab));
        assert!(!matches!(outcome, InputOutcome::Unchanged));
        assert_eq!(agent.prompt.textarea.selection_range(), None);
    }

    #[test]
    fn right_arrow_accepts_suggestion() {
        // Right at end-of-text is otherwise a no-op, so it doubles as accept whenever the ghost is visible, in any mode
        let mut agent = suggestion_agent("commit this");
        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Right));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "commit this");
        assert!(!agent.prompt.prompt_suggestion_visible());
    }

    #[test]
    fn right_arrow_accepts_remainder_after_matching_prefix() {
        let mut agent = suggestion_agent("run the tests");
        agent.prompt.textarea.insert_str("run ");
        assert_eq!(agent.prompt.prompt_suggestion_ghost(), Some("the tests"));

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Right));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "run the tests");
    }

    #[test]
    fn right_arrow_mid_text_stays_cursor_movement() {
        // Cursor away from end-of-text hides the ghost, so Right falls through to the widget as plain cursor movement
        let mut agent = suggestion_agent("run the tests");
        agent.prompt.textarea.insert_str("run ");
        agent.prompt.textarea.set_cursor(1);
        assert_eq!(agent.prompt.prompt_suggestion_ghost(), None);

        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Right));
        assert_eq!(agent.prompt.text(), "run ", "no acceptance mid-text");
        assert_eq!(agent.prompt.cursor(), 2, "Right moved the cursor");
        assert!(agent.prompt.prompt_suggestion.has_suggestion());
    }

    #[test]
    fn left_arrow_never_accepts() {
        let mut agent = suggestion_agent("commit this");
        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Left));
        assert_eq!(agent.prompt.text(), "", "Left must not accept");
        assert!(agent.prompt.prompt_suggestion.has_suggestion());
    }

    #[test]
    fn esc_dismisses_suggestion_on_empty_prompt() {
        let mut agent = suggestion_agent("run the tests");

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Esc));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(!agent.prompt.prompt_suggestion_visible());
        assert!(!agent.prompt.prompt_suggestion.has_suggestion());
    }

    #[test]
    fn running_turn_gates_ghost_off() {
        let mut agent = suggestion_agent("run the tests");
        agent.session.start_turn(&mut agent.scrollback);
        agent.refresh_prompt_suggestion_gate();
        assert!(!agent.prompt.prompt_suggestion_visible());

        // Tab while running falls through instead of accepting.
        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(
            !matches!(outcome, InputOutcome::Changed if agent.prompt.text() == "run the tests")
        );
        assert_eq!(agent.prompt.text(), "");
    }

    #[test]
    fn bash_mode_gates_ghost_off() {
        let mut agent = suggestion_agent("run the tests");
        agent.prompt_input_mode = PromptInputMode::Bash;
        agent.refresh_prompt_suggestion_gate();
        assert!(!agent.prompt.prompt_suggestion_visible());
    }

    #[test]
    fn typing_matching_prefix_shrinks_ghost() {
        let mut agent = suggestion_agent("run the tests");
        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Char('r')));
        assert_eq!(agent.prompt.text(), "r");
        assert_eq!(agent.prompt.prompt_suggestion_ghost(), Some("un the tests"));

        // Divergent char hides it; suggestion stays loaded for backspace.
        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Char('x')));
        assert_eq!(agent.prompt.prompt_suggestion_ghost(), None);
        assert!(agent.prompt.prompt_suggestion.has_suggestion());
    }

    /// A suggestion that loads behind a divergent draft logs no `shown` impression at load.
    /// Once the draft is cleared the ghost becomes visible and the next key event latches `shown` *before* its Tab intercept logs `accepted`.
    /// The funnel can't record an accept without an impression.
    #[test]
    fn shown_latches_at_first_visibility_after_divergent_draft_clears() {
        crate::appearance::cache::set_prompt_suggestions(true);
        let mut agent = super::test_fixtures::make_agent();
        // Divergent draft typed while the suggestion fetch was in flight.
        agent.prompt.textarea.insert_str("x");
        // The load path: install + gate refresh + latch-if-visible.
        let generation = agent.prompt.prompt_suggestion.begin_fetch();
        assert!(
            agent
                .prompt
                .prompt_suggestion
                .on_loaded(Some("run the tests".to_owned()), generation)
        );
        agent.refresh_prompt_suggestion_gate();
        agent.log_prompt_suggestion_shown_if_visible();
        assert!(!agent.prompt.prompt_suggestion_visible());
        assert!(
            !agent.prompt.prompt_suggestion.shown_logged(),
            "a ghost hidden by a divergent draft is not an impression"
        );

        // Backspace empties the draft
        // The intercept ran before the edit (ghost still hidden then), so this event doesn't latch either
        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Backspace));
        assert_eq!(agent.prompt.text(), "");
        assert!(agent.prompt.prompt_suggestion_visible());
        assert!(!agent.prompt.prompt_suggestion.shown_logged());

        // The next key event sees the visible ghost and latches `shown` first; the same event's Tab intercept then accepts
        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(agent.prompt.prompt_suggestion.shown_logged());
        assert_eq!(agent.prompt.text(), "run the tests");
    }

    /// Esc-dismiss on a late-visible ghost also latches `shown` first (same key event), so `dismissed` never outruns `shown` either.
    #[test]
    fn shown_latches_before_dismiss_on_same_key_event() {
        let mut agent = suggestion_agent("run the tests");
        assert!(!agent.prompt.prompt_suggestion.shown_logged());

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Esc));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert!(
            agent.prompt.prompt_suggestion.shown_logged(),
            "the key event latches the impression before dismissing"
        );
        assert!(!agent.prompt.prompt_suggestion.has_suggestion());
    }

    /// Typing a few characters that prefix a stored draft shows the ghost.
    /// Tab accepts the stored remainder. A novel prefix hides it.
    #[test]
    #[serial_test::serial(TOKEN_ECONOMY_LIVE)]
    fn typing_stored_draft_prefix_shows_ghost_tab_accepts_novel_hides() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let db = tmp.path().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).expect("open isolated grok_oss.db");
        store
            .insert_prompt_task_draft("finish the schema slice")
            .unwrap();
        xai_grok_shell::token_economy::set_token_economy_live(
            xai_grok_shell::token_economy::TokenEconomyConfig {
                grok_oss_database_path: Some(db),
                ..xai_grok_shell::token_economy::TokenEconomyConfig::default()
            },
        );
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                xai_grok_shell::token_economy::reset_token_economy_live_to_defaults();
            }
        }
        let _guard = Guard;

        crate::appearance::cache::set_prompt_suggestions(true);
        let mut agent = super::test_fixtures::make_agent();
        agent.refresh_prompt_suggestion_gate();

        for ch in ['f', 'i'] {
            let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Char(ch)));
        }
        assert_eq!(agent.prompt.text(), "fi");
        assert!(
            !agent.prompt.prompt_suggestion_visible(),
            "two characters is not yet a few"
        );

        let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Char('n')));
        assert_eq!(agent.prompt.text(), "fin");
        assert_eq!(
            agent.prompt.prompt_suggestion_ghost(),
            Some("ish the schema slice")
        );

        let outcome = agent.handle_prompt_key_for_test(&key(KeyCode::Tab));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(agent.prompt.text(), "finish the schema slice");
        assert!(!agent.prompt.prompt_suggestion_visible());

        agent.prompt.set_text("");
        for ch in ['x', 'y', 'z'] {
            let _ = agent.handle_prompt_key_for_test(&key(KeyCode::Char(ch)));
        }
        assert_eq!(agent.prompt.text(), "xyz");
        assert!(
            !agent.prompt.prompt_suggestion_visible(),
            "a novel prompt hides the stored suggestion"
        );
    }
}

#[cfg(test)]
mod apple_terminal_ctrl_o_upgrade_cta_tests {
    use super::*;
    use crate::app::agent::AgentState;
    use crate::app::app_view::InputOutcome;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use xai_grok_telemetry::events::AnnouncementCtaSurface;

    fn ctrl_o() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)
    }

    #[test]
    fn apple_terminal_idle_ctrl_o_opens_pinned_upgrade_cta() {
        let mut agent = super::test_fixtures::make_agent();
        agent.pinned_upgrade_cta_live = true;
        let registry = ActionRegistry::apple_terminal_for_test();

        let outcome = agent.handle_prompt_key_with_registry_for_test(&ctrl_o(), &registry);
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::AnnouncementsOpenCta(
                    AnnouncementCtaSurface::Keyboard
                ))
            ),
            "idle Apple-Terminal Ctrl+O must open pinned CTA, got {outcome:?}"
        );
    }

    #[test]
    fn apple_terminal_idle_ctrl_o_without_promo_toggles_yolo() {
        let mut agent = super::test_fixtures::make_agent();
        agent.pinned_upgrade_cta_live = false;
        let was_yolo = agent.session.is_yolo();
        let registry = ActionRegistry::apple_terminal_for_test();

        let outcome = agent.handle_prompt_key_with_registry_for_test(&ctrl_o(), &registry);
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::SetYoloMode(m)) if m != was_yolo
            ),
            "idle Apple-Terminal Ctrl+O without promo must toggle YOLO, got {outcome:?}"
        );
    }

    #[test]
    fn apple_terminal_running_ctrl_o_still_interjects() {
        let mut agent = super::test_fixtures::make_agent();
        agent.session.state = AgentState::TurnRunning;
        agent.prompt.set_text("steer mid-turn");
        agent.pinned_upgrade_cta_live = true;
        let registry = ActionRegistry::apple_terminal_for_test();

        let outcome = agent.handle_prompt_key_with_registry_for_test(&ctrl_o(), &registry);
        assert!(
            matches!(
                outcome,
                InputOutcome::Action(Action::Interject { ref text, .. })
                    if text == "steer mid-turn"
            ),
            "running + payload: interject must win over CTA, got {outcome:?}"
        );
    }

    #[test]
    fn non_apple_ctrl_enter_idle_stays_noop() {
        let mut agent = super::test_fixtures::make_agent();
        agent.pinned_upgrade_cta_live = true;
        let registry = ActionRegistry::non_vscode_for_test();
        let ctrl_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);

        let outcome = agent.handle_prompt_key_with_registry_for_test(&ctrl_enter, &registry);
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "idle Ctrl+Enter must stay a silent interject no-op, got {outcome:?}"
        );
    }
}

#[cfg(test)]
mod queue_recall_tests {
    use super::*;
    use crate::app::agent_view::test_fixtures::make_running_agent;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn up(agent: &mut AgentView) -> InputOutcome {
        agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
    }

    /// Focus lands on the bottom row, not the top one send-now takes.
    #[test]
    fn up_focuses_the_queue_on_its_bottom_row() {
        let mut agent = make_running_agent();
        agent.active_pane = AgentPane::Prompt;
        agent.queue.overlay.focused = false;

        up(&mut agent);

        assert_eq!(agent.active_pane, AgentPane::Queue);
        assert!(agent.queue.overlay.focused);
        let bottom = *agent.queue.entry_ids().last().unwrap();
        assert_eq!(agent.queue.selected_id(), Some(bottom));
    }

    #[test]
    fn up_leaves_the_composer_and_history_untouched() {
        let mut agent = make_running_agent();
        agent.active_pane = AgentPane::Prompt;
        agent.queue.overlay.focused = false;
        agent.session.prompt_history = vec!["an older prompt".into()];

        up(&mut agent);

        assert!(agent.prompt.text().is_empty());
        assert!(!matches!(
            agent.prompt_mode,
            PromptMode::EditingQueued { .. }
        ));
        assert!(!agent.prompt.history_search.is_browse());
    }

    /// Up stays cursor motion while the composer holds text.
    #[test]
    fn up_with_a_non_empty_composer_leaves_the_queue_alone() {
        let mut agent = make_running_agent();
        agent.active_pane = AgentPane::Prompt;
        agent.queue.overlay.focused = false;
        agent.prompt.set_text("half a thought");

        up(&mut agent);

        assert_eq!(agent.active_pane, AgentPane::Prompt);
        assert_eq!(agent.prompt.text(), "half a thought");
    }

    #[test]
    fn up_falls_back_to_history_with_an_empty_queue() {
        let mut agent = make_running_agent();
        agent.active_pane = AgentPane::Prompt;
        agent.queue.overlay.focused = false;
        agent.session.pending_prompts.clear();
        agent.shared_queue.clear();
        agent.sync_queue_pane();
        agent.session.prompt_history = vec!["an older prompt".into()];

        up(&mut agent);

        assert_eq!(agent.active_pane, AgentPane::Prompt);
        assert_eq!(agent.prompt.text(), "an older prompt");
    }
}

#[cfg(test)]
mod shared_prompt_key_tests {
    use super::test_fixtures;
    use crate::actions::ActionRegistry;
    use crate::views::file_search::line_viewer::{LineViewerKind, LineViewerState};
    use crate::views::plan_approval_view::PlanApprovalFocus;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    /// Same seed on every surface. The caret sits in the middle line so Up,
    /// Down, Left, and Right each move, and Ctrl-Backspace has a word to delete.
    const SEED: &str = "alpha beta\nsecond line\nthird";

    fn caret() -> usize {
        SEED.find("second").expect("second") + 3
    }

    fn key_event(name: &str) -> KeyEvent {
        match name {
            "Shift-Enter" => KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
            "Up" => KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            "Down" => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            "Left" => KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            "Right" => KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            "Ctrl-Backspace" => KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL),
            "Ctrl-A" => KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            "Ctrl-E" => KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
            other => panic!("unknown prompt key {other}"),
        }
    }

    /// Start of the seeded middle line. Ctrl-A must land here.
    fn current_line_start() -> usize {
        let cursor = caret();
        SEED[..cursor]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0)
    }

    /// End of the seeded middle line, on the newline. Ctrl-E must land here.
    fn current_line_end() -> usize {
        let cursor = caret();
        SEED[cursor..]
            .find('\n')
            .map(|index| cursor + index)
            .unwrap_or(SEED.len())
    }

    /// `handle_prompt_key` clears this at entry. A second match that only
    /// calls `prompt.handle_key` leaves it set.
    fn arm_composer_toast(agent: &mut super::AgentView) {
        agent.toast = Some(("main-composer-key".to_string(), 1));
    }

    fn composer(agent: &super::AgentView) -> (String, usize) {
        (agent.prompt.text().to_string(), agent.prompt.cursor())
    }

    fn seed(agent: &mut super::AgentView) {
        agent.multiline_mode = true;
        agent.active_pane = super::AgentPane::Prompt;
        agent.prompt.set_text(SEED);
        agent.prompt.set_cursor(caret());
    }

    /// Plan side panel open. Preview focus is the default, so Shift-Enter,
    /// the arrows, and Ctrl-Backspace do not reach `handle_prompt_key`.
    fn plan_approval_screen() -> super::AgentView {
        let mut agent = test_fixtures::make_agent();
        seed(&mut agent);
        agent.plan_mode_active = true;
        agent.plan_approval_view = Some(test_fixtures::make_plan_approval_view_state());
        let Some(mut viewer) =
            LineViewerState::open_markdown_content("plan.md", "# Plan\n\nStep\n".to_owned(), None)
        else {
            panic!("plan side panel must open");
        };
        viewer.kind = LineViewerKind::PlanPreview;
        agent.line_viewer = Some(viewer);
        agent
    }

    fn ask_prompt() -> super::AgentView {
        let mut agent = test_fixtures::make_agent();
        seed(&mut agent);
        agent.plan_mode_active = false;
        agent.session_mode_pending = None;
        agent.session_mode = xai_grok_tools::types::SessionMode::Ask;
        agent
    }

    /// Comment composer on the plan screen. Session multiline is on, so
    /// Shift-Enter can submit here instead of inserting a newline.
    fn comment_prompt() -> super::AgentView {
        let mut agent = plan_approval_screen();
        let Some(pav) = agent.plan_approval_view.as_mut() else {
            panic!("comment needs the plan-approval screen");
        };
        pav.focus = PlanApprovalFocus::Commenting;
        pav.commenting_range = Some(0..1);
        agent
    }

    /// Plan mode with no plan pane. This is not the plan-approval prompt:
    /// that screen keeps the line viewer open on Preview.
    fn plan_mode_prompt() -> super::AgentView {
        let mut agent = test_fixtures::make_agent();
        seed(&mut agent);
        agent.plan_mode_active = true;
        agent.session_mode_pending = None;
        agent.session_mode = xai_grok_tools::types::SessionMode::Plan;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent
    }

    fn oracle(key: &KeyEvent) -> (String, usize) {
        let mut agent = test_fixtures::make_agent();
        seed(&mut agent);
        arm_composer_toast(&mut agent);
        let _ = agent.handle_prompt_key_for_test(key);
        assert!(
            agent.toast.is_none(),
            "main composer handle_prompt_key clears the toast"
        );
        composer(&agent)
    }

    fn press_screen(agent: &mut super::AgentView, key: &KeyEvent) -> (String, usize) {
        arm_composer_toast(agent);
        let registry = ActionRegistry::non_vscode_for_test();
        let _ = agent.handle_input(&Event::Key(*key), &registry);
        composer(agent)
    }

    /// Shift-Enter, Up, Down, Left, Right, Ctrl-Backspace, Ctrl-A, and
    /// Ctrl-E on the plan-mode prompt, the plan-approval prompt, Ask, and
    /// comment must match the main composer (`AgentView::handle_prompt_key`).
    /// A dropped key is a failure. Ctrl-A moves to the start of the current
    /// line. Ctrl-E moves to the end of that line. The text stays. A surface
    /// that skips `handle_prompt_key`, including one that only calls
    /// `prompt.handle_key`, leaves the toast set.
    #[test]
    fn every_prompt_handles_shift_enter_arrows_and_ctrl_backspace_like_the_main_composer() {
        crate::appearance::cache::set_composer_multiline(true);
        let names = [
            "Shift-Enter",
            "Up",
            "Down",
            "Left",
            "Right",
            "Ctrl-Backspace",
            "Ctrl-A",
            "Ctrl-E",
        ];
        let seed_snap = (SEED.to_string(), caret());
        let mut misses = Vec::new();
        for name in names {
            let key = key_event(name);
            let expected = oracle(&key);
            assert_ne!(
                expected, seed_snap,
                "main composer handle_prompt_key must change the prompt for {name}"
            );
            if name == "Ctrl-A" {
                assert_eq!(
                    expected,
                    (SEED.to_string(), current_line_start()),
                    "Ctrl-A on the main composer moves to the start of the current line and keeps the text"
                );
            }
            if name == "Ctrl-E" {
                assert_eq!(
                    expected,
                    (SEED.to_string(), current_line_end()),
                    "Ctrl-E on the main composer moves to the end of the current line and keeps the text"
                );
            }
            let surfaces: [(&str, super::AgentView); 4] = [
                ("plan-mode prompt", plan_mode_prompt()),
                ("plan-approval prompt", plan_approval_screen()),
                ("Ask", ask_prompt()),
                ("comment", comment_prompt()),
            ];
            for (surface, mut agent) in surfaces {
                let got = press_screen(&mut agent, &key);
                if got != expected {
                    misses.push(format!(
                        "{surface} dropped or diverged on {name}: composer {got:?}, main composer {expected:?}"
                    ));
                }
                if agent.toast.is_some() {
                    misses.push(format!(
                        "{surface} kept the toast on {name}; the key did not reach AgentView::handle_prompt_key"
                    ));
                }
            }
        }
        assert!(
            misses.is_empty(),
            "prompt keys must match AgentView::handle_prompt_key:\n{}",
            misses.join("\n")
        );
    }

    /// Ctrl-Left and Ctrl-Right move by a word on the main composer, the
    /// plan-approval prompt, Ask, and comment. Plain Left and Right still
    /// move one cell. The caret starts inside a word on a multi-word line.
    /// `plan_prompt_key_reaches_main_composer` forwards Ctrl-Left and
    /// Ctrl-Right so the plan-approval prompt uses that same word motion.
    #[test]
    fn ctrl_left_and_ctrl_right_move_by_word_on_every_prompt() {
        crate::appearance::cache::set_composer_multiline(true);
        let word_start = SEED.find("second").expect("second");
        let word_end = word_start + "second".len();
        let origin = caret();
        assert!(
            origin > word_start + 1 && origin + 1 < word_end,
            "caret must sit inside the word, not on an edge"
        );
        let cases = [
            (
                "Left",
                KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
                origin - 1,
            ),
            (
                "Right",
                KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
                origin + 1,
            ),
            (
                "Ctrl-Left",
                KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL),
                word_start,
            ),
            (
                "Ctrl-Right",
                KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL),
                word_end,
            ),
        ];
        let mut misses = Vec::new();
        for (name, key, want_cursor) in cases {
            let mut main = test_fixtures::make_agent();
            seed(&mut main);
            let _ = main.handle_prompt_key_for_test(&key);
            let (text, cursor) = composer(&main);
            if text != SEED || cursor != want_cursor {
                misses.push(format!(
                    "main composer {name}: text {text:?} cursor {cursor}, want cursor {want_cursor}"
                ));
            }
            let surfaces: [(&str, super::AgentView); 3] = [
                ("plan approval", plan_approval_screen()),
                ("Ask", ask_prompt()),
                ("comment", comment_prompt()),
            ];
            for (surface, mut agent) in surfaces {
                let (text, cursor) = press_screen(&mut agent, &key);
                if text != SEED || cursor != want_cursor {
                    misses.push(format!(
                        "{surface} {name}: text {text:?} cursor {cursor}, want cursor {want_cursor}"
                    ));
                }
            }
        }
        assert!(
            misses.is_empty(),
            "Ctrl-Left and Ctrl-Right must move by a word, and plain Left and Right must move one cell:\n{}",
            misses.join("\n")
        );
    }

    fn empty_main_prompt() -> super::AgentView {
        let mut agent = test_fixtures::make_agent();
        agent.plan_mode_active = false;
        agent.line_viewer = None;
        agent.plan_approval_view = None;
        agent.active_pane = super::AgentPane::Prompt;
        agent
    }

    /// Plan mode with the plan pane open. Preview focus is where a copy
    /// shortcut can take Y before the planning prompt inserts it.
    fn empty_planning_prompt() -> super::AgentView {
        let mut agent = test_fixtures::make_agent();
        agent.plan_mode_active = true;
        agent.active_pane = super::AgentPane::Prompt;
        agent.plan_approval_view = Some(test_fixtures::make_plan_approval_view_state());
        let Some(mut viewer) =
            LineViewerState::open_markdown_content("plan.md", "# Plan\n\nStep\n".to_owned(), None)
        else {
            panic!("the planning prompt must open the plan pane");
        };
        viewer.kind = LineViewerKind::PlanPreview;
        agent.line_viewer = Some(viewer);
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.focus == PlanApprovalFocus::Preview),
            "the planning prompt starts on the plan pane"
        );
        assert!(
            agent.prompt.text().is_empty(),
            "the planning prompt starts empty so Y is an insert"
        );
        agent
    }

    fn press_char(agent: &mut super::AgentView, key: KeyEvent) {
        let registry = ActionRegistry::non_vscode_for_test();
        let _ = agent.handle_input(&Event::Key(key), &registry);
    }

    fn assert_straight_lower_left_after_y(agent: &mut super::AgentView, surface: &str) {
        let _theme = crate::theme::cache::pin_theme();
        let area = ratatui::layout::Rect::new(0, 0, 100, 40);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let mut scratch = crate::scrollback::render::ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            crate::app::agent_view::AppRenderParams::default(),
        );
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "{surface}: the prompt input is open after Y; got {prompt:?}"
        );
        let rounded = ["\u{256d}", "\u{256e}", "\u{2570}", "\u{256f}"];
        let mut painted_rounded = Vec::new();
        for y in prompt.y..prompt.y.saturating_add(prompt.height) {
            for x in prompt.x..prompt.x.saturating_add(prompt.width) {
                if let Some(cell) = buf.cell((x, y))
                    && rounded.contains(&cell.symbol())
                {
                    painted_rounded.push(cell.symbol().to_string());
                }
            }
        }
        assert!(
            painted_rounded.is_empty(),
            "{surface}: after Y, the prompt input keeps a straight lower-left corner └. \
             This draw paints rounded corners {painted_rounded:?}"
        );
        let bottom = prompt.y.saturating_add(prompt.height).saturating_sub(1);
        let lower_left = buf
            .cell((prompt.x, bottom))
            .map(|cell| cell.symbol().to_string())
            .unwrap_or_default();
        assert_eq!(
            lower_left, "\u{2514}",
            "{surface}: after Y, the prompt's lower-left cell is └"
        );
        let next = buf
            .cell((prompt.x.saturating_add(1), bottom))
            .map(|cell| cell.symbol().to_string())
            .unwrap_or_default();
        assert_eq!(
            next, "\u{2500}",
            "{surface}: after Y, the lower border row stays intact, got {next:?}"
        );
    }

    /// The character Y and Shift+Y both insert Y in the main prompt and in
    /// the planning prompt. The key is not swallowed by a shortcut. After Y,
    /// the lower-left prompt corner stays └.
    #[test]
    fn character_y_and_shift_y_insert_y_in_the_main_prompt_and_the_planning_prompt() {
        let keys = [
            ("Y", KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE)),
            (
                "Shift+Y",
                KeyEvent::new(KeyCode::Char('y'), KeyModifiers::SHIFT),
            ),
            (
                "Shift+Y uppercase",
                KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT),
            ),
        ];
        let mut misses = Vec::new();
        for (name, key) in keys {
            let mut main = empty_main_prompt();
            press_char(&mut main, key);
            if main.prompt.text() != "Y" {
                misses.push(format!(
                    "main prompt {name} must insert Y, got {:?}",
                    main.prompt.text()
                ));
            } else {
                assert_straight_lower_left_after_y(&mut main, &format!("main prompt {name}"));
            }
            let mut planning = empty_planning_prompt();
            press_char(&mut planning, key);
            if planning.prompt.text() != "Y" {
                misses.push(format!(
                    "planning prompt {name} must insert Y and must not swallow the key, got {:?}",
                    planning.prompt.text()
                ));
            } else {
                assert_straight_lower_left_after_y(
                    &mut planning,
                    &format!("planning prompt {name}"),
                );
            }
        }
        assert!(
            misses.is_empty(),
            "Y and Shift+Y insert Y in the main prompt and in the planning prompt:\n{}",
            misses.join("\n")
        );
    }
}
