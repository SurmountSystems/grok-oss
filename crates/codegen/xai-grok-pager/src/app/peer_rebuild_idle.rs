//! Peer `/rebuild` SIGUSR1 waits until L1 is idle with no running L2/L3.

use super::actions::{Action, Effect};
use super::agent::AgentState;
use super::app_view::AppView;
use super::dispatch::rebuild::{
    PeerRebuildExitReason, arm_peer_rebuild_before_exit, peek_peer_rebuild_relaunch,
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

/// When a peer rebuild is pending and the session is idle, arm re-exec and quit.
pub(crate) fn maybe_quit_for_pending_peer_rebuild(app: &mut AppView) -> Option<Vec<Effect>> {
    if !peek_peer_rebuild_relaunch() {
        return None;
    }
    if !session_is_idle_for_peer_rebuild(app) {
        return None;
    }
    let _ = arm_peer_rebuild_before_exit(app, PeerRebuildExitReason::SignalOrFlag);
    Some(super::dispatch::dispatch(Action::Quit, app))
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
    fn pending_peer_rebuild_quits_when_idle() {
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let effects = maybe_quit_for_pending_peer_rebuild(&mut app)
            .expect("a pending peer rebuild must quit when idle");
        assert!(
            effects.iter().any(|effect| matches!(effect, Effect::Quit)),
            "idle pending peer rebuild must dispatch Quit"
        );
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
    }
}
