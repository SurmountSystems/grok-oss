//! Grok OSS / Surmount fork (ours). Named tests in this file are
//! **contracts**, not optional chrome. Do not delete or weaken them on
//! recon / onto / import. This diverges from upstream xAI because FORK.md
//! lost-prompt extra and the catalog Clickable Approve table pin that click
//! Approve must not drop the Human-box prompt.
//!
//! Clickable Approve on an isolated present must not lose a Human-box
//! prompt. Unit tests that only call `AgentView::approve_plan` or
//! `handle_plan_feedback_key` do not cover that path: the operator
//! clicks the footer Approve hit rect, `AppView::handle_input` routes
//! the mouse, and `dispatch` paints Interject. Letter `a` / `A` types;
//! it is not Approve.
//!
//! Hunter's razor: an older unit test may require Approve to clear the
//! composer after consume. That wipe is not this contract. If the box
//! is empty after click, scrollback / Interject must still carry the
//! typed string. Leftover composer text without an implement payload is
//! also a miss (typed after an empty present, stash does not match).
//!
//! Catalog: `FORK.md` Land checklist and
//! `doc/dev/upstream-regression-filters.md` name these functions.

use super::*;
use crate::app::actions::{Action, Effect};
use crate::app::app_view::InputOutcome;
use crate::scrollback::block::RenderBlock;
use crate::views::plan_approval_view::{
    PLAN_APPROVED_IMPLEMENT_MESSAGE, PLAN_APPROVED_REVIEW_COMMENTS_LEAD, PlanApprovalFocus,
    PlanPromptIntent,
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

const HUMAN_BOX_PROMPT: &str = "keep this review comment after click approve";
const APPROVE_HIT: Rect = Rect {
    x: 10,
    y: 20,
    width: 8,
    height: 1,
};
const COMMENT_HIT: Rect = Rect {
    x: 30,
    y: 20,
    width: 8,
    height: 1,
};
const MODAL_AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 80,
    height: 24,
};

struct AfterClickApprove {
    interject_text: Option<String>,
    effects: Vec<Effect>,
}

fn isolated_present(
    app: &mut AppView,
    tool_call_id: &str,
    plan: &str,
) -> tokio::sync::oneshot::Receiver<xai_acp_lib::AcpResult<acp::ExtResponse>> {
    let session_id = {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        seed_pending_tool(agent, tool_call_id, "CreatePlan");
        agent.pane_areas.prompt = Rect::new(0, 22, 80, 3);
        agent
            .session
            .session_id
            .as_ref()
            .map(|s| s.0.to_string())
            .unwrap_or_else(|| "sess-1".into())
    };
    let (ext, rx) = make_exit_plan_ext_for_session(&session_id, tool_call_id, Some(plan));
    assert!(
        handle_exit_plan_mode(ext, app),
        "isolated present must park the live waiter and dock the pane"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(agent.plan_approval_view.is_some());
    assert!(
        agent.line_viewer.is_some(),
        "isolated present must auto-open the plan side panel"
    );
    rx
}

fn arm_approve_hit_rect(app: &mut AppView) {
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let viewer = agent.line_viewer.as_mut().expect("plan pane open");
    viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
    viewer.last_modal_area = Some(MODAL_AREA);
}

fn arm_comment_and_approve_hit_rects(app: &mut AppView) {
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let viewer = agent.line_viewer.as_mut().expect("plan pane open");
    viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
    viewer.plan_mut().comment_button_area = Some(COMMENT_HIT);
    viewer.last_modal_area = Some(MODAL_AREA);
}

fn mouse_down(column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn dispatch_outcome(app: &mut AppView, outcome: InputOutcome) -> Vec<Effect> {
    match outcome {
        InputOutcome::Action(action) | InputOutcome::ActionThenForward(action) => {
            crate::app::dispatch::dispatch(action, app)
        }
        InputOutcome::ActionPair(first, second) => {
            let mut effects = crate::app::dispatch::dispatch(first, app);
            effects.extend(crate::app::dispatch::dispatch(second, app));
            effects
        }
        _ => Vec::new(),
    }
}

fn click_approve_via_app(app: &mut AppView) -> AfterClickApprove {
    arm_approve_hit_rect(app);
    let outcome = app.handle_input(&mouse_down(12, 20));
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
                | InputOutcome::ActionPair(Action::Interject { .. }, _)
                | InputOutcome::ActionPair(_, Action::Interject { .. })
        ),
        "click Approve must not Interject; got {outcome:?}"
    );
    let effects = dispatch_outcome(app, outcome);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "click Approve must not Interject; effects={effects:?}"
    );
    AfterClickApprove {
        interject_text: None,
        effects,
    }
}

fn type_into_human_box(app: &mut AppView, text: &str) {
    for ch in text.chars() {
        let ev = Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        let outcome = app.handle_input(&ev);
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(_)
                    | InputOutcome::ActionThenForward(_)
                    | InputOutcome::ActionPair(_, _)
            ),
            "typing in the Human box must not Approve or send, got {outcome:?}"
        );
    }
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.prompt.text().contains(text),
        "typed Human-box text must land in the composer, got {:?}",
        agent.prompt.text()
    );
}

fn user_prompt_texts(app: &AppView) -> Vec<String> {
    let agent = app.agents.get(&AgentId(0)).unwrap();
    (0..agent.scrollback.len())
        .filter_map(|i| match agent.scrollback.get(i).map(|e| &e.block) {
            Some(RenderBlock::UserPrompt(b)) => Some(b.text.clone()),
            _ => None,
        })
        .collect()
}

fn prompt_in_scrollback_or_interject(
    app: &AppView,
    interject_text: Option<&str>,
    needle: &str,
) -> bool {
    interject_text.is_some_and(|t| t.contains(needle))
        || user_prompt_texts(app).iter().any(|t| t.contains(needle))
        || last_interjection_text(&app.agents.get(&AgentId(0)).unwrap().scrollback)
            .is_some_and(|t| t.contains(needle))
}

fn wrapped_review_has_prompt(app: &AppView, interject_text: Option<&str>, needle: &str) -> bool {
    let lead = PLAN_APPROVED_REVIEW_COMMENTS_LEAD;
    let hit = |t: &str| t.contains(lead) && t.contains(needle);
    interject_text.is_some_and(hit)
        || user_prompt_texts(app).iter().any(|t| hit(t))
        || last_interjection_text(&app.agents.get(&AgentId(0)).unwrap().scrollback)
            .as_deref()
            .is_some_and(hit)
}

/// Composer OR Interject/scrollback must still hold the typed string.
/// Empty composer plus a bare `"approved"` ACP result plus the implement
/// sentence only is a fail: the prompt was lost.
fn assert_human_box_prompt_not_lost(app: &AppView, after: &AfterClickApprove, needle: &str) {
    let agent = app.agents.get(&AgentId(0)).unwrap();
    let composer = agent.prompt.text().to_string();
    let in_composer = composer.contains(needle);
    let in_payload =
        prompt_in_scrollback_or_interject(app, after.interject_text.as_deref(), needle);
    assert!(
        in_composer || in_payload,
        "click Approve must not drop the Human-box prompt; composer={composer:?} interject={:?} scrollback={:?}",
        after.interject_text,
        user_prompt_texts(app)
    );
    if composer.trim().is_empty() {
        assert!(
            in_payload,
            "composer was cleared; Interject or UserPrompt scrollback must carry {needle:?}; interject={:?} scrollback={:?}",
            after.interject_text,
            user_prompt_texts(app)
        );
        let implement_only =
            after.interject_text.as_deref().is_some_and(|t| {
                t.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE) && !t.contains(needle)
            }) || user_prompt_texts(app)
                .iter()
                .any(|t| t.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE) && !t.contains(needle));
        assert!(
            !implement_only,
            "empty composer + implement sentence without the typed prompt is a lost prompt; interject={:?} scrollback={:?}",
            after.interject_text,
            user_prompt_texts(app)
        );
    }
    let persist = agent.unsent_composer_draft_to_persist();
    assert!(
        in_composer || in_payload || !persist.contains(needle),
        "feedback_draft / unsent persist must not be the only home after the pane is taken down; persist={persist:?}"
    );
}

fn assert_prompt_sent_on_implement_turn(app: &AppView, after: &AfterClickApprove, needle: &str) {
    assert_human_box_prompt_not_lost(app, after, needle);
    assert!(
        !after
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "Approve must not Interject; effects={:?}",
        after.effects
    );
    assert!(
        !notes_queued_as_prompt(app, after, needle),
        "Approve must not queue a Prompt row; effects={:?} pending={:?}",
        after.effects,
        app.agents.get(&AgentId(0)).unwrap().session.pending_prompts
    );
    assert!(
        prompt_in_scrollback_or_interject(app, after.interject_text.as_deref(), needle),
        "typed Human-box prompt must ride the implement turn (Interject / UserPrompt), not only leftover composer; composer={:?} interject={:?} scrollback={:?}",
        app.agents.get(&AgentId(0)).unwrap().prompt.text(),
        after.interject_text,
        user_prompt_texts(app)
    );
    assert!(
        wrapped_review_has_prompt(app, after.interject_text.as_deref(), needle),
        "implement payload must wrap review comments with {PLAN_APPROVED_REVIEW_COMMENTS_LEAD:?} plus the typed string; interject={:?} scrollback={:?}",
        after.interject_text,
        user_prompt_texts(app)
    );
}

fn assert_acp_approved_notes_not_in_feedback(
    mut rx: tokio::sync::oneshot::Receiver<xai_acp_lib::AcpResult<acp::ExtResponse>>,
) {
    let response = rx
        .try_recv()
        .expect("click Approve must complete the live exit_plan_mode waiter");
    let raw = response.expect("waiter response Ok");
    let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
    assert_eq!(
        parsed["outcome"], "approved",
        "ACP waiter must be approved; got {parsed:?}"
    );
    let feedback = parsed
        .get("feedback")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    assert!(
        feedback.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD),
        "the comment stays on the approval; got {parsed:?}"
    );
}

/// Grok OSS / Surmount fork (ours). Named tests are contracts.
/// Case A: text already in the Human box at isolated present (stash match).
/// Click Approve via App handle_input, then dispatch. The prompt must not
/// vanish into an empty composer with no Interject copy. This diverges from
/// upstream xAI because FORK.md lost-prompt extra and the catalog Clickable Approve table.
#[test]
fn isolated_present_preview_click_approve_does_not_drop_human_box_prompt() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text(HUMAN_BOX_PROMPT);
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nCase A\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().contains(HUMAN_BOX_PROMPT),
            "present must keep the live composer draft"
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview),
            "isolated present starts Preview"
        );
    }

    let after = click_approve_via_app(&mut app);
    assert!(
        app.agents
            .get(&AgentId(0))
            .unwrap()
            .plan_approval_view
            .is_none(),
        "click Approve must decide the parked plan"
    );
    assert_human_box_prompt_not_lost(&app, &after, HUMAN_BOX_PROMPT);
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Grok OSS / Surmount fork (ours). Named tests are contracts.
/// Case B: composer empty at present, then type in isolated Preview, then
/// click Approve. Stash does not match. The typed string must still go on
/// the implement turn. Leftover composer without Interject is a miss.
/// Grok OSS: This diverges from upstream xAI because FORK.md lost-prompt extra and the catalog
/// Clickable Approve table.
#[test]
fn isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nCase B\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().trim().is_empty(),
            "fixture: present with an empty Human box"
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
    }
    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);

    let after = click_approve_via_app(&mut app);
    assert!(
        app.agents
            .get(&AgentId(0))
            .unwrap()
            .plan_approval_view
            .is_none(),
        "click Approve must decide the parked plan"
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Grok OSS / Surmount fork (ours). Named tests are contracts.
/// Prompt-focused: Comment CTA (same as Tab to Prompt), type the same
/// Human-box string, click Approve through App handle_input + dispatch. This
/// diverges from upstream xAI because FORK.md lost-prompt extra and the catalog
/// Clickable Approve table.
#[test]
fn isolated_present_prompt_focus_click_approve_does_not_drop_human_box_prompt() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nPrompt focus\n",
    );

    arm_comment_and_approve_hit_rects(&mut app);
    let comment_outcome = app.handle_input(&mouse_down(32, 20));
    assert!(
        !matches!(
            comment_outcome,
            InputOutcome::Action(Action::Interject { .. })
        ),
        "Comment CTA arms Prompt; it must not Approve, got {comment_outcome:?}"
    );
    let _ = dispatch_outcome(&mut app, comment_outcome);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("Comment CTA must leave the plan parked");
        assert_eq!(pav.focus, PlanApprovalFocus::Prompt);
        assert_eq!(pav.prompt_intent, PlanPromptIntent::Comment);
    }

    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);
    let after = click_approve_via_app(&mut app);
    assert!(
        app.agents
            .get(&AgentId(0))
            .unwrap()
            .plan_approval_view
            .is_none(),
        "click Approve must decide the parked plan"
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Grok OSS / Surmount fork (ours). Named tests are contracts.
/// The live event loop is handle_input then dispatch. Interject must
/// carry the typed prompt and paint UserPrompt / interjection_prompt
/// scrollback. ACP stays `"approved"` with no feedback field. This diverges
/// from upstream xAI because FORK.md lost-prompt extra and the catalog Clickable
/// Approve table.
#[test]
fn isolated_present_click_approve_dispatches_interject_with_prompt_text() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text(HUMAN_BOX_PROMPT);
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nDispatch Interject\n",
    );

    arm_approve_hit_rect(&mut app);
    let outcome = app.handle_input(&mouse_down(12, 20));
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "click Approve with a Human-box prompt must not Interject; got {outcome:?}"
    );
    assert!(
        matches!(&outcome, InputOutcome::Changed),
        "click Approve with a live waiter is not an interject and not a queued Prompt; got {outcome:?}"
    );
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "dispatch must not emit SendInterject; got {effects:?}"
    );
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendPromptNow { .. }
        )),
        "click Approve must not queue or send a Prompt row; got {effects:?}"
    );
    let after = AfterClickApprove {
        interject_text: None,
        effects,
    };
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Isolated Preview idle plus a non-empty Operator paste plus Enter
/// Approves with those notes. It does not Plan-Exit and leave the paste.
/// Empty Enter never Approves.
/// Grok OSS: This diverges from upstream xAI because
/// FORK.md lost-prompt extra and the catalog Clickable Approve table.
#[test]
fn isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit() {
    let mut app = make_app_with_agent("sess-paste-approve");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nApprove with pasted notes\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
        if let Some(viewer) = agent.line_viewer.as_mut() {
            viewer.plan_mut().selected_cta =
                Some(crate::views::file_search::line_viewer::SelectedPlanCta::Exit);
        }
    }

    let paste: String = (1..=15)
        .map(|i| format!("line {i} of the pasted review"))
        .collect::<Vec<_>>()
        .join("\n");
    let paste_outcome = app.handle_input(&Event::Paste(paste.clone()));
    assert!(
        !matches!(
            paste_outcome,
            InputOutcome::Action(_)
                | InputOutcome::ActionThenForward(_)
                | InputOutcome::ActionPair(_, _)
        ),
        "pasting into the Operator box must not Approve or Exit, got {paste_outcome:?}"
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().contains("line 1 of the pasted review"),
            "15-line paste must land in the Operator box, got {:?}",
            agent.prompt.text()
        );
        assert!(
            agent
                .prompt
                .textarea
                .elements()
                .iter()
                .any(|e| e.kind == crate::views::prompt_widget::KIND_PASTE),
            "15-line paste must fold into a paste chip"
        );
        agent.prompt.set_cursor(0);
        assert!(
            agent.prompt.paste_element_at_cursor().is_some(),
            "caret on the paste chip must still Approve with those notes"
        );
    }

    let empty_enter = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let enter_effects = dispatch_outcome(&mut app, empty_enter);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none() || agent.plan_decision_resolved,
            "Isolated Preview idle plus a non-empty Operator paste plus Enter must Approve"
        );
        assert!(
            agent.prompt.text().trim().is_empty(),
            "composer clears only after Approve lands, got {:?}",
            agent.prompt.text()
        );
        assert!(
            !agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text.contains("pasted review")
                    && !p.text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)),
            "Approve with pasted notes must not queue those notes as a Prompt, got {:?}",
            agent.session.pending_prompts
        );
    }
    assert!(
        !enter_effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "Enter Approve must not Interject; effects={enter_effects:?}"
    );
    assert!(
        user_prompt_texts(&app).iter().any(|text| {
            text.contains("line 1 of the pasted review")
                && text.contains("line 15 of the pasted review")
                && text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
        }),
        "the pasted comment stays on the approval; scrollback={:?}",
        user_prompt_texts(&app)
    );
    assert!(
        !enter_effects.iter().any(|effect| match effect {
            Effect::SendPrompt { text, .. } => {
                text.contains("pasted review") && !text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
            }
            Effect::SendPromptNow { .. } => true,
            _ => false,
        }),
        "Approve with pasted notes must not SendPrompt those notes; effects={enter_effects:?}"
    );
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Operator: "Also approve with comment STILL does not work on the latest
/// commit and build you gave me yesterday." Isolated Preview idle after
/// present: leftover slash-palette `/` plus Operator notes plus click
/// Approve must Approve with those notes. It must not Approve empty and
/// leave the notes sitting. Empty Enter never Approves. This diverges
/// from upstream xAI because FORK.md lost-prompt extra and the catalog
/// Clickable Approve table.
#[test]
fn isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment() {
    let mut app = make_app_with_agent("sess-leftover-slash-approve-click");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nApprove with comment still broken\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
        agent.prompt.set_text("/");
        agent.prompt.refresh_slash(&agent.session.models);
        assert!(
            agent.prompt.slash_open() || agent.prompt.text().trim() == "/",
            "fixture: leftover slash palette `/`"
        );
        // set_text, not keystroke snapshot. Leftover `/` used to skip
        // `feedback_draft`, so click Approve consumed nothing.
        agent.prompt.set_text(HUMAN_BOX_PROMPT);
        if let Some(pav) = agent.plan_approval_view.as_mut() {
            pav.feedback_draft.set_text("");
            pav.focus = PlanApprovalFocus::Preview;
            pav.prompt_intent = PlanPromptIntent::Revise;
        }
    }

    let after = click_approve_via_app(&mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none() || agent.plan_decision_resolved,
            "click Approve with notes in the Operator box is Approve with comment"
        );
        assert!(
            agent.prompt.text().trim().is_empty(),
            "composer clears only after Approve lands, got {:?}",
            agent.prompt.text()
        );
        assert!(
            !agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text.contains(HUMAN_BOX_PROMPT)
                    && !p.text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)),
            "Approve with comment must not queue those notes as a Prompt, got {:?}",
            agent.session.pending_prompts
        );
    }
    assert!(
        !notes_queued_as_prompt(&app, &after, HUMAN_BOX_PROMPT),
        "click Approve with notes must not Interject and must not queue a Prompt; the comment stays on the approval; effects={:?} pending={:?}",
        after.effects,
        app.agents.get(&AgentId(0)).unwrap().session.pending_prompts
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Operator: "Also approve with comment STILL does not work on the latest
/// commit and build you gave me yesterday." Isolated Preview vanished
/// (pane shut) with a live waiter and Preview focus: Operator notes plus
/// Enter must Approve with those notes. It must not mill-continue close
/// or hold a toast with no Approve button. Empty Enter never Approves.
#[test]
fn isolated_preview_vanished_pane_notes_enter_approves_with_comment() {
    let mut app = make_app_with_agent("sess-vanished-pane-approve-empty");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx_empty = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nVanished Isolated Preview empty Enter\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.cancel_line_viewer();
        assert!(
            agent.line_viewer.is_none(),
            "fixture: Isolated Preview vanished"
        );
        agent.prompt.set_text("");
        if let Some(pav) = agent.plan_approval_view.as_mut() {
            pav.focus = PlanApprovalFocus::Preview;
            pav.feedback_draft.set_text("");
        }
    }
    let empty = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "empty Enter never Approves"
        );
        assert!(
            !empty_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendPrompt { .. }
                    | Effect::SendInterject { .. }
                    | Effect::SendPromptNow { .. }
            )),
            "empty Enter must not start a Prompt; effects={empty_effects:?}"
        );
    }
    std::mem::drop(rx_empty);

    let mut app = make_app_with_agent("sess-vanished-pane-approve-notes");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nVanished Isolated Preview notes\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.cancel_line_viewer();
        if let Some(pav) = agent.plan_approval_view.as_mut() {
            pav.focus = PlanApprovalFocus::Preview;
            pav.prompt_intent = PlanPromptIntent::Revise;
            pav.feedback_draft.set_text("");
        }
        agent.prompt.set_text(HUMAN_BOX_PROMPT);
    }
    let enter = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    assert!(
        !matches!(
            &enter,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "vanished Isolated Preview plus Operator notes plus Enter must not Interject; got {enter:?}"
    );
    assert!(
        matches!(&enter, InputOutcome::Changed),
        "vanished Isolated Preview plus Operator notes plus Enter approves without an interject or a queued Prompt; got {enter:?}"
    );
    let enter_effects = dispatch_outcome(&mut app, enter);
    assert!(
        user_prompt_texts(&app)
            .iter()
            .any(|text| text.contains(HUMAN_BOX_PROMPT)
                && text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)),
        "the comment stays on the approval; scrollback={:?}",
        user_prompt_texts(&app)
    );
    let after = AfterClickApprove {
        interject_text: None,
        effects: enter_effects,
    };
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none() || agent.plan_decision_resolved,
            "non-empty Enter must Approve the parked plan"
        );
        assert!(
            agent.prompt.text().trim().is_empty(),
            "composer clears only after Approve lands, got {:?}",
            agent.prompt.text()
        );
    }
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Isolated Preview idle plus a typed Operator sentence: Enter is the
/// human turn and leaves the plan waiting. Click Approve is the approve.
/// The notes ride along on that click, and that click is not an
/// interjection. Empty Enter never Approves.
#[test]
fn isolated_present_preview_enter_is_human_turn_then_click_approve() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let mut rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nEnter then Approve\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
    }

    let empty_enter = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let empty_effects = dispatch_outcome(&mut app, empty_enter);
    assert!(
        app.agents
            .get(&AgentId(0))
            .unwrap()
            .plan_approval_view
            .is_some(),
        "empty Enter never Approves"
    );
    assert!(
        !empty_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter must not start a Prompt; effects={empty_effects:?}"
    );
    assert!(
        matches!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ),
        "empty Enter must leave the live waiter parked"
    );

    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);
    let enter = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    assert!(
        !matches!(
            &enter,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "Isolated Preview idle plus a non-empty Operator box plus Enter must not Interject; got {enter:?}"
    );
    assert!(
        matches!(&enter, InputOutcome::Changed),
        "Isolated Preview idle plus a non-empty Operator box plus Enter approves without an interject or a queued Prompt; got {enter:?}"
    );
    let enter_effects = dispatch_outcome(&mut app, enter);
    assert!(
        !enter_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "Enter is the human turn and must not send or interject; effects={enter_effects:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "Enter must leave the plan waiting"
        );
        assert!(
            agent.prompt.text().contains(HUMAN_BOX_PROMPT),
            "Enter must leave the sentence in the composer so click Approve can send it as notes, got {:?}",
            agent.prompt.text()
        );
    }
    let after = click_approve_via_app(&mut app);
    assert!(
        app.agents
            .get(&AgentId(0))
            .unwrap()
            .plan_approval_view
            .is_none(),
        "click Approve must decide the parked plan"
    );
    assert!(
        user_prompt_texts(&app).iter().any(|text| {
            text.contains(HUMAN_BOX_PROMPT) && text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
        }),
        "the comment stays on the approval; scrollback={:?}",
        user_prompt_texts(&app)
    );
    assert!(
        after.interject_text.is_none()
            && !after
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "click Approve is not an interjection; effects={:?}",
        after.effects
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

fn notes_queued_as_prompt(app: &AppView, after: &AfterClickApprove, needle: &str) -> bool {
    let queued = app
        .agents
        .get(&AgentId(0))
        .unwrap()
        .session
        .pending_prompts
        .iter()
        .any(|p| p.text.contains(needle) && !p.text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD));
    let send_prompt = after.effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text, .. } => {
            text.contains(needle) && !text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
        }
        Effect::SendPromptNow { .. } => true,
        _ => false,
    });
    queued || send_prompt
}

/// Grok OSS: Isolated Preview Approve with notes in the plan composer must submit
/// those notes with Approve, not queue them as a Prompt, and not drop
/// them. Empty Enter never Approves. This diverges from upstream xAI because
/// FORK.md lost-prompt extra and the catalog Clickable Approve table.
#[test]
fn isolated_preview_approve_with_plan_composer_notes_submits_with_approve_not_as_prompt() {
    let mut app = make_app_with_agent("sess-1");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nApprove with notes\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview),
            "Isolated Preview starts Preview"
        );
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview pane must be open"
        );
    }

    let empty_enter = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let empty_effects = dispatch_outcome(&mut app, empty_enter);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "empty Enter never Approves"
        );
        assert!(
            agent.session.pending_prompts.is_empty(),
            "empty Enter must not queue a Prompt, got {:?}",
            agent.session.pending_prompts
        );
    }
    assert!(
        !empty_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter must not start a Prompt; effects={empty_effects:?}"
    );

    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);
    let after = click_approve_via_app(&mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "click Approve must decide the parked plan"
        );
        assert!(
            !agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text.contains(HUMAN_BOX_PROMPT)
                    && !p.text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)),
            "Approve with notes must not queue those notes as a Prompt, got {:?}",
            agent.session.pending_prompts
        );
    }
    assert!(
        !notes_queued_as_prompt(&app, &after, HUMAN_BOX_PROMPT),
        "Approve with notes must not Interject and must not queue a Prompt; the comment stays on the approval; effects={:?} pending={:?}",
        after.effects,
        app.agents.get(&AgentId(0)).unwrap().session.pending_prompts
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// Operator: Isolated Preview vanished after present, so Comment then
/// Approve could not run. Present must keep Isolated Preview docked with
/// idle Approve / Comment / Revise / Exit. Empty Enter never Approves.
#[test]
fn isolated_preview_stays_after_present_so_comment_then_approve_can_run() {
    let mut app = make_app_with_agent("sess-stay-present");
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nPresent must keep Isolated Preview\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "present is not Approve"
        );
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview must stay after present so Comment then Approve can run"
        );
        let viewer = agent.line_viewer.as_ref().unwrap();
        assert!(
            viewer.feedback_active() || viewer.plan_ref().is_some_and(|p| p.show_action_buttons),
            "Isolated Preview idle CTAs must stay armed after present"
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.prompt_intent),
            Some(PlanPromptIntent::Revise)
        );
    }
    let empty = app.handle_input(&Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && agent.line_viewer.is_some(),
            "empty Enter never Approves and must not vanish Isolated Preview"
        );
        assert!(
            !empty_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendPrompt { .. }
                    | Effect::SendInterject { .. }
                    | Effect::SendPromptNow { .. }
            )),
            "empty Enter must not start a Prompt; effects={empty_effects:?}"
        );
    }
    std::mem::drop(rx);
}

/// Operator: "it still doesn't do approve with comment workflow."
/// Comment CTA, then composer notes, then click Approve submits as
/// Approve-with-notes, not only as a Human SendPrompt. Isolated Preview
/// Human Enter without Comment stays a Human send (lost-prompt).
#[test]
fn isolated_preview_comment_cta_then_notes_then_approve_submits_with_approve_not_as_prompt() {
    let mut app = make_app_with_agent("sess-comment-approve");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nComment then Approve\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview must stay after present so Comment then Approve can run"
        );
    }

    arm_comment_and_approve_hit_rects(&mut app);
    let comment_outcome = app.handle_input(&mouse_down(32, 20));
    assert!(
        !matches!(
            comment_outcome,
            InputOutcome::Action(Action::SendPrompt(_))
                | InputOutcome::Action(Action::Interject { .. })
        ),
        "Comment CTA is the hub; it must not Approve or send, got {comment_outcome:?}"
    );
    let _ = dispatch_outcome(&mut app, comment_outcome);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Prompt)
        );
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.prompt_intent),
            Some(PlanPromptIntent::Comment)
        );
        assert!(
            agent.line_viewer.is_some(),
            "Comment CTA must not vanish Isolated Preview"
        );
    }

    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);
    let after = click_approve_via_app(&mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "click Approve must decide the parked plan"
        );
        assert!(
            !agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text.contains(HUMAN_BOX_PROMPT)
                    && !p.text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)),
            "Approve with Comment notes must not queue those notes as a Prompt, got {:?}",
            agent.session.pending_prompts
        );
    }
    assert!(
        !notes_queued_as_prompt(&app, &after, HUMAN_BOX_PROMPT),
        "Comment then Approve must not Interject and must not queue a Prompt; the comment stays on the approval; effects={:?} pending={:?}",
        after.effects,
        app.agents.get(&AgentId(0)).unwrap().session.pending_prompts
    );
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}

/// `/view-plan` must re-open Isolated Preview from current disk plan.md
/// after Isolated Preview was closed. Comment then Approve still works.
#[test]
#[serial_test::serial(GROK_HOME)]
fn view_plan_reopens_isolated_preview_from_current_disk_plan_md_after_panel_closed() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "view-plan-reopen-iso";

    let mut app = make_app_with_agent(sid);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.session_id = Some(sid.to_string().into());
        agent.session.cwd = cwd;
        agent.prompt.set_text("");
    }
    let rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nReopen from disk\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.line_viewer.is_some());
        agent.cancel_line_viewer();
        assert!(
            agent.line_viewer.is_none(),
            "fixture: Isolated Preview closed"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "closing Isolated Preview must keep the live waiter"
        );
    }

    let _ = crate::app::dispatch::dispatch(Action::ShowPlan, &mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.is_some(),
            "/view-plan must re-open Isolated Preview from current disk plan.md"
        );
        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .unwrap_or_default();
        assert!(
            painted.contains("Reopen from disk") || painted.contains("Isolated plan.md"),
            "/view-plan must paint current disk plan.md; got {painted:?}"
        );
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|p| p.has_live_ext_waiter()),
            "/view-plan must keep the live waiter so Comment then Approve can run"
        );
    }

    arm_comment_and_approve_hit_rects(&mut app);
    let _ = app.handle_input(&mouse_down(32, 20));
    type_into_human_box(&mut app, HUMAN_BOX_PROMPT);
    let after = click_approve_via_app(&mut app);
    assert_prompt_sent_on_implement_turn(&app, &after, HUMAN_BOX_PROMPT);
    assert_acp_approved_notes_not_in_feedback(rx);
}
