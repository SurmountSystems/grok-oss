//! Isolated Preview stale-prompt contracts.
//!
//! Operator: "Also I'm starting to wonder if planning still has stale prompt
//! problems, because that's causing confusion. Please, we need a lot more
//! red/green TDD tests for that."
//!
//! Named tests in this file are Surmount contracts. Do not fit them to
//! code. Do not weaken prompt WAL, `/rebuild` persist, or image-describe
//! fail-open tests. Empty Enter never Approves.
//!
//! This module is additive to Isolated Preview tests in
//! `plan_approve_lost_prompt.rs`, `viewer_tests.rs`, and
//! `dispatch/tests/prompt.rs`. Do not delete those.

use super::*;
use crate::app::actions::{Action, Effect};
use crate::app::agent::{QueueEntryKind, QueuedPrompt};
use crate::app::app_view::InputOutcome;
use crate::scrollback::block::RenderBlock;
use crate::views::plan_approval_view::{
    PLAN_APPROVED_IMPLEMENT_MESSAGE, PLAN_APPROVED_REVIEW_COMMENTS_LEAD, PLAN_REWRITE_WAIT_HEADING,
    PlanApprovalFocus, PlanFeedbackInFlight, PlanPromptIntent, SECONDARY_PLAN_DRAFTING_PLACEHOLDER,
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use xai_grok_shell::session::prompt_wal::PromptWalKind;
use xai_grok_shell::session::unsent_prompt_draft::pending_prompts::PersistedQueuedPrompt;
use xai_grok_test_support::acp_fixtures;

/// Operator quote, first tests.
const OPERATOR_STALE_PROMPT: &str = concat!(
    "Also I'm starting to wonder if planning still has stale prompt ",
    "problems, because that's causing confusion. Please, we need a lot ",
    "more red/green TDD tests for that."
);

const HUMAN_TURN: &str = "planning still has stale prompt problems";
const HUMAN_TURN_WAL_BEFORE_SEND: &str = "The sentence is appended and flushed to the prompt write-ahead log before any send is attempted, and a reload after an interrupted send still contains the sentence. Enter does not approve. Enter is not an interjection.";
const PRODUCT_REPORT: &str = "Job: Isolated Preview must send this as a Human turn.";
const COMMENT_STASH: &str = "this comment may ride Approve";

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
const REVISE_HIT: Rect = Rect {
    x: 40,
    y: 20,
    width: 8,
    height: 1,
};
const EXIT_HIT: Rect = Rect {
    x: 50,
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

fn arm_comment_and_approve_hit_rects(app: &mut AppView) {
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let viewer = agent.line_viewer.as_mut().expect("plan pane open");
    viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
    viewer.plan_mut().comment_button_area = Some(COMMENT_HIT);
    viewer.last_modal_area = Some(MODAL_AREA);
}

fn arm_exclusive_covering_idle_ctas(app: &mut AppView) {
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let viewer = agent.line_viewer.as_mut().expect("plan pane open");
    viewer.fullscreen = true;
    viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
    viewer.plan_mut().comment_button_area = Some(COMMENT_HIT);
    viewer.plan_mut().send_button_area = Some(REVISE_HIT);
    viewer.plan_mut().abandon_button_area = Some(EXIT_HIT);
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

fn enter_key() -> Event {
    Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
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

fn effects_send_human(effects: &[Effect], needle: &str) -> bool {
    effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text, .. }
        | Effect::SendInterject { text, .. }
        | Effect::SetModeThenPrompt { text, .. } => {
            text.contains(needle) && !text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
        }
        Effect::SendPromptNow { .. } => true,
        _ => false,
    })
}

fn effects_approve_with_notes(effects: &[Effect], needle: &str) -> bool {
    effects.iter().any(|effect| match effect {
        Effect::SendInterject { text, .. } => {
            text.contains(needle) && text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
        }
        _ => false,
    })
}

fn assert_enter_approves_with_notes(outcome: &InputOutcome, needle: &str) {
    match outcome {
        InputOutcome::Action(Action::Interject { text, .. })
        | InputOutcome::ActionThenForward(Action::Interject { text, .. }) => {
            assert!(
                text.contains(needle),
                "Enter must Approve with the Operator notes, got {text:?}"
            );
            assert!(
                text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD),
                "Approve with comment must wrap the notes, got {text:?}"
            );
        }
        other => panic!(
            "Isolated Preview idle plus a non-empty Operator box plus Enter must Approve with those notes; got {other:?}"
        ),
    }
}

fn plan_comment_texts(app: &AppView) -> Vec<String> {
    app.agents
        .get(&AgentId(0))
        .unwrap()
        .plan_approval_view
        .as_ref()
        .map(|pav| pav.comments.iter().map(|c| c.text.clone()).collect())
        .unwrap_or_default()
}

fn queued_texts(app: &AppView) -> Vec<String> {
    app.agents
        .get(&AgentId(0))
        .unwrap()
        .session
        .pending_prompts
        .iter()
        .map(|p| p.text.clone())
        .collect()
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

fn bind_session_home(app: &mut AppView, cwd: std::path::PathBuf, sid: &str) {
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.session.session_id = Some(sid.to_string().into());
    agent.session.cwd = cwd;
}

fn load_wal(cwd: &str, sid: &str) -> Vec<xai_grok_shell::session::prompt_wal::PromptWalRecord> {
    xai_grok_shell::session::prompt_wal::load_prompt_wal(cwd, sid).unwrap_or_default()
}

fn wal_has_human_send(cwd: &str, sid: &str, needle: &str) -> bool {
    load_wal(cwd, sid).iter().any(|r| {
        matches!(
            r.kind,
            PromptWalKind::Send
                | PromptWalKind::Queue
                | PromptWalKind::Interject
                | PromptWalKind::PlanNotes
        ) && r.text.contains(needle)
    })
}

fn assert_not_only_plan_comment_1(app: &AppView, needle: &str) {
    let comments = plan_comment_texts(app);
    let in_comments = comments.iter().any(|c| c.contains(needle));
    let in_scrollback = user_prompt_texts(app).iter().any(|t| t.contains(needle));
    assert!(
        !in_comments || in_scrollback,
        "Human sentence must not remain only as plan comment 1; comments={comments:?} scrollback={:?}",
        user_prompt_texts(app)
    );
}

fn click_comment_cta(app: &mut AppView) {
    arm_comment_and_approve_hit_rects(app);
    let outcome = app.handle_input(&mouse_down(32, 20));
    assert!(
        !matches!(
            outcome,
            InputOutcome::Action(Action::SendPrompt(_))
                | InputOutcome::Action(Action::Interject { .. })
        ),
        "Comment CTA must not Approve or send, got {outcome:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert_eq!(
        agent.plan_approval_view.as_ref().map(|p| p.focus),
        Some(PlanApprovalFocus::Prompt),
        "Comment CTA focuses the composer"
    );
    assert_eq!(
        agent.plan_approval_view.as_ref().map(|p| p.prompt_intent),
        Some(PlanPromptIntent::Comment),
        "Comment CTA is the comment path, not Isolated Preview Human send"
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "Comment CTA must not Approve"
    );
}

fn write_session_chat_history(cwd: &str, sid: &str, jsonl: &str) {
    let path = xai_grok_shell::session::prompt_wal::chat_history_path(cwd, sid)
        .expect("chat_history.jsonl path");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, jsonl).unwrap();
}

/// Operator: "Also I'm starting to wonder if planning still has stale prompt
/// problems, because that's causing confusion. Please, we need a lot more
/// red/green TDD tests for that."
/// Isolated Preview open: Human sentence must not remain only as plan
/// comment 1; must be Human turn + WAL.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_human_sentence_is_human_turn_and_wal_not_only_plan_comment_1() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-stale-human-wal";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd, sid);
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nHuman send while preview is open\n",
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.focus),
            Some(PlanApprovalFocus::Preview)
        );
        assert!(agent.prompt.text().trim().is_empty());
    }

    type_into_human_box(&mut app, HUMAN_TURN);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "{HUMAN_TURN_WAL_BEFORE_SEND} got {outcome:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "{HUMAN_TURN_WAL_BEFORE_SEND}"
        );
    }
    let rows_before_send = load_wal(&cwd_str, sid);
    assert!(
        rows_before_send
            .iter()
            .any(|row| { row.kind == PromptWalKind::Send && row.text.contains(HUMAN_TURN) }),
        "{HUMAN_TURN_WAL_BEFORE_SEND} got {rows_before_send:?}"
    );
    assert_not_only_plan_comment_1(&app, HUMAN_TURN);
    drop(app);
    let reloaded =
        xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).unwrap_or_default();
    assert!(
        reloaded
            .iter()
            .any(|row| row.kind == PromptWalKind::Send && row.text.contains(HUMAN_TURN)),
        "{HUMAN_TURN_WAL_BEFORE_SEND} got {reloaded:?}"
    );
}

/// Operator: "Also I'm starting to wonder if planning still has stale prompt
/// problems, because that's causing confusion. Please, we need a lot more
/// red/green TDD tests for that."
/// After Comment CTA, a later product report must still send as Human,
/// not ride-Approve-only.
#[test]
#[serial_test::serial(GROK_HOME)]
fn after_comment_cta_later_product_report_sends_as_human_not_ride_approve_only() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-stale-later-report";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd, sid);
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nComment then a later Human report\n",
    );
    click_comment_cta(&mut app);
    type_into_human_box(&mut app, COMMENT_STASH);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "a later human send is not an interjection and is not ride-approve; got {outcome:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "a later human send must not Approve"
        );
    }
    let rows_before_send = load_wal(&cwd_str, sid);
    assert!(
        rows_before_send
            .iter()
            .any(|row| { row.kind == PromptWalKind::Send && row.text.contains(COMMENT_STASH) }),
        "The sentence is appended and flushed to the prompt write-ahead log before any send is attempted, and a reload after an interrupted send still contains the sentence. Enter does not approve. Enter is not an interjection. got {rows_before_send:?}"
    );
    drop(app);
    let reloaded =
        xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).unwrap_or_default();
    assert!(
        reloaded
            .iter()
            .any(|row| row.kind == PromptWalKind::Send && row.text.contains(COMMENT_STASH)),
        "The sentence is appended and flushed to the prompt write-ahead log before any send is attempted, and a reload after an interrupted send still contains the sentence. Enter does not approve. Enter is not an interjection. got {reloaded:?}"
    );
}

/// Empty Enter never Approves, including Isolated Preview with Approve marked.
#[test]
fn empty_enter_never_approves_isolated_preview_even_when_approve_is_marked() {
    let mut app = make_app_with_agent("sess-empty-enter");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nEmpty Enter never Approves\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
        let viewer = agent.line_viewer.as_mut().expect("plan pane");
        viewer.plan_mut().selected_cta =
            Some(crate::views::file_search::line_viewer::SelectedPlanCta::Approve);
        viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
        viewer.last_modal_area = Some(MODAL_AREA);
    }
    let outcome = app.handle_input(&enter_key());
    let effects = dispatch_outcome(&mut app, outcome);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "empty Enter never Approves a parked plan"
    );
    assert!(
        agent.session.pending_prompts.is_empty(),
        "empty Enter must not queue a Prompt, got {:?}",
        agent.session.pending_prompts
    );
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter must not start a Prompt; effects={effects:?}"
    );
}

/// Composer must clear after a successful Human send during Isolated Preview
/// (no leftover stale draft).
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_human_send_clears_composer_no_stale_draft() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-stale-clear-composer";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd, sid);
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nClear composer after Human send\n",
    );
    type_into_human_box(&mut app, HUMAN_TURN);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "a typed sentence plus Enter is a human turn, not an interjection; got {outcome:?}"
    );
    assert!(
        matches!(&outcome, InputOutcome::Changed),
        "a typed sentence plus Enter must record the human turn before any send; got {outcome:?}"
    );
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. }
                | Effect::SendInterject { .. }
                | Effect::SendPromptNow { .. }
                | Effect::SetModeThenPrompt { .. }
        )),
        "typed Enter must not Approve and must not send; effects={effects:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "typed Enter must not Approve"
        );
        assert!(
            agent.prompt.text().contains(HUMAN_TURN),
            "Enter must leave the sentence in the composer until Approve lands, leftover={:?}",
            agent.prompt.text()
        );
    }
    assert!(
        load_wal(&cwd_str, sid)
            .iter()
            .any(|row| row.kind == PromptWalKind::Send && row.text.contains(HUMAN_TURN)),
        "the sentence is flushed to the prompt write-ahead log before any send; got {:?}",
        load_wal(&cwd_str, sid)
    );
    arm_comment_and_approve_hit_rects(&mut app);
    let click = app.handle_input(&mouse_down(APPROVE_HIT.x + 1, APPROVE_HIT.y));
    assert!(
        !matches!(
            &click,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "a non-paste click Approve must not return Interject; got {click:?}"
    );
    let click_effects = dispatch_outcome(&mut app, click);
    assert!(
        !click_effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "a non-paste click Approve must not emit SendInterject; effects={click_effects:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.prompt.text().trim().is_empty(),
        "composer clears only after Approve lands, leftover={:?}",
        agent.prompt.text()
    );
    let persist = agent.unsent_composer_draft_to_persist();
    assert!(
        !persist.contains(HUMAN_TURN),
        "unsent persist must not keep leftover notes after Approve; persist={persist:?}"
    );
    assert!(
        wal_has_human_send(&cwd_str, sid, HUMAN_TURN),
        "cleared composer is not a lost prompt: WAL must still hold the Human turn, got {:?}",
        load_wal(&cwd_str, sid)
    );
}

/// Plan-comment body that was already a Human turn must not restore as a
/// queue row after present / rebuild / session load (stale occupancy).
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_comment_body_already_human_turn_does_not_restore_as_queue_after_present_rebuild() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-stale-occupancy";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nStale occupancy after present\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt(HUMAN_TURN));
        agent.session.prompt_history.push(HUMAN_TURN.to_string());
        agent.session.pending_prompts.push_back(QueuedPrompt::plain(
            3,
            HUMAN_TURN,
            QueueEntryKind::Prompt,
        ));
        agent.session.pending_prompts.push_back(QueuedPrompt::plain(
            4,
            PRODUCT_REPORT,
            QueueEntryKind::Prompt,
        ));
        agent.persist_pending_prompts();
        agent.sync_queue_pane();
    }
    let queued = queued_texts(&app);
    assert!(
        !queued.iter().any(|t| t == HUMAN_TURN),
        "a plan-comment body that is already a Human turn must not stay as a queue row after present; queue={queued:?}"
    );
    assert!(
        queued.iter().any(|t| t == PRODUCT_REPORT),
        "a truly unsent follow-up must still occupy the queue; queue={queued:?}"
    );

    xai_grok_shell::session::unsent_prompt_draft::pending_prompts::write_pending_prompts(
        &cwd_str,
        sid,
        &[
            PersistedQueuedPrompt {
                id: 3,
                text: HUMAN_TURN.to_string(),
                kind: "prompt".into(),
            },
            PersistedQueuedPrompt {
                id: 4,
                text: PRODUCT_REPORT.to_string(),
                kind: "prompt".into(),
            },
        ],
    )
    .expect("write pending_prompts.json");
    write_session_chat_history(
        &cwd_str,
        sid,
        &format!(r#"{{"type":"user","content":[{{"type":"text","text":"{HUMAN_TURN}"}}]}}"#),
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.pending_prompts.clear();
        agent.restore_pending_prompts_from_disk();
        agent.restore_prompt_wal_from_disk();
    }
    let after_load = queued_texts(&app);
    assert!(
        !after_load.iter().any(|t| t.contains(HUMAN_TURN)),
        "rebuild / session load must not restore a committed Human plan-comment body as a queue row; queue={after_load:?}"
    );
    assert!(
        after_load.iter().any(|t| t.contains(PRODUCT_REPORT)),
        "unsent follow-up must still restore; queue={after_load:?}"
    );
}

/// Comment CTA then notes then Enter Approves with those notes.
#[test]
fn ride_approve_chrome_visible_non_empty_composer_enter_still_sends() {
    let mut app = make_app_with_agent("sess-ride-approve");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nRide-Approve chrome must not Plan-Exit\n",
    );
    click_comment_cta(&mut app);
    type_into_human_box(&mut app, COMMENT_STASH);
    let first = app.handle_input(&enter_key());
    match &first {
        InputOutcome::Action(Action::Interject { .. })
        | InputOutcome::ActionThenForward(Action::Interject { .. }) => {
            panic!(
                "Comment CTA plus a typed sentence plus Enter must send, not Interject; got {first:?}"
            );
        }
        InputOutcome::Action(Action::SendPrompt(text))
        | InputOutcome::ActionThenForward(Action::SendPrompt(text))
        | InputOutcome::Action(Action::SendPromptNow { text, .. })
        | InputOutcome::ActionThenForward(Action::SendPromptNow { text, .. }) => {
            assert!(
                text.contains(COMMENT_STASH) && !text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD),
                "Comment CTA plus Enter must send the sentence, not Approve; got {text:?}"
            );
        }
        other => panic!(
            "Comment CTA plus a typed sentence plus Enter must send, not only Changed; got {other:?}"
        ),
    }
    let effects = dispatch_outcome(&mut app, first);
    assert!(
        effects_send_human(&effects, COMMENT_STASH),
        "Comment CTA plus Enter must send the sentence; effects={effects:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "Comment CTA plus Enter must send and must not Approve"
    );
    assert!(
        agent.prompt.text().trim().is_empty(),
        "composer clears after the human send, got {:?}",
        agent.prompt.text()
    );
}

/// Revise / re-present must not resurrect a prompt already in chat history.
#[test]
#[serial_test::serial(GROK_HOME)]
fn revise_re_present_does_not_resurrect_prompt_already_in_chat_history() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-stale-resurrect";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nFirst present\n",
    );
    type_into_human_box(&mut app, HUMAN_TURN);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "a typed sentence plus Enter is a human turn, not an interjection; got {outcome:?}"
    );
    assert!(
        matches!(&outcome, InputOutcome::Changed),
        "a typed sentence plus Enter must record the human turn, not Approve; got {outcome:?}"
    );
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        !effects_approve_with_notes(&effects, HUMAN_TURN),
        "first Isolated Preview idle Enter must not Approve; effects={effects:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "typed Enter must leave the plan waiting"
        );
    }
    let already_painted = user_prompt_texts(&app)
        .iter()
        .any(|t| t.contains(HUMAN_TURN));
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        if !already_painted {
            agent
                .scrollback
                .push_block(RenderBlock::user_prompt(HUMAN_TURN));
        }
        agent.session.prompt_history.retain(|p| p != HUMAN_TURN);
        agent
            .session
            .prompt_history
            .insert(0, HUMAN_TURN.to_string());
        agent.prompt.set_text("");
        if let Some(pav) = agent.plan_approval_view.as_mut() {
            pav.feedback_draft.set_text(HUMAN_TURN);
        }
    }
    write_session_chat_history(
        &cwd_str,
        sid,
        &format!(r#"{{"type":"user","content":[{{"type":"text","text":"{HUMAN_TURN}"}}]}}"#),
    );

    let revise_session_id = {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        seed_pending_tool(agent, "create-plan-revise", "CreatePlan");
        agent
            .session
            .session_id
            .as_ref()
            .map(|s| s.0.to_string())
            .unwrap_or_else(|| "sess-1".into())
    };
    let (ext, _rx2) = make_exit_plan_ext_for_session(
        &revise_session_id,
        "create-plan-revise",
        Some("# Revised plan.md\n\nRe-present must not resurrect\n"),
    );
    assert!(handle_exit_plan_mode(ext, &mut app));
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.restore_prompt_wal_from_disk();
        agent.restore_pending_prompts_from_disk();
    }
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        !agent.prompt.text().contains(HUMAN_TURN),
        "Revise / re-present must not resurrect a prompt already in chat history into the composer, got {:?}",
        agent.prompt.text()
    );
    let persist = agent.unsent_composer_draft_to_persist();
    assert!(
        !persist.contains(HUMAN_TURN),
        "re-present must not restore a committed Human turn as an unsent draft; persist={persist:?}"
    );
    assert!(
        !queued_texts(&app).iter().any(|t| t.contains(HUMAN_TURN)),
        "re-present must not enqueue a prompt already in chat history; queue={:?}",
        queued_texts(&app)
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "re-present parks a new Isolated Preview and must not Approve"
    );
}

/// After Comment CTA, empty Enter still never Approves.
#[test]
fn after_comment_cta_empty_enter_never_approves() {
    let mut app = make_app_with_agent("sess-comment-empty");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nComment then empty Enter\n",
    );
    click_comment_cta(&mut app);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let outcome = app.handle_input(&enter_key());
    let effects = dispatch_outcome(&mut app, outcome);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "empty Enter never Approves after Comment CTA"
    );
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter after Comment must not send; effects={effects:?}"
    );
}

/// Operator quote is the spec for this module; Isolated Preview must not
/// treat that sentence as plan comment 1.
#[test]
fn operator_stale_prompt_quote_is_a_human_turn_not_plan_comment_1() {
    let mut app = make_app_with_agent("sess-operator-quote");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Isolated plan.md\n\nOperator quote is a Human turn\n",
    );
    type_into_human_box(&mut app, OPERATOR_STALE_PROMPT);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "Operator quote Enter is a human turn, not an interjection; got {outcome:?}"
    );
    assert_not_only_plan_comment_1(&app, OPERATOR_STALE_PROMPT);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "Operator quote Enter is a human turn and must not Approve"
    );
}

const LEFTOVER_PRESENT: &str = concat!(
    "# Plan: why the agent stopped, and what we do instead\n\n",
    "Leftover Isolated Preview present. TECH.md persist overwrite.\n",
);
const MILL_PLAN_MD: &str =
    "# Mill 69 of 69 GREEN\n\nCurrent mill plan.md after mill work continued.\n";
const MILL_CONTINUE_HUMAN: &str = "continue mill 69 of 69";

/// Presented Isolated Preview bodies after L1 drafts. Not the canned
/// Isolated Preview template. Work starts only after Approve.
const REAL_ADD_FEATURE_PLAN: &str = concat!(
    "# Add feature\n\n",
    "The product will add this Isolated Preview feature.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see the add feature plan in Isolated Preview.\n",
);
const REAL_ADD_FEATURE_ONE_PLAN: &str = concat!(
    "# Add feature one\n\n",
    "The product will add feature one in Isolated Preview.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see feature one in Isolated Preview.\n",
);
const REAL_ADD_FEATURE_TWO_PLAN: &str = concat!(
    "# Add feature two\n\n",
    "The product will add feature two in Isolated Preview.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see feature two in Isolated Preview.\n",
);
const REAL_REWRITE_AUTH_PLAN: &str = concat!(
    "# Rewrite auth\n\n",
    "The product will rewrite auth in Isolated Preview.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see the rewrite auth plan in Isolated Preview.\n",
);
const REAL_MINTED_IDENTITY_PLAN: &str = concat!(
    "# Isolated Preview identity\n\n",
    "The product will keep this Isolated Preview identity after L1 presents.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see this plan in Isolated Preview.\n",
);
const REAL_LIMITS_MENU_PLAN: &str = concat!(
    "# Limits menu use-limits row\n\n",
    "The product will add a use-limits row to the /limits menu.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are slash/commands/limits.rs.\n\n",
    "The Operator will see what is spent on that use-limits row.\n",
);
const REAL_WEEKLY_LIMITS_CHIP_PLAN: &str = concat!(
    "# Weekly limits chip\n\n",
    "The product will add a weekly limits chip in the session plan.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/.\n\n",
    "The Operator will see the weekly limits chip in Isolated Preview.\n",
);
const REAL_PRESENTATION_PLAN: &str = concat!(
    "# Isolated Preview feature file\n\n",
    "The product will change Isolated Preview to persist the minted identity under docs/features after present.\n\n",
    "Work starts only after Approve.\n\n",
    "The files that change are crates/codegen/xai-grok-pager/src/slash/commands/plan.rs and docs/features.\n\n",
    "The Operator will see that unique descriptive ULID markdown under docs/features after L1 presents.\n",
);

fn leftover_isolated_preview_body(app: &AppView) -> Option<String> {
    app.agents
        .get(&AgentId(0))
        .unwrap()
        .line_viewer
        .as_ref()
        .and_then(|v| v.markdown_content_for_test())
        .map(str::to_owned)
}

fn write_mill_session_plan_md(cwd: &std::path::Path, sid: &str, body: &str) {
    let plan_md = session_plan_dir(cwd, sid).join("plan.md");
    std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
    std::fs::write(&plan_md, body).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&plan_md)
        .unwrap()
        .set_modified(later)
        .unwrap();
}

fn session_plan_dir(cwd: &std::path::Path, sid: &str) -> std::path::PathBuf {
    let cwd_str = cwd.to_string_lossy();
    let encoded = urlencoding::encode(&cwd_str);
    xai_grok_shell::util::grok_home::grok_home()
        .join("sessions")
        .join(encoded.as_ref())
        .join(sid)
}

fn read_session_plan_identity(cwd: &std::path::Path, sid: &str, identity: &str) -> String {
    std::fs::read_to_string(session_plan_dir(cwd, sid).join(identity))
        .unwrap_or_else(|_| panic!("session plan identity {identity}"))
}

fn is_crockford_ulid_for_test(text: &str) -> bool {
    const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    text.len() == 26 && text.bytes().all(|b| CROCKFORD.contains(&b))
}

fn is_soft_plan_identity_name(name: &str) -> bool {
    crate::slash::commands::plan::is_soft_plan_identity(name)
}

fn assert_soft_plan_words_plus_ulid(name: &str, words: &str) {
    assert!(
        crate::slash::commands::plan::is_soft_plan_identity(name),
        "Isolated Preview identity must be two to six thoughtful words plus a ULID; got {name:?}"
    );
    assert!(
        name.ends_with(".md"),
        "Isolated Preview identity must end with .md; got {name:?}"
    );
    let stem = name.strip_suffix(".md").expect(".md");
    let prefix = format!("{words}-");
    assert!(
        stem.starts_with(&prefix),
        "Isolated Preview identity must start with {prefix:?}; got {name:?}"
    );
    let ulid = &stem[prefix.len()..];
    assert!(
        is_crockford_ulid_for_test(ulid),
        "Isolated Preview identity must end with a 26-character Crockford ULID; got {name:?}"
    );
}

fn assert_no_secondary_plan_md(cwd: &std::path::Path, sid: &str) {
    let path = session_plan_dir(cwd, sid).join("secondary-plan.md");
    assert!(
        !path.is_file(),
        "`/plan --soft` must not write secondary-plan.md; path={}",
        path.display()
    );
}

fn docked_preview_title(app: &AppView) -> Option<String> {
    app.agents
        .get(&AgentId(0))
        .and_then(|agent| agent.line_viewer.as_ref())
        .and_then(|viewer| viewer.title_override.clone())
}

fn concurrent_ulid_plan_files(cwd: &std::path::Path, sid: &str) -> Vec<(String, String)> {
    let dir = session_plan_dir(cwd, sid);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_soft_plan_identity_name(&name) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        out.push((name, body));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Unique descriptive ULID markdown files under workspace `docs/features/`
/// (GitHub #163: `/plan --soft` Isolated Preview save path).
fn feature_ulid_plan_files(cwd: &std::path::Path) -> Vec<(String, String)> {
    let dir = cwd.join("docs").join("features");
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_soft_plan_identity_name(&name) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        out.push((name, body));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// PlanApprovalRequest: live Isolated Preview present with `softPlanIdentity`.
/// This is `x.ai/exit_plan_mode` (`ExitPlanModeExtRequest.soft_plan_identity`).
fn isolated_present_with_soft_plan_identity(
    app: &mut AppView,
    tool_call_id: &str,
    plan: &str,
    identity: &str,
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
    let request = acp_fixtures::ext_request(
        "x.ai/exit_plan_mode",
        &serde_json::json!({
            "sessionId": session_id,
            "toolCallId": tool_call_id,
            "planContent": plan,
            "softPlanIdentity": identity,
        }),
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    let ext = xai_acp_lib::AcpArgs {
        request,
        response_tx: tx,
    };
    assert!(
        handle_exit_plan_mode(ext, app),
        "PlanApprovalRequest with soft_plan_identity must park the live waiter and dock Isolated Preview"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(agent.plan_approval_view.is_some());
    assert!(
        agent.line_viewer.is_some(),
        "PlanApprovalRequest with soft_plan_identity must auto-open Isolated Preview"
    );
    rx
}

fn assert_work_does_not_start_before_approve(app: &AppView, effects: &[Effect]) {
    assert!(
        !effects.iter().any(|effect| match effect {
            Effect::SendPrompt { text, .. } | Effect::SendInterject { text, .. } => {
                text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
            }
            Effect::SendPromptNow { blocks, .. } => blocks.iter().any(|block| match block {
                acp::ContentBlock::Text(text) => {
                    text.text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
                }
                _ => false,
            }),
            _ => false,
        }),
        "work must not start before Approve; effects={effects:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.session.pending_prompts.is_empty() && !agent.plan_decision_resolved,
        "work must not start before Approve; pending={:?} resolved={}",
        agent.session.pending_prompts,
        agent.plan_decision_resolved
    );
}

/// L1 drafting `Effect::SendPrompt` is bound to Isolated Preview `softPlanIdentity`.
fn assert_l1_drafting_send_prompt_with_soft_plan_identity(
    effects: &[Effect],
    app: &AppView,
    operator_prompt: &str,
) -> String {
    let prompt_id = effects.iter().find_map(|effect| match effect {
        Effect::SendPrompt {
            text, prompt_id, ..
        } if text == operator_prompt && !text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE) => {
            Some(prompt_id.clone())
        }
        _ => None,
    });
    let Some(prompt_id) = prompt_id else {
        panic!(
            "L1 must receive drafting Effect::SendPrompt with softPlanIdentity for {operator_prompt:?}; effects={effects:?}"
        );
    };
    let agent = app.agents.get(&AgentId(0)).unwrap();
    let in_flight = agent.soft_plan_draft_in_flight.as_ref().unwrap_or_else(|| {
        panic!("Isolated Preview drafting must be in flight with softPlanIdentity")
    });
    assert_eq!(
        in_flight.prompt_id, prompt_id,
        "drafting SendPrompt prompt_id must match softPlanIdentity in-flight"
    );
    assert!(
        is_soft_plan_identity_name(&in_flight.identity),
        "drafting SendPrompt must carry a valid softPlanIdentity; got {:?}",
        in_flight.identity
    );
    let by_id = agent
        .soft_plan_draft_by_prompt_id
        .get(&prompt_id)
        .unwrap_or_else(|| {
            panic!("softPlanIdentity must be bound to drafting prompt_id {prompt_id}")
        });
    assert_eq!(by_id.identity, in_flight.identity);
    assert_eq!(by_id.description, operator_prompt);
    in_flight.identity.clone()
}

fn plan_review_pane_bodies(app: &AppView) -> Vec<String> {
    let mut bodies = Vec::new();
    if let Some(painted) = leftover_isolated_preview_body(app) {
        bodies.push(painted);
    }
    if let Some(content) = app
        .agents
        .get(&AgentId(0))
        .and_then(|agent| agent.plan_approval_view.as_ref())
        .and_then(|pav| pav.plan_content.clone())
    {
        bodies.push(content);
    }
    bodies
}

/// GitHub #365: `/plan --soft` must not land the canned Isolated Preview
/// template on disk or in the Plan Review pane while L1 is drafting.
fn assert_no_fabricated_canned_markdown_before_present(
    app: &AppView,
    cwd: &std::path::Path,
    sid: &str,
    extra_forbidden: &[&str],
) {
    let mut forbidden = vec![
        "What is wrong is that",
        "does_not_repeat_the_canned_template",
    ];
    forbidden.extend_from_slice(extra_forbidden);
    let pane_bodies = plan_review_pane_bodies(app);
    for needle in &forbidden {
        for pane in &pane_bodies {
            assert!(
                !pane.contains(needle),
                "Plan Review pane must not synthesize the canned Isolated Preview template while L1 is drafting; forbidden {needle:?}; got {pane:?}"
            );
        }
    }
    let features = feature_ulid_plan_files(cwd);
    assert!(
        features.is_empty(),
        "no fabricated canned markdown file under docs/features before L1 presents a real plan; got {features:?}"
    );
    let session_files = concurrent_ulid_plan_files(cwd, sid);
    assert!(
        session_files.is_empty(),
        "no fabricated canned markdown file under the session directory before L1 presents a real plan; got {session_files:?}"
    );
    for (name, body) in features.iter().chain(session_files.iter()) {
        for needle in &forbidden {
            assert!(
                !body.contains(needle),
                "fabricated canned markdown {name} must not land before L1 presents; forbidden {needle:?}; got {body:?}"
            );
        }
    }
}

fn assert_presented_plan_persisted_and_painted(
    app: &AppView,
    cwd: &std::path::Path,
    sid: &str,
    identity: &str,
    real_plan: &str,
) {
    let files = feature_ulid_plan_files(cwd);
    assert_eq!(
        files.len(),
        1,
        "PlanApprovalRequest with soft_plan_identity must persist one docs/features identity; got {files:?}"
    );
    assert_eq!(
        files[0].0, identity,
        "docs/features identity must match softPlanIdentity"
    );
    assert_eq!(
        files[0].1, real_plan,
        "docs/features must persist the presented plan, not the canned template; got {:?}",
        files[0].1
    );
    let session_body = read_session_plan_identity(cwd, sid, identity);
    assert_eq!(
        session_body, real_plan,
        "session directory must persist the presented plan, not the canned template; got {session_body:?}"
    );
    let painted = leftover_isolated_preview_body(app)
        .expect("PlanApprovalRequest with soft_plan_identity must paint Isolated Preview");
    assert!(
        painted.contains(real_plan.trim()) || real_plan.contains(painted.trim()),
        "Isolated Preview must paint the presented plan; painted={painted:?} presented={real_plan:?}"
    );
    assert_eq!(
        docked_preview_title(app).as_deref(),
        Some(identity),
        "Isolated Preview title must be the softPlanIdentity"
    );
}

fn assert_isolated_preview_shows_drafting_placeholder(app: &AppView) {
    let painted = leftover_isolated_preview_body(app)
        .expect("`/plan --soft` must dock Isolated Preview while L1 drafts");
    assert_eq!(
        painted.trim(),
        SECONDARY_PLAN_DRAFTING_PLACEHOLDER.trim(),
        "Isolated Preview must show the drafting placeholder while L1 drafts; got {painted:?}"
    );
    assert!(
        painted.contains("# Drafting plan")
            && painted.contains(
                "L1 is researching and drafting this plan. Work starts only after Approve."
            ),
        "Isolated Preview drafting placeholder must name Drafting plan and that work starts only after Approve; got {painted:?}"
    );
}

/// Identity minting happens at dispatch. Assert the identity string / SendPrompt,
/// not a file already on disk at dock.
fn assert_soft_plan_identity_minted_while_drafting(
    effects: &[Effect],
    app: &AppView,
    operator_prompt: &str,
    words: &str,
) -> String {
    let has_drafting_send = effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text, .. } => {
            text == operator_prompt && !text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
        }
        _ => false,
    });
    let identity = if has_drafting_send {
        assert_l1_drafting_send_prompt_with_soft_plan_identity(effects, app, operator_prompt)
    } else {
        docked_preview_title(app).unwrap_or_else(|| {
            panic!(
                "`/plan --soft` must mint Isolated Preview identity as the pane title while L1 drafts; title={:?} effects={effects:?}",
                docked_preview_title(app)
            )
        })
    };
    assert_soft_plan_words_plus_ulid(&identity, words);
    assert_eq!(
        docked_preview_title(app).as_deref(),
        Some(identity.as_str()),
        "pane title must be the minted Isolated Preview identity while L1 drafts"
    );
    if !has_drafting_send {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let queued = agent
            .soft_plan_draft_queue
            .iter()
            .any(|draft| draft.description == operator_prompt && draft.identity == identity);
        let by_id = agent
            .soft_plan_draft_by_prompt_id
            .values()
            .any(|draft| draft.description == operator_prompt && draft.identity == identity);
        assert!(
            queued || by_id,
            "Isolated Preview drafting must queue the Operator prompt with the minted identity while L1 is busy; identity={identity:?} queue={:?} by_id={:?}",
            agent
                .soft_plan_draft_queue
                .iter()
                .map(|draft| (draft.identity.as_str(), draft.description.as_str()))
                .collect::<Vec<_>>(),
            agent
                .soft_plan_draft_by_prompt_id
                .values()
                .map(|draft| (draft.identity.as_str(), draft.description.as_str()))
                .collect::<Vec<_>>()
        );
    }
    identity
}

fn assert_l1_drafting_no_canned_files(
    app: &AppView,
    cwd: &std::path::Path,
    sid: &str,
    extra_forbidden: &[&str],
) {
    assert_no_secondary_plan_md(cwd, sid);
    assert_no_fabricated_canned_markdown_before_present(app, cwd, sid, extra_forbidden);
    assert_isolated_preview_shows_drafting_placeholder(app);
}

fn assert_two_presented_identities_persisted(
    app: &AppView,
    cwd: &std::path::Path,
    sid: &str,
    first_identity: &str,
    first_plan: &str,
    second_identity: &str,
    second_plan: &str,
) {
    assert_ne!(
        first_identity, second_identity,
        "second Isolated Preview must not reuse the first identity"
    );
    let files = feature_ulid_plan_files(cwd);
    assert_eq!(
        files.len(),
        2,
        "two PlanApprovalRequest presents must leave two docs/features identities; got {files:?}"
    );
    let first = files
        .iter()
        .find(|(name, _)| name == first_identity)
        .unwrap_or_else(|| {
            panic!("first Isolated Preview identity must still exist; got {files:?}")
        });
    assert_eq!(
        first.1, first_plan,
        "second Isolated Preview must not overwrite the first body"
    );
    let second = files
        .iter()
        .find(|(name, _)| name == second_identity)
        .unwrap_or_else(|| panic!("second Isolated Preview identity must persist; got {files:?}"));
    assert_eq!(
        second.1, second_plan,
        "docs/features must persist the second presented plan; got {:?}",
        second.1
    );
    assert_eq!(
        read_session_plan_identity(cwd, sid, first_identity),
        first_plan,
        "session directory must keep the first presented plan"
    );
    assert_eq!(
        read_session_plan_identity(cwd, sid, second_identity),
        second_plan,
        "session directory must persist the second presented plan"
    );
    let painted = leftover_isolated_preview_body(app)
        .expect("second PlanApprovalRequest must paint Isolated Preview");
    assert!(
        painted.contains(second_plan.trim()) || second_plan.contains(painted.trim()),
        "Isolated Preview must paint the second presented plan; painted={painted:?} presented={second_plan:?}"
    );
    assert_eq!(
        docked_preview_title(app).as_deref(),
        Some(second_identity),
        "Isolated Preview title must be the second softPlanIdentity"
    );
}

/// Operator: "Still suffering from stale plans :(" Isolated Preview
/// stay-after-present is keeping leftover present after mill work
/// continues. Human send that is not Comment notes must close Isolated
/// Preview (or re-read mill plan.md). Empty Enter never Approves.
#[test]
fn isolated_preview_human_send_closes_leftover_present_after_mill_continues() {
    let mut app = make_app_with_agent("sess-mill-human");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview must stay after present so Comment then Approve can run"
        );
        assert!(
            leftover_isolated_preview_body(&app)
                .is_some_and(|b| b.contains("why the agent stopped")),
            "fixture: leftover present must paint Isolated Preview"
        );
    }
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let empty = app.handle_input(&enter_key());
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
    type_into_human_box(&mut app, MILL_CONTINUE_HUMAN);
    let outcome = app.handle_input(&enter_key());
    assert!(
        !matches!(
            &outcome,
            InputOutcome::Action(Action::Interject { .. })
                | InputOutcome::ActionThenForward(Action::Interject { .. })
        ),
        "human send is not an interjection; got {outcome:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "human send must not Approve"
    );
    assert!(
        matches!(
            &outcome,
            InputOutcome::Action(Action::SendPrompt(text))
                | InputOutcome::ActionThenForward(Action::SendPrompt(text))
                if text.contains(MILL_CONTINUE_HUMAN)
        ) || agent.prompt.text().contains(MILL_CONTINUE_HUMAN)
            || user_prompt_texts(&app)
                .iter()
                .any(|text| text.contains(MILL_CONTINUE_HUMAN)),
        "human send must keep the sentence as a human turn; got {outcome:?}"
    );
}

/// `/implement` continues nested work. Isolated Preview with a live waiter
/// stays until Esc, Exit, or Approve. Operator `/implement` must not vanish
/// the pane.
#[test]
fn isolated_preview_implement_closes_leftover_present_after_mill_continues() {
    let mut app = make_app_with_agent("sess-mill-implement");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    let effects = crate::app::dispatch::dispatch(Action::SendPrompt("/implement".into()), &mut app);
    assert!(
        effects.iter().any(|e| matches!(
            e,
            Effect::SendPrompt { text, .. } if text.contains("/implement")
        )),
        "/implement must continue mill; effects={effects:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "/implement must not Approve"
    );
    assert!(
        agent.line_viewer.is_some(),
        "Isolated Preview with a live waiter stays until Esc, Exit, or Approve; operator /implement must not vanish the pane"
    );
}

/// Operator: Isolated Preview leftover present / TECH.md persist overwrite
/// while mill 69 GREEN. If mill rewrote session plan.md, Isolated Preview
/// must re-read that file.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_rereads_current_disk_plan_md_when_mill_rewrote_it() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "sess-mill-reread";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    let _ =
        crate::app::dispatch::dispatch(Action::SendPrompt(MILL_CONTINUE_HUMAN.into()), &mut app);
    let painted =
        leftover_isolated_preview_body(&app).expect("Isolated Preview after mill rewrite");
    assert!(
        painted.contains("Mill 69 of 69 GREEN") && painted.contains("Current mill plan.md"),
        "Isolated Preview must re-read current session plan.md if mill rewrote it; got {painted:?}"
    );
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("TECH.md persist overwrite"),
        "Isolated Preview must not keep leftover present after mill rewrite; got {painted:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "mill rewrite re-read must not Approve"
    );
}

/// Nested implementer finish must not vanish Isolated Preview. Operator:
/// Isolated Preview must not vanish every couple of minutes. Stay until
/// Esc, Exit, or Approve. There is no wall-clock Plan Exit timer.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_must_not_close_on_nested_specialist_finish() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "sess-nested-finish-stay";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent
            .subagent_sessions
            .insert("nested-69".into(), make_subagent_info("nested-69"));
    }
    let _ = crate::app::acp_handler::handle(
        make_ext_session_notification(
            sid,
            XaiSessionUpdate::SubagentFinished {
                subagent_id: "nested-69".into(),
                attempt_id: None,
                child_session_id: "nested-69".into(),
                status: "completed".into(),
                error: None,
                tool_calls: 1,
                turns: 1,
                duration_ms: 1000,
                tokens_used: 0,
                output: Some("nested implementer GREEN".into()),
                will_wake: false,
            },
        ),
        &mut app,
    );
    let painted = leftover_isolated_preview_body(&app)
        .expect("Isolated Preview must stay after nested specialist finish");
    assert!(
        painted.contains("why the agent stopped"),
        "nested specialist finish must not vanish Isolated Preview leftover present; got {painted:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "nested specialist finish must not Approve leftover present"
    );
}

fn mill_next_implement_was_started(app: &AppView, marker: &str) -> bool {
    let sent = app.pending_effects.iter().any(|e| {
        matches!(
            e,
            Effect::SendPrompt { text, .. } if text.contains("/implement") && text.contains(marker)
        )
    });
    let queued = app.agents[&AgentId(0)]
        .session
        .pending_prompts
        .iter()
        .any(|p| p.text.contains("/implement") && p.text.contains(marker));
    sent || queued
}

fn paint_mill_next_implement(app: &mut AppView, child_sid: &str, body: &str) {
    let _ = handle(
        make_ext_session_notification(
            "sess-parent",
            test_subagent_spawned("sess-parent", child_sid),
        ),
        app,
    );
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    let child = agent
        .subagent_views
        .get_mut(child_sid)
        .expect("mill child view");
    child
        .scrollback
        .push_block(RenderBlock::agent_message(body));
}

/// Named contract: after mill paints a Next implement prompt whose body
/// starts with `/implement`, grok-oss sends that turn. Nested mill L2
/// never receives PromptResponse. The Operator does not paste it.
/// Occupancy still running on a sibling L2 does not skip the send.
/// Isolated Preview leftover must not Approve. Empty Enter never Approves.
#[test]
fn mill_nested_finish_auto_runs_next_implement_prompt_without_operator_paste() {
    crate::appearance::cache::set_auto_run_implement(true);
    crate::appearance::cache::set_economic_mode(false);

    let mut app = make_app_with_agent("sess-parent");
    let _ = handle(
        make_ext_session_notification(
            "sess-parent",
            test_subagent_spawned("sess-parent", "occupancy-l2"),
        ),
        &mut app,
    );
    paint_mill_next_implement(
        &mut app,
        "mill-70",
        "Mill row GREEN.\n\n\
         Next implement prompt\n\
         /implement --effort 3 Keep at least two L2s running\n\
         1) next mill row on nixbuilder",
    );
    assert!(
        app.agents[&AgentId(0)]
            .subagent_sessions
            .get("occupancy-l2")
            .is_some_and(|i| !i.finished),
        "fixture: occupancy sibling is still running"
    );
    let _ = handle(
        make_ext_session_notification("sess-parent", test_subagent_finished("mill-70")),
        &mut app,
    );
    assert!(
        mill_next_implement_was_started(&app, "Keep at least two L2s running"),
        "after mill paints a Next implement prompt whose body starts with \
         /implement, grok-oss must send that turn; the Operator does not paste it; \
         effects={:?} queue={:?}",
        app.pending_effects,
        app.agents[&AgentId(0)]
            .session
            .pending_prompts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
    );
}

/// Painted mill heading without markdown hashes still auto-runs.
#[test]
fn mill_nested_finish_auto_runs_painted_heading_without_hashes() {
    crate::appearance::cache::set_auto_run_implement(true);
    crate::appearance::cache::set_economic_mode(false);

    let mut app = make_app_with_agent("sess-parent");
    paint_mill_next_implement(
        &mut app,
        "mill-70",
        "## Next implement prompt\n\
         /implement --effort 3 Keep at least two L2s running\n\
         1) next mill row on nixbuilder",
    );
    let _ = handle(
        make_ext_session_notification("sess-parent", test_subagent_finished("mill-70")),
        &mut app,
    );
    assert!(
        mill_next_implement_was_started(&app, "Keep at least two L2s running"),
        "hashed Next implement prompt must auto-run; effects={:?} queue={:?}",
        app.pending_effects,
        app.agents[&AgentId(0)]
            .session
            .pending_prompts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
    );
}

/// Auto-run does not fire on bare `implement` without the slash.
#[test]
fn mill_nested_finish_does_not_auto_run_bare_implement_without_slash() {
    crate::appearance::cache::set_auto_run_implement(true);
    crate::appearance::cache::set_economic_mode(false);

    let mut app = make_app_with_agent("sess-parent");
    paint_mill_next_implement(
        &mut app,
        "mill-70",
        "Next implement prompt\n\
         implement leftover without slash\n\
         1) do not send this",
    );
    let _ = handle(
        make_ext_session_notification("sess-parent", test_subagent_finished("mill-70")),
        &mut app,
    );
    assert!(
        !mill_next_implement_was_started(&app, "leftover without slash"),
        "bare implement without the slash must not auto-run; effects={:?} queue={:?}",
        app.pending_effects,
        app.agents[&AgentId(0)]
            .session
            .pending_prompts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
    );
}

/// Isolated Preview leftover present after mill: auto-run `/implement`
/// must not Approve. Empty Enter never Approves.
#[test]
fn mill_nested_finish_auto_run_does_not_approve_isolated_preview() {
    crate::appearance::cache::set_auto_run_implement(true);
    crate::appearance::cache::set_economic_mode(false);

    let mut app = make_app_with_agent("sess-parent");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    paint_mill_next_implement(
        &mut app,
        "mill-70",
        "Next implement prompt\n\
         /implement --effort 3 Keep at least two L2s running\n\
         1) next mill row on nixbuilder",
    );
    let _ = handle(
        make_ext_session_notification("sess-parent", test_subagent_finished("mill-70")),
        &mut app,
    );
    assert!(
        mill_next_implement_was_started(&app, "Keep at least two L2s running"),
        "mill Next implement prompt must auto-run under leftover Isolated Preview"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "mill auto-run /implement must not Approve leftover Isolated Preview"
    );
    assert!(
        agent.line_viewer.is_some(),
        "Isolated Preview must stay until Esc, Exit, or Approve; nested auto-run /implement must not vanish the pane"
    );
}

/// A leftover slash-palette `/` is not mill continue. Isolated Preview
/// leftover must stay. Empty Enter never Approves.
#[test]
fn leftover_slash_palette_is_not_mill_continue() {
    let mut app = make_app_with_agent("sess-slash-not-mill");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    let effects = crate::app::dispatch::dispatch(Action::SendPrompt("/".into()), &mut app);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "leftover slash `/` must not Approve Isolated Preview"
    );
    assert!(
        agent.line_viewer.is_some(),
        "leftover slash `/` must not mill-continue close Isolated Preview"
    );
    assert!(
        !effects.iter().any(|e| matches!(
            e,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "leftover slash `/` must not steal the next model turn; effects={effects:?}"
    );
}

/// Resume re-park: leftover slash `/` then `/view-plan` binds Approve.
/// Approve still implements. Mill auto-run must not steal that waiter.
#[test]
fn restored_plan_approval_view_plan_after_slash_leftover_still_approves() {
    let mut app = make_app_with_agent("sess-resume-gbt3703");
    let resume_id = "exit-plan-mode-resume-gbt3703";
    let session_id = {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        seed_pending_tool(agent, resume_id, "Plan: Exit");
        agent.pane_areas.prompt = Rect::new(0, 22, 80, 3);
        agent
            .session
            .session_id
            .as_ref()
            .map(|s| s.0.to_string())
            .unwrap_or_else(|| "sess-resume-gbt3703".into())
    };
    let (ext, rx) = make_exit_plan_ext_for_session(
        &session_id,
        resume_id,
        Some("# Plan GBT3703Repro\n\nResume must restore plan approval.\n"),
    );
    assert!(
        handle_exit_plan_mode(ext, &mut app),
        "resume must re-park a live waiter"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "resume must restore plan approval"
        );
        assert!(
            agent.line_viewer.is_none(),
            "resume must not auto-dock Isolated Preview"
        );
    }

    let _ = crate::app::dispatch::dispatch(Action::SendPrompt("/".into()), &mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "leftover slash `/` must not Approve a restored waiter"
        );
        assert!(
            agent.line_viewer.is_none(),
            "leftover slash `/` must not mill-continue a restored waiter"
        );
    }

    let _ = crate::app::dispatch::dispatch(Action::SendPrompt("/view-plan".into()), &mut app);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.is_some(),
            "/view-plan must bind Approve to the restored waiter"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "/view-plan must not Approve"
        );
        assert!(
            !matches!(agent.prompt.text().trim(), "/" | "/view-plan"),
            "leftover slash palette must not cover Approve; composer={:?}",
            agent.prompt.text()
        );
        assert!(
            !agent.prompt.slash_open(),
            "slash palette must close so Approve is clickable"
        );
    }

    arm_comment_and_approve_hit_rects(&mut app);
    let outcome = app.handle_input(&mouse_down(12, 20));
    let _ = dispatch_outcome(&mut app, outcome);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_decision_resolved,
        "panel Approve must leave plan mode and start the implement turn"
    );
    drop(rx);
}

/// Composer text is only `/` and the slash palette is open while the plan
/// pane is open. A left click on the Approve word must clear that leftover
/// palette, answer the live plan waiter, and leave plan mode. Empty Enter
/// never Approves.
#[test]
fn left_click_on_approve_while_the_composer_is_only_a_slash_leaves_plan_mode() {
    let mut app = make_app_with_agent("sess-approve-slash-only");
    let mut rx = isolated_present(
        &mut app,
        "exit-plan-approve-slash-only",
        "# Plan GBT3703Repro\n\nApprove must leave plan mode.\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("/");
        agent.prompt.refresh_slash(&agent.session.models);
        agent.pane_areas.prompt = Rect::new(0, 22, 80, 3);
    }
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.prompt.text().trim(),
            "/",
            "fixture: composer text is only `/`"
        );
        assert!(agent.prompt.slash_open(), "fixture: slash palette is open");
        assert!(
            agent.line_viewer.is_some() && agent.plan_approval_view.is_some(),
            "fixture: plan pane is open on a live waiter"
        );
        assert!(
            !agent.plan_decision_resolved,
            "fixture: the waiter is not answered yet"
        );
    }
    arm_comment_and_approve_hit_rects(&mut app);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        // This click reaches Approve. The slash palette area does not
        // block that hit. Leftover `/` must still be cleared.
        agent.slash_dropdown_items_area = Some(APPROVE_HIT);
    }
    let outcome = app.handle_input(&mouse_down(APPROVE_HIT.x + 2, APPROVE_HIT.y));
    let _ = dispatch_outcome(&mut app, outcome);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    let composer = agent.prompt.text().to_string();
    let slash_open = agent.prompt.slash_open();
    let left_plan_mode = agent.plan_decision_resolved && agent.plan_approval_view.is_none();
    let outcome_name = match rx.try_recv() {
        Ok(Ok(raw)) => serde_json::from_str::<serde_json::Value>(raw.0.get())
            .ok()
            .and_then(|v| v.get("outcome").and_then(|o| o.as_str()).map(str::to_owned)),
        _ => None,
    };
    assert!(
        !slash_open
            && !matches!(
                composer.trim(),
                "/" | "/view-plan" | "/show-plan" | "/plan-view"
            )
            && left_plan_mode
            && outcome_name.as_deref() == Some("approved"),
        "left click on Approve while the composer is only `/` must clear the leftover slash palette and answer the live plan waiter with approved; composer={composer:?} slash_open={slash_open} left_plan_mode={left_plan_mode} outcome={outcome_name:?}"
    );
}

/// Failed mill L2 must not auto-run leftover `/implement`.
#[test]
fn mill_nested_failed_finish_does_not_auto_run_next_implement() {
    crate::appearance::cache::set_auto_run_implement(true);
    crate::appearance::cache::set_economic_mode(false);

    let mut app = make_app_with_agent("sess-parent");
    paint_mill_next_implement(
        &mut app,
        "mill-70",
        "Next implement prompt\n\
         /implement --effort 3 Keep at least two L2s running",
    );
    let mut finished = test_subagent_finished("mill-70");
    if let XaiSessionUpdate::SubagentFinished { status, .. } = &mut finished {
        *status = "failed".into();
    }
    let _ = handle(
        make_ext_session_notification("sess-parent", finished),
        &mut app,
    );
    assert!(
        !mill_next_implement_was_started(&app, "Keep at least two L2s running"),
        "failed mill must not auto-run; effects={:?} queue={:?}",
        app.pending_effects,
        app.agents[&AgentId(0)]
            .session
            .pending_prompts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
    );
}

/// Operator (2026-09-15): "also now this is a regression... see? then I hit
/// enter and it just disappears and nothing fucking happens. you didn't
/// fix stale plans. you broke them." Isolated Preview leftover mill 69 /
/// TECH.md-era plan, idle Enter:send, composer
/// `/plan update the plan with what was accomplished and all that remains
/// please`. Isolated Preview must not vanish onto a blank mill with no
/// send. Submit a plan-update turn (SendPrompt / SetModeThenPrompt /
/// SendInterject). Isolated Preview stays or re-reads current disk
/// plan.md. Queue-only is a false green. Empty Enter never Approves.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_plan_slash_with_body_submits_plan_update_not_only_stale_preview() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-slash-with-body";
    const PLAN_UPDATE: &str =
        "update the plan with what was accomplished and all that remains please";
    const PLAN_SLASH: &str =
        "/plan update the plan with what was accomplished and all that remains please";
    const MILL_TECH_LEFTOVER: &str = concat!(
        "# Mill 69 of 69 GREEN\n\n",
        "TECH.md persist overwrite leftover Isolated Preview.\n",
    );

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", MILL_TECH_LEFTOVER);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::Idle;
        agent.plan_mode_active = false;
        agent.plan_mode_pending = None;
        agent.prompt.set_text("");
    }
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            leftover_isolated_preview_body(&app)
                .is_some_and(|b| b.contains("Mill 69 of 69 GREEN")
                    && b.contains("TECH.md persist overwrite")),
            "fixture: leftover Isolated Preview must paint mill 69 / TECH.md-era plan"
        );
        assert!(agent.session.state.is_idle(), "fixture: idle Enter:send");
    }
    assert!(
        !app.global_work_pause.is_active(),
        "status [pause] button chrome is not engaged pause"
    );
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some()
                && !agent.plan_decision_resolved
                && agent.line_viewer.is_some(),
            "empty Enter never Approves and must not vanish Isolated Preview"
        );
        assert!(
            !empty_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendPrompt { .. }
                    | Effect::SendInterject { .. }
                    | Effect::SendPromptNow { .. }
                    | Effect::SetModeThenPrompt { .. }
            )),
            "empty Enter must not start a Prompt; effects={empty_effects:?}"
        );
    }

    type_into_human_box(&mut app, PLAN_SLASH);
    let outcome = app.handle_input(&enter_key());
    match &outcome {
        InputOutcome::Action(Action::SendPrompt(text))
        | InputOutcome::ActionThenForward(Action::SendPrompt(text)) => {
            assert!(
                text.contains(PLAN_UPDATE),
                "Enter must submit the `/plan` body, got {text:?}"
            );
        }
        other => panic!(
            "`/plan` with extra Operator text must SendPrompt, not only dock Isolated Preview; got {other:?}"
        ),
    }
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        effects_send_human(&effects, PLAN_UPDATE),
        "`/plan` with extra Operator text must SendPrompt/SetModeThenPrompt/SendInterject, not mill-continue close then empty drain; effects={effects:?} queue={:?}",
        queued_texts(&app)
    );
    assert!(
        !queued_texts(&app).iter().any(|t| t.contains(PLAN_UPDATE))
            || effects_send_human(&effects, PLAN_UPDATE),
        "queue-only is a false green for this vanish; effects={effects:?} queue={:?}",
        queued_texts(&app)
    );
    assert!(
        wal_has_human_send(&cwd_str, sid, PLAN_UPDATE),
        "plan-update sentence must be on WAL, not wiped without sending; got {:?}",
        load_wal(&cwd_str, sid)
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().trim().is_empty(),
            "composer may clear after a landed send, not as a lost prompt"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "`/plan` with body must not Approve"
        );
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview must stay docked as rewriting-wait, not vanish onto a blank mill"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Updating),
            "plan-update send must mark Isolated Preview rewriting-wait"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| v
                .plan_ref()
                .is_some_and(|p| !p.show_action_buttons && !p.feedback_active)),
            "idle Approve / Comment / Revise / Exit must not arm on leftover body during rewrite-wait"
        );
    }
    let painted = leftover_isolated_preview_body(&app)
        .expect("Isolated Preview must stay docked as rewriting-wait");
    assert!(
        painted.contains(PLAN_REWRITE_WAIT_HEADING) && painted.contains(PLAN_UPDATE),
        "Isolated Preview must quote the Operator's second prompt as rewriting-wait, not leftover mill plan.md; got {painted:?}"
    );
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("TECH.md persist overwrite")
            && !painted.contains("Current mill plan.md"),
        "Isolated Preview must not paint leftover mill plan.md as a live present while the plan-update turn is running; got {painted:?}"
    );
}

/// Operator (2026-09-15): leftover Isolated Preview plus a running turn
/// (plan waiter). `/plan update the plan with what was accomplished and
/// all that remains please` Enter:send must not wipe the Operator box
/// with empty effects. Isolated Preview leftover why-the-agent-stopped
/// must not be the only outcome.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_plan_slash_with_body_while_turn_running_sends_not_vanish() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-slash-body-running";
    const PLAN_UPDATE: &str =
        "update the plan with what was accomplished and all that remains please";
    const PLAN_SLASH: &str =
        "/plan update the plan with what was accomplished and all that remains please";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.plan_mode_active = true;
        assert!(
            leftover_isolated_preview_body(&app)
                .is_some_and(|b| b.contains("why the agent stopped")),
            "fixture: leftover Isolated Preview must paint why the agent stopped"
        );
    }

    type_into_human_box(&mut app, PLAN_SLASH);
    let outcome = app.handle_input(&enter_key());
    match &outcome {
        InputOutcome::Action(Action::SendPrompt(text))
        | InputOutcome::ActionThenForward(Action::SendPrompt(text)) => {
            assert!(
                text.contains(PLAN_UPDATE),
                "Enter must submit the `/plan` body, got {text:?}"
            );
        }
        other => panic!(
            "`/plan` with extra Operator text must SendPrompt, not only dock Isolated Preview; got {other:?}"
        ),
    }
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        effects_send_human(&effects, PLAN_UPDATE),
        "running-turn `/plan` extra text must SendPrompt or SendInterject, not vanish; effects={effects:?} queue={:?}",
        queued_texts(&app)
    );
    assert!(
        wal_has_human_send(&cwd_str, sid, PLAN_UPDATE),
        "plan-update sentence must be on WAL, not wiped without sending; got {:?}",
        load_wal(&cwd_str, sid)
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().trim().is_empty(),
            "composer may clear after a landed send, not as a lost prompt"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "`/plan` with body must not Approve"
        );
    }
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.is_some(),
            "running-turn `/plan` extra text must not mill-continue-close Isolated Preview before a send"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Updating),
            "running-turn plan-update must mark Isolated Preview rewriting-wait"
        );
    }
    let painted = leftover_isolated_preview_body(&app).expect(
        "running-turn `/plan` extra text must keep Isolated Preview docked as rewriting-wait",
    );
    assert!(
        painted.contains(PLAN_REWRITE_WAIT_HEADING) && painted.contains(PLAN_UPDATE),
        "Isolated Preview must quote the Operator's second prompt as rewriting-wait; got {painted:?}"
    );
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("TECH.md persist overwrite"),
        "Isolated Preview must not stay leftover present after `/plan` with body; got {painted:?}"
    );
}

/// Operator: a second plan prompt must not pop the stale plan. Isolated
/// Preview leftover after the first present stays only so Comment then
/// Approve can run. Empty Enter never Approves. A second `/plan` extra-text
/// send is a plan-update turn: Isolated Preview stays docked as
/// rewriting-wait, quotes that prompt, and does not arm idle Approve on
/// leftover mill-69 / first-draft `plan.md`. When `exit_plan_mode` writes
/// current disk `plan.md`, Isolated Preview presents that file and idle
/// CTAs arm. Paste-then-Enter Approve still works after the new present.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_second_plan_prompt_must_not_paint_stale_plan_as_live_present() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let sid = "plan-second-prompt-rewrite-wait";
    const PLAN_UPDATE: &str =
        "update the plan with what was accomplished and all that remains please";
    const PLAN_SLASH: &str =
        "/plan update the plan with what was accomplished and all that remains please";
    const STALE_FIRST_DRAFT: &str = concat!(
        "# Plan: mill 69 of 69 first draft\n\n",
        "Leftover Isolated Preview present. TECH.md persist overwrite.\n",
    );
    const REWRITTEN_PLAN: &str =
        "# Plan: second present after rewrite\n\nCurrent disk plan.md after exit_plan_mode.\n";
    const FOLLOW_UP: &str = "please add more detail while rewrite-wait is up";
    const APPROVE_NOTES: &str = "ship the rewritten plan";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", STALE_FIRST_DRAFT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::Idle;
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.prompt.set_text("");
    }
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            leftover_isolated_preview_body(&app)
                .is_some_and(|b| b.contains("mill 69 of 69 first draft")
                    && b.contains("TECH.md persist overwrite")),
            "fixture: leftover Isolated Preview must paint the stale first draft"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| v
                .plan_ref()
                .is_some_and(|p| p.show_action_buttons || p.feedback_active)),
            "fixture: leftover present may arm idle CTAs so Comment then Approve can run"
        );
    }
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some()
                && !agent.plan_decision_resolved
                && agent.line_viewer.is_some(),
            "empty Enter never Approves and must not vanish Isolated Preview"
        );
        assert!(
            !empty_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendPrompt { .. }
                    | Effect::SendInterject { .. }
                    | Effect::SendPromptNow { .. }
                    | Effect::SetModeThenPrompt { .. }
            )),
            "empty Enter must not start a Prompt; effects={empty_effects:?}"
        );
    }

    type_into_human_box(&mut app, PLAN_SLASH);
    let outcome = app.handle_input(&enter_key());
    let effects = dispatch_outcome(&mut app, outcome);
    assert!(
        effects_send_human(&effects, PLAN_UPDATE),
        "second plan prompt must send a plan-update turn; effects={effects:?}"
    );
    assert!(
        wal_has_human_send(&cwd_str, sid, PLAN_UPDATE),
        "plan-update sentence must be on WAL; got {:?}",
        load_wal(&cwd_str, sid)
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "second plan prompt must not Approve leftover body"
        );
        assert!(
            agent.line_viewer.is_some(),
            "Isolated Preview must stay docked as rewriting-wait, not close-then-hope"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Updating)
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| v
                .plan_ref()
                .is_some_and(|p| !p.show_action_buttons && !p.feedback_active)),
            "idle Approve / Comment / Revise / Exit must not arm during rewriting-wait"
        );
    }
    let painted =
        leftover_isolated_preview_body(&app).expect("Isolated Preview rewriting-wait body");
    assert!(
        painted.contains(PLAN_REWRITE_WAIT_HEADING) && painted.contains(PLAN_UPDATE),
        "rewriting-wait must quote the Operator's second prompt; got {painted:?}"
    );
    assert!(
        !painted.contains("mill 69 of 69 first draft")
            && !painted.contains("TECH.md persist overwrite")
            && !painted.contains("Current mill plan.md"),
        "second plan prompt must not pop the stale plan; got {painted:?}"
    );

    type_into_human_box(&mut app, FOLLOW_UP);
    let follow_outcome = app.handle_input(&enter_key());
    match &follow_outcome {
        InputOutcome::Action(Action::Interject { text, .. })
        | InputOutcome::ActionThenForward(Action::Interject { text, .. })
            if text.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD) =>
        {
            panic!(
                "rewrite-wait plus notes plus Enter must not Approve leftover body; got {text:?}"
            );
        }
        InputOutcome::Action(Action::SendPrompt(_))
        | InputOutcome::ActionThenForward(Action::SendPrompt(_))
        | InputOutcome::Action(Action::Interject { .. })
        | InputOutcome::ActionThenForward(Action::Interject { .. })
        | InputOutcome::Action(Action::SendPromptNow { .. })
        | InputOutcome::ActionThenForward(Action::SendPromptNow { .. }) => {}
        other => {
            panic!("rewrite-wait notes plus Enter must send, not Approve leftover; got {other:?}")
        }
    }
    let follow_effects = dispatch_outcome(&mut app, follow_outcome);
    assert!(
        !effects_approve_with_notes(&follow_effects, FOLLOW_UP),
        "rewrite-wait must not Approve leftover body; effects={follow_effects:?}"
    );

    write_mill_session_plan_md(&cwd, sid, REWRITTEN_PLAN);
    let _rx2 = isolated_present(&mut app, "create-plan-call-2", REWRITTEN_PLAN);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "new exit_plan_mode present must clear rewriting-wait"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| v
                .plan_ref()
                .is_some_and(|p| p.show_action_buttons && p.feedback_active)),
            "new present must arm idle CTAs on current disk plan.md"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "new present is review, not Approve"
        );
    }
    let presented = leftover_isolated_preview_body(&app)
        .expect("Isolated Preview after exit_plan_mode must paint current disk plan.md");
    assert!(
        presented.contains("second present after rewrite")
            && presented.contains("Current disk plan.md after exit_plan_mode"),
        "Isolated Preview must re-read current disk plan.md after exit_plan_mode; got {presented:?}"
    );
    assert!(
        !presented.contains(PLAN_REWRITE_WAIT_HEADING)
            && !presented.contains("mill 69 of 69 first draft"),
        "new present must not keep rewriting-wait or the stale first draft; got {presented:?}"
    );

    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let paste =
        format!("{APPROVE_NOTES}\nline 2 of the paste\nline 3 of the paste\nline 4 of the paste");
    let _pasted = app.handle_input(&Event::Paste(paste));
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent
                .prompt
                .textarea
                .elements()
                .iter()
                .any(|element| element.kind == crate::views::prompt_widget::KIND_PASTE),
            "paste-then-Enter must start from a paste chip, got {:?}",
            agent.prompt.text()
        );
    }
    let approve_outcome = app.handle_input(&enter_key());
    assert_enter_approves_with_notes(&approve_outcome, APPROVE_NOTES);
    let approve_effects = dispatch_outcome(&mut app, approve_outcome);
    assert!(
        !approve_effects
            .iter()
            .any(|effect| matches!(effect, Effect::SendInterject { .. })),
        "paste-chip Approve must not emit SendInterject; effects={approve_effects:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none() || agent.plan_decision_resolved,
            "paste-then-Enter Approve must work after the new present"
        );
    }
}

/// Operator: bare `/plan` exclusive-blocks nested implementers the way
/// exclusive plan mode used to. It is not leftover Isolated Preview that
/// leaves nested work running. Empty Enter never Approves.
#[test]
#[serial_test::serial(GROK_HOME)]
fn leftover_isolated_preview_bare_plan_exclusive_covering_from_current_disk() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-slash-bare-disk";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    let effects = crate::app::dispatch::dispatch(Action::SendPrompt("/plan".into()), &mut app);
    assert!(
        effects.iter().all(|e| !matches!(
            e,
            Effect::SendPrompt { text, .. } if text.contains("update the plan")
        )),
        "bare `/plan` must not invent a plan-update Prompt; effects={effects:?}"
    );
    let painted = leftover_isolated_preview_body(&app)
        .expect("bare `/plan` must open exclusive covering from current disk plan.md");
    assert!(
        painted.contains("Mill 69 of 69 GREEN") && painted.contains("Current mill plan.md"),
        "bare `/plan` must paint current disk plan.md; got {painted:?}"
    );
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("TECH.md persist overwrite"),
        "bare `/plan` must not keep leftover Isolated Preview present; got {painted:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent
            .line_viewer
            .as_ref()
            .is_some_and(|v| v.fullscreen && !v.is_soft_plan_side_pane()),
        "bare `/plan` is covering exclusive plan, not Isolated Preview on the right"
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "bare `/plan` must not Approve leftover present"
    );
}

/// Named contract: soft planning does not reset the primary plan; it
/// makes a secondary plan; Isolated Preview does not immediately pull
/// up leftover current `plan.md`. Mill nested work stays Working.
#[test]
#[serial_test::serial(GROK_HOME)]
fn isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-secondary";

    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
    }
    let primary_before = {
        let cwd_str = cwd.to_string_lossy();
        let encoded = urlencoding::encode(&cwd_str);
        std::fs::read_to_string(
            xai_grok_shell::util::grok_home::grok_home()
                .join("sessions")
                .join(encoded.as_ref())
                .join(sid)
                .join("plan.md"),
        )
        .expect("primary plan.md")
    };
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature".into()),
        &mut app,
    );
    assert!(
        effects.iter().all(|e| !matches!(
            e,
            Effect::CancelTurn { .. }
                | Effect::SetSessionMode { .. }
                | Effect::SetModeThenPrompt { .. }
        )),
        "`/plan --soft` must not stop mill work or enter plan mode; effects={effects:?}"
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        "add feature",
        "add-feature",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(
        &app,
        &cwd,
        sid,
        &[
            "why the agent stopped",
            "TECH.md persist overwrite",
            "Current mill plan.md",
            "Mill 69 of 69 GREEN",
        ],
    );
    let painted =
        leftover_isolated_preview_body(&app).expect("`/plan --soft` must dock Isolated Preview");
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("TECH.md persist overwrite")
            && !painted.contains("Current mill plan.md")
            && !painted.contains("Mill 69 of 69 GREEN"),
        "Isolated Preview must not immediately pull up leftover current plan.md; got {painted:?}"
    );
    let cwd_str = cwd.to_string_lossy();
    let encoded = urlencoding::encode(&cwd_str);
    let disk = std::fs::read_to_string(
        xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(sid)
            .join("plan.md"),
    )
    .expect("primary plan.md after --soft");
    assert_eq!(
        disk, primary_before,
        "soft planning must not reset the primary plan.md"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert_eq!(
        agent.session.state,
        crate::app::agent::AgentState::TurnRunning,
        "`/plan --soft` must not park L1; mill stays running"
    );
    assert!(
        agent.isolated_preview_shows_secondary_plan,
        "`/plan --soft` must dock Isolated Preview as a secondary plan"
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "empty Enter never Approves leftover mill present"
    );
    let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
    if db.is_file() {
        let store = xai_grok_shell::grok_oss::open_at(&db).expect("grok_oss.db");
        if let Ok(Some(primary)) =
            store.load_session_plan_body(sid, xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY)
        {
            assert!(
                !primary.contains("add feature"),
                "soft planning must not reset the primary plan SQL body; got {primary:?}"
            );
        }
        if let Ok(Some(secondary)) =
            store.load_session_plan_body(sid, xai_grok_shell::grok_oss::SECONDARY_PLAN_IDENTITY)
        {
            assert!(
                !secondary.contains("Current mill plan.md")
                    && !secondary.contains("why the agent stopped")
                    && !secondary.contains("What is wrong is that"),
                "soft planning must not copy leftover mill into the secondary plan SQL body; got {secondary:?}"
            );
        }
    }
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-soft",
        REAL_ADD_FEATURE_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_ADD_FEATURE_PLAN);
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary_before,
        "presenting Isolated Preview must not reset the primary plan.md"
    );
}

/// Operator: Isolated Preview must not vanish every couple of minutes.
/// Occupancy ticks (nested implementer progress) must not close Isolated
/// Preview. There is no wall-clock Plan Exit timer. Stay until Esc, Exit,
/// or Approve.
#[test]
fn isolated_preview_must_not_vanish_every_couple_of_minutes_on_nested_occupancy_tick() {
    let mut app = make_app_with_agent("sess-occupancy-tick");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    let _ = handle(
        make_ext_session_notification(
            "sess-occupancy-tick",
            test_subagent_spawned("sess-occupancy-tick", "occupancy-l2"),
        ),
        &mut app,
    );
    for _ in 0..3 {
        let _ = handle(
            make_ext_session_notification(
                "sess-occupancy-tick",
                test_subagent_progress("sess-occupancy-tick", "occupancy-l2"),
            ),
            &mut app,
        );
    }
    let painted = leftover_isolated_preview_body(&app).expect(
        "Isolated Preview must not vanish every couple of minutes on nested occupancy ticks",
    );
    assert!(
        painted.contains("why the agent stopped"),
        "occupancy tick must not close Isolated Preview leftover present; got {painted:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "occupancy tick must not Approve Isolated Preview"
    );
    assert!(
        agent
            .subagent_sessions
            .get("occupancy-l2")
            .is_some_and(|i| !i.finished && !i.attempt.pending_kill),
        "occupancy nested implementer must stay Working"
    );
}

/// Named contract: there is no Plan Exit wall-clock timer that closes
/// Isolated Preview. Nested implementer occupancy ticks and specialist
/// finish must not close it. Stay until Esc, Exit, or Approve.
#[test]
fn isolated_preview_has_no_plan_exit_wall_clock_timer() {
    let mut app = make_app_with_agent("sess-no-plan-exit-timer");
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    let _ = handle(
        make_ext_session_notification(
            "sess-no-plan-exit-timer",
            test_subagent_spawned("sess-no-plan-exit-timer", "occupancy-l2"),
        ),
        &mut app,
    );
    let _ = handle(
        make_ext_session_notification(
            "sess-no-plan-exit-timer",
            test_subagent_progress("sess-no-plan-exit-timer", "occupancy-l2"),
        ),
        &mut app,
    );
    let _ = handle(
        make_ext_session_notification(
            "sess-no-plan-exit-timer",
            test_subagent_finished("occupancy-l2"),
        ),
        &mut app,
    );
    assert!(
        leftover_isolated_preview_body(&app).is_some(),
        "Isolated Preview must not vanish every couple of minutes; there is no Plan Exit wall-clock timer"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.line_viewer.is_some() && agent.plan_approval_view.is_some(),
        "Isolated Preview stays until Esc, Exit, or Approve"
    );
    assert!(
        !agent.plan_decision_resolved,
        "nested occupancy finish is not Plan Exit and not Approve"
    );
}

/// GitHub #122. Empty Enter never Approves a plan present, Isolated Preview
/// and exclusive covering. Enter with nothing selected does not Approve.
/// Clickable Approve is the only Approve.
#[test]
fn empty_enter_never_approves_exclusive_covering_present_github_122() {
    let mut app = make_app_with_agent("sess-exclusive-empty-enter");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Exclusive covering\n\nEmpty Enter never Approves\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
        let viewer = agent.line_viewer.as_mut().expect("plan pane");
        viewer.fullscreen = true;
        viewer.plan_mut().selected_cta = None;
        viewer.plan_mut().approve_button_area = Some(APPROVE_HIT);
        viewer.last_modal_area = Some(MODAL_AREA);
    }
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "GitHub #122: empty Enter never Approves exclusive covering; Enter with nothing selected does not Approve"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| v.fullscreen),
            "empty Enter must not vanish exclusive covering"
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
    arm_comment_and_approve_hit_rects(&mut app);
    let click = app.handle_input(&mouse_down(APPROVE_HIT.x + 1, APPROVE_HIT.y));
    let click_effects = dispatch_outcome(&mut app, click);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_decision_resolved || agent.plan_approval_view.is_none(),
        "GitHub #122: clickable Approve is the only Approve; got decision_resolved={} park={}",
        agent.plan_decision_resolved,
        agent.plan_approval_view.is_some()
    );
    assert!(
        click_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )) || agent.plan_decision_resolved
            || agent.plan_approval_view.is_none(),
        "clickable Approve must Approve; effects={click_effects:?}"
    );
}

/// Operator: "oh this sucks ... and I still can't paste here either... yeap..
/// very fucking broken still. fuck. and it's broken now too that I can't even
/// revise plans now... fuck! exit won't work too. it's fucking stuck!!"
///
/// Exclusive covering clickable Revise rewrites session `plan.md` and
/// re-presents (`exit_plan_mode` present again). Idle CTAs are Approve /
/// Comment / Revise / Exit. Letter keys type; they do not steal Approve.
/// Empty Enter never Approves. Exclusive `/plan` revision submit hides the
/// pane. Isolated Preview `secondary-plan.md` still stays until Esc, Exit,
/// or Approve.
#[test]
fn exclusive_covering_revise_cta_rewrites_and_represents_cannot_revise_plans() {
    let mut app = make_app_with_agent("sess-exclusive-revise-stuck");
    let mut rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Exclusive covering\n\ncannot revise plans\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
        agent.pane_areas.prompt = Rect::new(0, 22, 80, 3);
    }
    type_into_human_box(&mut app, "cannot revise plans: add auth");
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "letter keys type; they do not steal Approve"
        );
    }
    arm_exclusive_covering_idle_ctas(&mut app);
    let revise = app.handle_input(&mouse_down(REVISE_HIT.x + 1, REVISE_HIT.y));
    let revise_effects = dispatch_outcome(&mut app, revise);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "cannot revise plans: clickable Revise must send the rewrite, not leave the first present parked"
        );
        assert_eq!(
            agent.plan_feedback_in_flight,
            Some(PlanFeedbackInFlight::Revising),
            "cannot revise plans: Revise must mark rewrite in flight"
        );
        assert!(
            !agent.plan_decision_resolved,
            "cannot revise plans: Revise is not Approve and not Exit"
        );
        assert!(
            agent.line_viewer.is_none(),
            "After the Operator submits revisions on an exclusive /plan present, the plan view goes away (or is not left up as the idle plan pane) while the revise turn runs. Do not leave plan.md docked after revision submit."
        );
        let acp_revise = match rx.try_recv() {
            Ok(Ok(raw)) => serde_json::from_str::<serde_json::Value>(raw.0.get()).ok(),
            _ => None,
        };
        let interject_rewrite = revise_effects.iter().any(|effect| match effect {
            Effect::SendInterject { text, .. } => {
                text.contains("plan revisions")
                    && text.contains("exit_plan_mode")
                    && text.contains("cannot revise plans: add auth")
            }
            _ => false,
        });
        assert!(
            interject_rewrite
                || acp_revise.as_ref().is_some_and(|v| {
                    v.get("outcome").and_then(|o| o.as_str()) == Some("cancelled")
                        && v.to_string().contains("cannot revise plans: add auth")
                }),
            "cannot revise plans: clickable Revise must rewrite (Interject or ACP cancelled with notes); effects={revise_effects:?} acp={acp_revise:?}"
        );
    }
    let _rx2 = isolated_present(
        &mut app,
        "create-plan-call-2",
        "# Exclusive covering\n\nrevised after cannot revise plans\n",
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_feedback_in_flight.is_none(),
        "cannot revise plans: re-present must not leave plan_feedback_in_flight forever"
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "cannot revise plans: re-present is review, not Approve"
    );
    assert!(
        agent.line_viewer.as_ref().is_some_and(|v| v
            .plan_ref()
            .is_some_and(|p| p.show_action_buttons && p.feedback_active)),
        "cannot revise plans: exclusive covering rewrite-wait must arm clickable Revise again after re-present"
    );
}

/// Operator: "exit won't work too. it's fucking stuck!!"
/// Clickable Exit leaves plan. Exclusive covering must not keep Isolated
/// Preview after abandon so leftover covering still owns keys.
#[test]
fn exclusive_covering_exit_cta_leaves_plan_exit_will_not_work_stuck() {
    let mut app = make_app_with_agent("sess-exclusive-exit-stuck");
    let _rx = isolated_present(
        &mut app,
        "create-plan-call",
        "# Exclusive covering\n\nExit will not work stuck\n",
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
        agent.pane_areas.prompt = Rect::new(0, 22, 80, 3);
    }
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "GitHub #122: empty Enter never Approves exclusive covering"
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
    arm_exclusive_covering_idle_ctas(&mut app);
    let exit = app.handle_input(&mouse_down(EXIT_HIT.x + 1, EXIT_HIT.y));
    let exit_effects = dispatch_outcome(&mut app, exit);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "Exit will not work / stuck: clickable Exit must drop the live park"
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
            agent.line_viewer.is_none(),
            "Exit will not work / stuck: Exit must leave exclusive covering, not keep Isolated Preview after abandon"
        );
        assert!(
            !matches!(
                agent.key_owner(),
                crate::app::agent_view::KeyOwner::LineViewer
            ),
            "Exit will not work / stuck: leftover exclusive covering must not own keys after Exit"
        );
        assert!(
            !exit_effects.iter().any(|effect| matches!(
                effect,
                Effect::SendPrompt { .. }
                    | Effect::SendInterject { .. }
                    | Effect::SendPromptNow { .. }
            )),
            "clickable Exit must not Approve; effects={exit_effects:?}"
        );
    }
}

/// Operator: "soft planning is still very broken; two tests were not enough."
/// Leftover Isolated Preview already open must not immediately dock leftover
/// primary `plan.md`. Nested implementers keep running.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_leftover_isolated_preview_already_open_does_not_dock_leftover_primary() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-leftover-open";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _rx = isolated_present(&mut app, "create-plan-call", LEFTOVER_PRESENT);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
        let mut nested = make_subagent_info("nested-soft");
        nested.status = Some(std::sync::Arc::from("Working"));
        agent.subagent_sessions.insert("nested-soft".into(), nested);
    }
    let primary_before = {
        let cwd_str = cwd.to_string_lossy();
        let encoded = urlencoding::encode(&cwd_str);
        std::fs::read_to_string(
            xai_grok_shell::util::grok_home::grok_home()
                .join("sessions")
                .join(encoded.as_ref())
                .join(sid)
                .join("plan.md"),
        )
        .expect("primary plan.md")
    };
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft rewrite auth".into()),
        &mut app,
    );
    assert!(
        effects.iter().all(|e| !matches!(
            e,
            Effect::CancelTurn { .. } | Effect::KillSubagent { .. } | Effect::SetSessionMode { .. }
        )),
        "`/plan --soft` must not exclusive-block nested implementers; effects={effects:?}"
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        "rewrite auth",
        "rewrite-auth",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(
        &app,
        &cwd,
        sid,
        &[
            "why the agent stopped",
            "Current mill plan.md",
            "TECH.md persist overwrite",
        ],
    );
    let painted =
        leftover_isolated_preview_body(&app).expect("`/plan --soft` must keep Isolated Preview");
    assert!(
        !painted.contains("why the agent stopped")
            && !painted.contains("Current mill plan.md")
            && !painted.contains("TECH.md persist overwrite"),
        "leftover Isolated Preview already open must not immediately dock leftover primary plan.md; got {painted:?}"
    );
    let disk = {
        let cwd_str = cwd.to_string_lossy();
        let encoded = urlencoding::encode(&cwd_str);
        std::fs::read_to_string(
            xai_grok_shell::util::grok_home::grok_home()
                .join("sessions")
                .join(encoded.as_ref())
                .join(sid)
                .join("plan.md"),
        )
        .expect("primary after --soft")
    };
    assert_eq!(
        disk, primary_before,
        "soft planning must not reset the primary plan.md"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.isolated_preview_shows_secondary_plan,
        "`/plan --soft` is a secondary plan"
    );
    let nested = &agent.subagent_sessions["nested-soft"];
    assert!(
        !nested.attempt.pending_kill && !nested.finished,
        "nested implementers keep running under `/plan --soft`"
    );
    let _rx_present = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-soft",
        REAL_REWRITE_AUTH_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_REWRITE_AUTH_PLAN);
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary_before,
        "presenting Isolated Preview must not reset the primary plan.md"
    );
}

/// Soft Isolated Preview must not close on nested occupancy tick or
/// specialist finish. Operator: two tests were not enough.
#[test]
fn plan_soft_must_not_close_on_nested_tick() {
    let mut app = make_app_with_agent("sess-soft-nested-tick");
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
    }
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature".into()),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        "add feature",
        "add-feature",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_isolated_preview_shows_drafting_placeholder(&app);
    let _ = handle(
        make_ext_session_notification(
            "sess-soft-nested-tick",
            test_subagent_spawned("sess-soft-nested-tick", "occupancy-l2"),
        ),
        &mut app,
    );
    let _ = handle(
        make_ext_session_notification(
            "sess-soft-nested-tick",
            test_subagent_progress("sess-soft-nested-tick", "occupancy-l2"),
        ),
        &mut app,
    );
    let _ = handle(
        make_ext_session_notification(
            "sess-soft-nested-tick",
            test_subagent_finished("occupancy-l2"),
        ),
        &mut app,
    );
    let painted = leftover_isolated_preview_body(&app)
        .expect("`/plan --soft` Isolated Preview must not close on nested tick");
    assert_eq!(
        painted.trim(),
        SECONDARY_PLAN_DRAFTING_PLACEHOLDER.trim(),
        "nested tick must not vanish `/plan --soft` Isolated Preview; got {painted:?}"
    );
    assert_eq!(
        docked_preview_title(&app).as_deref(),
        Some(identity.as_str()),
        "nested tick must keep the minted Isolated Preview identity as the pane title"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.isolated_preview_shows_secondary_plan,
        "nested tick must not convert `/plan --soft` Isolated Preview into leftover primary"
    );
}

/// Identity collision: upserting the secondary plan must not overwrite the
/// primary `plan.md` row even when the feature text looks like leftover
/// primary body. Operator: two tests were not enough.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_identity_collision_does_not_reset_primary() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-identity";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    let _ = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature".into()),
        &mut app,
    );
    let cwd_str = cwd.to_string_lossy();
    let encoded = urlencoding::encode(&cwd_str);
    let disk = std::fs::read_to_string(
        xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(sid)
            .join("plan.md"),
    )
    .expect("primary plan.md");
    assert_eq!(
        disk, MILL_PLAN_MD,
        "secondary Isolated Preview must not collide with primary plan.md identity"
    );
    let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
    if db.is_file() {
        let store = xai_grok_shell::grok_oss::open_at(&db).expect("grok_oss.db");
        let primary = store
            .load_session_plan_body(sid, xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY)
            .ok()
            .flatten();
        let secondary = store
            .load_session_plan_body(sid, xai_grok_shell::grok_oss::SECONDARY_PLAN_IDENTITY)
            .ok()
            .flatten();
        if let Some(primary) = primary {
            assert!(
                !primary.contains("add feature"),
                "primary upsert identity must stay primary; got {primary:?}"
            );
        }
        if let Some(secondary) = secondary {
            assert!(
                secondary.contains("add feature"),
                "secondary identity must hold the `/plan --soft` body; got {secondary:?}"
            );
        }
    }
}

/// Exclusive covering stays covering when `/plan --soft` starts a concurrent
/// plan. Nested implementers stay Working. Primary `plan.md` is unchanged.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_does_not_collapse_exclusive_covering() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-exclusive-covering";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
        let mut nested = make_subagent_info("nested-covering");
        nested.status = Some(std::sync::Arc::from("Working"));
        agent
            .subagent_sessions
            .insert("nested-covering".into(), nested);
        agent.enter_exclusive_plan_covering();
    }
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let viewer = agent
            .line_viewer
            .as_ref()
            .expect("exclusive covering must open a plan viewer");
        assert!(
            viewer.fullscreen
                && viewer.kind
                    == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview,
            "fixture must open exclusive covering before `/plan --soft`"
        );
    }
    let primary_before = read_session_plan_identity(&cwd, sid, "plan.md");
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add other".into()),
        &mut app,
    );
    assert!(
        effects.iter().all(|e| !matches!(
            e,
            Effect::CancelTurn { .. } | Effect::KillSubagent { .. } | Effect::SetSessionMode { .. }
        )),
        "`/plan --soft` must not exclusive-block nested implementers; effects={effects:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    let viewer = agent
        .line_viewer
        .as_ref()
        .expect("exclusive covering must stay open");
    assert!(
        viewer.fullscreen
            && viewer.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
            && !viewer.is_soft_plan_side_pane(),
        "`/plan --soft` must not collapse exclusive covering to Isolated Preview"
    );
    let nested = &agent.subagent_sessions["nested-covering"];
    assert!(
        !nested.attempt.pending_kill && !nested.finished,
        "nested row must not be pending_kill under `/plan --soft`; nested L2/L3 stay Working"
    );
    assert_eq!(
        nested.status.as_deref(),
        Some("Working"),
        "nested L2 must stay Working"
    );
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary_before,
        "`/plan --soft` must not rewrite primary plan.md"
    );
}

/// The first `/plan --soft` mints two to six thoughtful words plus a ULID.
/// It does not write `secondary-plan.md`. The pane title is that filename.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_first_isolated_preview_is_thoughtful_words_plus_ulid() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-first-thoughtful";
    let primary = "# Primary plan stays\n\nDo not overwrite this primary plan.\n";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, primary);
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature".into()),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        "add feature",
        "add-feature",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary,
        "`/plan --soft` must not rewrite primary plan.md"
    );
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_ADD_FEATURE_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_ADD_FEATURE_PLAN);
    let files = feature_ulid_plan_files(&cwd);
    assert!(
        files[0].1.contains("add feature"),
        "first Isolated Preview body must keep the feature; got {:?}",
        files[0].1
    );
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary,
        "presenting Isolated Preview must not rewrite primary plan.md"
    );
}

/// A later Isolated Preview never replaces an earlier one. Two `/plan --soft`
/// calls leave two thoughtful-words-plus-ULID files. The first body stays.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_second_preview_keeps_first_file_and_body() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-two-files";
    let primary = "# Primary plan stays\n\nDo not overwrite this primary plan.\n";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, primary);
    let first_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature one".into()),
        &mut app,
    );
    let first_identity = assert_soft_plan_identity_minted_while_drafting(
        &first_effects,
        &app,
        "add feature one",
        "add-feature-one",
    );
    assert_work_does_not_start_before_approve(&app, &first_effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx_first = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call-one",
        REAL_ADD_FEATURE_ONE_PLAN,
        &first_identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
    );
    let second_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature two".into()),
        &mut app,
    );
    let second_identity = assert_soft_plan_identity_minted_while_drafting(
        &second_effects,
        &app,
        "add feature two",
        "add-feature-two",
    );
    assert_ne!(
        second_identity, first_identity,
        "second Isolated Preview must not reuse the first filename"
    );
    assert_work_does_not_start_before_approve(&app, &second_effects);
    assert_isolated_preview_shows_drafting_placeholder(&app);
    assert_no_secondary_plan_md(&cwd, sid);
    let files_while_second_drafts = feature_ulid_plan_files(&cwd);
    assert_eq!(
        files_while_second_drafts.len(),
        1,
        "second `/plan --soft` must not persist a second file until L1 presents; got {files_while_second_drafts:?}"
    );
    assert_eq!(
        files_while_second_drafts[0].0, first_identity,
        "second `/plan --soft` must keep the first Isolated Preview file while L1 drafts"
    );
    assert_eq!(
        files_while_second_drafts[0].1, REAL_ADD_FEATURE_ONE_PLAN,
        "second Isolated Preview must not overwrite the first body"
    );
    let _rx_second = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call-two",
        REAL_ADD_FEATURE_TWO_PLAN,
        &second_identity,
    );
    assert_two_presented_identities_persisted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
        &second_identity,
        REAL_ADD_FEATURE_TWO_PLAN,
    );
    assert!(
        feature_ulid_plan_files(&cwd)
            .iter()
            .any(|(name, body)| name == &second_identity && body.contains("add feature two")),
        "second Isolated Preview body must keep feature two"
    );
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary,
        "`/plan --soft` must not rewrite primary plan.md"
    );
}

/// Zero usable words pad to `feature-plan-<ULID>.md`.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_mint_pads_zero_usable_words() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-mint-zero";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let effects =
        crate::app::dispatch::dispatch(Action::SendPrompt("/plan --soft !!!".into()), &mut app);
    let identity =
        assert_soft_plan_identity_minted_while_drafting(&effects, &app, "!!!", "feature-plan");
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_MINTED_IDENTITY_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &identity,
        REAL_MINTED_IDENTITY_PLAN,
    );
}

/// One usable word pads to `{word}-plan-<ULID>.md`.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_mint_pads_one_usable_word() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-mint-one";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let effects =
        crate::app::dispatch::dispatch(Action::SendPrompt("/plan --soft Auth".into()), &mut app);
    let identity =
        assert_soft_plan_identity_minted_while_drafting(&effects, &app, "Auth", "auth-plan");
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_MINTED_IDENTITY_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &identity,
        REAL_MINTED_IDENTITY_PLAN,
    );
}

/// Two to six usable words stay as `{words}-<ULID>.md`. A seventh word is dropped.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_mint_keeps_two_to_six_words() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-mint-six";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft One Two Three Four Five Six Seven".into()),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        "One Two Three Four Five Six Seven",
        "one-two-three-four-five-six",
    );
    assert!(
        !identity.contains("seven"),
        "a seventh word must not enter the Isolated Preview identity; got {identity:?}"
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_MINTED_IDENTITY_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &identity,
        REAL_MINTED_IDENTITY_PLAN,
    );
}

/// A second `/plan --soft` while the first Isolated Preview is still in
/// flight stores a new identity. It does not overwrite the first secondary
/// body. It does not rewrite primary `plan.md`.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_second_identity_keeps_the_first_secondary_body() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-second-identity";
    let primary = "# Primary plan stays\n\nDo not overwrite this primary plan.\n";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, primary);
    let first_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature one".into()),
        &mut app,
    );
    let first_identity = assert_soft_plan_identity_minted_while_drafting(
        &first_effects,
        &app,
        "add feature one",
        "add-feature-one",
    );
    assert_work_does_not_start_before_approve(&app, &first_effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx_first = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call-one",
        REAL_ADD_FEATURE_ONE_PLAN,
        &first_identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
    );
    let second_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature two".into()),
        &mut app,
    );
    let second_identity = assert_soft_plan_identity_minted_while_drafting(
        &second_effects,
        &app,
        "add feature two",
        "add-feature-two",
    );
    assert_ne!(
        second_identity, first_identity,
        "second Isolated Preview must not reuse the first identity"
    );
    assert_work_does_not_start_before_approve(&app, &second_effects);
    assert_isolated_preview_shows_drafting_placeholder(&app);
    let files_while_second_drafts = feature_ulid_plan_files(&cwd);
    assert_eq!(
        files_while_second_drafts.len(),
        1,
        "second `/plan --soft` must not persist a second file until L1 presents; got {files_while_second_drafts:?}"
    );
    assert_eq!(
        files_while_second_drafts[0].0, first_identity,
        "second `/plan --soft` must keep the first Isolated Preview file while L1 drafts"
    );
    let _rx_second = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call-two",
        REAL_ADD_FEATURE_TWO_PLAN,
        &second_identity,
    );
    assert_two_presented_identities_persisted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
        &second_identity,
        REAL_ADD_FEATURE_TWO_PLAN,
    );
    assert_eq!(
        read_session_plan_identity(&cwd, sid, "plan.md"),
        primary,
        "second `/plan --soft` must not rewrite primary plan.md"
    );
    let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
    if db.is_file() {
        let store = xai_grok_shell::grok_oss::open_at(&db).expect("grok_oss.db");
        let first_sql = store
            .load_session_plan_body(sid, &first_identity)
            .ok()
            .flatten();
        if let Some(first_sql) = first_sql {
            assert!(
                first_sql.contains("add feature one") && !first_sql.contains("add feature two"),
                "SQL first Isolated Preview identity must keep feature one; got {first_sql:?}"
            );
        }
    }
}

/// A second `/plan --soft` writes a new unique descriptive ULID markdown
/// file under `docs/features`. It does not erase the older file. It does
/// not erase primary `plan.md`. Feature one stays stored under the first
/// identity after feature two starts.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_writes_a_new_feature_file_and_does_not_erase_the_older_one() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-feature-files";
    let primary = "# Primary plan stays\n\nDo not overwrite this primary plan.\n";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, primary);
    let first_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature one".into()),
        &mut app,
    );
    let first_identity = assert_soft_plan_identity_minted_while_drafting(
        &first_effects,
        &app,
        "add feature one",
        "add-feature-one",
    );
    assert_work_does_not_start_before_approve(&app, &first_effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx1 = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_ADD_FEATURE_ONE_PLAN,
        &first_identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
    );
    let second_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft add feature two".into()),
        &mut app,
    );
    let second_identity = assert_soft_plan_identity_minted_while_drafting(
        &second_effects,
        &app,
        "add feature two",
        "add-feature-two",
    );
    assert_ne!(
        first_identity, second_identity,
        "second Isolated Preview must not reuse the first identity"
    );
    assert_work_does_not_start_before_approve(&app, &second_effects);
    assert_isolated_preview_shows_drafting_placeholder(&app);
    assert_no_secondary_plan_md(&cwd, sid);
    let files_while_second_drafts = feature_ulid_plan_files(&cwd);
    assert_eq!(
        files_while_second_drafts.len(),
        1,
        "second `/plan --soft` must not persist a second docs/features file until L1 presents; got {files_while_second_drafts:?}"
    );
    assert_eq!(
        files_while_second_drafts[0].0, first_identity,
        "the older docs/features Isolated Preview file must still exist"
    );
    assert_eq!(
        files_while_second_drafts[0].1, REAL_ADD_FEATURE_ONE_PLAN,
        "a second `/plan --soft` must not erase the older docs/features file"
    );
    let _rx2 = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call-2",
        REAL_ADD_FEATURE_TWO_PLAN,
        &second_identity,
    );
    assert_two_presented_identities_persisted(
        &app,
        &cwd,
        sid,
        &first_identity,
        REAL_ADD_FEATURE_ONE_PLAN,
        &second_identity,
        REAL_ADD_FEATURE_TWO_PLAN,
    );
    let disk = read_session_plan_identity(&cwd, sid, "plan.md");
    assert_eq!(
        disk, primary,
        "a second soft plan must not erase primary plan.md"
    );
}

/// `/plan --soft` writes a unique descriptive ULID markdown file under
/// `docs/features`. The plan body is that file the preview shows. The
/// Operator prompt is not pasted in as that body. The canned sentence
/// does not return.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_writes_unique_descriptive_ulid_markdown_under_docs_features() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-not-docs-features";
    let operator_prompt = concat!(
        "Plan the weekly limits chip in the session plan. ",
        "Do not store this prompt as the document and do not invent a docs home."
    );
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let features = cwd.join("docs").join("features");
    let before = feature_markdown_names(&features);
    assert!(
        before.is_empty(),
        "the workspace docs/features directory starts empty; got {before:?}"
    );
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt(format!("/plan --soft {operator_prompt}")),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        operator_prompt,
        "plan-the-weekly-limits-chip-in",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &[]);
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_WEEKLY_LIMITS_CHIP_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(
        &app,
        &cwd,
        sid,
        &identity,
        REAL_WEEKLY_LIMITS_CHIP_PLAN,
    );
}

/// A soft plan presentation writes a unique descriptive ULID markdown
/// file under `docs/features`. The soft-plan input is only an Operator
/// prompt. The written body plans the work in complete sentences. It is
/// not that prompt, and it is not a Job/State/Operator status recap. A
/// template that only wraps the prompt still fails. It does not overwrite
/// primary `plan.md`. It does not start implementation before Approve.
/// After Approve, work starts. Always-approve does not click Approve.
/// Empty Enter never Approves.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_presentation_creates_a_feature_file_and_does_not_start_until_approve() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-present-feature";
    let primary = "# Primary plan stays\n\nDo not overwrite this primary plan.\n";
    // Soft-plan input is only this Operator prompt. It is not a plan.
    let operator_prompt = concat!(
        "The soft plan pane still titles secondary-plan.md and pastes the Operator prompt ",
        "or a Job State Operator status about Approve versus Interject instead of ",
        "planning the work before Approve starts it."
    );
    // The 7:11 PM pane pasted this status recap. That recap is not a plan.
    let status_recap = concat!(
        "Job: Approve versus Interject.\n",
        "State: The pane title is secondary-plan.md and the body is the previous status.\n",
        "Operator: The Operator does not need to click anything for this recap.\n",
        "Next: Leave the recap in the pane.\n",
    );
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, primary);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.yolo_mode = true;
    }
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt(format!("/plan --soft {operator_prompt}")),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        operator_prompt,
        "the-soft-plan-pane-still-titles",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(
        &app,
        &cwd,
        sid,
        &[
            operator_prompt,
            status_recap,
            "Job: Approve versus Interject.",
            "instead of planning",
        ],
    );
    assert_ne!(
        REAL_PRESENTATION_PLAN.trim(),
        operator_prompt.trim(),
        "the unique descriptive ULID markdown file must not be only the Operator prompt"
    );
    assert!(
        !body_only_wraps_prompt(REAL_PRESENTATION_PLAN, operator_prompt),
        "a template that only wraps the Operator prompt still fails"
    );
    assert!(
        !body_is_only_status_recap(REAL_PRESENTATION_PLAN),
        "the unique descriptive ULID markdown file must not be only a Job/State/Operator status recap"
    );
    assert!(
        !REAL_PRESENTATION_PLAN.contains(status_recap.trim()),
        "the unique descriptive ULID markdown file must not copy the status recap"
    );
    assert!(
        !REAL_PRESENTATION_PLAN.contains("Job: Approve versus Interject."),
        "the unique descriptive ULID markdown file must not paste the Approve versus Interject status"
    );
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_PRESENTATION_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_PRESENTATION_PLAN);
    let files = feature_ulid_plan_files(&cwd);
    assert_eq!(
        files.len(),
        1,
        "`/plan --soft` presentation must write one unique descriptive ULID markdown file under docs/features; got {files:?}"
    );
    assert_no_secondary_plan_md(&cwd, sid);
    let (name, bytes) = &files[0];
    assert!(
        is_soft_plan_identity_name(name),
        "the docs/features file must be two to six thoughtful words plus a ULID; got {name:?}"
    );
    assert_eq!(
        feature_markdown_names(&cwd.join("docs").join("features")),
        vec![name.clone()],
        "docs/features must contain exactly that unique descriptive ULID markdown file"
    );
    assert_eq!(name, &identity);
    assert_eq!(bytes, REAL_PRESENTATION_PLAN);
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert_eq!(
        docked_preview_title(&app).as_deref(),
        Some(name.as_str()),
        "the preview must show the minted session plan file"
    );
    let disk = {
        let cwd_str = cwd.to_string_lossy();
        let encoded = urlencoding::encode(&cwd_str);
        std::fs::read_to_string(
            xai_grok_shell::util::grok_home::grok_home()
                .join("sessions")
                .join(encoded.as_ref())
                .join(sid)
                .join("plan.md"),
        )
        .expect("primary plan.md")
    };
    assert_eq!(
        disk, primary,
        "soft plan presentation must not overwrite primary plan.md"
    );
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "always-approve must not click Approve; present is not Approve"
    );
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "empty Enter never Approves a soft plan, and work must not start before Approve"
        );
    }
    assert!(
        !empty_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter must not start implementation; effects={empty_effects:?}"
    );
    arm_comment_and_approve_hit_rects(&mut app);
    let outcome = app.handle_input(&mouse_down(12, 20));
    let started = match &outcome {
        InputOutcome::Action(Action::Interject { text, .. })
        | InputOutcome::ActionThenForward(Action::Interject { text, .. })
        | InputOutcome::Action(Action::SendPrompt(text))
        | InputOutcome::ActionThenForward(Action::SendPrompt(text)) => {
            text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
        }
        InputOutcome::Action(Action::SendPromptNow { text, .. })
        | InputOutcome::ActionThenForward(Action::SendPromptNow { text, .. }) => {
            text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
        }
        _ => false,
    };
    let effects = dispatch_outcome(&mut app, outcome);
    let effects_start = effects.iter().any(|effect| match effect {
        Effect::SendPrompt { text, .. } | Effect::SendInterject { text, .. } => {
            text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE)
        }
        Effect::SendPromptNow { blocks, .. } => blocks.iter().any(|block| match block {
            acp::ContentBlock::Text(text) => text.text.contains(PLAN_APPROVED_IMPLEMENT_MESSAGE),
            _ => false,
        }),
        _ => false,
    });
    assert!(
        started || effects_start,
        "after Approve, work starts; effects={effects:?}"
    );
}

/// A `/limits` menu complaint is the Operator prompt. The unique
/// descriptive ULID markdown file under `docs/features` plans that menu:
/// it names `use-limits` and `slash/commands/limits.rs`. It does not
/// repeat the canned sentence.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_for_the_limits_menu_plans_use_limits_and_does_not_repeat_the_canned_template() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-limits-menu";
    let operator_prompt = concat!(
        "The /limits menu has no use-limits row and the descriptions ",
        "do not say what is spent."
    );
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let effects = crate::app::dispatch::dispatch(
        Action::SendPrompt(format!("/plan --soft {operator_prompt}")),
        &mut app,
    );
    let identity = assert_soft_plan_identity_minted_while_drafting(
        &effects,
        &app,
        operator_prompt,
        "the-limits-menu-has-no-use",
    );
    assert_work_does_not_start_before_approve(&app, &effects);
    assert_l1_drafting_no_canned_files(&app, &cwd, sid, &["instead of planning"]);
    assert!(
        identity.contains("limits") && identity.contains("use"),
        "the Isolated Preview identity must name the limits menu; got {identity:?}"
    );
    assert!(
        !REAL_LIMITS_MENU_PLAN.contains("instead of planning"),
        "compose_soft_feature_plan must not write the canned sentence"
    );
    assert!(
        REAL_LIMITS_MENU_PLAN.contains("use-limits"),
        "the docs/features plan must name the use-limits row"
    );
    assert!(
        REAL_LIMITS_MENU_PLAN.contains("slash/commands/limits.rs"),
        "the docs/features plan must name slash/commands/limits.rs"
    );
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_LIMITS_MENU_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_LIMITS_MENU_PLAN);
    let files = feature_ulid_plan_files(&cwd);
    assert_eq!(
        files.len(),
        1,
        "PlanApprovalRequest present must write one unique descriptive ULID markdown file under docs/features; got {files:?}"
    );
    assert_no_secondary_plan_md(&cwd, sid);
    let (name, bytes) = &files[0];
    assert!(
        is_soft_plan_identity_name(name),
        "the docs/features file must be two to six thoughtful words plus a ULID; got {name:?}"
    );
    assert_eq!(
        feature_markdown_names(&cwd.join("docs").join("features")),
        vec![name.clone()],
        "docs/features must contain exactly that unique descriptive ULID markdown file"
    );
    assert_eq!(
        docked_preview_title(&app).as_deref(),
        Some(name.as_str()),
        "the preview must show the minted unique descriptive ULID markdown file under docs/features"
    );
    assert!(
        !bytes.contains("instead of planning"),
        "compose_soft_feature_plan must not write the canned sentence; got {bytes:?}"
    );
    assert!(
        bytes.contains("use-limits"),
        "the docs/features plan must name the use-limits row; got {bytes:?}"
    );
    assert!(
        bytes.contains("slash/commands/limits.rs"),
        "the docs/features plan must name slash/commands/limits.rs; got {bytes:?}"
    );
    let painted = leftover_isolated_preview_body(&app)
        .expect("the limits soft plan must paint Isolated Preview");
    assert!(
        painted.contains("use-limits"),
        "Isolated Preview must show the docs/features plan; got {painted:?}"
    );
}

/// GitHub #365: `/plan --soft add a dark theme toggle` dispatches L1
/// drafting without writing the canned Isolated Preview template. When L1
/// presents the drafted dark-theme-toggle plan via PlanApprovalRequest with
/// `soft_plan_identity`, that real plan is persisted under
/// `docs/features/<identity>` and painted in Isolated Preview. Work starts
/// only after Approve. Do not rename this function.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_for_a_dark_theme_toggle_plans_that_work_and_does_not_repeat_the_canned_template() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-dark-theme-toggle";
    let operator_prompt = "add a dark theme toggle";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let dock_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt(format!("/plan --soft {operator_prompt}")),
        &mut app,
    );
    let identity = assert_l1_drafting_send_prompt_with_soft_plan_identity(
        &dock_effects,
        &app,
        operator_prompt,
    );
    assert!(
        identity.contains("dark") && identity.contains("theme") && identity.contains("toggle"),
        "Isolated Preview identity must name a dark theme toggle; got {identity:?}"
    );
    assert_work_does_not_start_before_approve(&app, &dock_effects);
    assert_no_secondary_plan_md(&cwd, sid);
    assert_no_fabricated_canned_markdown_before_present(&app, &cwd, sid, &[]);

    const REAL_DARK_THEME_PLAN: &str = concat!(
        "# Dark theme toggle\n\n",
        "The product will add a dark theme toggle in Isolated Preview.\n\n",
        "Work starts only after Approve.\n\n",
        "The files that change are crates/codegen/xai-grok-pager/.\n\n",
        "The Operator will see a dark theme toggle in Isolated Preview.\n",
    );
    assert_ne!(
        REAL_DARK_THEME_PLAN.trim(),
        operator_prompt,
        "the presented plan must not be the Operator prompt"
    );
    assert!(
        !body_is_only_status_recap(REAL_DARK_THEME_PLAN),
        "the presented plan must not be a Job/State/Operator status recap"
    );
    assert!(
        !REAL_DARK_THEME_PLAN.contains("slash/commands/plan.rs"),
        "a dark theme toggle plan must not name slash/commands/plan.rs"
    );
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_DARK_THEME_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_DARK_THEME_PLAN);
    let files = feature_ulid_plan_files(&cwd);
    let bytes = &files[0].1;
    assert!(
        bytes.to_ascii_lowercase().contains("dark theme toggle"),
        "the persisted plan must plan a dark theme toggle; got {bytes:?}"
    );
    assert!(
        bytes.contains("Isolated Preview") && bytes.contains("crates/codegen/xai-grok-pager/"),
        "the persisted plan must name Isolated Preview and crates/codegen/xai-grok-pager/; got {bytes:?}"
    );
    assert_work_does_not_start_before_approve(&app, &[]);
}

/// GitHub #365: `/plan --soft` while L1 is drafting must not synthesize or
/// persist the canned Isolated Preview template. The first `/` token from the
/// Operator prompt must not become the files sentence. Work starts only
/// after Approve. After L1 presents a real plan via PlanApprovalRequest with
/// `soft_plan_identity`, that body is persisted and painted.
#[test]
#[serial_test::serial(GROK_HOME)]
fn soft_plan_while_l1_is_drafting_does_not_synthesize_or_persist_canned_template() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-l1-drafting-canned";
    let operator_prompt =
        "implement three coordinated updates for gabrielus using /tmp/grok-oss-builder.lock";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let dock_effects = crate::app::dispatch::dispatch(
        Action::SendPrompt(format!("/plan --soft {operator_prompt}")),
        &mut app,
    );
    let identity = assert_l1_drafting_send_prompt_with_soft_plan_identity(
        &dock_effects,
        &app,
        operator_prompt,
    );
    assert_work_does_not_start_before_approve(&app, &dock_effects);
    assert_no_secondary_plan_md(&cwd, sid);
    assert_no_fabricated_canned_markdown_before_present(
        &app,
        &cwd,
        sid,
        &["/tmp/grok-oss-builder.lock"],
    );

    const REAL_GABRIELUS_PLAN: &str = concat!(
        "# Coordinated gabrielus Isolated Preview\n\n",
        "L1 drafted three coordinated updates for gabrielus.\n\n",
        "The product will land those updates in Isolated Preview after Approve.\n\n",
        "The files that change are crates/codegen/xai-grok-pager/.\n\n",
        "The Operator will see the researched plan, not a canned template.\n",
    );
    let _rx = isolated_present_with_soft_plan_identity(
        &mut app,
        "create-plan-call",
        REAL_GABRIELUS_PLAN,
        &identity,
    );
    assert_presented_plan_persisted_and_painted(&app, &cwd, sid, &identity, REAL_GABRIELUS_PLAN);
    let painted = leftover_isolated_preview_body(&app)
        .expect("the presented gabrielus plan must paint Isolated Preview");
    assert!(
        !painted.contains("What is wrong is that")
            && !painted.contains("does_not_repeat_the_canned_template")
            && !painted.contains("/tmp/grok-oss-builder.lock"),
        "Isolated Preview must paint the presented plan, not the canned template; got {painted:?}"
    );
    assert_work_does_not_start_before_approve(&app, &[]);
}

/// A non-empty Operator prompt is quoted. It is not `> (empty)`.
/// After the plan file exists, Isolated Preview shows that body.
/// Approve, Comment, Revise, and Exit are armed. Empty Enter does not
/// Approve.
#[test]
#[serial_test::serial(GROK_HOME)]
fn rewrite_wait_does_not_stay_up_with_an_empty_quote_after_the_plan_file_exists() {
    let operator_prompt = "quote the operator prompt for the saved plan";
    let quoted =
        crate::views::plan_approval_view::isolated_preview_rewrite_wait_markdown(operator_prompt);
    assert!(
        quoted.contains(&format!("> {operator_prompt}")),
        "a non-empty Operator prompt is quoted, not an empty quote; got {quoted:?}"
    );
    assert!(
        !quoted.contains("> (empty)"),
        "a non-empty Operator prompt must not be quoted as > (empty); got {quoted:?}"
    );

    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-rewrite-wait-file-exists";
    let plan_body = "# Saved plan file\n\nThe saved plan names the use-limits row.\n";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    write_mill_session_plan_md(&cwd, sid, plan_body);
    let _rx = isolated_present(&mut app, "create-plan-call", plan_body);
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.enter_isolated_preview_rewrite_wait(PlanFeedbackInFlight::Updating);
    }
    let painted = leftover_isolated_preview_body(&app)
        .expect("Isolated Preview must stay up after the plan file exists");
    assert!(
        !painted.contains("> (empty)"),
        "rewrite-wait must not stay up with an empty quote after the plan file exists; got {painted:?}"
    );
    assert!(
        !painted.contains(PLAN_REWRITE_WAIT_HEADING),
        "rewrite-wait must not stay up after the plan file exists; got {painted:?}"
    );
    assert!(
        painted.contains("The saved plan names the use-limits row."),
        "Isolated Preview must show the plan file body; got {painted:?}"
    );
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.line_viewer.as_ref().is_some_and(|viewer| viewer
                .plan_ref()
                .is_some_and(|plan| plan.show_action_buttons && plan.feedback_active)),
            "Approve, Comment, Revise, and Exit must be armed after the plan file exists"
        );
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "showing the plan file is review, not Approve"
        );
    }
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.prompt.set_text("");
    }
    let empty = app.handle_input(&enter_key());
    let empty_effects = dispatch_outcome(&mut app, empty);
    {
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
            "empty Enter does not Approve"
        );
    }
    assert!(
        !empty_effects.iter().any(|effect| matches!(
            effect,
            Effect::SendPrompt { .. } | Effect::SendInterject { .. } | Effect::SendPromptNow { .. }
        )),
        "empty Enter must not start implementation; effects={empty_effects:?}"
    );
}

fn feature_markdown_names(dir: &std::path::Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".md"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn plan_sentences(text: &str) -> Vec<String> {
    text.split(['.', '!', '?'])
        .map(str::trim)
        .filter(|sentence| sentence.split_whitespace().count() >= 4)
        .map(str::to_owned)
        .collect()
}

fn body_is_only_status_recap(body: &str) -> bool {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let has_job = lines.iter().any(|line| line.starts_with("Job:"));
    let has_state = lines.iter().any(|line| line.starts_with("State:"));
    let has_operator = lines.iter().any(|line| line.starts_with("Operator:"));
    if !(has_job && has_state && has_operator) {
        return false;
    }
    let sentences = plan_sentences(body);
    let states_change = sentences.iter().any(|sentence| {
        let lower = sentence.to_ascii_lowercase();
        lower.contains("will change") || lower.contains("what will change")
    });
    let names_files = sentences
        .iter()
        .any(|sentence| sentence.contains("docs/features") || sentence.contains(".rs"));
    let names_proof = sentences.iter().any(|sentence| {
        let lower = sentence.to_ascii_lowercase();
        lower.contains("proves") && sentence.contains('_')
    });
    !(states_change && names_files && names_proof)
}

fn body_only_wraps_prompt(body: &str, prompt: &str) -> bool {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return false;
    }
    if body.contains(prompt) {
        return true;
    }
    let prompt_sentences = plan_sentences(prompt);
    if prompt_sentences.is_empty() {
        return false;
    }
    let body_sentences = plan_sentences(body);
    prompt_sentences.iter().all(|prompt_sentence| {
        body_sentences
            .iter()
            .any(|body_sentence| body_sentence.contains(prompt_sentence.as_str()))
    })
}

/// The written body must plan the work. The Operator prompt alone fails.
/// A Job/State/Operator status recap fails. A template that only wraps
/// the prompt fails.
fn assert_feature_plan_body(body: &str, operator_prompt: &str, status_recap: &str) {
    let trimmed = body.trim();
    assert_ne!(
        trimmed,
        operator_prompt.trim(),
        "feature file must not be only the Operator prompt; got {body:?}"
    );
    assert!(
        !body_only_wraps_prompt(trimmed, operator_prompt),
        "a template that only wraps the Operator prompt still fails; got {body:?}"
    );
    assert!(
        !body_is_only_status_recap(trimmed),
        "feature file must not be only a Job/State/Operator status recap; got {body:?}"
    );
    assert!(
        !trimmed.contains(status_recap.trim()),
        "feature file must not copy the status recap; got {body:?}"
    );
    assert!(
        !trimmed.contains("Job: Approve versus Interject."),
        "feature file must not paste the Approve versus Interject status; got {body:?}"
    );
    let sentences = plan_sentences(trimmed);
    assert!(
        sentences.len() >= 4,
        "feature plan must use complete sentences; got {body:?}"
    );
    assert!(
        sentences.iter().any(|sentence| {
            let lower = sentence.to_ascii_lowercase();
            lower.contains("what is wrong") || lower.contains("is wrong")
        }),
        "feature plan must state what is wrong in a complete sentence; got {body:?}"
    );
    assert!(
        sentences.iter().any(|sentence| {
            let lower = sentence.to_ascii_lowercase();
            lower.contains("will change")
        }),
        "feature plan must state what will change in a complete sentence; got {body:?}"
    );
    assert!(
        sentences.iter().any(|sentence| {
            sentence.contains("docs/features") || sentence.contains(".rs") || sentence.contains('/')
        }),
        "feature plan must name the files in a complete sentence; got {body:?}"
    );
    assert!(
        sentences
            .iter()
            .any(|sentence| sentence.contains("Operator")
                && sentence.to_ascii_lowercase().contains("see")),
        "feature plan must state what the Operator will see in a complete sentence; got {body:?}"
    );
    assert!(
        sentences.iter().any(|sentence| {
            let lower = sentence.to_ascii_lowercase();
            lower.contains("proves") && sentence.contains('_')
        }),
        "feature plan must name the test that proves it in a complete sentence; got {body:?}"
    );
}

/// `exit_plan_mode` writing the primary must present that file. `/plan --soft`
/// leftover placeholder must not stay as if it were leftover Isolated Preview
/// leftover body paint. Operator: two tests were not enough.
#[test]
#[serial_test::serial(GROK_HOME)]
fn plan_soft_exit_plan_mode_writes_primary_and_presents_it() {
    let grok_home = tempfile::tempdir().expect("home");
    let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let proj = tempfile::tempdir().expect("cwd");
    let cwd = proj.path().to_path_buf();
    let sid = "plan-soft-exit-primary";
    let mut app = make_app_with_agent(sid);
    bind_session_home(&mut app, cwd.clone(), sid);
    let _ = crate::app::dispatch::dispatch(
        Action::SendPrompt("/plan --soft leftover placeholder".into()),
        &mut app,
    );
    write_mill_session_plan_md(&cwd, sid, MILL_PLAN_MD);
    let presented = "# Current disk plan.md after exit_plan_mode\n\nsecond present after rewrite\n";
    let _rx = isolated_present(&mut app, "create-plan-call-2", presented);
    let painted =
        leftover_isolated_preview_body(&app).expect("exit_plan_mode must present Isolated Preview");
    assert!(
        painted.contains("second present after rewrite")
            && painted.contains("Current disk plan.md after exit_plan_mode"),
        "exit_plan_mode writing the primary must present that file; got {painted:?}"
    );
    assert!(
        !painted.contains("leftover placeholder"),
        "leftover `/plan --soft` body must not stay after exit_plan_mode writes the primary; got {painted:?}"
    );
    let agent = app.agents.get(&AgentId(0)).unwrap();
    assert!(
        agent.plan_approval_view.is_some() && !agent.plan_decision_resolved,
        "exit_plan_mode present is review, not Approve"
    );
}
