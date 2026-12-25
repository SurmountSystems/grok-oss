//! Session-bus client identity: stable `client_id` vs status-indicator display name.
//!
//! Resolution is local only (env, `[bus]` config, JSON identity file). Refresh is
//! `mtime`-gated with [`IDENTITY_CACHE_MIN_INTERVAL`] so the status label can
//! track a rename without tight-loop file reads.

use super::config::BusConfig;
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
mod resolve_and_cache_tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    const FIXTURE_ID: &str = "fixture-bot";
    const FIXTURE_NAME: &str = "Fixture Bot";
    const FIXTURE_EMAIL: &str = "user1@example.com";

    fn unique_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-ident-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("mkdir identity home");
        dir
    }

    fn env_map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn resolve(
        explicit: Option<&str>,
        grok_home: &Path,
        env: &dyn Fn(&str) -> Option<String>,
        bus_config: &BusConfig,
    ) -> ClientIdentity {
        resolve_client_identity(ResolveClientIdentityRequest {
            explicit_client: explicit,
            grok_home,
            env,
            bus_config,
        })
    }

    fn write_identity_json(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir identity parent");
        }
        fs::write(path, body).expect("write identity json");
    }

    fn bump_mtime(path: &Path) {
        let current = fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Ok(file) = fs::File::options().write(true).open(path) {
            if let Some(current) = current {
                let bumped = current + Duration::from_secs(2);
                if file.set_modified(bumped).is_ok() {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1100));
        let bytes = fs::read(path).expect("reread for mtime");
        fs::write(path, bytes).expect("rewrite for mtime");
    }

    #[test]
    fn resolve_client_identity_prefers_explicit_client_flag() {
        let home = unique_home();
        let path = home.join("bus_client.json");
        write_identity_json(
            &path,
            &format!(
                r#"{{"client_id":"{FIXTURE_ID}","display_name":"{FIXTURE_NAME}","email":"{FIXTURE_EMAIL}"}}"#
            ),
        );
        let map = env_map(&[
            ("GROK_BUS_CLIENT", "env-bus-client"),
            ("GROK_BOT_NAME", "env-bot"),
        ]);
        let env = |key: &str| map.get(key).cloned();
        let bus = BusConfig {
            client_name: Some("config-client".into()),
            ..BusConfig::default()
        };
        let ident = resolve(Some("explicit-fixture"), &home, &env, &bus);
        assert_eq!(ident.client_id, "explicit-fixture");
        assert_eq!(ident.display_name, "explicit-fixture");
        assert_eq!(ident.identity_file, None);
        let empty_map = env_map(&[]);
        let empty_env = |key: &str| empty_map.get(key).cloned();
        let empty = resolve(Some("   "), &home, &empty_env, &BusConfig::default());
        assert_eq!(empty.client_id, FIXTURE_ID);
        assert_eq!(empty.display_name, FIXTURE_NAME);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_from_identity_file_json() {
        let home = unique_home();
        let path = home.join("bus_client.json");
        write_identity_json(
            &path,
            &format!(
                r#"{{"id":"{FIXTURE_ID}","name":"{FIXTURE_NAME}","email":"{FIXTURE_EMAIL}"}}"#
            ),
        );
        let env = |_: &str| None;
        let ident = resolve(None, &home, &env, &BusConfig::default());
        assert_eq!(ident.client_id, FIXTURE_ID);
        assert_eq!(ident.display_name, FIXTURE_NAME);
        assert_eq!(ident.identity_file.as_deref(), Some(path.as_path()));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_prefers_identity_file_over_grok_bus_client() {
        let home = unique_home();
        let path = home.join("bus_client.json");
        write_identity_json(
            &path,
            &format!(r#"{{"client_id":"{FIXTURE_ID}","display_name":"{FIXTURE_NAME}"}}"#),
        );
        let map = env_map(&[("GROK_BUS_CLIENT", "env-bus-client")]);
        let env = |key: &str| map.get(key).cloned();
        let ident = resolve(None, &home, &env, &BusConfig::default());
        assert_eq!(ident.client_id, FIXTURE_ID);
        assert_eq!(ident.display_name, FIXTURE_NAME);
        assert_eq!(ident.identity_file.as_deref(), Some(path.as_path()));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_from_grok_bus_client_env() {
        let home = unique_home();
        let map = env_map(&[("GROK_BUS_CLIENT", FIXTURE_ID)]);
        let env = |key: &str| map.get(key).cloned();
        let ident = resolve(
            None,
            &home,
            &env,
            &BusConfig {
                client_name: Some("config-client".into()),
                ..BusConfig::default()
            },
        );
        assert_eq!(ident.client_id, FIXTURE_ID);
        assert_eq!(ident.display_name, FIXTURE_ID);
        assert_eq!(ident.identity_file, None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_from_grok_bot_name_env() {
        let home = unique_home();
        let map = env_map(&[("GROK_BOT_NAME", FIXTURE_NAME)]);
        let env = |key: &str| map.get(key).cloned();
        let ident = resolve(None, &home, &env, &BusConfig::default());
        assert_eq!(ident.client_id, FIXTURE_NAME);
        assert_eq!(ident.display_name, FIXTURE_NAME);
        assert_eq!(ident.identity_file, None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_from_bus_config_client_name() {
        let home = unique_home();
        let env = |_: &str| None;
        let ident = resolve(
            None,
            &home,
            &env,
            &BusConfig {
                client_name: Some(FIXTURE_ID.to_owned()),
                ..BusConfig::default()
            },
        );
        assert_eq!(ident.client_id, FIXTURE_ID);
        assert_eq!(ident.display_name, FIXTURE_ID);
        assert_eq!(ident.identity_file, None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_client_identity_from_user_then_bus_client_fallback() {
        let home = unique_home();
        let user_map = env_map(&[("USER", FIXTURE_ID)]);
        let user_env = |key: &str| user_map.get(key).cloned();
        let from_user = resolve(None, &home, &user_env, &BusConfig::default());
        assert_eq!(from_user.client_id, FIXTURE_ID);
        assert_eq!(from_user.display_name, FIXTURE_ID);
        let username_map = env_map(&[("USERNAME", FIXTURE_NAME)]);
        let username_env = |key: &str| username_map.get(key).cloned();
        let from_username = resolve(None, &home, &username_env, &BusConfig::default());
        assert_eq!(from_username.client_id, FIXTURE_NAME);
        assert_eq!(from_username.display_name, FIXTURE_NAME);
        let empty = |_: &str| None;
        let fallback = resolve(None, &home, &empty, &BusConfig::default());
        assert_eq!(fallback.client_id, "bus-client");
        assert_eq!(fallback.display_name, "bus-client");
        assert_eq!(fallback.identity_file, None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn identity_cache_skips_redundant_reads_when_mtime_unchanged() {
        let home = unique_home();
        let path = home.join("bus_client.json");
        write_identity_json(
            &path,
            &format!(r#"{{"client_id":"{FIXTURE_ID}","display_name":"{FIXTURE_NAME}"}}"#),
        );
        let mut cache = ClientIdentityCache::new(Duration::ZERO);
        let first = cache.refresh(&path);
        assert_eq!(first.as_deref(), Some(FIXTURE_NAME));
        assert_eq!(cache.read_count(), 1);
        let second = cache.refresh(&path);
        assert_eq!(second, None);
        assert_eq!(
            cache.read_count(),
            1,
            "unchanged mtime must not reread identity JSON"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn identity_cache_reads_once_when_mtime_changes() {
        let home = unique_home();
        let path = home.join("bus_client.json");
        write_identity_json(
            &path,
            &format!(r#"{{"client_id":"{FIXTURE_ID}","display_name":"{FIXTURE_NAME}"}}"#),
        );
        let mut cache = ClientIdentityCache::new(Duration::ZERO);
        let first = cache.refresh(&path);
        assert_eq!(first.as_deref(), Some(FIXTURE_NAME));
        assert_eq!(cache.read_count(), 1);
        write_identity_json(
            &path,
            &format!(r#"{{"client_id":"{FIXTURE_ID}","display_name":"Fixture Bot Renamed"}}"#),
        );
        bump_mtime(&path);
        let second = cache.refresh(&path);
        assert_eq!(second.as_deref(), Some("Fixture Bot Renamed"));
        assert_eq!(
            cache.read_count(),
            2,
            "mtime change must reread identity JSON once"
        );
        let _ = fs::remove_dir_all(&home);
    }
}
