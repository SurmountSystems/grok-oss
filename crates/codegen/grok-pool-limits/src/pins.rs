//! Stay-SuperGrok and meter-source pins sidecar (`$GROK_HOME/limits_pins.json`).
//!
//! Missing or unreadable file is fail-open (no stay pin, no meter-source pin).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::rank::SupergrokIdentityPin;

/// Filename under `$GROK_HOME`. Sibling of `exhausted_credits/`.
pub const LIMITS_PINS_FILE: &str = "limits_pins.json";

/// Meter chrome / `/limits` emphasis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeterSource {
    Included,
    DollarCredits,
    Console,
    Combined,
}

impl MeterSource {
    /// Plain American English name for compact `/limits` chrome.
    ///
    /// Combined is only honest when remaining is across distinct SuperGrok
    /// identities. grok-oss limits JSON is a client printout, not xAI billing
    /// truth. Do not invent remaining. Do not call any pool used up.
    pub fn as_human(self) -> &'static str {
        match self {
            Self::Included => "included SuperGrok period limits",
            Self::DollarCredits => "SuperGrok dollar credits",
            Self::Console => "console team prepaid / console API credits",
            Self::Combined => "combined",
        }
    }
}

/// Sidecar pin settings persisted in `$GROK_HOME/limits_pins.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LimitsPins {
    /// When true, reconstruct keeps SuperGrok as sampler. Missing file or key = false.
    #[serde(default)]
    pub stay_supergrok: bool,
    /// When true, the operator asked for the console key (sidecar, not `[auth]`).
    #[serde(default)]
    pub use_console: bool,
    /// Which meter chrome should emphasize. None = no pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_source: Option<MeterSource>,
    /// Operator SuperGrok paying identity (`use-personal` / `use-business`).
    /// Unset means default rank. Not a `[auth]` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supergrok_identity: Option<SupergrokIdentityPin>,
}

/// Outcome of applying `stay-supergrok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaySupergrokApply {
    /// Sidecar `stay_supergrok` is true and exhaust memos were cleared.
    Applied,
    /// Stock `[auth] preferred_method = "api_key"` pins console. Command does
    /// not override that key.
    BlockedByPreferredApiKey,
}

pub(crate) fn grok_home_path() -> PathBuf {
    if let Some(home) = xai_dirs::thread_grok_home_for_tests() {
        return home;
    }
    if let Ok(v) = std::env::var("GROK_HOME") {
        return PathBuf::from(v);
    }
    let home = xai_dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".grok")
}

/// `$GROK_HOME/limits_pins.json`. Reads `GROK_HOME` each call (not OnceLock).
pub fn limits_pins_path() -> PathBuf {
    grok_home_path().join(LIMITS_PINS_FILE)
}

/// Missing, empty, or unreadable file returns [`LimitsPins::default`]. Never errors.
pub fn load_limits_pins() -> LimitsPins {
    load_limits_pins_under(&grok_home_path())
}

/// Same as [`load_limits_pins`], under an explicit home (unit tests).
pub fn load_limits_pins_under(grok_home: &Path) -> LimitsPins {
    let path = grok_home.join(LIMITS_PINS_FILE);
    let Ok(mut file) = File::open(&path) else {
        return LimitsPins::default();
    };
    let mut buf = String::new();
    if file.read_to_string(&mut buf).is_err() {
        return LimitsPins::default();
    }
    if buf.trim().is_empty() {
        return LimitsPins::default();
    }
    serde_json::from_str(buf.trim()).unwrap_or_default()
}

/// Best-effort atomic write (temp + rename), like exhaust memos.
pub fn save_limits_pins(pins: &LimitsPins) -> std::io::Result<()> {
    save_limits_pins_under(&grok_home_path(), pins)
}

/// Same as [`save_limits_pins`], under an explicit home (unit tests).
pub fn save_limits_pins_under(grok_home: &Path, pins: &LimitsPins) -> std::io::Result<()> {
    fs::create_dir_all(grok_home)?;
    let path = grok_home.join(LIMITS_PINS_FILE);
    let data = serde_json::to_vec_pretty(pins)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    let write = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&data)?;
        let _ = f.sync_all();
        drop(f);
        fs::rename(&tmp, &path)
    })();
    if write.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn missing_file_loads_fail_open_defaults() {
        let dir = TempDir::new().expect("tempdir");
        let pins = load_limits_pins_under(dir.path());
        assert_eq!(pins, LimitsPins::default());
        assert!(!pins.stay_supergrok);
        assert!(!pins.use_console);
        assert_eq!(pins.meter_source, None);
        assert_eq!(pins.supergrok_identity, None);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = TempDir::new().expect("tempdir");
        let pins = LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: Some(SupergrokIdentityPin::Personal),
        };
        save_limits_pins_under(dir.path(), &pins).expect("save pins");
        let loaded = load_limits_pins_under(dir.path());
        assert_eq!(loaded, pins);
    }

    #[test]
    fn meter_source_human_labels_stay_distinct() {
        assert_eq!(
            MeterSource::Included.as_human(),
            "included SuperGrok period limits"
        );
        assert_eq!(
            MeterSource::DollarCredits.as_human(),
            "SuperGrok dollar credits"
        );
        assert_eq!(
            MeterSource::Console.as_human(),
            "console team prepaid / console API credits"
        );
        assert_eq!(MeterSource::Combined.as_human(), "combined");
    }
}
