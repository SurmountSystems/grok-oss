//! `[bus]` in `~/.grok/config.toml`. `allow_act`, `allow_approve`, and
//! `readonly` default false.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Session-bus gates. Flags stay false until config sets them true.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusConfig {
    #[serde(default)]
    pub allow_act: bool,
    #[serde(default)]
    pub allow_approve: bool,
    #[serde(default)]
    pub readonly: bool,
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
