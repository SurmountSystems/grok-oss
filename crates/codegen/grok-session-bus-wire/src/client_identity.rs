//! Session-bus client identity: stable `client_id` vs status-indicator display name.
//!
//! Resolution is local only (env, `[bus]` config, JSON identity file). Refresh is
//! `mtime`-gated with [`IDENTITY_CACHE_MIN_INTERVAL`] so the status label can
//! track a rename without tight-loop file reads.

use crate::config::BusConfig;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Product minimum time between identity-file content reads.
pub const IDENTITY_CACHE_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Resolved bus client: authorization id, status-indicator name, optional file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIdentity {
    pub client_id: String,
    pub display_name: String,
    pub identity_file: Option<PathBuf>,
}

/// Inputs for [`resolve_client_identity`]. Empty `explicit_client` is omitted.
pub struct ResolveClientIdentityRequest<'a> {
    pub explicit_client: Option<&'a str>,
    pub grok_home: &'a Path,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub bus_config: &'a BusConfig,
}

fn env_nonempty(env: &dyn Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    let raw = env(key)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn nonempty_owned(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn json_string_field(
    obj: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    for key in keys {
        let Some(value) = obj.get(*key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn parse_identity_json(text: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let id = json_string_field(obj, &["client_id", "id"]);
    let name = json_string_field(obj, &["display_name", "name"]);
    match (id, name) {
        (Some(id), Some(name)) => Some((id, name)),
        (Some(id), None) => Some((id.clone(), id)),
        (None, Some(name)) => Some((name.clone(), name)),
        (None, None) => None,
    }
}

fn identity_file_path(req: &ResolveClientIdentityRequest<'_>) -> Option<PathBuf> {
    if let Some(path) = env_nonempty(req.env, "GROK_BUS_CLIENT_FILE") {
        return Some(PathBuf::from(path));
    }
    if let Some(path) = nonempty_owned(req.bus_config.client_identity_file.as_deref()) {
        let buf = PathBuf::from(&path);
        if buf.is_absolute() {
            return Some(buf);
        }
        return Some(req.grok_home.join(path));
    }
    let default = req.grok_home.join("bus_client.json");
    default.is_file().then_some(default)
}

fn identity_from_file(req: &ResolveClientIdentityRequest<'_>) -> Option<ClientIdentity> {
    let path = identity_file_path(req)?;
    let text = fs::read_to_string(&path).ok()?;
    let (client_id, display_name) = parse_identity_json(&text)?;
    Some(ClientIdentity {
        client_id,
        display_name,
        identity_file: Some(path),
    })
}

/// Resolve id + display name. Stop at the first complete identity.
#[must_use]
pub fn resolve_client_identity(req: ResolveClientIdentityRequest<'_>) -> ClientIdentity {
    if let Some(explicit) = nonempty_owned(req.explicit_client) {
        return ClientIdentity {
            client_id: explicit.clone(),
            display_name: explicit,
            identity_file: None,
        };
    }
    if let Some(from_file) = identity_from_file(&req) {
        return from_file;
    }
    let named = env_nonempty(req.env, "GROK_BUS_CLIENT")
        .or_else(|| env_nonempty(req.env, "GROK_BOT_NAME"))
        .or_else(|| nonempty_owned(req.bus_config.client_name.as_deref()))
        .or_else(|| env_nonempty(req.env, "USER"))
        .or_else(|| env_nonempty(req.env, "USERNAME"))
        .unwrap_or_else(|| "bus-client".to_owned());
    ClientIdentity {
        client_id: named.clone(),
        display_name: named,
        identity_file: None,
    }
}

/// Cached identity-file reads. `read_count` counts JSON content reads only.
pub struct ClientIdentityCache {
    min_interval: Duration,
    last_check: Option<Instant>,
    last_mtime: Option<SystemTime>,
    last_display_name: Option<String>,
    read_count: u64,
}

impl ClientIdentityCache {
    /// Tests inject `Duration::ZERO` so they do not wait the product floor.
    #[must_use]
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_check: None,
            last_mtime: None,
            last_display_name: None,
            read_count: 0,
        }
    }

    /// JSON content reads. Tests assert this stays 1 when `mtime` is unchanged.
    #[must_use]
    pub fn read_count(&self) -> u64 {
        self.read_count
    }

    /// Some only when the display name changed. Interval skip and unchanged
    /// `mtime` do not read file contents.
    pub fn refresh(&mut self, path: &Path) -> Option<String> {
        let now = Instant::now();
        if let Some(last) = self.last_check
            && now.duration_since(last) < self.min_interval
        {
            return None;
        }
        self.last_check = Some(now);
        let mtime = fs::metadata(path).ok()?.modified().ok()?;
        if self.last_mtime == Some(mtime) {
            return None;
        }
        let text = fs::read_to_string(path).ok()?;
        self.last_mtime = Some(mtime);
        self.read_count = self.read_count.saturating_add(1);
        let display_name = parse_identity_json(&text)?.1;
        if self.last_display_name.as_deref() == Some(display_name.as_str()) {
            return None;
        }
        self.last_display_name = Some(display_name.clone());
        Some(display_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tempfile::TempDir;

    #[test]
    fn explicit_client_wins_over_env_and_file() {
        let dir = TempDir::new().expect("tempdir");
        fs::write(
            dir.path().join("bus_client.json"),
            r#"{"client_id":"file-id","display_name":"File Name"}"#,
        )
        .expect("write");
        let env_map: HashMap<String, String> = [("GROK_BUS_CLIENT".into(), "env-id".into())].into();
        let env = |k: &str| env_map.get(k).cloned();
        let ident = resolve_client_identity(ResolveClientIdentityRequest {
            explicit_client: Some("explicit-bot"),
            grok_home: dir.path(),
            env: &env,
            bus_config: &BusConfig::default(),
        });
        assert_eq!(ident.client_id, "explicit-bot");
        assert_eq!(ident.display_name, "explicit-bot");
    }

    #[test]
    fn identity_file_beats_env_and_cache_skips_unchanged_mtime() {
        let dir = TempDir::new().expect("tempdir");
        let file = dir.path().join("bus_client.json");
        fs::write(&file, r#"{"client_id":"bot-1","display_name":"Bot One"}"#).expect("write");
        let env = |_: &str| None;
        let ident = resolve_client_identity(ResolveClientIdentityRequest {
            explicit_client: None,
            grok_home: dir.path(),
            env: &env,
            bus_config: &BusConfig::default(),
        });
        assert_eq!(ident.client_id, "bot-1");
        assert_eq!(ident.display_name, "Bot One");

        let mut cache = ClientIdentityCache::new(Duration::ZERO);
        assert_eq!(cache.refresh(&file).as_deref(), Some("Bot One"));
        assert_eq!(cache.read_count(), 1);
        assert_eq!(cache.refresh(&file), None);
        assert_eq!(cache.read_count(), 1);
    }
}
