//! `[bus]` in `~/.grok/config.toml`. `allow_act`, `allow_approve`,
//! `allow_plan_approve`, and `readonly` default false.
//! `refused_sign_in_emails` defaults to an empty vec.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Env key that overrides `[bus] ingest_host` when non-empty after trim.
pub const GROK_BUS_INGEST_HOST: &str = "GROK_BUS_INGEST_HOST";
/// Env key that overrides `[bus] ingest_command` when non-empty after trim.
pub const GROK_BUS_INGEST_COMMAND: &str = "GROK_BUS_INGEST_COMMAND";

/// Session-bus gates. Flags stay false until config sets them true.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusConfig {
    #[serde(default)]
    pub allow_act: bool,
    #[serde(default)]
    pub allow_approve: bool,
    #[serde(default)]
    pub allow_plan_approve: bool,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub ingest_host: Option<String>,
    #[serde(default)]
    pub ingest_command: Option<String>,
    /// Trimmed, case-insensitive compare at sign-in. Empty or missing refuses nothing.
    #[serde(default)]
    pub refused_sign_in_emails: Vec<String>,
    /// Fallback bus client id/display when env and identity file are absent.
    #[serde(default)]
    pub client_name: Option<String>,
    /// Optional identity JSON path. Relative paths are resolved from `$GROK_HOME`.
    #[serde(default)]
    pub client_identity_file: Option<String>,
}

impl BusConfig {
    /// Sending is on only when both keys are present after trim and neither is empty.
    #[must_use]
    pub fn ingest_sending_is_on(&self) -> bool {
        self.ingest_host_and_command().is_some()
    }

    /// Trimmed host and command when sending is on.
    #[must_use]
    pub fn ingest_host_and_command(&self) -> Option<(&str, &str)> {
        let host = self.ingest_host.as_deref()?.trim();
        let command = self.ingest_command.as_deref()?.trim();
        if host.is_empty() || command.is_empty() {
            None
        } else {
            Some((host, command))
        }
    }
}

fn resolved_ingest_side(
    config: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
    env_key: &str,
) -> String {
    let from_env = env(env_key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = from_env {
        value
    } else {
        config.unwrap_or("").trim().to_string()
    }
}

/// Non-empty trimmed env overrides the matching config field.
#[must_use]
pub fn resolved_ingest_host_and_command(
    cfg: &BusConfig,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    let host = resolved_ingest_side(cfg.ingest_host.as_deref(), env, GROK_BUS_INGEST_HOST);
    let command = resolved_ingest_side(cfg.ingest_command.as_deref(), env, GROK_BUS_INGEST_COMMAND);
    if host.is_empty() || command.is_empty() {
        None
    } else {
        Some((host, command))
    }
}

#[derive(Debug, Deserialize, Default)]
struct BusConfigFile {
    #[serde(default)]
    bus: BusConfig,
}

/// Parse a config.toml document. Missing `[bus]` yields default flags.
#[must_use]
pub fn parse_bus_config(toml_text: &str) -> BusConfig {
    toml::from_str::<BusConfigFile>(toml_text)
        .map(|file| file.bus)
        .unwrap_or_default()
}

/// Load `[bus]` from `$GROK_HOME/config.toml`. Missing file yields defaults.
#[must_use]
pub fn load_bus_config(grok_home: &Path) -> BusConfig {
    let path = grok_home.join("config.toml");
    let Ok(text) = std::fs::read_to_string(path) else {
        return BusConfig::default();
    };
    parse_bus_config(&text)
}

#[cfg(test)]
mod parse_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn missing_flags_default_false() {
        let cfg = parse_bus_config("[bus]\nallow_act = true\n");
        assert!(cfg.allow_act);
        assert!(!cfg.allow_approve);
        assert!(!cfg.allow_plan_approve);
        assert!(!cfg.readonly);
        assert!(cfg.refused_sign_in_emails.is_empty());
    }

    #[test]
    fn env_overrides_ingest_fields() {
        let cfg = parse_bus_config(
            "[bus]\ningest_host = \"config-host\"\ningest_command = \"config-cmd\"\n",
        );
        let map: HashMap<String, String> =
            [(GROK_BUS_INGEST_HOST.into(), "  env-host  ".into())].into();
        let env = |k: &str| map.get(k).cloned();
        assert_eq!(
            resolved_ingest_host_and_command(&cfg, &env),
            Some(("env-host".into(), "config-cmd".into()))
        );
    }
}
