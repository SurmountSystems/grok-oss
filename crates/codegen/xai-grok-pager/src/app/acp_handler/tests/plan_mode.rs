#![cfg_attr(rustfmt, rustfmt::skip)]
    use super::*;
    use crate::app::actions::PermissionLabel;
    use xai_grok_shell::extensions::notification::SessionUpdate as XaiSessionUpdate;

    /// Named contract (operator): live `exit_plan_mode` present-park docks
    /// Isolated Preview and must not cancel nested L2s. Nested
    /// `subagent_sessions` stay Working: `pending_kill` false, `finished`
    /// false, no `Effect::CancelTurn` from the dock.
    #[test]
    fn live_exit_plan_mode_present_still_docks_side_panel() {
        use crate::app::actions::Effect;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.subagent_sessions.insert(
                "child-l2".into(),
                make_subagent_info("child-sess"),
            );
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Live present"));

        assert!(handle_exit_plan_mode(ext, &mut app));
        assert!(
            app.pending_effects.iter().all(|e| !matches!(
                e,
                Effect::CancelTurn { .. }
            )),
            "present-park must not emit Effect::CancelTurn, got {:?}",
            app.pending_effects
        );
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(agent.plan_approval_view.is_some());
        assert!(
            agent.line_viewer.is_some(),
            "live mid-turn present must still auto-open the plan side panel"
        );
        assert_eq!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
        );
        assert!(
            !agent.plan_decision_resolved,
            "present is not Approve; present-park must not resolve the plan"
        );
        let nested = agent
            .subagent_sessions
            .get("child-l2")
            .expect("present-park must keep the nested L2 session");
        assert!(
            !nested.attempt.pending_kill && !nested.finished,
            "nested L2 must stay Working; present-park is not Cancelling"
        );
    }

    /// Restore that arrives before the session is bound must not drop the
    /// reverse-request. SessionLoaded flush parks the waiter. `/view-plan`
    /// during reconnect must dock on that SessionLoaded, not a later manual open.
    #[test]
    fn resume_restore_held_until_session_binds() {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::dispatch::dispatch;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.unbind_session_id();
        }
        app.reconnect_pending = true;
        let slash = dispatch(Action::SendPrompt("/view-plan".into()), &mut app);
        assert!(
            slash.is_empty(),
            "/view-plan is a local slash during reconnect, got {slash:?}"
        );
        assert!(
            app.agents.get(&AgentId(0)).unwrap().view_plan_requested,
            "/view-plan during reconnect must stick until SessionLoaded"
        );
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Held until bind"),
        );
        assert!(!handle_exit_plan_mode(ext, &mut app));
        assert!(
            app.pending_exit_plan_mode.is_some(),
            "restore with no local view must hold the reverse-request"
        );
        assert!(
            app.agents.get(&AgentId(0)).unwrap().plan_approval_view.is_none(),
            "must not park until the session is bound"
        );
        assert!(
            app.agents.get(&AgentId(0)).unwrap().line_viewer.is_none(),
            "held restore must not dock before SessionLoaded"
        );

        dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id: AgentId(0),
                session_id: acp::SessionId::new("sess-1"),
                models: None,
                modes: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
            }),
            &mut app,
        );
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| !p.is_local_idle_decision && p.has_live_ext_waiter()),
                "SessionLoaded flush after bind must park the live waiter"
            );
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "SessionLoaded must dock Approve for /view-plan requested during reconnect"
            );
            agent.approve_plan();
        }
        let response = rx.blocking_recv().expect("Approve must complete the held waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// Named contract (operator): Isolated Preview open, `/rebuild` persist,
    /// SessionLoaded restore docks `line_viewer` again and keeps the live
    /// waiter bind when one exists. Resume / `--continue` must still not
    /// auto-dock when the pane was not open.
    ///
    /// `handle_rebuild_done` calls `persist_session_work_to_disk_for_rebuild`.
    /// That persist path is the product write; this test does not edit
    /// `rebuild.rs`.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_persists_open_plan_pane_and_session_load_docks_it() {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::dispatch::dispatch;
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "sess-1";
        let plan_body = "# Isolated Preview\n\nMust reopen after rebuild\n";
        let marker = xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(
            &cwd_str, sid,
        )
        .expect("session dir")
        .parent()
        .expect("session dir")
        .join("isolated_preview_open");

        let mut closed = make_app_with_agent(sid);
        {
            let agent = closed.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.plan_mode_active = true;
            agent.latest_inline_plan_content = Some(plan_body.into());
            assert!(agent.line_viewer.is_none());
            agent.persist_session_work_to_disk_for_rebuild();
        }
        assert!(
            !marker.is_file(),
            "rebuild persist must not write Isolated Preview open when the pane was shut"
        );
        let _ = dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id: AgentId(0),
                session_id: acp::SessionId::new(sid),
                models: None,
                modes: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
            }),
            &mut closed,
        );
        assert!(
            closed.agents.get(&AgentId(0)).unwrap().line_viewer.is_none(),
            "SessionLoaded must not auto-dock Isolated Preview when the pane was not open"
        );

        let mut app = make_app_with_agent(sid);
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.plan_mode_active = true;
            agent.latest_inline_plan_content = Some(plan_body.into());
            agent.show_plan_preview();
            assert!(
                agent.line_viewer.is_some(),
                "fixture: Isolated Preview is open before /rebuild persist"
            );
            agent.persist_session_work_to_disk_for_rebuild();
        }
        assert!(
            marker.is_file(),
            "successful /rebuild persist must write Isolated Preview open when the pane was docked"
        );

        let mut reopened = make_app_with_agent(sid);
        {
            let agent = reopened.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.cwd = cwd;
            agent.plan_mode_active = true;
            agent.latest_inline_plan_content = Some(plan_body.into());
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.unbind_session_id();
            agent.line_viewer = None;
            agent.plan_approval_view = None;
            agent.session.loading_replay = true;
        }
        reopened.reconnect_pending = true;
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some(plan_body),
        );
        assert!(!handle_exit_plan_mode(ext, &mut reopened));
        assert!(reopened.pending_exit_plan_mode.is_some());
        assert!(
            reopened.agents.get(&AgentId(0)).unwrap().line_viewer.is_none(),
            "held restore must not dock before SessionLoaded"
        );

        dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id: AgentId(0),
                session_id: acp::SessionId::new(sid),
                models: None,
                modes: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent.line_viewer.is_some(),
                "session load after /rebuild must dock Isolated Preview when the pane was open"
            );
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "session load after /rebuild must bind Approve when a live waiter exists"
            );
            assert!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| !p.is_local_idle_decision && p.has_live_ext_waiter()),
                "session load after /rebuild must keep the live waiter bind"
            );
            agent.approve_plan();
        }
        let response = rx.blocking_recv().expect("Approve must complete the restored waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
        assert!(
            !marker.is_file(),
            "SessionLoaded must consume the Isolated Preview open marker so a later resume without the pane does not dock"
        );
    }

    /// Restore / resume re-park must keep the live waiter and must not dock.
    #[test]
    fn resume_restore_parks_waiter_without_docking_side_panel() {
        use crate::app::actions::Action;
        use crate::app::dispatch::dispatch;
        use crate::views::plan_approval_view::{PLAN_IDLE_REVIEW_STATUS, PLAN_READY_STATUS};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
        }
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            assert!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| !p.is_local_idle_decision && p.has_live_ext_waiter()),
                "restore must park a live waiter"
            );
            assert!(
                agent.line_viewer.is_none(),
                "restore must not auto-dock the plan side panel"
            );
            assert_ne!(
                agent.plan_loop_status_label(),
                Some(PLAN_READY_STATUS),
                "restore must not paint Plan ready while the pane is shut"
            );
            assert_ne!(
                agent.plan_loop_status_label(),
                Some(PLAN_IDLE_REVIEW_STATUS),
                "restore must not idle as Plan written. Click or /view-plan"
            );
            assert_ne!(
                agent.plan_loop_status_label(),
                Some("Plan ready. Side panel open"),
                "restore must not claim the side panel is open"
            );
        }

        let _ = dispatch(Action::ShowPlan, &mut app);
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("/view-plan must reopen the restored waiter");
            assert!(!pav.is_local_idle_decision);
            assert!(pav.has_live_ext_waiter());
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "/view-plan must bind Approve to the restored waiter"
            );
            agent.approve_plan();
        }
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// `/view-plan` can open the pane before the resume reverse-request
    /// lands. Restore must keep that pane and bind Approve to the live waiter.
    #[test]
    fn resume_restore_keeps_already_open_plan_pane_and_binds_approve() {
        use crate::views::plan_approval_view::PlanApprovalFocus;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.latest_inline_plan_content = Some("# Already open\n\nBind the waiter\n".into());
            agent.show_plan_preview();
            assert!(
                agent.line_viewer.is_some(),
                "fixture: /view-plan opened the pane before restore"
            );
            assert!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| p.is_local_idle_decision),
                "fixture: open pane is a local idle park until restore"
            );
        }
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent.line_viewer.is_some(),
                "restore must keep the already-open plan pane"
            );
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "restore must bind Approve on the open pane"
            );
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("restore must park the live waiter");
            assert!(!pav.is_local_idle_decision);
            assert!(pav.has_live_ext_waiter());
            assert_eq!(
                pav.focus,
                PlanApprovalFocus::Preview,
                "restore must leave Preview so the composer stays the agent prompt"
            );
            agent.approve_plan();
            assert_eq!(
                agent.prompt.text(),
                "",
                "empty-composer Approve must not invent review notes"
            );
        }
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// `/view-plan` can run before the restore waiter and fail to leave a pane
    /// (no body yet, or a later stale dismiss). Restore must still dock and
    /// bind Approve. Idle `--continue` without that slash must not auto-dock.
    #[test]
    fn resume_restore_docks_when_view_plan_already_requested() {
        use crate::views::plan_approval_view::PlanApprovalFocus;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.open_plan_from_view_plan_or_status();
            agent.line_viewer = None;
            assert!(
                agent.view_plan_requested,
                "fixture: /view-plan ran and still wants the pane"
            );
            assert!(agent.plan_approval_view.is_none() || agent.line_viewer.is_none());
        }
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter after slash"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent.line_viewer.is_some(),
                "restore must open the pane the slash already asked for"
            );
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "restore must bind Approve after a racing /view-plan"
            );
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("restore must park the live waiter");
            assert!(!pav.is_local_idle_decision);
            assert!(pav.has_live_ext_waiter());
            assert_eq!(pav.focus, PlanApprovalFocus::Preview);
            agent.approve_plan();
            assert_eq!(agent.prompt.text(), "");
        }
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// Restore can land while `/view-plan` is still in the composer (Enter
    /// not processed). That slash is a command, not keep-draft review notes.
    #[test]
    fn resume_restore_docks_when_composer_holds_view_plan_slash() {
        use crate::views::plan_approval_view::PlanApprovalFocus;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.prompt.set_text("/view-plan");
        }
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter from in-flight slash"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent.line_viewer.is_some(),
                "restore must dock for an in-flight /view-plan slash"
            );
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "restore must bind Approve for an in-flight /view-plan slash"
            );
            assert_eq!(
                agent.prompt.text(),
                "",
                "/view-plan in the composer is the slash, not a draft"
            );
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("restore must park the live waiter");
            assert!(!pav.is_local_idle_decision);
            assert_eq!(pav.focus, PlanApprovalFocus::Preview);
            assert_ne!(
                pav.stashed_prompt.text.trim(),
                "/view-plan",
                "Approve must not treat the slash as keep-draft review notes"
            );
            agent.approve_plan();
            assert_eq!(agent.prompt.text(), "");
        }
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// `--continue` restore must keep typed Revise-box text and must not
    /// wrap it as Approve review notes (isolated present stays Preview).
    #[test]
    fn resume_restore_keeps_revise_box_draft() {
        use crate::app::app_view::InputOutcome;
        use crate::views::plan_approval_view::PlanApprovalFocus;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# First park"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            if let Some(ref mut pav) = agent.plan_approval_view {
                pav.focus = PlanApprovalFocus::Prompt;
                pav.prompt_intent = crate::views::plan_approval_view::PlanPromptIntent::Revise;
            }
            agent.prompt.set_text("please add auth middleware");
            agent.snapshot_or_clear_plan_feedback_draft();
            agent.cancel_line_viewer();
            assert_eq!(agent.prompt.text(), "please add auth middleware");
        }

        seed_pending_tool(
            app.agents.get_mut(&AgentId(0)).unwrap(),
            "exit-plan-mode-resume-sess-1",
            "CreatePlan",
        );
        let (ext, rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert_eq!(
                agent.prompt.text(),
                "please add auth middleware",
                "--continue restore must keep the Revise box text, got {:?}",
                agent.prompt.text()
            );
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("restore must park the live waiter");
            assert_eq!(pav.focus, PlanApprovalFocus::Preview);
            assert_eq!(
                pav.feedback_draft.text(),
                "please add auth middleware"
            );
            let outcome = agent.approve_plan();
            assert_eq!(
                agent.prompt.text(),
                "please add auth middleware",
                "Approve must not consume a later composer draft as review notes"
            );
            assert!(
                !matches!(
                    &outcome,
                    InputOutcome::Action(crate::app::actions::Action::Interject { text, .. })
                        if text.contains("review comments")
                ),
                "isolated present Approve must not wrap the restored draft; got {outcome:?}"
            );
        }
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(parsed["outcome"], "approved");
    }

    /// Restore after Approve/Quit must not re-arm Plan ready chrome.
    #[test]
    fn resume_restore_skips_when_plan_decision_resolved() {
        use crate::views::plan_approval_view::PLAN_READY_STATUS;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.plan_decision_resolved = true;
            agent.prompt.set_text("btcdragonlord.com is not mine either btw");
        }
        let (ext, _rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Leftover after Approve"),
        );
        let _ = handle_exit_plan_mode(ext, &mut app);
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_none(),
            "restore must not re-park after Approve/Quit"
        );
        assert!(agent.plan_decision_resolved);
        assert!(agent.line_viewer.is_none());
        assert_ne!(agent.plan_loop_status_label(), Some(PLAN_READY_STATUS));
        assert_eq!(
            agent.prompt.text(),
            "btcdragonlord.com is not mine either btw",
            "restore skip must keep the mid-type draft"
        );
    }

    #[test]
    fn exit_plan_mode_auto_opens_inline_cursor_plan_preview() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Cursor Plan"));

        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();

        assert!(agent.plan_approval_view.is_some());
        assert_eq!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|v| v.markdown_content_for_test()),
            Some("# Cursor Plan")
        );
    }

    #[test]
    fn exit_plan_keeps_inline_plan_preview_available() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# First Plan"));

        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert_eq!(
                agent.plan_approval_view.as_ref().map(|s| s.source),
                Some(crate::views::plan_approval_view::PlanReviewSource::Inline)
            );
            agent.line_viewer = None;
            agent.show_plan_preview();
            assert_eq!(
                agent
                    .line_viewer
                    .as_ref()
                    .and_then(|v| v.markdown_content_for_test()),
                Some("# First Plan")
            );
        }
    }

    #[test]
    fn exit_plan_without_inline_content_uses_file_backed_source() {
        let mut app = make_app_with_agent("sess-1");
        let (ext, _rx) = make_exit_plan_ext(Some("# File Plan"));

        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.kept_plan.body().is_none());

        assert_eq!(
            agent.plan_approval_view.as_ref().map(|s| s.source),
            Some(crate::views::plan_approval_view::PlanReviewSource::FileBacked)
        );
        // A file-backed body still opens from the request's plan_content even when plan.md is not on disk under the agent's cwd
        assert_eq!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|v| v.markdown_content_for_test()),
            Some("# File Plan")
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.feedback_active()),
            "file-backed exit_plan_mode must arm five-CTA approval chrome"
        );
        assert_eq!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
            "file-backed park is review, not Waiting on plan approval"
        );
    }

    #[test]
    fn exit_plan_mode_empty_opens_placeholder_preview() {
        // An empty plan.md must still open the approval UI
        // Otherwise the user only sees "Waiting on plan approval" with a dead Tab:plan and thinks the session is stuck
        let mut app = make_app_with_agent("sess-1");
        let (ext, _rx) = make_exit_plan_ext(None);

        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();

        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("plan_approval_view must be set");
        assert!(!pav.has_plan);
        assert_eq!(
            pav.focus,
            crate::views::plan_approval_view::PlanApprovalFocus::Preview,
            "empty approval must keep Preview focus once the placeholder opens"
        );
        assert_eq!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|v| v.markdown_content_for_test()),
            Some(crate::views::plan_approval_view::EMPTY_PLAN_PLACEHOLDER)
        );
    }

    #[test]
    fn exit_plan_mode_dismisses_open_modal() {
        // Regression: if the Ctrl+P command palette is open when the agent calls exit_plan_mode, the modal must be dismissed
        // Otherwise the modal hides the line viewer in draw order while input routes to the invisible line viewer, leaving the user stuck
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.active_modal = Some(crate::views::modal::ActiveModal::CommandPalette {
                entries: crate::views::modal::default_palette_entries(
                    agent.sharing_enabled,
                    &agent.prompt.slash_controller,
                ),
                state: crate::views::picker::PickerState::input_active(),
                window: crate::views::modal_window::ModalWindowState::new(),
            });
        }

        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Cursor Plan"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.active_modal.is_none(),
            "exit_plan_mode must dismiss the open modal so the plan preview is visible"
        );
        assert!(agent.plan_approval_view.is_some());
        assert!(agent.line_viewer.is_some());
    }

    #[test]
    fn exit_plan_mode_dismisses_open_block_viewer() {
        // Regression: if an Edit/tool block_viewer is open when exit_plan_mode opens, dismiss it so wheel scroll reaches the plan line_viewer
        // Draw returns on line_viewer (the plan stays visible), but handle_scroll prefers block_viewer while it remains in state
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.block_viewer = Some(crate::views::block_viewer::BlockViewerPane::for_plain_text(
                "edit",
                "diff content",
            ));
        }

        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Cursor Plan"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.block_viewer.is_none(),
            "exit_plan_mode must dismiss open block_viewer so the plan can scroll"
        );
        assert!(agent.plan_approval_view.is_some());
        assert!(agent.line_viewer.is_some());
    }

    #[test]
    fn new_exit_plan_mode_present_clears_decision_resolved_and_in_flight() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.plan_decision_resolved = true;
            agent.plan_feedback_in_flight = Some(
                crate::views::plan_approval_view::PlanFeedbackInFlight::Revising,
            );
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Second plan"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            !agent.plan_decision_resolved,
            "new exit_plan_mode present must clear plan_decision_resolved"
        );
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "new exit_plan_mode present must clear plan_feedback_in_flight"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "new present must park review chrome (not auto-approve)"
        );
    }

    #[test]
    fn later_empty_exit_plan_request_clears_stale_inline_plan() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (first, _first_rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# First Plan"));
        let (second, _second_rx) = make_exit_plan_ext(None);

        assert!(handle_exit_plan_mode(first, &mut app));
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            assert_eq!(
                agent.kept_plan.body(),
                Some("# First Plan")
            );
        }
        assert!(handle_exit_plan_mode(second, &mut app));
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.kept_plan.body().is_none());
        // An empty approval still opens the placeholder, not a silent "no plan" toast, so the user always sees a way to proceed
        assert_eq!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|v| v.markdown_content_for_test()),
            Some(crate::views::plan_approval_view::EMPTY_PLAN_PLACEHOLDER)
        );
    }

    #[test]
    fn later_oversized_exit_plan_request_clears_stale_inline_plan() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (first, _first_rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# First Plan"));
        let over = "x".repeat(
            usize::try_from(crate::app::agent_view::MAX_KEPT_PLAN_FILE_BYTES.saturating_add(1))
                .expect("cap fits usize"),
        );
        let (second, _second_rx) = make_exit_plan_ext(Some(over.as_str()));

        assert!(handle_exit_plan_mode(first, &mut app));
        assert!(handle_exit_plan_mode(second, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            !agent.kept_plan.is_kept(),
            "oversized inline must not leave the prior keep"
        );
        assert_ne!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|v| v.markdown_content_for_test()),
            Some("# First Plan"),
            "preview must not fall back to the stale keep"
        );
    }

    #[test]
    fn exit_plan_mode_shows_overlay() {
        let mut app = make_app_with_agent("sess-A");
        assert!(!app.agents.get(&AgentId(0)).unwrap().session.is_yolo());

        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let ext_req = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "sess-A".into(),
            tool_call_id: "tc-normal".into(),
            plan_content: Some("# Plan\nDo stuff".into()),
            soft_plan_identity: None,
        };
        let raw = serde_json::value::to_raw_value(&ext_req).unwrap();
        let msg = AcpClientMessage::ExtMethod(xai_acp_lib::AcpArgs {
            request: acp::ExtRequest::new("x.ai/exit_plan_mode", raw.into()),
            response_tx: tx,
        });

        let affected = handle(msg, &mut app);

        assert!(affected, "opening the overlay should need a redraw");
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some(),
            "plan_approval_view must be set for interactive approval"
        );
        assert!(
            rx.try_recv().is_err(),
            "response must NOT have been sent yet (waiting for user)"
        );
    }

    #[test]
    fn exit_plan_mode_shows_overlay_even_in_yolo() {
        let mut app = make_app_with_agent("sess-A");
        app.agents.get_mut(&AgentId(0)).unwrap().session.yolo_mode = true;

        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let ext_req = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "sess-A".into(),
            tool_call_id: "tc-yolo".into(),
            plan_content: Some("# Plan\nDo stuff".into()),
            soft_plan_identity: None,
        };
        let raw = serde_json::value::to_raw_value(&ext_req).unwrap();
        let msg = AcpClientMessage::ExtMethod(xai_acp_lib::AcpArgs {
            request: acp::ExtRequest::new("x.ai/exit_plan_mode", raw.into()),
            response_tx: tx,
        });

        let affected = handle(msg, &mut app);

        assert!(affected, "overlay should open even in yolo mode");
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.plan_approval_view.is_some(),
            "plan_approval_view must be set even in always-approve mode"
        );
        assert!(
            rx.try_recv().is_err(),
            "response must NOT have been sent yet (waiting for user)"
        );
    }

    #[test]
    fn exit_plan_mode_routes_to_background_session_not_active_view() {
        let mut app = make_app_with_agent("sess-A");
        insert_agent(&mut app, AgentId(1), Some("sess-B"));

        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let ext_req = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "sess-B".into(),
            tool_call_id: "tc-bg-plan".into(),
            plan_content: Some("# Plan".into()),
            soft_plan_identity: None,
        };
        let raw = serde_json::value::to_raw_value(&ext_req).unwrap();
        let msg = AcpClientMessage::ExtMethod(xai_acp_lib::AcpArgs {
            request: acp::ExtRequest::new("x.ai/exit_plan_mode", raw.into()),
            response_tx: tx,
        });

        let affected = handle(msg, &mut app);

        assert!(
            !affected,
            "a background-session plan approval must not redraw the active view"
        );
        assert!(
            app.agents
                .get(&AgentId(1))
                .unwrap()
                .plan_approval_view
                .is_some(),
            "plan approval must be parked on the session that asked (background agent B)"
        );
        assert!(
            app.agents
                .get(&AgentId(0))
                .unwrap()
                .plan_approval_view
                .is_none(),
            "plan approval must NOT land on the unrelated active agent A"
        );
        assert!(rx.try_recv().is_err(), "response must NOT be sent yet");
    }

    /// Regression: tool-call titles containing `"enter_plan_mode"` must not flip plan mode.
    /// The substring matcher used to flip it on any tool mentioning the phrase, e.g. a Grep with that pattern, leaving the session stuck.
    #[test]
    fn tool_call_with_enter_plan_mode_substring_does_not_activate_plan_mode() {
        let mut agent = make_agent(Some("s1"));
        assert!(!agent.plan_mode_active);

        let updates = [
            make_tool_call("enter_plan_mode"),
            make_tool_call_update("enter_plan_mode"),
            make_tool_call("Execute `rg enter_plan_mode`"),
            make_tool_call_update("Execute `rg enter_plan_mode`"),
            make_tool_call_update("Plan mode entered"),
            make_tool_call("mcp__foo__enter_plan_mode"),
        ];
        for update in &updates {
            let transition = detect_plan_mode_change_replayed(update, &mut agent, false);
            assert_eq!(
                transition,
                None,
                "tool-call title (not a CurrentModeUpdate) must not request refresh"
            );
            assert!(
                !agent.plan_mode_active,
                "tool-call title must not flip plan mode"
            );
        }
    }

    /// Symmetric: tool-call titles containing `"exit_plan_mode"` must not deactivate plan mode either.
    /// Exit is signaled by `CurrentModeUpdate`.
    #[test]
    fn tool_call_with_exit_plan_mode_substring_does_not_deactivate_plan_mode() {
        let mut agent = make_agent(Some("s1"));
        agent.plan_mode_active = true;

        let updates = [
            make_tool_call("exit_plan_mode"),
            make_tool_call_update("exit_plan_mode"),
            make_tool_call_update("Plan mode exited"),
            make_tool_call("Execute `rg exit_plan_mode`"),
        ];
        for update in &updates {
            let transition = detect_plan_mode_change_replayed(update, &mut agent, false);
            assert_eq!(transition, None);
            assert!(
                agent.plan_mode_active,
                "tool-call title must not flip plan mode"
            );
        }
    }

    #[test]
    fn detect_plan_mode_change_classifies_transitions() {
        // (staged pending, was_active, mode id; `None` is a tool-call update) -> transition
        let cases = [
            (None, false, Some("plan"), Some(PlanModeTransition::EnteredByAgent)),
            (Some(true), false, Some("plan"), Some(PlanModeTransition::EnteredByUser)),
            (Some(false), false, Some("plan"), Some(PlanModeTransition::EnteredByUser)),
            (Some(true), true, Some("plan"), Some(PlanModeTransition::Unchanged)),
            (Some(true), true, Some("default"), Some(PlanModeTransition::Exited)),
            (None, true, Some("browser_use"), Some(PlanModeTransition::Exited)),
            (Some(true), false, None, None),
        ];
        for (pending, was_active, mode_id, expected) in cases {
            let label = format!("pending={pending:?} was_active={was_active} mode={mode_id:?}");
            let mut agent = make_agent(Some("s1"));
            agent.plan_mode_active = was_active;
            agent.plan_mode_pending = pending;
            let update = match mode_id {
                Some(id) => make_current_mode_update(id),
                None => make_tool_call("enter_plan_mode"),
            };

            let transition = detect_plan_mode_change_replayed(&update, &mut agent, false);

            assert_eq!(transition, expected, "{label}");
            if transition.is_some() {
                assert_eq!(agent.plan_mode_active, mode_id == Some("plan"), "{label}");
                if pending == Some(true) && mode_id == Some("default") {
                    assert_eq!(agent.plan_mode_pending, Some(true), "{label}");
                } else {
                    assert!(agent.plan_mode_pending.is_none(), "{label}");
                }
            } else {
                assert_eq!(agent.plan_mode_active, was_active, "{label}");
                assert_eq!(agent.plan_mode_pending, pending, "{label}");
            }
        }
    }

    fn current_mode_update_msg(session_id: &str, mode_id: &str, is_replay: bool) -> AcpClientMessage {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = acp::SessionNotification::new(
            acp::SessionId::new(session_id),
            make_current_mode_update(mode_id),
        )
        .meta(serde_json::json!({ "isReplay": is_replay }).as_object().cloned());
        AcpClientMessage::SessionNotification(xai_acp_lib::AcpArgs {
            request,
            response_tx: tx,
        })
    }

    fn plan_entry_rows(app: &AppView) -> Vec<PermissionLabel> {
        test_agent(app, AgentId(0))
            .scrollback
            .session_events()
            .into_iter()
            .filter_map(|event| match event {
                SessionEvent::PlanModeEnteredByAgent { permission } => Some(permission),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn agent_plan_entry_pushes_scrollback_row_once() {
        let mut app = make_app_with_agent("sess-plan");
        app.current_ui.permission_mode = Some("auto".into());
        app.agents.get_mut(&AgentId(0)).unwrap().session.yolo_mode = true;

        let _ = handle(current_mode_update_msg("sess-plan", "plan", false), &mut app);
        assert_eq!(plan_entry_rows(&app), vec![PermissionLabel::AlwaysApprove]);
        assert!(test_agent(&app, AgentId(0)).plan_mode_active);

        // `loading_replay` makes the replayed update acceptable, so the gate (not the drop) suppresses the row
        let _ = handle(current_mode_update_msg("sess-plan", "default", false), &mut app);
        app.agents.get_mut(&AgentId(0)).unwrap().session.loading_replay = true;
        let _ = handle(current_mode_update_msg("sess-plan", "plan", true), &mut app);
        assert_eq!(plan_entry_rows(&app).len(), 1, "replayed entry must not add a row");
        assert!(test_agent(&app, AgentId(0)).plan_mode_active, "state still applies on replay");

        let _ = handle(current_mode_update_msg("sess-plan", "default", false), &mut app);
        let _ = handle(current_mode_update_msg("sess-plan", "plan", false), &mut app);
        assert_eq!(plan_entry_rows(&app).len(), 1, "entry during a session load must not add a row");

        app.agents.get_mut(&AgentId(0)).unwrap().session.loading_replay = false;
        for staged in [Some(true), Some(false)] {
            let _ = handle(current_mode_update_msg("sess-plan", "default", false), &mut app);
            app.agents.get_mut(&AgentId(0)).unwrap().plan_mode_pending = staged;
            let _ = handle(current_mode_update_msg("sess-plan", "plan", false), &mut app);
            assert_eq!(
                plan_entry_rows(&app).len(),
                1,
                "user-driven entry (staged {staged:?}) must not add a row"
            );
            assert!(test_agent(&app, AgentId(0)).plan_mode_active);
        }
    }

    fn plan_kept_msg(session_id: &str, plan_uri: &str, content: &str) -> AcpClientMessage {
        make_ext_session_notification(
            session_id,
            XaiSessionUpdate::PlanKept {
                plan_uri: plan_uri.to_owned(),
                content: content.to_owned(),
            },
        )
    }

    fn create_plan_tool_call(text: &str) -> AcpClientMessage {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = acp::SessionNotification::new(
            acp::SessionId::new("sess-plan"),
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(acp::ToolCallId::new("tc-plan"), "CreatePlan".to_owned())
                    .kind(acp::ToolKind::Other)
                    .status(acp::ToolCallStatus::Completed)
                    .content(vec![acp::ToolCallContent::Content(acp::Content::new(
                        acp::ContentBlock::Text(acp::TextContent::new(text)),
                    ))]),
            ),
        );
        AcpClientMessage::SessionNotification(xai_acp_lib::AcpArgs {
            request,
            response_tx: tx,
        })
    }

    #[test]
    fn tool_call_create_plan_does_not_become_a_keep() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
        }
        let _ = handle(create_plan_tool_call("# Build it\n"), &mut app);
        assert!(
            !test_agent(&app, AgentId(0)).kept_plan.is_kept(),
            "keep comes from PlanKept, not a tool-call title"
        );
    }

    #[test]
    fn default_confirm_does_not_cancel_in_turn_review() {
        let mut app = make_app_with_agent("sess-1");
        let (ext, mut rx) = make_exit_plan_ext(Some("# Held plan"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.plan_mode_active = true;

        let transition = detect_plan_mode_change_replayed(&make_current_mode_update("default"), agent, false);
        assert_eq!(transition, Some(PlanModeTransition::Exited));
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_in_turn()),
            "Shift+Tab Default must not drop a held in-turn review"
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
    fn default_confirm_still_dismisses_post_turn_review() {
        let mut app = make_app_with_agent("sess-1");
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.plan_mode_active = true;
        agent.post_turn_plan_review = true;
        agent.kept_plan = crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.open_post_turn_plan_review();
        assert!(agent.plan_approval_view.as_ref().is_some_and(|pav| pav.is_after_turn()));

        detect_plan_mode_change_replayed(&make_current_mode_update("default"), agent, false);
        assert!(
            agent.plan_approval_view.is_none(),
            "Default still drops a post-turn review after last_plan is gone"
        );
        assert!(!agent.kept_plan.is_kept());
    }

    #[test]
    fn handle_end_turn_then_plan_kept_opens_post_turn_review() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
            agent.begin_local_turn("p-plan");
        }
        prompt_response(&mut app, "p-plan");
        assert!(
            test_agent(&app, AgentId(0)).plan_approval_view.is_none(),
            "EndTurn with no keep must not mount approve/build"
        );
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        let agent = test_agent(&app, AgentId(0));
        assert_eq!(
            agent
                .plan_approval_view
                .as_ref()
                .and_then(|pav| pav.plan_content.as_deref()),
            Some("# Build it\n"),
        );
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_after_turn()),
            "late PlanKept after EndTurn must open approve/build"
        );
    }

    #[test]
    fn handle_plan_kept_then_end_turn_opens_post_turn_review() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
            agent.begin_local_turn("p-plan");
        }
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        assert_eq!(
            Some("# Build it\n"),
            test_agent(&app, AgentId(0)).kept_plan.body(),
            "PlanKept must set the keep through handle()"
        );
        prompt_response(&mut app, "p-plan");
        let agent = test_agent(&app, AgentId(0));
        assert_eq!(
            agent
                .plan_approval_view
                .as_ref()
                .and_then(|pav| pav.plan_content.as_deref()),
            Some("# Build it\n"),
        );
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_after_turn()),
            "EndTurn must open approve/build from PlanKept"
        );
    }

    #[test]
    fn plan_kept_replaces_the_keep_and_refreshes_mounted_review() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
        }
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/first.plan.md", "# First body\n"),
            &mut app,
        );
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .open_post_turn_plan_review();
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/second.plan.md", "# Second body\n"),
            &mut app,
        );
        let agent = test_agent(&app, AgentId(0));
        assert_eq!(
            agent
                .plan_approval_view
                .as_ref()
                .and_then(|pav| pav.plan_content.as_deref()),
            Some("# Second body\n"),
        );
        assert_eq!(
            agent.kept_plan.path(),
            Some(std::path::Path::new("/tmp/second.plan.md")),
        );
    }

    #[test]
    fn plan_cleared_forgets_the_keep() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
        }
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .open_post_turn_plan_review();
        let _ = handle(
            make_ext_session_notification("sess-plan", XaiSessionUpdate::PlanCleared),
            &mut app,
        );
        let agent = test_agent(&app, AgentId(0));
        assert!(!agent.kept_plan.is_kept());
        assert!(agent.plan_approval_view.is_none());
    }

    #[test]
    fn plan_cleared_during_staged_reentry_keeps_the_review() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
        }
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.open_post_turn_plan_review();
            agent.stage_plan_mode(true);
        }
        // confirm_mode: CurrentModeUpdate(Default) then PlanCleared.
        let _ = handle(current_mode_update_msg("sess-plan", "default", false), &mut app);
        let _ = handle(
            make_ext_session_notification("sess-plan", XaiSessionUpdate::PlanCleared),
            &mut app,
        );
        let agent = test_agent(&app, AgentId(0));
        assert!(
            agent.kept_plan.is_kept(),
            "PlanCleared during staged re-entry must keep the plan"
        );
        assert!(
            agent
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.is_after_turn()),
            "PlanCleared during staged re-entry must leave approve/build mounted"
        );
        assert_eq!(agent.plan_mode_pending, Some(true));
    }

    #[test]
    fn plan_executing_commits_approved() {
        let mut app = make_app_with_agent("sess-plan");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.post_turn_plan_review = true;
            agent.plan_mode_active = true;
        }
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .open_post_turn_plan_review();
        let _ = handle(
            make_ext_session_notification(
                "sess-plan",
                XaiSessionUpdate::PlanExecuting,
            ),
            &mut app,
        );
        let agent = test_agent(&app, AgentId(0));
        assert!(agent.plan_approval_view.is_none());
        assert!(!agent.plan_mode_active);
    }

    #[test]
    fn replayed_plan_kept_does_not_set_a_keep() {
        let mut app = make_app_with_agent("sess-plan");
        app.agents.get_mut(&AgentId(0)).unwrap().session.loading_replay = true;
        let _ = handle(
            plan_kept_msg("sess-plan", "file:///tmp/p.plan.md", "# Build it\n"),
            &mut app,
        );
        assert!(!test_agent(&app, AgentId(0)).kept_plan.is_kept());
    }

    /// Isolated `plan.md` present must not wipe a mid-compose draft or treat
    /// the next letter as Approve. L1 stays the typer.
    #[test]
    fn exit_plan_mode_keeps_mid_compose_draft_and_a_types() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("oh you interrupted my typing");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Isolated plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().contains("oh you interrupted my typing"),
            "present must keep the live composer draft, got {:?}",
            agent.prompt.text()
        );
        assert!(agent.plan_approval_view.is_some());
        assert!(
            agent.line_viewer.is_some(),
            "soft park still auto-opens the plan.md side panel"
        );

        let a = Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        let _ = agent.handle_input(&a, &ActionRegistry::defaults());
        assert!(
            agent.plan_approval_view.is_some(),
            "mid-compose `a` must type, not Approve"
        );
        assert!(
            agent.prompt.text().contains("oh you interrupted my typing"),
            "draft must still be in the composer after `a`"
        );
        assert!(
            agent.prompt.text().contains('a'),
            "the typed `a` must land in the composer, got {:?}",
            agent.prompt.text()
        );
    }

    /// Force-fullscreen modal park is paint-only. Mid-compose keys stay text.
    #[test]
    fn exit_plan_mode_modal_park_does_not_steal_mid_compose_keys() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        app.current_ui.plan_approval_park = Some("modal".into());
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("still typing a thought");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Modal plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let viewer = agent
            .line_viewer
            .as_ref()
            .expect("modal park still opens plan.md");
        assert!(
            viewer.fullscreen,
            "modal park may paint fullscreen; it must not steal keys"
        );
        assert!(
            agent.prompt.text().contains("still typing a thought"),
            "modal present must keep the live draft, got {:?}",
            agent.prompt.text()
        );

        let q = Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        let _ = agent.handle_input(&q, &ActionRegistry::defaults());
        assert!(
            agent.plan_approval_view.is_some(),
            "mid-compose `q` must type, not Quit"
        );
        assert!(
            agent.prompt.text().contains('q'),
            "typed `q` must land in the composer, got {:?}",
            agent.prompt.text()
        );
    }

    /// Empty composer after present: printable letters still go to the
    /// composer (non-capturing side panel). Empty-prompt `a` types the letter a.
    #[test]
    fn exit_plan_mode_empty_present_printable_goes_to_composer() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Empty present"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.prompt.text().trim().is_empty());
        let h = Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        let _ = agent.handle_input(&h, &ActionRegistry::defaults());
        assert!(
            agent.plan_approval_view.is_some(),
            "a non-accelerator letter must not decide the plan"
        );
        assert_eq!(
            agent.prompt.text(),
            "h",
            "printable keys go to the composer after present, got {:?}",
            agent.prompt.text()
        );
    }

    fn assert_exit_plan_approved(
        rx: tokio::sync::oneshot::Receiver<xai_acp_lib::AcpResult<acp::ExtResponse>>,
    ) {
        let response = rx.blocking_recv().expect("Approve must complete the live waiter");
        let raw = response.expect("waiter response Ok");
        let parsed: serde_json::Value = serde_json::from_str(raw.0.get()).expect("json");
        assert_eq!(
            parsed["outcome"], "approved",
            "Approve must complete x.ai/exit_plan_mode as approved; got {parsed:?}"
        );
    }

    /// `/view-plan` after the live present panel is dismissed must reopen
    /// that waiter. Approve must complete the reverse-request. Do not invent
    /// a local idle park whose Approve does nothing to the tool.
    #[test]
    fn view_plan_slash_binds_approve_to_live_exit_plan_mode_waiter() {
        use crate::app::actions::Action;
        use crate::app::dispatch::dispatch;

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "call-view-plan-waiter", "CreatePlan");
            agent.plan_mode_active = true;
        }
        let (ext, rx) =
            make_exit_plan_ext_with_tool_call_id("call-view-plan-waiter", Some("# Live waiter"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| !p.is_local_idle_decision && p.has_live_ext_waiter()),
                "fixture: live exit_plan_mode waiter is parked"
            );
            agent.cancel_line_viewer();
            assert!(agent.line_viewer.is_none(), "fixture: panel dismissed");
        }

        let _ = dispatch(Action::ShowPlan, &mut app);

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("/view-plan must reopen the live waiter park");
        assert!(
            !pav.is_local_idle_decision,
            "/view-plan must not replace the live waiter with a local idle park"
        );
        assert!(
            pav.has_live_ext_waiter(),
            "/view-plan must keep the live reverse-request channel"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.feedback_active()),
            "/view-plan must open the live waiter panel with Approve bound"
        );

        agent.approve_plan();
        assert_exit_plan_approved(rx);
    }

    /// Status click uses the same bind as `/view-plan`: reopen the live
    /// waiter, do not open a second view-only panel.
    #[test]
    fn plan_status_click_binds_approve_to_live_exit_plan_mode_waiter() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "call-status-waiter", "CreatePlan");
            agent.plan_mode_active = true;
        }
        let (ext, rx) =
            make_exit_plan_ext_with_tool_call_id("call-status-waiter", Some("# Status waiter"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.cancel_line_viewer();
            // Status click / plan-chip path (`open_plan_from_view_plan_or_status`).
            agent.open_plan_from_view_plan_or_status();
            let pav = agent
                .plan_approval_view
                .as_ref()
                .expect("status click must reopen the live waiter");
            assert!(!pav.is_local_idle_decision);
            assert!(pav.has_live_ext_waiter());
            assert!(
                agent
                    .line_viewer
                    .as_ref()
                    .is_some_and(|v| v.feedback_active()),
                "status click must open the live waiter panel"
            );
            agent.approve_plan();
        }
        assert_exit_plan_approved(rx);
    }

    /// `/view-plan` while a subagent is focused must still bind to the live
    /// parent `exit_plan_mode` waiter. Do not park a local idle on the child
    /// whose Approve leaves the tool waiting.
    #[test]
    fn view_plan_from_subagent_binds_to_parent_live_waiter() {
        use crate::app::actions::Action;
        use crate::app::dispatch::dispatch;

        let mut app = make_app_with_parent_and_child("sess-1", "child-sess");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "call-parent-waiter", "CreatePlan");
            agent.plan_mode_active = true;
        }
        let (ext, rx) =
            make_exit_plan_ext_with_tool_call_id("call-parent-waiter", Some("# Parent waiter"));
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.cancel_line_viewer();
            agent.active_subagent = Some("child-sess".into());
        }

        let _ = dispatch(Action::ShowPlan, &mut app);

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(
            agent
                .subagent_views
                .get("child-sess")
                .is_some_and(|c| c.plan_approval_view.is_none()
                    || c.plan_approval_view
                        .as_ref()
                        .is_some_and(|p| !p.is_local_idle_decision)),
            "/view-plan must not invent a child local-idle park"
        );
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("/view-plan must keep the parent live waiter");
        assert!(!pav.is_local_idle_decision);
        assert!(pav.has_live_ext_waiter());
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.feedback_active()),
            "/view-plan must open the parent live waiter panel"
        );
        agent.approve_plan();
        assert_exit_plan_approved(rx);
    }

    /// Resume / rebuild with a live waiter and a mid-type draft must not
    /// paint Plan ready while the pane is shut and Enter is send.
    #[test]
    fn resume_restore_does_not_paint_plan_ready_while_composer_is_send_armed() {
        use crate::app::agent::AgentState;
        use crate::views::plan_approval_view::{PLAN_IDLE_REVIEW_STATUS, PLAN_READY_STATUS};

        const DRAFT: &str = "btcdragonlord.com is not mine either btw";
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.session.state = AgentState::Idle;
            agent.prompt.set_text(DRAFT);
        }
        let (ext, _rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert_eq!(agent.prompt.text(), DRAFT, "restore must keep the mid-type draft");
        assert!(
            agent.line_viewer.is_none(),
            "restore must not auto-dock the plan side panel"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "shut pane + Enter:send must not paint Plan ready"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_IDLE_REVIEW_STATUS),
            "restore must not idle as Plan written. Click or /view-plan"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some("Plan ready. Side panel open"),
        );
    }

    /// Resume / rebuild re-park must not dock the pane when they were typing.
    #[test]
    fn resume_restore_does_not_open_pane_when_composer_has_draft() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.prompt.set_text("still typing after the reboot");
        }
        let (ext, _rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.prompt.text(),
            "still typing after the reboot",
            "resume present must keep the mid-compose draft"
        );
        assert!(
            agent.line_viewer.is_none(),
            "resume must not auto-open the plan pane while they are typing"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(crate::views::plan_approval_view::PLAN_READY_STATUS),
            "resume must not paint Plan ready while the pane is shut"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(crate::views::plan_approval_view::PLAN_IDLE_REVIEW_STATUS),
        );
    }

    /// Idle resume waiter must not steal Enter. A non-empty composer submits
    /// a normal prompt. Empty Enter still never Approves.
    #[test]
    fn resume_restore_mid_compose_enter_sends_normal_prompt() {
        use crate::actions::ActionRegistry;
        use crate::app::actions::Action;
        use crate::app::app_view::InputOutcome;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.prompt.set_text("send this as a normal prompt");
        }
        let (ext, mut rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert!(
                    text.contains("send this as a normal prompt"),
                    "Enter must submit the composer as a normal prompt, got {text:?}"
                );
            }
            other => panic!("Enter must SendPrompt, got {other:?}"),
        }
        assert!(
            agent.plan_approval_view.is_some(),
            "submitting a normal prompt must not Approve or Revise the parked plan"
        );
        assert_ne!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Plan revision sent."),
            "Enter must not steal the draft as Revise notes"
        );
        assert!(
            rx.try_recv().is_err(),
            "Enter must not complete the exit_plan_mode waiter"
        );
    }

    /// Live mid-turn present must not steal Enter either. Draft stays a
    /// normal prompt, not Revise notes.
    #[test]
    fn live_present_mid_compose_enter_sends_normal_prompt() {
        use crate::actions::ActionRegistry;
        use crate::app::actions::Action;
        use crate::app::app_view::InputOutcome;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("oh you interrupted my typing");
        }
        let (ext, mut rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Isolated plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(
            agent.prompt.text().contains("oh you interrupted my typing"),
            "present must keep the live composer draft"
        );
        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        match outcome {
            InputOutcome::Action(Action::SendPrompt(text)) => {
                assert!(
                    text.contains("oh you interrupted my typing"),
                    "Enter must submit the draft as a normal prompt, got {text:?}"
                );
            }
            other => panic!("Enter must SendPrompt after live present, got {other:?}"),
        }
        assert!(
            agent.plan_approval_view.is_some(),
            "normal submit must leave the plan waiter parked"
        );
        assert_ne!(
            agent.toast.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Plan revision sent.")
        );
        assert!(rx.try_recv().is_err(), "Enter must not Approve or Revise");
    }

    /// Empty Enter on the idle resume waiter never Approves.
    #[test]
    fn resume_restore_empty_enter_never_approves() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "exit-plan-mode-resume-sess-1", "CreatePlan");
            agent.plan_mode_active = true;
            agent.prompt.set_text("");
        }
        let (ext, mut rx) = make_exit_plan_ext_with_tool_call_id(
            "exit-plan-mode-resume-sess-1",
            Some("# Restored waiter"),
        );
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let _ = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "empty Enter must not Approve"
        );
        assert!(
            rx.try_recv().is_err(),
            "empty Enter must not complete the waiter"
        );
    }

    /// Esc still dismisses the open plan pane and keeps the draft.
    #[test]
    fn live_present_esc_dismisses_pane_and_keeps_draft() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("keep this draft");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Isolated plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.line_viewer.is_some(), "live present docks the pane");
        let _ = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            agent.line_viewer.is_none(),
            "Esc must dismiss the plan pane"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "Esc dismisses the pane, it does not Exit the waiter"
        );
        assert_eq!(
            agent.prompt.text(),
            "keep this draft",
            "Esc must not wipe the composer draft"
        );
    }

    fn draw_plan_present_frame(agent: &mut crate::app::agent_view::AgentView) {
        draw_plan_present_frame_sized(agent, 120, 40);
    }

    fn draw_plan_present_frame_sized(
        agent: &mut crate::app::agent_view::AgentView,
        width: u16,
        height: u16,
    ) {
        use crate::scrollback::render::ScratchBuffer;
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;

        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.last_terminal_size = (width, height);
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
    }

    /// Iso 2026-08-19: plan present with a draft and the side panel shut
    /// must still accept printable keys into the composer.
    #[test]
    fn plan_present_closed_panel_nonempty_composer_accepts_printable_keys() {
        use crate::actions::ActionRegistry;
        use crate::app::agent_view::KeyOwner;
        use crate::views::plan_approval_view::PlanApprovalFocus;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text(
                "Need you to spawn a subagent to comply with our new process rules",
            );
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Iso plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let _ = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            agent.line_viewer.is_none(),
            "fixture: panel is shut after Esc"
        );
        // Click-composer-then-close left Prompt focus on a hidden park.
        // A shut panel must not keep exclusive plan key ownership.
        agent
            .plan_approval_view
            .as_mut()
            .expect("waiter stays")
            .focus = PlanApprovalFocus::Prompt;
        assert_eq!(
            agent.key_owner(),
            KeyOwner::Pane,
            "shut plan panel must not steal the composer keyboard"
        );

        let x = Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        let _ = agent.handle_input(&x, &ActionRegistry::defaults());
        assert!(
            agent.prompt.text().contains(
                "Need you to spawn a subagent to comply with our new process rules"
            ),
            "present must keep the mid-compose draft, got {:?}",
            agent.prompt.text()
        );
        assert!(
            agent.prompt.text().contains('x'),
            "printable keys must land in the composer with the panel shut, got {:?}",
            agent.prompt.text()
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "typing must not Approve or Exit the parked plan"
        );
    }

    /// Iso 2026-08-19: mouse drag on the composer is not eaten by the plan
    /// key owner, including while the present pane is still docked.
    #[test]
    fn plan_present_composer_mouse_drag_is_not_eaten() {
        use crate::actions::ActionRegistry;
        use crossterm::event::{
            Event, MouseButton, MouseEvent, MouseEventKind,
        };

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text(
                "Need you to spawn a subagent to comply with our new process rules",
            );
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Iso plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.line_viewer.is_some(), "fixture: live present docks");
        draw_plan_present_frame(agent);
        let ta = agent.prompt.textarea_area();
        assert!(
            ta.area() > 0,
            "composer textarea must paint so a drag can hit it"
        );
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.area() > 0,
            "composer pane must paint so a drag can hit it"
        );

        let mouse = |kind: MouseEventKind, column: u16, row: u16| Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        let row = ta.y;
        let start = ta.x.saturating_add(1);
        let end = ta.x.saturating_add(8).min(ta.x.saturating_add(ta.width.saturating_sub(1)));
        let registry = ActionRegistry::defaults();
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Down(MouseButton::Left), start, row),
            &registry,
        );
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Drag(MouseButton::Left), end, row),
            &registry,
        );
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Up(MouseButton::Left), end, row),
            &registry,
        );
        assert!(
            agent.prompt.textarea.selection_range().is_some(),
            "composer mouse drag must select text; plan present must not eat it"
        );
        assert!(
            agent.prompt.text().contains(
                "Need you to spawn a subagent to comply with our new process rules"
            ),
            "a composer drag must not wipe the draft, got {:?}",
            agent.prompt.text()
        );
    }

    /// Iso 2026-08-19 follow-up: a drag on the transcript while the plan
    /// side panel is still docked must select scrollback text, not get eaten
    /// by the parked line-viewer waiter.
    #[test]
    fn plan_present_transcript_mouse_drag_is_not_eaten() {
        use crate::actions::ActionRegistry;
        use crate::scrollback::text_selection::{
            ResolvedSelectableLine, ResolvedSelectionModel,
        };
        use crossterm::event::{
            Event, MouseButton, MouseEvent, MouseEventKind,
        };

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text(
                "Need you to spawn a subagent to comply with our new process rules",
            );
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Iso plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        assert!(agent.line_viewer.is_some(), "fixture: live present docks");
        // Below 200 columns the pane is the full draw, so a left-column
        // drag lands inside it. At 200 the pane is the right half.
        draw_plan_present_frame_sized(agent, 200, 40);

        let sb = agent.pane_areas.scrollback;
        let prompt = agent.pane_areas.prompt;
        let modal = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.last_modal_area);
        assert!(
            sb.area() > 0,
            "scrollback must paint so a drag can hit it; sb={sb:?}"
        );
        let row = sb.y.saturating_add(sb.height / 2).max(sb.y.saturating_add(1));
        let start = sb.x.saturating_add(1);
        let end = sb
            .x
            .saturating_add(8)
            .min(sb.x.saturating_add(sb.width.saturating_sub(1)));
        let hit = |col: u16| (col, row).into();
        assert!(
            sb.contains(hit(start)) && sb.contains(hit(end)),
            "drag must stay inside the transcript; sb={sb:?} start={start} end={end} row={row}"
        );
        if let Some(m) = modal {
            assert!(
                !m.contains(hit(start)) && !m.contains(hit(end)),
                "drag must miss the plan popup; modal={m:?} start={start} end={end} row={row}"
            );
        }
        assert!(
            !prompt.contains(hit(start)) && !prompt.contains(hit(end)),
            "drag must miss the composer; prompt={prompt:?} start={start} end={end} row={row}"
        );

        let mut model = ResolvedSelectionModel::default();
        model.push_line(ResolvedSelectableLine {
            entry_idx: 0,
            range_id: 0,
            block_line_idx: 0,
            screen_y: row,
            screen_x: sb.x,
            selectable_cols: 0..40,
            text: "selectable scrollback line for plan-present drag".into(),
            painted_region: None,
            joiner_to_previous: None,
        });
        agent.update_scrollback_selection_state(model, Default::default());

        let mouse = |kind: MouseEventKind, column: u16, row: u16| Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        let registry = ActionRegistry::defaults();
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Down(MouseButton::Left), start, row),
            &registry,
        );
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Drag(MouseButton::Left), end, row),
            &registry,
        );
        assert!(
            agent.drag_selection.is_some(),
            "transcript mouse drag must select scrollback text; docked plan present must not eat it"
        );
        let _ = agent.handle_input(
            &mouse(MouseEventKind::Up(MouseButton::Left), end, row),
            &registry,
        );
        assert!(
            agent.prompt.text().contains(
                "Need you to spawn a subagent to comply with our new process rules"
            ),
            "a transcript drag must not wipe the draft, got {:?}",
            agent.prompt.text()
        );
        assert!(
            agent.line_viewer.is_some(),
            "transcript drag must not dismiss the docked plan pane"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "transcript drag must not Approve or Exit the parked plan"
        );
    }

    /// Iso 2026-08-19: idle cue must not be Plan written. Click or /view-plan
    /// while the side panel is shut. Shut panel + Enter:send must not paint
    /// Plan ready either.
    #[test]
    fn plan_present_closed_panel_idle_cue_is_not_plan_written_click() {
        use crate::actions::ActionRegistry;
        use crate::views::plan_approval_view::{PLAN_IDLE_REVIEW_STATUS, PLAN_READY_STATUS};
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
            agent.prompt.set_text("draft stays");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some("# Iso plan.md"));
        assert!(handle_exit_plan_mode(ext, &mut app));

        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let _ = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(agent.line_viewer.is_none(), "fixture: panel is shut");
        assert_eq!(
            agent.prompt.text(),
            "draft stays",
            "Esc dismiss must keep the composer draft"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_READY_STATUS),
            "shut panel + send-armed composer must not paint Plan ready"
        );
        assert_ne!(
            agent.plan_loop_status_label(),
            Some(PLAN_IDLE_REVIEW_STATUS),
            "shut panel must not idle as Plan written. Click or /view-plan"
        );
        let label = agent.plan_loop_status_label().unwrap_or("");
        assert!(
            !label.contains("Click or /view-plan"),
            "shut-panel status must not be the exclusive click cue, got {label:?}"
        );
        assert!(
            agent.plan_approval_view.is_some(),
            "Esc dismisses the viewer, not the waiter"
        );
    }

    /// Rebuild / session rebind restores an unsent draft into an empty composer.
    #[test]
    fn session_rebind_restores_unsent_composer_draft() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("unsent_prompt_draft");
        xai_grok_shell::session::unsent_prompt_draft::write_draft_at(
            &path,
            "still typing a plan note",
        )
        .unwrap();
        let mut agent = make_agent(Some("sess-1"));
        agent.prompt.set_text("");
        let draft = xai_grok_shell::session::unsent_prompt_draft::load_draft_at(&path)
            .unwrap()
            .expect("draft file");
        agent.apply_unsent_draft_if_empty(&draft);
        assert_eq!(
            agent.prompt.text(),
            "still typing a plan note",
            "empty composer after rebuild must restore the unsent draft"
        );
    }

    /// Operator (2026-09-11): Isolated Preview showed TECH.md while the
    /// transcript was mill/WATCHER. After Plan Exit and a new present,
    /// Isolated Preview must paint current disk plan.md. Chrome must not
    /// keep Plan ready. Side panel open for the exited present.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn isolated_preview_after_exit_represent_paints_disk_not_frozen_sql() {
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "sess-1";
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

        let mut app = make_app_with_agent(session_id);
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.cwd = std::path::PathBuf::from(&cwd);
            seed_pending_tool(agent, "create-plan-call", "CreatePlan");
        }
        let (ext, _rx) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call", Some(tech_tree));
        assert!(handle_exit_plan_mode(ext, &mut app));
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            assert_eq!(
                agent.plan_loop_status_label(),
                Some("Plan ready. Side panel open")
            );
            let _ = agent.abandon_plan();
            assert!(agent.plan_approval_view.is_none());
            assert_ne!(
                agent.plan_loop_status_label(),
                Some("Plan ready. Side panel open"),
                "after Plan Exit, chrome must not keep Plan ready. Side panel open"
            );
        }

        let mill = "# Mill WATCHER plan\nlive disk plan.md after Exit\n";
        std::fs::write(&plan_md, mill).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&plan_md)
            .unwrap()
            .set_modified(later)
            .unwrap();
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            seed_pending_tool(agent, "create-plan-call-2", "CreatePlan");
        }
        let (ext2, _rx2) =
            make_exit_plan_ext_with_tool_call_id("create-plan-call-2", Some(mill));
        assert!(handle_exit_plan_mode(ext2, &mut app));
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let painted = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.markdown_content_for_test())
            .expect("Isolated Preview must paint after re-present");
        assert!(
            painted.contains("Mill WATCHER plan") && painted.contains("live disk plan.md"),
            "Isolated Preview must paint current disk plan.md after Exit+re-present; got {painted:?}"
        );
        assert!(
            !painted.contains("TECH.md dependency tree"),
            "Isolated Preview must not keep a frozen TECH.md snapshot; got {painted:?}"
        );
        let disk = std::fs::read_to_string(&plan_md).unwrap();
        assert!(
            disk.contains("live disk plan.md") && painted.contains("live disk plan.md"),
            "two different plan texts after Exit+re-present is a fail unless the panel matches disk"
        );
    }


