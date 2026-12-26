//! `/disconnect` — drop the Session Bus arm for this session.

use crate::app::actions::Action;
use crate::slash::command::{CommandExecCtx, CommandResult, SlashCommand};

/// Drop the live Session Bus connection without waiting for Ctrl+Shift+B.
pub struct DisconnectCommand;

impl SlashCommand for DisconnectCommand {
    fn name(&self) -> &str {
        "disconnect"
    }

    fn aliases(&self) -> &[&str] {
        &[]
    }

    fn description(&self) -> &str {
        "Disconnect the Session Bus for this session"
    }

    fn usage(&self) -> &str {
        "/disconnect"
    }

    fn takes_args(&self) -> bool {
        false
    }

    fn session_scoped(&self) -> bool {
        true
    }

    fn run(&self, _ctx: &mut CommandExecCtx, args: &str) -> CommandResult {
        if !args.trim().is_empty() {
            return CommandResult::Error(
                "Usage: /disconnect\n\
                 Drops the Session Bus connection for this session. \
                 Also: Ctrl+Shift+B, or grok-oss bus disconnect NAME."
                    .into(),
            );
        }
        CommandResult::Action(Action::DisconnectBus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::model_state::ModelState;
    use crate::slash::commands::builtin_commands;

    #[test]
    fn disconnect_is_registered_builtin() {
        let names: Vec<_> = builtin_commands()
            .iter()
            .map(|c| c.name().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n == "disconnect"),
            "/disconnect must be registered"
        );
    }

    #[test]
    fn disconnect_run_returns_disconnect_bus_action() {
        let models = ModelState::default();
        let mut ctx = crate::slash::commands::tests::make_ctx(&models);
        assert!(matches!(
            DisconnectCommand.run(&mut ctx, ""),
            CommandResult::Action(Action::DisconnectBus)
        ));
        assert!(matches!(
            DisconnectCommand.run(&mut ctx, "extra"),
            CommandResult::Error(_)
        ));
    }
}
