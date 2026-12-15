//! `grok-oss pool` clap types. Extracted from the pager CLI `Command` enum.
//! `BusCommand` stays in `cli.rs`. The verb runs in pager-bin `pool_cmd`.

use clap::Subcommand;

/// `grok-oss pool` arguments.
#[derive(Debug, clap::Args, Clone)]
pub struct PoolArgs {
    #[command(subcommand)]
    pub command: PoolCommand,
}

/// SuperGrok failover pool verbs.
#[derive(Debug, Subcommand, Clone)]
pub enum PoolCommand {
    /// Copy the current single login into the SuperGrok pool as a peer.
    /// Leaves `auth.json` unchanged.
    #[command(name = "add-current-login")]
    AddCurrentLogin,
}
