//! Shared session plan file resolver.
//!
//! Never creates a file. Never mints a ULID. Writers still use
//! `plan_file_path_for` in `plan_mode`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Crockford alphabet: 26 chars after `plan-` and before `.md`.
const PLAN_ULID_CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Basename `plan.md`, or `plan-` plus 26 Crockford ULID chars plus `.md`.
pub fn is_session_plan_basename(name: &str) -> bool {
    name == "plan.md" || is_plan_ulid_basename(name)
}

/// `plan-<26 Crockford chars>.md`. Alphabet `0123456789ABCDEFGHJKMNPQRSTVWXYZ`.
pub fn is_plan_ulid_basename(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("plan-")
        .and_then(|s| s.strip_suffix(".md"))
    else {
        return false;
    };
    is_crockford_ulid(rest)
}

pub(crate) fn is_crockford_ulid(text: &str) -> bool {
    text.len() == 26 && text.bytes().all(|b| PLAN_ULID_CROCKFORD.contains(&b))
}

/// Existing session plan path, or `session_dir/plan.md` when none exist.
///
/// Order:
/// 1. `plan_mode.json` `plan_file` basename `plan.md` or `plan-<ulid>.md` when
///    that path is a file.
/// 2. Existing `plan.md` and `plan-<ulid>.md`. Newest mtime wins. Tie-break by
///    basename.
/// 3. `session_dir.join("plan.md")` with no create.
pub fn resolve_session_plan_file(session_dir: &Path) -> PathBuf {
    if let Some(pinned) = pinned_plan_file(session_dir) {
        return pinned;
    }
    newest_existing_plan_file(session_dir).unwrap_or_else(|| session_dir.join("plan.md"))
}

#[derive(serde::Deserialize)]
struct PlanFilePin {
    #[serde(default)]
    plan_file: Option<String>,
}

fn pinned_plan_file(session_dir: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(session_dir.join("plan_mode.json")).ok()?;
    let pin: PlanFilePin = serde_json::from_slice(&bytes).ok()?;
    let name = pin.plan_file?;
    if !is_session_plan_basename(&name) {
        return None;
    }
    let path = session_dir.join(name);
    path.is_file().then_some(path)
}

fn newest_existing_plan_file(session_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(session_dir).ok()?;
    let mut best: Option<(SystemTime, String, PathBuf)> = None;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_session_plan_basename(&name) {
            continue;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        let candidate = (mtime, name, path);
        if best.as_ref().is_none_or(|cur| candidate > *cur) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};

    const OLDER_ULID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const NEWER_ULID: &str = "01M9RC9A7JSZTJMY5H34SN6RBA";

    fn set_mtime(path: &Path, newer: bool) {
        let now = SystemTime::now();
        let time = if newer {
            now + Duration::from_secs(2)
        } else {
            now - Duration::from_secs(120)
        };
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime")
            .set_modified(time)
            .expect("set mtime");
    }

    #[test]
    fn is_plan_ulid_basename_accepts_crockford_and_rejects_decoys() {
        assert!(is_plan_ulid_basename(&format!("plan-{NEWER_ULID}.md")));
        assert!(is_session_plan_basename("plan.md"));
        assert!(!is_plan_ulid_basename("plan.md"));
        assert!(!is_plan_ulid_basename("plan-not-a-ulid.md"));
        assert!(!is_plan_ulid_basename("plan-01M4EQ09QMP7BG3MK6TNEKNT9.md"));
        assert!(!is_plan_ulid_basename("plan-01M4EQ09QMP7BG3MK6TNEKNT9I.md"));
        assert!(!is_session_plan_basename("PLAN.md"));
    }

    #[test]
    fn missing_files_return_plan_md_without_creating_or_minting() {
        let dir = tempfile::tempdir().expect("session dir");
        let path = resolve_session_plan_file(dir.path());
        assert_eq!(path, dir.path().join("plan.md"));
        assert!(!path.exists(), "resolver must not create plan.md");
        let names: Vec<_> = fs::read_dir(dir.path())
            .expect("read")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert!(
            names.is_empty(),
            "resolver must not mint a plan-<ulid>.md, got {names:?}"
        );
    }

    #[test]
    fn json_plan_file_wins_over_newer_plan_md() {
        let dir = tempfile::tempdir().expect("session dir");
        let ulid_name = format!("plan-{OLDER_ULID}.md");
        let ulid_path = dir.path().join(&ulid_name);
        let plan_md = dir.path().join("plan.md");
        fs::write(&ulid_path, "json named\n").expect("ulid");
        fs::write(&plan_md, "newer plan.md\n").expect("plan.md");
        set_mtime(&ulid_path, false);
        set_mtime(&plan_md, true);
        fs::write(
            dir.path().join("plan_mode.json"),
            format!(r#"{{"plan_file":"{ulid_name}"}}"#),
        )
        .expect("json");
        assert_eq!(resolve_session_plan_file(dir.path()), ulid_path);
    }

    #[test]
    fn json_plan_file_missing_file_falls_through_to_mtime() {
        let dir = tempfile::tempdir().expect("session dir");
        let missing_name = format!("plan-{OLDER_ULID}.md");
        let plan_md = dir.path().join("plan.md");
        let newer_ulid = dir.path().join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "older\n").expect("plan.md");
        fs::write(&newer_ulid, "newer\n").expect("ulid");
        set_mtime(&plan_md, false);
        set_mtime(&newer_ulid, true);
        fs::write(
            dir.path().join("plan_mode.json"),
            format!(r#"{{"plan_file":"{missing_name}"}}"#),
        )
        .expect("json");
        assert_eq!(resolve_session_plan_file(dir.path()), newer_ulid);
    }

    #[test]
    fn newest_mtime_wins_when_json_names_no_file() {
        let dir = tempfile::tempdir().expect("session dir");
        let plan_md = dir.path().join("plan.md");
        let ulid_path = dir.path().join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "older plan.md\n").expect("plan.md");
        fs::write(&ulid_path, "newer ulid\n").expect("ulid");
        set_mtime(&plan_md, false);
        set_mtime(&ulid_path, true);
        assert_eq!(resolve_session_plan_file(dir.path()), ulid_path);
    }

    #[test]
    fn only_ulid_file_wins_when_plan_md_is_missing() {
        let dir = tempfile::tempdir().expect("session dir");
        let ulid_path = dir.path().join(format!("plan-{OLDER_ULID}.md"));
        fs::write(&ulid_path, "only ulid\n").expect("ulid");
        fs::write(dir.path().join("plan-not-a-ulid.md"), "decoy\n").expect("decoy");
        assert!(!dir.path().join("plan.md").exists());
        assert_eq!(resolve_session_plan_file(dir.path()), ulid_path);
    }

    #[test]
    fn invalid_json_basename_falls_through() {
        let dir = tempfile::tempdir().expect("session dir");
        let plan_md = dir.path().join("plan.md");
        fs::write(&plan_md, "plan.md\n").expect("plan.md");
        fs::write(
            dir.path().join("plan_mode.json"),
            r#"{"plan_file":"notes.md"}"#,
        )
        .expect("json");
        assert_eq!(resolve_session_plan_file(dir.path()), plan_md);
    }
}
