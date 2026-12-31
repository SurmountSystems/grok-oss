//! Inverse of Issue 260: Approve after Revise plus re-present is Approve.
//!
//! Issue 260 stays: Revise must not be returned as Approve. This contract is
//! the other direction. After Revise, then re-present, then Approve, the
//! `exit_plan_mode` decision names Approve and must not attach the prior
//! Revise comment as this decision's review comments. Stale review comments
//! on an Approve return must not convert Approve into Revise.
//!
//! This is a crate test. `test_fixtures::make_agent` is `#[cfg(test)]` and
//! `pub(crate)`, so an integration test under `tests/` cannot construct an
//! `AgentView`.

use crate::app::agent_view::test_fixtures::make_agent;
use crate::app::app_view::InputOutcome;
use crate::views::plan_approval_view::{
    ExitPlanModeExtRequest, PLAN_APPROVED_REVIEW_COMMENTS_LEAD, PlanApprovalViewState,
    PlanReviewSource,
};

use super::AgentView;

const PRIOR_REVISE: &str = "don't be lazy, actually check pls!";
const NEW_APPROVE_NOTES: &str = "Love it! Execute now.";

fn agent_with_live_waiter() -> (
    AgentView,
    tokio::sync::oneshot::Receiver<
        xai_acp_lib::AcpResult<agent_client_protocol::v1::schema::ExtResponse>,
    >,
) {
    let mut agent = make_agent();
    agent.plan_mode_active = true;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let request = ExitPlanModeExtRequest {
        session_id: "test-session".into(),
        tool_call_id: "call-plan-1".into(),
        plan_content: Some("# Plan\n\n## Step 1\nDo something\n".into()),
        soft_plan_identity: None,
    };
    agent.plan_approval_view = Some(PlanApprovalViewState::new(
        request,
        agent.prompt.stash(),
        tx,
    ));
    (agent, rx)
}

fn represent_live_waiter(
    agent: &mut AgentView,
    tool_call_id: &str,
) -> tokio::sync::oneshot::Receiver<
    xai_acp_lib::AcpResult<agent_client_protocol::v1::schema::ExtResponse>,
> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let request = ExitPlanModeExtRequest {
        session_id: "test-session".into(),
        tool_call_id: tool_call_id.into(),
        plan_content: Some("# Plan\n\n## Step 1\nRewritten after Revise\n".into()),
        soft_plan_identity: None,
    };
    agent.plan_approval_view = Some(PlanApprovalViewState::new(
        request,
        agent.prompt.stash(),
        tx,
    ));
    agent.plan_mode_active = true;
    agent.plan_decision_resolved = false;
    agent.plan_approved_implement = false;
    agent.plan_feedback_in_flight = None;
    rx
}

fn parse_exit_plan_response(
    mut rx: tokio::sync::oneshot::Receiver<
        xai_acp_lib::AcpResult<agent_client_protocol::v1::schema::ExtResponse>,
    >,
) -> (String, Option<String>) {
    let raw = rx
        .try_recv()
        .expect("plan decision response must be sent")
        .expect("Ok");
    let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("JSON");
    let outcome = parsed
        .get("outcome")
        .and_then(|v| v.as_str())
        .expect("outcome")
        .to_string();
    let feedback = parsed
        .get("feedback")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    (outcome, feedback)
}

const FILE_BACKED_ISOLATED_PREVIEW_SESSION: &str = "file-backed-isolated-preview-approve";
const FILE_BACKED_ISOLATED_PREVIEW_FIRST_DRAFT: &str = "# Isolated Preview\n\nDo something\n";
const FILE_BACKED_ISOLATED_PREVIEW_REWRITTEN: &str =
    "# Isolated Preview\n\nRewritten after Revise\n";

fn write_file_backed_isolated_preview_draft(cwd: &str, session_id: &str, body: &str) {
    let encoded = urlencoding::encode(cwd);
    let plan_md = xai_grok_shell::util::grok_home::grok_home()
        .join("sessions")
        .join(encoded.as_ref())
        .join(session_id)
        .join("plan.md");
    std::fs::create_dir_all(plan_md.parent().unwrap()).expect("session plan.md dir");
    std::fs::write(&plan_md, body).expect("write session plan.md");
    assert!(
        plan_md.is_file(),
        "Isolated Preview draft must be a real file on disk: {}",
        plan_md.display()
    );
}

fn park_file_backed_isolated_preview_draft(
    agent: &mut AgentView,
    session_id: &str,
    tool_call_id: &str,
    body: &str,
) -> tokio::sync::oneshot::Receiver<
    xai_acp_lib::AcpResult<agent_client_protocol::v1::schema::ExtResponse>,
> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let request = ExitPlanModeExtRequest {
        session_id: session_id.into(),
        tool_call_id: tool_call_id.into(),
        plan_content: Some(body.to_owned()),
        soft_plan_identity: None,
    };
    agent.plan_approval_view = Some(PlanApprovalViewState::with_source(
        request,
        PlanReviewSource::FileBacked,
        agent.prompt.stash(),
        tx,
    ));
    agent.plan_mode_active = true;
    agent.plan_decision_resolved = false;
    agent.plan_approved_implement = false;
    agent.plan_feedback_in_flight = None;
    agent.show_plan_preview_if_available();
    assert_eq!(
        agent.plan_approval_view.as_ref().map(|pav| pav.source),
        Some(PlanReviewSource::FileBacked),
        "Isolated Preview draft must be FileBacked"
    );
    assert!(
        agent.line_viewer.is_some(),
        "Isolated Preview must be docked for the file-backed draft"
    );
    rx
}

/// Revise still completes the parked tool as cancelled, not approved.
/// Do not weaken this: Issue 260 stays.
#[test]
fn revise_submit_is_cancelled_not_approved() {
    let (mut agent, rx) = agent_with_live_waiter();
    agent.prompt.set_text(PRIOR_REVISE);
    let outcome = agent.send_plan_feedback(Some(PRIOR_REVISE.to_string()));
    assert!(
        matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
        "Revise must submit; got {outcome:?}"
    );
    assert!(!agent.plan_approved_implement, "Revise must not Approve");
    let (decision, feedback) = parse_exit_plan_response(rx);
    assert_eq!(
        decision, "cancelled",
        "Issue 260: Revise must not be returned as Approve; got {decision}"
    );
    let notes = feedback.expect("Revise sends the operator notes");
    assert!(
        notes.contains(PRIOR_REVISE),
        "Revise must carry the operator notes; got {notes:?}"
    );
    assert!(
        !notes.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD),
        "Revise must not wrap notes as Approve review comments; got {notes:?}"
    );
}

/// After Revise, then re-present, then Approve: leftover Revise text still
/// sitting in the composer is not this Approve's review comments.
#[test]
fn approve_after_revise_and_represent_does_not_carry_prior_revise_comment() {
    let (mut agent, rx_revise) = agent_with_live_waiter();
    agent.prompt.set_text(PRIOR_REVISE);
    let _ = agent.send_plan_feedback(Some(PRIOR_REVISE.to_string()));
    let (revise_outcome, _) = parse_exit_plan_response(rx_revise);
    assert_eq!(
        revise_outcome, "cancelled",
        "fixture: first click is Revise"
    );
    assert!(
        !agent.plan_approved_implement,
        "fixture: Revise must not Approve"
    );

    let rx_approve = represent_live_waiter(&mut agent, "call-plan-2");
    // The leak: leftover Revise text is still in the composer on the new present.
    agent.prompt.set_text(PRIOR_REVISE);
    let outcome = agent.approve_plan();
    assert!(
        matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
        "Approve must complete the parked tool; got {outcome:?}"
    );
    assert!(agent.plan_approved_implement, "click Approve is Approve");
    let (decision, feedback) = parse_exit_plan_response(rx_approve);
    assert_eq!(
        decision, "approved",
        "after Revise plus re-present, click Approve must name Approve; got {decision}"
    );
    if let Some(notes) = feedback.as_deref() {
        assert!(
            !notes.contains(PRIOR_REVISE),
            "Approve after Revise plus re-present must not attach the prior Revise comment as this decision's review comments; got {notes:?}"
        );
        assert!(
            !notes.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD) || !notes.contains(PRIOR_REVISE),
            "stale Revise comments on an Approve return must not convert Approve into mixed review comments; got {notes:?}"
        );
    }
}

/// Newly typed notes on the re-present still ride this Approve. The prior
/// Revise drop must not wipe a different comment typed on this present.
#[test]
fn approve_after_revise_and_represent_still_sends_new_notes() {
    let (mut agent, rx_revise) = agent_with_live_waiter();
    agent.prompt.set_text(PRIOR_REVISE);
    let _ = agent.send_plan_feedback(Some(PRIOR_REVISE.to_string()));
    let (revise_outcome, _) = parse_exit_plan_response(rx_revise);
    assert_eq!(revise_outcome, "cancelled");

    let rx_approve = represent_live_waiter(&mut agent, "call-plan-2");
    agent.prompt.set_text(NEW_APPROVE_NOTES);
    let _ = agent.approve_plan();
    let (decision, feedback) = parse_exit_plan_response(rx_approve);
    assert_eq!(decision, "approved");
    let notes = feedback.expect("new notes typed on this present ride Approve");
    assert!(
        notes.contains(NEW_APPROVE_NOTES),
        "new Approve notes must ride this decision; got {notes:?}"
    );
    assert!(
        !notes.contains(PRIOR_REVISE),
        "prior Revise comment must not mix into this Approve; got {notes:?}"
    );
}

/// After Revise, then re-present, then Approve: leftover Revise text still
/// sitting in the composer is not this Approve's review comments when the
/// parked Isolated Preview draft is session `plan.md` on disk.
#[serial_test::serial(GROK_HOME)]
#[test]
fn approve_after_revise_and_represent_with_file_backed_isolated_preview_draft_does_not_carry_prior_revise_comment()
 {
    let mut fx = crate::test_util::GrokHomeFixture::new();
    let cwd = fx.cwd_str();
    let session_id = FILE_BACKED_ISOLATED_PREVIEW_SESSION;
    fx.write_summary(&cwd, session_id, serde_json::json!({}));
    write_file_backed_isolated_preview_draft(
        &cwd,
        session_id,
        FILE_BACKED_ISOLATED_PREVIEW_FIRST_DRAFT,
    );

    let mut agent =
        crate::app::agent_view::test_agent_view(Some(session_id), std::path::PathBuf::from(&cwd));
    let rx_revise = park_file_backed_isolated_preview_draft(
        &mut agent,
        session_id,
        "call-plan-1",
        FILE_BACKED_ISOLATED_PREVIEW_FIRST_DRAFT,
    );
    agent.prompt.set_text(PRIOR_REVISE);
    let _ = agent.send_plan_feedback(Some(PRIOR_REVISE.to_string()));
    let (revise_outcome, _) = parse_exit_plan_response(rx_revise);
    assert_eq!(
        revise_outcome, "cancelled",
        "fixture: first click is Revise"
    );
    assert!(
        !agent.plan_approved_implement,
        "fixture: Revise must not Approve"
    );

    write_file_backed_isolated_preview_draft(
        &cwd,
        session_id,
        FILE_BACKED_ISOLATED_PREVIEW_REWRITTEN,
    );
    let rx_approve = park_file_backed_isolated_preview_draft(
        &mut agent,
        session_id,
        "call-plan-2",
        FILE_BACKED_ISOLATED_PREVIEW_REWRITTEN,
    );
    // The leak: leftover Revise text is still in the composer on the new present.
    agent.prompt.set_text(PRIOR_REVISE);
    let outcome = agent.approve_plan();
    assert!(
        matches!(outcome, InputOutcome::Changed | InputOutcome::Action(_)),
        "Approve must complete the parked tool; got {outcome:?}"
    );
    assert!(agent.plan_approved_implement, "click Approve is Approve");
    let (decision, feedback) = parse_exit_plan_response(rx_approve);
    assert_eq!(
        decision, "approved",
        "after Revise plus re-present, click Approve must name Approve; got {decision}"
    );
    if let Some(notes) = feedback.as_deref() {
        assert!(
            !notes.contains(PRIOR_REVISE),
            "Approve after Revise plus re-present must not attach the prior Revise comment as this decision's review comments; got {notes:?}"
        );
        assert!(
            !notes.contains(PLAN_APPROVED_REVIEW_COMMENTS_LEAD) || !notes.contains(PRIOR_REVISE),
            "stale Revise comments on an Approve return must not convert Approve into mixed review comments; got {notes:?}"
        );
    }
}
