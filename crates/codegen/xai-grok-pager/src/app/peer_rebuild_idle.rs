//! Peer `/rebuild` SIGUSR1 waits until L1 is idle with no running L2/L3.

use super::actions::{Action, Effect};
use super::agent::AgentState;
use super::app_view::AppView;
use super::dispatch::rebuild::{
    PeerRebuildExitReason, arm_peer_rebuild_before_exit, mark_peer_rebuild_relaunch_from_sigusr1,
    peek_peer_rebuild_relaunch, take_peer_rebuild_relaunch,
};

/// True when every agent is [`AgentState::Idle`] and no L2/L3 is running.
pub(crate) fn session_is_idle_for_peer_rebuild(app: &AppView) -> bool {
    app.agents.values().all(|agent| {
        matches!(agent.session.state, AgentState::Idle)
            && !agent
                .subagent_sessions
                .values()
                .any(|info| info.is_running())
    })
}

/// When a peer rebuild is pending and the session is idle, arm re-exec and
/// quit only if arming succeeded. Failed arm keeps this session running.
pub(crate) fn maybe_quit_for_pending_peer_rebuild(app: &mut AppView) -> Option<Vec<Effect>> {
    if !peek_peer_rebuild_relaunch() {
        return None;
    }
    if !session_is_idle_for_peer_rebuild(app) {
        return None;
    }
    let request_before = xai_grok_update::read_rebuild_relaunch_request();
    if arm_peer_rebuild_before_exit(app, PeerRebuildExitReason::SignalOrFlag) {
        return Some(super::dispatch::dispatch(Action::Quit, app));
    }
    if clear_failed_peer_rebuild_pending(request_before.as_ref()) {
        warn_peer_rebuild_arm_failed(app, request_before.as_ref());
    }
    None
}

/// Clear the failed pending flag only when the on-disk request is still the
/// same one that failed to arm, so a newer SIGUSR1 is not dropped.
fn clear_failed_peer_rebuild_pending(
    failed: Option<&xai_grok_update::RebuildRelaunchRequest>,
) -> bool {
    let after = xai_grok_update::read_rebuild_relaunch_request();
    if after.as_ref() != failed {
        return false;
    }
    let _ = take_peer_rebuild_relaunch();
    let final_request = xai_grok_update::read_rebuild_relaunch_request();
    if final_request.as_ref() != failed {
        mark_peer_rebuild_relaunch_from_sigusr1();
        return false;
    }
    true
}

fn warn_peer_rebuild_arm_failed(
    app: &mut AppView,
    failed: Option<&xai_grok_update::RebuildRelaunchRequest>,
) {
    let now = xai_grok_update::rebuild::now_unix_secs();
    let expired = failed
        .is_some_and(|request| !xai_grok_update::peer_rebuild_request_is_actionable(request, now));
    let message = if expired {
        "Peer rebuild request expired. This session stays open."
    } else {
        "Peer rebuild could not arm a relaunch. This session stays open."
    };
    tracing::warn!(expired, "{message}");
    app.show_toast(message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agent::AgentState;

    #[test]
    fn session_is_idle_for_peer_rebuild_is_false_while_turn_running() {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.values_mut().next().expect("agent");
            agent.session.state = AgentState::TurnRunning;
        }
        assert!(
            !session_is_idle_for_peer_rebuild(&app),
            "TurnRunning is not idle for a peer rebuild"
        );
    }

    #[test]
    fn session_is_idle_for_peer_rebuild_is_false_while_subagent_running() {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.values_mut().next().expect("agent");
            agent.session.state = AgentState::Idle;
            agent.subagent_sessions.insert(
                "cs-1".to_string(),
                crate::app::subagent::test_support::make_info(),
            );
        }
        assert!(
            !session_is_idle_for_peer_rebuild(&app),
            "a running L2/L3 is not idle for a peer rebuild"
        );
    }

    #[test]
    fn pending_peer_rebuild_does_not_quit_while_busy() {
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.values_mut().next().expect("agent");
            agent.session.state = AgentState::TurnRunning;
        }
        assert!(
            maybe_quit_for_pending_peer_rebuild(&mut app).is_none(),
            "a pending peer rebuild must not quit while a turn is running"
        );
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "busy session must leave the peer rebuild flag set"
        );
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
    }

    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn pending_peer_rebuild_quits_when_idle() {
        let home = isolate_peer_rebuild_home();
        let now = xai_grok_update::rebuild::now_unix_secs();
        write_peer_rebuild_request(home.installed_exe.clone(), now);
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = idle_test_app();
        let effects = maybe_quit_for_pending_peer_rebuild(&mut app)
            .expect("a pending peer rebuild must quit when idle");
        assert!(
            app.rebuild_relaunch.is_some(),
            "idle pending peer rebuild must arm relaunch before dispatching Quit"
        );
        assert!(
            effects.iter().any(|effect| matches!(effect, Effect::Quit)),
            "idle pending peer rebuild must dispatch Quit"
        );
    }

    /// Temp `GROK_HOME` plus the peer-rebuild flag. Drop restores both.
    /// Never points at the operator `~/.grok/rebuild_relaunch_request.json`.
    struct IsolatedPeerRebuildHome {
        _dir: tempfile::TempDir,
        _env: xai_grok_test_support::EnvGuard,
        _thread_home: xai_dirs::ThreadGrokHomeGuard,
        installed_exe: std::path::PathBuf,
    }

    impl Drop for IsolatedPeerRebuildHome {
        fn drop(&mut self) {
            let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        }
    }

    fn isolate_peer_rebuild_home() -> IsolatedPeerRebuildHome {
        let dir = tempfile::tempdir().expect("temp GROK_HOME");
        let env = xai_grok_test_support::EnvGuard::set("GROK_HOME", dir.path());
        let thread_home = xai_dirs::set_thread_grok_home_for_tests(dir.path());
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        let installed_exe = dir.path().join("grok-oss-installed");
        std::fs::write(&installed_exe, b"stub").expect("write stub installed exe");
        IsolatedPeerRebuildHome {
            _dir: dir,
            _env: env,
            _thread_home: thread_home,
            installed_exe,
        }
    }

    fn idle_test_app() -> AppView {
        let app = crate::app::app_view::tests::test_app_with_agent();
        assert!(
            session_is_idle_for_peer_rebuild(&app),
            "fixture must start idle with no running L2/L3"
        );
        app
    }

    fn write_peer_rebuild_request(installed_exe: std::path::PathBuf, requested_at_unix_secs: u64) {
        let request = xai_grok_update::make_rebuild_relaunch_request(
            installed_exe,
            "1.0.45 (peer-rebuild-idle-test)",
            requested_at_unix_secs,
        );
        xai_grok_update::write_rebuild_relaunch_request(&request)
            .expect("write rebuild relaunch request under temp GROK_HOME");
    }

    fn agent_toast(app: &AppView) -> Option<String> {
        app.agents
            .get(&crate::app::agent::AgentId(0))
            .and_then(|agent| agent.toast.as_ref().map(|(msg, _)| msg.clone()))
    }

    fn clear_agent_toast(app: &mut AppView) {
        if let Some(agent) = app.agents.get_mut(&crate::app::agent::AgentId(0)) {
            agent.toast = None;
        }
    }

    fn effects_include_quit(effects: Option<&[Effect]>) -> bool {
        effects
            .map(|effects| effects.iter().any(|effect| matches!(effect, Effect::Quit)))
            .unwrap_or(false)
    }

    /// Expired request (older than 15 minutes): idle session must not quit,
    /// must not arm relaunch, and must show a warning.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn expired_peer_rebuild_keeps_idle_session_running() {
        let home = isolate_peer_rebuild_home();
        let now = xai_grok_update::rebuild::now_unix_secs();
        let expired_at = now.saturating_sub(15 * 60 + 1);
        write_peer_rebuild_request(home.installed_exe.clone(), expired_at);
        let stored = xai_grok_update::read_rebuild_relaunch_request()
            .expect("expired request must be on disk under temp GROK_HOME");
        assert!(
            !xai_grok_update::peer_rebuild_request_is_actionable(&stored, now),
            "request older than 15 minutes must not be actionable"
        );
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = idle_test_app();
        let effects = maybe_quit_for_pending_peer_rebuild(&mut app);
        assert!(
            effects.is_none(),
            "an expired peer rebuild must not quit an idle session, got {effects:?}"
        );
        assert!(
            !effects_include_quit(effects.as_deref()),
            "expired idle peer rebuild must not dispatch Quit"
        );
        assert!(
            app.rebuild_relaunch.is_none(),
            "arming must not succeed on an expired request"
        );
        let toast = agent_toast(&app).expect("expired peer rebuild must show a warning");
        assert!(
            toast.to_ascii_lowercase().contains("expired"),
            "warning must name that the request expired, got {toast:?}"
        );
        assert!(
            !crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "an expired peer rebuild must clear the pending flag so the event loop does not retry"
        );
    }

    /// Failed arm: keep the session, clear the pending flag, warn once, and
    /// still honor a later fresh request.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn failed_peer_rebuild_clears_pending_request_and_allows_new_request() {
        let home = isolate_peer_rebuild_home();
        let now = xai_grok_update::rebuild::now_unix_secs();
        let missing_exe = home
            .installed_exe
            .parent()
            .expect("temp GROK_HOME")
            .join("missing-grok-oss");
        assert!(
            !missing_exe.is_file(),
            "failed arm uses a request whose installed exe is not a file"
        );
        write_peer_rebuild_request(missing_exe, now);
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = idle_test_app();

        let first = maybe_quit_for_pending_peer_rebuild(&mut app);
        assert!(
            first.is_none(),
            "a failed peer rebuild arm must keep the idle session running, got {first:?}"
        );
        assert!(
            app.rebuild_relaunch.is_none(),
            "failed arm must not set rebuild_relaunch"
        );
        assert!(
            !crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "failed arm must clear the pending peer rebuild flag"
        );
        let warning = agent_toast(&app).expect("failed peer rebuild must show a warning");
        assert!(
            !warning.trim().is_empty(),
            "failed peer rebuild warning must not be empty"
        );

        clear_agent_toast(&mut app);
        let second = maybe_quit_for_pending_peer_rebuild(&mut app);
        assert!(
            second.is_none(),
            "a second check after a failed arm must not quit, got {second:?}"
        );
        assert!(
            agent_toast(&app).is_none(),
            "a cleared failed request must not show the warning again"
        );
        assert!(
            !crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "repeated checks must leave the pending flag clear"
        );

        let failed_snapshot = xai_grok_update::read_rebuild_relaunch_request();
        write_peer_rebuild_request(home.installed_exe.clone(), now);
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        assert!(
            !clear_failed_peer_rebuild_pending(failed_snapshot.as_ref()),
            "clearing a failed request must not drop a newer on-disk SIGUSR1 request"
        );
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "a newer SIGUSR1 must keep the pending peer rebuild flag"
        );
        let stored_after = xai_grok_update::read_rebuild_relaunch_request()
            .expect("newer request must remain on disk under temp GROK_HOME");
        assert_eq!(
            stored_after.installed_exe.as_path(),
            home.installed_exe.as_path(),
            "newer SIGUSR1 request must not be replaced by the failed clear"
        );

        let third = maybe_quit_for_pending_peer_rebuild(&mut app);
        let third = third.expect("a later fresh request must still arm and quit");
        assert!(
            third.iter().any(|effect| matches!(effect, Effect::Quit)),
            "a later fresh request must dispatch Quit, got {third:?}"
        );
        assert!(
            app.rebuild_relaunch.is_some(),
            "a later fresh request must arm relaunch before quit"
        );
    }

    /// Pending flag with no request file: arm returns false; never Quit.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn unarmed_peer_rebuild_never_quits_idle_session() {
        let _home = isolate_peer_rebuild_home();
        assert!(
            xai_grok_update::read_rebuild_relaunch_request().is_none(),
            "unarmed case is a missing rebuild_relaunch_request.json"
        );
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = idle_test_app();
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "pending peer rebuild flag must be set"
        );
        let effects = maybe_quit_for_pending_peer_rebuild(&mut app);
        assert!(
            effects.is_none(),
            "an unarmed peer rebuild must never quit an idle session, got {effects:?}"
        );
        assert!(
            app.rebuild_relaunch.is_none(),
            "unarmed peer rebuild must not set rebuild_relaunch"
        );
        let warning = agent_toast(&app).expect("an unarmed peer rebuild must show a warning");
        assert!(
            !warning.trim().is_empty(),
            "unarmed peer rebuild warning must not be empty"
        );
        assert!(
            !crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "an unarmed peer rebuild must clear the pending flag so the event loop does not retry"
        );
        clear_agent_toast(&mut app);
        let again = maybe_quit_for_pending_peer_rebuild(&mut app);
        assert!(
            again.is_none(),
            "a second unarmed check must still not quit, got {again:?}"
        );
        assert!(
            agent_toast(&app).is_none(),
            "a cleared unarmed request must not show the warning again"
        );
    }

    /// Fresh actionable request: arm relaunch, then Quit.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn fresh_peer_rebuild_arms_relaunch_before_quitting_idle_session() {
        let home = isolate_peer_rebuild_home();
        let now = xai_grok_update::rebuild::now_unix_secs();
        write_peer_rebuild_request(home.installed_exe.clone(), now);
        let stored = xai_grok_update::read_rebuild_relaunch_request()
            .expect("fresh request must be on disk under temp GROK_HOME");
        assert!(
            xai_grok_update::peer_rebuild_request_is_actionable(&stored, now),
            "fresh request must be actionable"
        );
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = idle_test_app();
        let effects = maybe_quit_for_pending_peer_rebuild(&mut app)
            .expect("a fresh peer rebuild must quit when idle after arming");
        assert!(
            app.rebuild_relaunch.is_some(),
            "fresh peer rebuild must arm relaunch before dispatching Quit"
        );
        assert_eq!(
            app.rebuild_relaunch
                .as_ref()
                .map(|relaunch| relaunch.installed_exe.as_path()),
            Some(home.installed_exe.as_path()),
            "armed relaunch must target the installed exe from the request"
        );
        assert!(
            effects.iter().any(|effect| matches!(effect, Effect::Quit)),
            "fresh idle peer rebuild must dispatch Quit after arming, got {effects:?}"
        );
    }
}
