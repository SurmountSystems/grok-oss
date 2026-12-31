//! Fork-only runtime toggles for non-SpaceXSI providers.
//!
//! Stored at `$GROK_HOME/grok-oss.toml`, never in `config.toml`. Default ON when
//! the matching Cargo feature is compiled in. A compiled-out feature cannot be
//! turned on at runtime. Toggling off is fail-closed: no silent fallback to
//! another provider.
//!
//! Load uses [`xai_dirs::set_thread_grok_home_for_tests`] in tests. Save uses
//! [`xai_grok_config::fs_atomic::write_user_file_atomically`]. The sandbox floor
//! already protects `$GROK_HOME` ([`xai_grok_sandbox::command::protected`]).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xai_grok_config::USER_CONFIG_FILENAME;

/// Filename under `$GROK_HOME`. Not `config.toml`.
pub const GROK_OSS_TOML_FILENAME: &str = "grok-oss.toml";

const _: () = assert!(!matches!(GROK_OSS_TOML_FILENAME.as_bytes(), b"config.toml"));

fn default_on() -> bool {
    true
}

/// First-class non-SpaceXSI providers that grok-oss.toml can toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NonSpaceXsiFeature {
    Anthropic,
    Google,
    OpenRouter,
}

impl NonSpaceXsiFeature {
    pub const ALL: [Self; 3] = [Self::Anthropic, Self::Google, Self::OpenRouter];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Google => "google",
            Self::OpenRouter => "openrouter",
        }
    }

    /// Parse a grok-oss.toml key. Unknown names are not a provider fallback.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "anthropic" => Some(Self::Anthropic),
            "google" => Some(Self::Google),
            "openrouter" => Some(Self::OpenRouter),
            _ => None,
        }
    }
}

/// On-disk requested runtime toggles. Missing keys default on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrokOssToml {
    #[serde(default = "default_on")]
    pub anthropic: bool,
    #[serde(default = "default_on")]
    pub google: bool,
    #[serde(default = "default_on")]
    pub openrouter: bool,
}

impl Default for GrokOssToml {
    fn default() -> Self {
        Self {
            anthropic: true,
            google: true,
            openrouter: true,
        }
    }
}

impl GrokOssToml {
    pub fn runtime_requested(&self, feature: NonSpaceXsiFeature) -> bool {
        match feature {
            NonSpaceXsiFeature::Anthropic => self.anthropic,
            NonSpaceXsiFeature::Google => self.google,
            NonSpaceXsiFeature::OpenRouter => self.openrouter,
        }
    }

    pub fn set_runtime_requested(&mut self, feature: NonSpaceXsiFeature, on: bool) {
        match feature {
            NonSpaceXsiFeature::Anthropic => self.anthropic = on,
            NonSpaceXsiFeature::Google => self.google = on,
            NonSpaceXsiFeature::OpenRouter => self.openrouter = on,
        }
    }
}

/// Fail-closed error when a caller tries to use a disabled non-SpaceXSI feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonSpaceXsiFeatureDisabled {
    CompiledOut(NonSpaceXsiFeature),
    RuntimeOff(NonSpaceXsiFeature),
}

impl NonSpaceXsiFeatureDisabled {
    pub fn feature(self) -> NonSpaceXsiFeature {
        match self {
            Self::CompiledOut(feature) | Self::RuntimeOff(feature) => feature,
        }
    }

    /// Always `None`. A disabled feature does not hop to Chat Completions or another host.
    pub fn silent_fallback_provider(self) -> Option<&'static str> {
        None
    }
}

impl std::fmt::Display for NonSpaceXsiFeatureDisabled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CompiledOut(feature) => write!(
                f,
                "{} is compiled out of this grok-oss binary",
                feature.as_str()
            ),
            Self::RuntimeOff(feature) => {
                write!(f, "{} is turned off in grok-oss.toml", feature.as_str())
            }
        }
    }
}

impl std::error::Error for NonSpaceXsiFeatureDisabled {}

/// Persist error from [`set_non_spacexsi_feature_runtime`]. Save write failures are
/// [`SetNonSpaceXsiFeatureError::Save`], not swallowed.
#[derive(Debug)]
pub enum SetNonSpaceXsiFeatureError {
    Disabled(NonSpaceXsiFeatureDisabled),
    Save(io::Error),
}

impl From<io::Error> for SetNonSpaceXsiFeatureError {
    fn from(err: io::Error) -> Self {
        Self::Save(err)
    }
}

impl From<NonSpaceXsiFeatureDisabled> for SetNonSpaceXsiFeatureError {
    fn from(err: NonSpaceXsiFeatureDisabled) -> Self {
        Self::Disabled(err)
    }
}

impl std::fmt::Display for SetNonSpaceXsiFeatureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled(err) => write!(f, "{err}"),
            Self::Save(err) => write!(f, "failed to write grok-oss.toml: {err}"),
        }
    }
}

impl std::error::Error for SetNonSpaceXsiFeatureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Disabled(err) => Some(err),
            Self::Save(err) => Some(err),
        }
    }
}

fn grok_home() -> Option<PathBuf> {
    xai_dirs::resolve_grok_home()
}

/// `$GROK_HOME/grok-oss.toml` when a grok home resolves.
pub fn grok_oss_toml_path() -> Option<PathBuf> {
    grok_home().map(|home| grok_oss_toml_path_in(&home))
}

fn parse_grok_oss_toml(source: &str) -> io::Result<GrokOssToml> {
    if source.trim().is_empty() {
        return Ok(GrokOssToml::default());
    }
    toml::from_str(source).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("grok-oss.toml: {}", err.message()),
        )
    })
}

/// Load `$GROK_HOME/grok-oss.toml`. A missing or empty file defaults every toggle on.
/// A missing grok home also defaults on. Parse errors are returned; callers that
/// check enablement treat those as fail-closed (unavailable).
pub fn load_grok_oss_toml() -> io::Result<GrokOssToml> {
    let Some(path) = grok_oss_toml_path() else {
        return Ok(GrokOssToml::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(source) => parse_grok_oss_toml(&source),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(GrokOssToml::default()),
        Err(err) => Err(err),
    }
}

/// Atomically write `$GROK_HOME/grok-oss.toml` using the user-file helper (symlink-safe under grok home).
/// Returns the write error (`io::Result<()>`). Does not swallow IO.
pub fn save_grok_oss_toml(file: &GrokOssToml) -> io::Result<()> {
    let Some(home) = grok_home() else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "GROK_HOME is not resolved",
        ));
    };
    std::fs::create_dir_all(&home)?;
    let path = grok_oss_toml_path_in(&home);
    if path
        .file_name()
        .is_some_and(|name| name == USER_CONFIG_FILENAME)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fork-only provider toggles must not be written to config.toml",
        ));
    }
    let contents = toml::to_string(file).map_err(io::Error::other)?;
    xai_grok_config::fs_atomic::write_user_file_atomically(&path, &contents, Some(0o600))
}

/// Compile-time gate: false when the Cargo feature is off.
pub fn non_spacexsi_feature_compiled_in(feature: NonSpaceXsiFeature) -> bool {
    match feature {
        NonSpaceXsiFeature::Anthropic => cfg!(feature = "anthropic"),
        NonSpaceXsiFeature::Google => cfg!(feature = "google"),
        NonSpaceXsiFeature::OpenRouter => cfg!(feature = "openrouter"),
    }
}

pub(crate) fn feature_runtime_enabled_at(feature: NonSpaceXsiFeature, compiled_in: bool) -> bool {
    if !compiled_in {
        return false;
    }
    match load_grok_oss_toml() {
        Ok(file) => file.runtime_requested(feature),
        Err(_) => false,
    }
}

/// True only when the feature is compiled in and grok-oss.toml has not turned it off.
pub fn non_spacexsi_feature_runtime_enabled(feature: NonSpaceXsiFeature) -> bool {
    feature_runtime_enabled_at(feature, non_spacexsi_feature_compiled_in(feature))
}

/// Test-only: same as runtime-enabled with `compiled_in` forced false.
/// Product cannot compile a feature out of this crate in-process.
#[cfg(test)]
pub(crate) fn non_spacexsi_feature_runtime_enabled_if_compiled_out(
    feature: NonSpaceXsiFeature,
) -> bool {
    feature_runtime_enabled_at(feature, false)
}

pub(crate) fn require_non_spacexsi_feature_at(
    feature: NonSpaceXsiFeature,
    compiled_in: bool,
    runtime_on: bool,
) -> Result<(), NonSpaceXsiFeatureDisabled> {
    if !compiled_in {
        return Err(NonSpaceXsiFeatureDisabled::CompiledOut(feature));
    }
    if !runtime_on {
        return Err(NonSpaceXsiFeatureDisabled::RuntimeOff(feature));
    }
    Ok(())
}

/// Persist a runtime request. Save write failures are returned, not swallowed.
/// Setting true on a compiled-out feature does not make it available.
pub fn set_non_spacexsi_feature_runtime(
    feature: NonSpaceXsiFeature,
    on: bool,
) -> Result<GrokOssToml, SetNonSpaceXsiFeatureError> {
    let mut file = load_grok_oss_toml().unwrap_or_default();
    file.set_runtime_requested(feature, on);
    save_grok_oss_toml(&file)?;
    if !non_spacexsi_feature_compiled_in(feature) {
        return Err(NonSpaceXsiFeatureDisabled::CompiledOut(feature).into());
    }
    Ok(file)
}

/// Call before using a non-SpaceXSI provider. Never falls back to another provider.
pub fn require_non_spacexsi_feature(
    feature: NonSpaceXsiFeature,
) -> Result<(), NonSpaceXsiFeatureDisabled> {
    let compiled_in = non_spacexsi_feature_compiled_in(feature);
    let runtime_on = match load_grok_oss_toml() {
        Ok(file) => file.runtime_requested(feature),
        Err(_) => false,
    };
    require_non_spacexsi_feature_at(feature, compiled_in, runtime_on)
}

/// Path helper for Settings and tests. Prefer [`grok_oss_toml_path`].
pub fn grok_oss_toml_path_in(home: &Path) -> PathBuf {
    debug_assert_ne!(GROK_OSS_TOML_FILENAME, USER_CONFIG_FILENAME);
    home.join(GROK_OSS_TOML_FILENAME)
}

#[cfg(test)]
#[path = "grok_oss_toml_tests.rs"]
mod grok_oss_toml_tests;
