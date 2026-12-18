//! Session-bus `limits` read method. Does not consult `[bus] allow_act`.
//! grok-oss limits output is a client printout, not xAI billing truth.

use crate::auth::{PoolUsageReport, pool_usage_snapshot_report};

/// `grok-oss bus limits`. Read method. Does not need `[bus] allow_act`.
/// Snapshot-only: does not take `limits_leader.lock` and does not hop.
pub fn limits_reply(grok_home: &std::path::Path, refresh: bool) -> PoolUsageReport {
    let _ = refresh;
    // Names the real limits leader, or none, never the calling process (#303).
    pool_usage_snapshot_report(grok_home)
}

#[cfg(test)]
mod tests {
    use super::limits_reply;
    use crate::session_bus::config::load_bus_config;
    use std::path::{Path, PathBuf};

    const CONTRACT: &str = "bus limits is a read method and does not need [bus] allow_act";

    fn unique_grok_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-limits-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir temp GROK_HOME");
        dir
    }

    fn write_act_disabled_config(grok_home: &Path) {
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nallow_act = false\nallow_approve = false\nreadonly = true\n",
        )
        .expect("write temp GROK_HOME config.toml");
    }

    #[test]
    fn bus_limits_is_a_read_method_without_allow_act() {
        let grok_home = unique_grok_home();
        write_act_disabled_config(&grok_home);
        let cfg = load_bus_config(&grok_home);
        assert!(
            !cfg.allow_act && !cfg.allow_approve && cfg.readonly,
            "{CONTRACT}: fixture must leave act off"
        );
        let report = limits_reply(&grok_home, false);
        assert!(
            report.printout_not_billing_truth,
            "{CONTRACT}: grok-oss limits output is a client printout, not xAI billing truth"
        );
        assert_eq!(report.schema_version, "1", "{CONTRACT}");
        assert_eq!(report.kind, "supergrok_pool_usage", "{CONTRACT}");
        assert!(
            report.mode == "pooled" || report.mode == "single_login",
            "{CONTRACT}: mode is pooled or single_login, got {}",
            report.mode
        );
        let _ = std::fs::remove_dir_all(&grok_home);
    }

    #[test]
    // Grok OSS: #303. bus limits must not name the calling process as the limits leader when no leader is running.
    fn bus_limits_without_a_leader_does_not_name_the_caller_as_leader() {
        let home = unique_grok_home();
        let report = limits_reply(&home, false);
        assert!(!report.leader.this_process);
        assert_ne!(report.leader.pid, std::process::id());
        assert!(!report.leader.running, "no leader is running");
        let _ = std::fs::remove_dir_all(&home);
    }
}
