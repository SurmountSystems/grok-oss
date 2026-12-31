//! `grok-oss pool`. Extracted from pager-bin startup so it does not sit next to `BusCommand`.
//!
//! Clap types stay in `xai_grok_pager::app::pool_cmd`. This module runs the verb.

use anyhow::{Result, bail};
use xai_grok_pager::app::cli::{grok_home_for_login, refused_sign_in_emails_from_bus};
use xai_grok_pager::app::pool_cmd::{PoolArgs, PoolCommand};

/// Run `grok-oss pool`.
pub fn run(args: PoolArgs) -> Result<()> {
    let grok_home = grok_home_for_login();
    let refused = refused_sign_in_emails_from_bus(&grok_home);
    match args.command {
        PoolCommand::AddCurrentLogin => {
            let report = xai_grok_login::flow::add_current_login_to_pool(&grok_home, &refused)
                .map_err(|err| anyhow::anyhow!("{err}"))?;
            if !report.copied_current_login_as_peer {
                bail!("pool add-current-login did not copy the current login");
            }
            println!("Copied the current login into the SuperGrok pool as a peer.");
            match xai_grok_shell::auth::notify_limits_leader_of_new_pool_account(&grok_home) {
                xai_grok_shell::auth::NotifyNewPoolAccount::LeaderAccepted => {
                    println!("The limits leader accepted the refresh for the new account.");
                }
                xai_grok_shell::auth::NotifyNewPoolAccount::NoLeaderRunning => {
                    println!(
                        "No limits leader is running. The new account will be polled when a grok-oss TUI starts."
                    );
                }
                xai_grok_shell::auth::NotifyNewPoolAccount::TimedOut => {
                    println!("The poll timed out. Login still succeeded.");
                }
                xai_grok_shell::auth::NotifyNewPoolAccount::UnreadableReply => {
                    println!("The limits leader reply could not be read. Login still succeeded.");
                }
            }
            Ok(())
        }
    }
}
