//! Resume after an approved plan (issue #313).
//!
//! A plan approved over the Session Bus, whose wave already started, must
//! not reopen as pending review when the session is resumed in a new
//! process. The approval is recorded on disk and honored on load.

#[cfg(test)]
mod tests {
    use crate::app::actions::{Action, TaskResult};
    use crate::app::agent::AgentId;
    use crate::app::app_view::AppView;
    use crate::app::app_view::InputOutcome;
    use crate::views::plan_approval_view::{
        PLAN_APPROVED_IMPLEMENT_MESSAGE, PlanApprovalViewState,
    };
    use agent_client_protocol::v1::schema as acp;
    use std::path::{Path, PathBuf};

    const PLAN_BODY: &str =
        "# Wave 2\n\n1. Fix the pooled failover line.\n2. Name the quit keys.\n";

    struct Fixture {
        _grok_home: tempfile::TempDir,
        _home_guard: xai_grok_test_support::EnvGuard,
        _proj: tempfile::TempDir,
        cwd: PathBuf,
        sid: &'static str,
    }

    fn fixture(sid: &'static str) -> Fixture {
        let grok_home = tempfile::tempdir().unwrap();
        let home_guard = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let fx = Fixture {
            _grok_home: grok_home,
            _home_guard: home_guard,
            _proj: proj,
            cwd,
            sid,
        };
        let plan_path = session_dir(&fx.cwd, sid).join("plan.md");
        std::fs::create_dir_all(plan_path.parent().unwrap()).unwrap();
        std::fs::write(&plan_path, PLAN_BODY).unwrap();
        fx
    }

    fn session_dir(cwd: &Path, sid: &str) -> PathBuf {
        xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(
            &cwd.to_string_lossy(),
            sid,
        )
        .expect("draft path")
        .parent()
        .expect("session dir")
        .to_path_buf()
    }

    /// First process: the plan review is open and the bus presses Approve.
    /// That starts the implement turn (the wave).
    fn approve_over_bus_in_first_process(fx: &Fixture) {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.session_id = Some(fx.sid.into());
        agent.session.cwd = fx.cwd.clone();
        agent.plan_mode_active = true;
        agent.plan_approval_view = Some(PlanApprovalViewState::for_idle_decision(Some(
            PLAN_BODY.into(),
        )));
        let outcome = agent.bus_approve_plan();
        assert!(
            matches!(
                &outcome,
                InputOutcome::Action(Action::SendPrompt(text)) if text == PLAN_APPROVED_IMPLEMENT_MESSAGE
            ),
            "fixture: bus Approve on the idle plan review starts the implement turn, got {outcome:?}"
        );
        assert!(
            agent.plan_decision_resolved,
            "fixture: Approve resolves the plan"
        );
    }

    /// Second process: `grok-oss --resume` binds the same session id.
    fn resume_in_new_process(fx: &Fixture, plan_mode_active: bool) -> AppView {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.session_id = Some(fx.sid.into());
            agent.session.cwd = fx.cwd.clone();
            agent.session.loading_replay = true;
            agent.plan_mode_active = plan_mode_active;
            agent.prompt.set_text("");
        }
        let _ = crate::app::dispatch::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id: AgentId(0),
                session_id: acp::SessionId::new(fx.sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut app,
        );
        app
    }

    fn assert_no_pending_review(app: &mut AppView, contract: &str) {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "{contract} the plan review was parked again"
        );
        assert!(
            !agent.is_plan_viewer(),
            "{contract} the plan review screen was opened again (look state plan_ready)"
        );
        let outcome = agent.bus_approve_plan();
        assert!(
            !matches!(&outcome, InputOutcome::Action(Action::SendPrompt(_))),
            "{contract} a second bus Approve must not queue the implement prompt again, got {outcome:?}"
        );
    }

    /// #313: the pane was open when the first process last saved its draft.
    /// Resume must not dock that already approved plan as a pending review.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn resume_after_bus_approve_does_not_reopen_the_plan_review_from_the_open_pane_marker() {
        const CONTRACT: &str = "After the plan was approved and its wave started, resume must not reopen it for review:";
        let fx = fixture("resume-approved-plan-marker");
        approve_over_bus_in_first_process(&fx);
        crate::slash::commands::plan::persist_isolated_preview_open(
            &fx.cwd.to_string_lossy(),
            fx.sid,
            true,
        );
        let mut app = resume_in_new_process(&fx, false);
        assert_no_pending_review(&mut app, CONTRACT);
    }

    /// #313: plan mode restored on the resumed session. The draw hook that
    /// opens a resolved plan file must not reopen an approved plan.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn resume_after_bus_approve_does_not_reopen_the_plan_review_on_draw() {
        const CONTRACT: &str = "After the plan was approved and its wave started, a resumed draw must not reopen it for review:";
        let fx = fixture("resume-approved-plan-draw");
        approve_over_bus_in_first_process(&fx);
        let mut app = resume_in_new_process(&fx, true);
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .show_active_resolved_plan_file_if_hidden();
        assert_no_pending_review(&mut app, CONTRACT);
    }
}
