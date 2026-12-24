//! Session-bus `limits` read method. Does not consult `[bus] allow_act`.
//! grok-oss limits output is a client printout, not xAI billing truth.

use crate::auth::{PoolUsageReport, pool_usage_snapshot_report};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// `grok-oss bus limits`. Read method. Does not need `[bus] allow_act`.
/// Does not take `limits_leader.lock` and does not hop. `refresh` asks the
/// limits leader to poll (ForceRefresh) over `limits_billing_ask.sock`.
pub fn limits_reply(grok_home: &Path, refresh: bool) -> PoolUsageReport {
    if refresh {
        let _ = ask_leader_force_refresh(grok_home);
    }
    // Names the real limits leader, or none, never the calling process (#303).
    pool_usage_snapshot_report(grok_home)
}

/// Copy of the limits-leader UnixStream ask helper. Writes ForceRefresh and
/// does not take `limits_leader.lock`.
fn ask_leader_force_refresh(grok_home: &Path) -> bool {
    let path = grok_home.join("limits_billing_ask.sock");
    let Ok(mut stream) = UnixStream::connect(&path) else {
        return false;
    };
    if stream
        .set_read_timeout(Some(Duration::from_secs(32)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .is_err()
    {
        return false;
    }
    if stream.write_all(b"{\"refresh\":true}\n").is_err() {
        return false;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    !buf.is_empty()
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

    #[test]
    // Grok OSS: #303. bus limits refresh asks the limits leader and must not
    // take limits_leader.lock in the calling process.
    fn bus_limits_refresh_asks_leader_without_cli_taking_the_lock() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let home = unique_grok_home();
        // Copy of the UnixListener bind used by the limits leader ask socket.
        let sock_path = home.join("limits_billing_ask.sock");
        let listener = UnixListener::bind(&sock_path).expect("fake limits leader ask socket");
        listener
            .set_nonblocking(true)
            .expect("nonblocking fake leader listener");
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        let mut buf = Vec::new();
                        let _ = stream.read_to_end(&mut buf);
                        let reply = br#"{"kind":"supergrok_pool_usage","schema_version":"1","mode":"single_login","printout_not_billing_truth":true,"accounts":[],"total":{},"leader":{"pid":0,"running":false,"this_process":false}}"#;
                        let _ = stream.write_all(reply);
                        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                        return;
                    }
                    Err(_) if start.elapsed() < Duration::from_secs(2) => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        let _ = tx.send(String::new());
                        return;
                    }
                }
            }
        });

        let report = limits_reply(&home, true);
        let asked = rx.recv_timeout(Duration::from_secs(3)).unwrap_or_default();
        let _ = handle.join();
        assert!(
            asked.contains("\"refresh\":true"),
            "bus limits refresh must ask the limits leader to poll (ForceRefresh); socket write was {asked:?}"
        );

        let lock_path = home.join("limits_leader.lock");
        if lock_path.exists() {
            let pid: u32 = std::fs::read_to_string(&lock_path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            assert!(
                pid == 0 || pid != std::process::id(),
                "bus limits refresh must not take the limits leader file lock"
            );
        }
        assert!(
            !report.leader.this_process,
            "bus limits refresh must not name this process as the limits leader"
        );
        assert_ne!(report.leader.pid, std::process::id());
        let _ = std::fs::remove_dir_all(&home);
    }
}
