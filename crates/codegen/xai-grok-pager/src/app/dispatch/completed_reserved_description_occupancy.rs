//! Issue 277: occupancy persist leftover of a completed reserved-description child.
//!
//! After a `goal achievement skeptic` finishes (`meta.status` completed, host
//! exited or output Not Refuted), occupancy persist must not keep that reserved
//! description as live. A later default-description spawn must not
//! uniqueness-reject because occupancy still lists the finished child. Vacant
//! occupancy restore after rebuild must drop that completed reserved-description
//! row the same way `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited`
//! drops Responding when meta says host exited.

#[cfg(test)]
mod tests {
    use crate::app::acp_handler::handle;
    use crate::app::agent::{AgentId, AgentState};
    use crate::app::agent_view::AgentView;
    use crate::app::app_view::AppView;
    use crate::app::subagent::live_subagent_list;
    use std::path::{Path, PathBuf};
    use xai_acp_lib::AcpClientMessage;
    use xai_grok_shell::extensions::notification::{
        SessionNotification, SessionUpdate as XaiSessionUpdate,
    };
    use xai_grok_test_support::acp_fixtures;

    const SKEPTIC: &str = "goal achievement skeptic";
    const OWED: &str = "After a `goal achievement skeptic` finishes (`meta.status` completed, host exited or output Not Refuted), occupancy persist must not keep that reserved description as live. A later default-description spawn must not uniqueness-reject because occupancy still lists the finished child. Vacant occupancy restore after rebuild must drop that completed reserved-description row the same way `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited` drops Responding when meta says host exited.";
    const CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY: &str = "A completed reserved-description `goal achievement skeptic` is removed from occupancy JSON on child-channel SubagentFinished and on Goal Done stop. Replay loading never rewrites occupancy JSON on disk, including a replayed GoalUpdate -> Complete.";

    fn occupancy_json_path(cwd: &str, sid: &str) -> PathBuf {
        xai_grok_shell::util::grok_home::sessions_cwd_dir(cwd)
            .join(sid)
            .join("nested_occupancy.json")
    }

    fn occupancy_json_lists_reserved_description(path: &Path, description: &str) -> bool {
        let Ok(body) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(rows) = serde_json::from_str::<Vec<serde_json::Value>>(&body) else {
            return false;
        };
        rows.iter()
            .any(|row| row.get("description").and_then(|v| v.as_str()) == Some(description))
    }

    fn occupancy_json_lists_child_session_id(path: &Path, child_session_id: &str) -> bool {
        let Ok(body) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(rows) = serde_json::from_str::<Vec<serde_json::Value>>(&body) else {
            return false;
        };
        rows.iter().any(|row| {
            row.get("child_session_id").and_then(|v| v.as_str()) == Some(child_session_id)
        })
    }

    fn occupancy_disk_snapshot(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
        let meta = std::fs::metadata(path).expect("occupancy JSON must exist for snapshot");
        let bytes = std::fs::read(path).expect("occupancy JSON readable");
        (bytes, meta.modified().expect("occupancy JSON mtime"))
    }

    fn dispatch_xai_session_update(
        app: &mut AppView,
        session_id: &str,
        update: XaiSessionUpdate,
        meta: Option<serde_json::Value>,
    ) {
        let payload = SessionNotification {
            session_id: acp_fixtures::session_id(session_id),
            update,
            meta,
        };
        let (response_tx, _rx) = tokio::sync::oneshot::channel();
        handle(
            AcpClientMessage::ExtNotification(xai_acp_lib::AcpArgs {
                request: acp_fixtures::ext_notification("x.ai/session_notification", &payload),
                response_tx,
            }),
            app,
        );
    }

    fn subagent_finished_update(child_sid: &str) -> XaiSessionUpdate {
        XaiSessionUpdate::SubagentFinished {
            subagent_id: child_sid.into(),
            attempt_id: None,
            child_session_id: child_sid.into(),
            status: "completed".into(),
            error: None,
            tool_calls: 2,
            turns: 1,
            duration_ms: 500,
            tokens_used: 0,
            output: None,
            will_wake: false,
        }
    }

    fn subagent_spawned_update(
        parent_sid: &str,
        child_sid: &str,
        description: &str,
    ) -> XaiSessionUpdate {
        XaiSessionUpdate::SubagentSpawned {
            subagent_id: child_sid.into(),
            attempt_id: None,
            parent_session_id: parent_sid.into(),
            parent_prompt_id: None,
            child_session_id: child_sid.into(),
            subagent_type: "explore".into(),
            description: description.into(),
            effective_context_source: None,
            context_normalized: false,
            capability_mode: None,
            workflow_run_id: None,
            persona: None,
            role: None,
            model: None,
            resumed_from: None,
            agent_address: None,
        }
    }

    fn goal_updated_update(goal_id: &str, status: &str) -> XaiSessionUpdate {
        serde_json::from_value(serde_json::json!({
            "sessionUpdate": "goal_updated",
            "goal_id": goal_id,
            "objective": "obj",
            "status": status,
            "phase": "executing",
            "tokens_used": 0,
            "elapsed_ms": 1,
            "total_deliverables": 0,
            "completed_deliverables": 0,
            "total_worker_rounds": 0,
            "total_verify_rounds": 0,
            "token_baseline": 0,
            "finished_subagent_tokens": 0,
        }))
        .expect("GoalUpdated wire object")
    }

    fn seed_live_skeptic_occupancy(
        app: &mut AppView,
        sid: &str,
        cwd: PathBuf,
        child: &str,
        subagent: &str,
    ) -> PathBuf {
        let occupancy_path = occupancy_json_path(&cwd.to_string_lossy(), sid);
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        let owned_sid: String = sid.to_owned();
        agent.session.session_id = Some(owned_sid.into());
        agent.session.cwd = cwd;
        agent.session.state = AgentState::TurnRunning;
        agent.subagent_sessions.insert(
            child.into(),
            AgentView::live_nested_occupancy_row_for_tests(child, subagent, SKEPTIC, None),
        );
        // Seed occupancy JSON before finish. New tests must not call persist_unsent_prompt_draft after finish.
        agent.persist_unsent_prompt_draft();
        occupancy_path
    }

    fn occupancy_map_lists_reserved_description(agent: &AgentView, description: &str) -> bool {
        agent
            .subagent_sessions
            .values()
            .any(|info| info.description.as_ref() == description)
    }

    fn write_completed_skeptic_meta(grok_home: &Path, cwd: &Path, sid: &str, subagent_id: &str) {
        let meta_dir = grok_home
            .join("sessions")
            .join(urlencoding::encode(&cwd.to_string_lossy()).as_ref())
            .join(sid)
            .join("subagents")
            .join(subagent_id);
        std::fs::create_dir_all(&meta_dir).unwrap();
        std::fs::write(
            meta_dir.join("meta.json"),
            r#"{"prompt":"x","status":"completed","description":"goal achievement skeptic","duration_ms":254453}"#,
        )
        .unwrap();
        std::fs::write(
            meta_dir.join("output.json"),
            r#"{"schema_version":1,"output":"Not Refuted"}"#,
        )
        .unwrap();
    }

    /// Occupancy persist must not keep a completed reserved description as live.
    ///
    /// After a `goal achievement skeptic` finishes (`meta.status` completed, host
    /// exited or output Not Refuted), occupancy persist must not keep that reserved
    /// description as live. A later default-description spawn must not
    /// uniqueness-reject because occupancy still lists the finished child.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn occupancy_persist_drops_completed_goal_achievement_skeptic_reserved_description() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "occupancy-persist-completed-skeptic";
        let child = "cs-persist-completed-skeptic";
        let subagent = "sa-persist-completed-skeptic";
        let occupancy_path = occupancy_json_path(&cwd_str, sid);

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.session_id = Some(sid.into());
        agent.session.cwd = cwd.clone();
        agent.session.state = AgentState::TurnRunning;
        agent.subagent_sessions.insert(
            child.into(),
            AgentView::live_nested_occupancy_row_for_tests(child, subagent, SKEPTIC, None),
        );
        agent.persist_unsent_prompt_draft();
        assert!(
            occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "live reserved-description occupancy must persist while the child is still live and meta is not completed; path={occupancy_path:?} body={:?}",
            std::fs::read_to_string(&occupancy_path).ok()
        );

        write_completed_skeptic_meta(grok_home.path(), &cwd, sid, subagent);
        agent.persist_unsent_prompt_draft();

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            !occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{OWED} occupancy JSON still lists the finished reserved description as live; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// Vacant occupancy restore after rebuild must drop the completed reserved
    /// description, not insert-and-finish it.
    ///
    /// After a `goal achievement skeptic` finishes (`meta.status` completed, host
    /// exited or output Not Refuted), occupancy persist must not keep that reserved
    /// description as live. A later default-description spawn must not
    /// uniqueness-reject because occupancy still lists the finished child. Vacant
    /// occupancy restore after rebuild must drop that completed reserved-description
    /// row the same way `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited`
    /// drops Responding when meta says host exited.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn vacant_occupancy_restore_drops_completed_goal_achievement_skeptic_reserved_description() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "occupancy-restore-completed-skeptic";
        let child = "cs-restore-completed-skeptic";
        let subagent = "sa-restore-completed-skeptic";
        let occupancy_path = occupancy_json_path(&cwd_str, sid);

        if let Some(parent) = occupancy_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(
            &occupancy_path,
            format!(
                r#"[{{"child_session_id":"{child}","subagent_id":"{subagent}","description":"{SKEPTIC}","subagent_type":"general-purpose","activity_label":null}}]"#
            ),
        )
        .unwrap();
        write_completed_skeptic_meta(grok_home.path(), &cwd, sid, subagent);

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent.session.session_id = Some(sid.into());
        agent.session.cwd = cwd;
        agent.session.state = AgentState::TurnRunning;
        agent.subagent_sessions.clear();
        agent.restore_nested_occupancy_from_disk();

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            !occupancy_map_lists_reserved_description(agent, SKEPTIC),
            "{OWED} occupancy map still lists the finished reserved description; keys={:?} descriptions={:?}",
            agent.subagent_sessions.keys().collect::<Vec<_>>(),
            agent
                .subagent_sessions
                .values()
                .map(|info| info.description.to_string())
                .collect::<Vec<_>>()
        );
        assert!(
            !agent.subagent_sessions.contains_key(child),
            "{OWED} vacant occupancy restore after rebuild must drop that completed reserved-description row, not insert-and-finish it; remaining={:?}",
            agent.subagent_sessions.keys().collect::<Vec<_>>()
        );
        assert!(
            live_subagent_list(agent.subagent_sessions.values()).is_empty(),
            "{OWED} live occupancy list still has the finished reserved description"
        );
        assert!(
            !occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{OWED} occupancy JSON still lists the finished reserved description as live; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// Child-channel `SubagentFinished` must persist occupancy without the completed reserved description.
    ///
    /// Drive `handle_child_session_notification` -> `apply_nested_subagent_update` ->
    /// `SubagentFinished`. Persist must come from that arm, not `persist_unsent_prompt_draft`.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn child_channel_subagent_finished_rewrites_occupancy_without_goal_achievement_skeptic() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "occupancy-child-channel-finished";
        let child = "cs-child-channel-finished";
        let subagent = "sa-child-channel-finished";

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let occupancy_path = seed_live_skeptic_occupancy(&mut app, sid, cwd, child, subagent);
        assert!(
            occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "seed occupancy JSON must list the live reserved description before child-channel finish; path={occupancy_path:?} body={:?}",
            std::fs::read_to_string(&occupancy_path).ok()
        );

        // Envelope session_id is the child so routing takes SessionMatch::Child
        // (handle_child_session_notification -> apply_nested_subagent_update -> SubagentFinished).
        dispatch_xai_session_update(&mut app, child, subagent_finished_update(child), None);

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            !occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} child-channel SubagentFinished left occupancy JSON listing `{SKEPTIC}`; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// Goal Done must persist occupancy without the completed reserved description.
    ///
    /// Drive `GoalUpdated` Complete -> `stop_live_goal_role_nested_rows` ->
    /// `stop_one_live_goal_role_row`. Persist must come from that stop, not
    /// `persist_unsent_prompt_draft`.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn goal_done_stop_rewrites_occupancy_without_goal_achievement_skeptic() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "occupancy-goal-done-stop";
        let child = "cs-goal-done-stop";
        let subagent = "sa-goal-done-stop";

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let occupancy_path = seed_live_skeptic_occupancy(&mut app, sid, cwd, child, subagent);
        assert!(
            occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "seed occupancy JSON must list the live reserved description before Goal Done; path={occupancy_path:?} body={:?}",
            std::fs::read_to_string(&occupancy_path).ok()
        );

        dispatch_xai_session_update(
            &mut app,
            sid,
            goal_updated_update("g-occupancy-done", "complete"),
            None,
        );

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            !occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} Goal Done stop left occupancy JSON listing `{SKEPTIC}`; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// After Goal Done, a later live goal-role spawn must rewrite occupancy JSON.
    ///
    /// Match `nested_occupancy_row_should_persist`: a live `goal achievement skeptic`
    /// is present; the completed skeptic is absent. Do not call
    /// `persist_unsent_prompt_draft` after finish.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn goal_role_spawned_after_done_rewrites_occupancy() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "occupancy-goal-role-spawned-after-done";
        let old_child = "cs-goal-role-old";
        let new_child = "cs-goal-role-new";
        let subagent = "sa-goal-role-old";

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let occupancy_path = seed_live_skeptic_occupancy(&mut app, sid, cwd, old_child, subagent);
        assert!(
            occupancy_json_lists_child_session_id(&occupancy_path, old_child),
            "seed occupancy JSON must list the completed skeptic child before Goal Done; path={occupancy_path:?} body={:?}",
            std::fs::read_to_string(&occupancy_path).ok()
        );

        dispatch_xai_session_update(
            &mut app,
            sid,
            goal_updated_update("g-occupancy-spawn-after-done", "complete"),
            None,
        );
        // New reserved-description spawn stays live only if Goal is no longer Complete
        // (`stop_goal_role_row_if_goal_already_complete`). Then occupancy persist
        // (`nested_occupancy_row_should_persist`) keeps the live skeptic.
        dispatch_xai_session_update(
            &mut app,
            sid,
            goal_updated_update("g-occupancy-spawn-after-done", "active"),
            None,
        );
        dispatch_xai_session_update(
            &mut app,
            sid,
            subagent_spawned_update(sid, new_child, SKEPTIC),
            None,
        );

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            occupancy_json_lists_child_session_id(&occupancy_path, new_child),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} later live goal-role spawn did not rewrite occupancy JSON with the new live row; path={occupancy_path:?} body={occupancy_body:?}"
        );
        assert!(
            occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} later live skeptic spawn must persist while live (`nested_occupancy_row_should_persist`); path={occupancy_path:?} body={occupancy_body:?}"
        );
        assert!(
            !occupancy_json_lists_child_session_id(&occupancy_path, old_child),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} completed skeptic child must be absent after Goal Done plus later spawn persist; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// Characterization: parent-channel `SubagentFinished` already persists occupancy
    /// (`session_notification.rs`, guarded by `!resuming && !meta.is_replay`).
    ///
    /// Do not call `persist_unsent_prompt_draft` after finish.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn parent_channel_subagent_finished_rewrites_occupancy() {
        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        crate::app::subagent::set_replay_grok_home_for_tests(Some(grok_home.path().to_path_buf()));
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "occupancy-parent-channel-finished";
        let child = "cs-parent-channel-finished";
        let subagent = "sa-parent-channel-finished";

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let occupancy_path = seed_live_skeptic_occupancy(&mut app, sid, cwd, child, subagent);
        assert!(
            occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "seed occupancy JSON must list the live reserved description before parent-channel finish; path={occupancy_path:?} body={:?}",
            std::fs::read_to_string(&occupancy_path).ok()
        );

        // Envelope session_id is the parent so routing takes handle_session_notification
        // SubagentFinished (persist at the parent-channel arm).
        dispatch_xai_session_update(&mut app, sid, subagent_finished_update(child), None);

        let occupancy_body = std::fs::read_to_string(&occupancy_path).ok();
        assert!(
            !occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
            "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} parent-channel SubagentFinished left occupancy JSON listing `{SKEPTIC}`; path={occupancy_path:?} body={occupancy_body:?}"
        );
        crate::app::subagent::set_replay_grok_home_for_tests(None);
    }

    /// Replay loading must not rewrite occupancy JSON on disk, including a replayed
    /// `GoalUpdated` Complete. Persist is guarded by `!resuming && !meta.is_replay`
    /// / `!loading_replay`.
    ///
    /// Do not call `persist_unsent_prompt_draft` after finish.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn replay_loading_does_not_rewrite_occupancy_on_disk() {
        fn run_replayed_complete(sid: &str, child: &str, subagent: &str, is_replay: bool) {
            let grok_home = tempfile::tempdir().unwrap();
            let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
            crate::app::subagent::set_replay_grok_home_for_tests(Some(
                grok_home.path().to_path_buf(),
            ));
            let proj = tempfile::tempdir().unwrap();
            let cwd = proj.path().to_path_buf();

            let mut app = crate::app::app_view::tests::test_app_with_agent();
            let occupancy_path = seed_live_skeptic_occupancy(&mut app, sid, cwd, child, subagent);
            assert!(
                occupancy_json_lists_reserved_description(&occupancy_path, SKEPTIC),
                "seed occupancy JSON must exist before replayed Complete; path={occupancy_path:?} body={:?}",
                std::fs::read_to_string(&occupancy_path).ok()
            );
            let (before_bytes, before_mtime) = occupancy_disk_snapshot(&occupancy_path);

            {
                let agent = app.agents.get_mut(&AgentId(0)).unwrap();
                agent.session.loading_replay = true;
            }
            let meta = is_replay.then(|| serde_json::json!({ "isReplay": true }));
            dispatch_xai_session_update(
                &mut app,
                sid,
                goal_updated_update("g-occupancy-replay", "complete"),
                meta,
            );

            let (after_bytes, after_mtime) = occupancy_disk_snapshot(&occupancy_path);
            assert_eq!(
                before_bytes,
                after_bytes,
                "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} replayed GoalUpdate Complete rewrote occupancy JSON bytes; loading_replay=true is_replay={is_replay} path={occupancy_path:?} before={} after={}",
                String::from_utf8_lossy(&before_bytes),
                String::from_utf8_lossy(&after_bytes)
            );
            assert_eq!(
                before_mtime, after_mtime,
                "{CHILD_CHANNEL_AND_GOAL_DONE_OCCUPANCY} replayed GoalUpdate Complete rewrote occupancy JSON mtime; loading_replay=true is_replay={is_replay} path={occupancy_path:?}"
            );
            crate::app::subagent::set_replay_grok_home_for_tests(None);
        }

        run_replayed_complete(
            "occupancy-replay-is-replay",
            "cs-replay-is-replay",
            "sa-replay-is-replay",
            true,
        );
        run_replayed_complete(
            "occupancy-replay-loading-only",
            "cs-replay-loading-only",
            "sa-replay-loading-only",
            false,
        );
    }
}
