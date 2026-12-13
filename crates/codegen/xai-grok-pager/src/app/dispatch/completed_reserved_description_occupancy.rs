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
    use crate::app::agent::{AgentId, AgentState};
    use crate::app::agent_view::AgentView;
    use crate::app::subagent::live_subagent_list;
    use std::path::{Path, PathBuf};

    const SKEPTIC: &str = "goal achievement skeptic";
    const OWED: &str = "After a `goal achievement skeptic` finishes (`meta.status` completed, host exited or output Not Refuted), occupancy persist must not keep that reserved description as live. A later default-description spawn must not uniqueness-reject because occupancy still lists the finished child. Vacant occupancy restore after rebuild must drop that completed reserved-description row the same way `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited` drops Responding when meta says host exited.";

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
}
