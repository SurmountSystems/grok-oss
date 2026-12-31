//! Automatic fail-fast per-path write lock, soft `write_paths` assignment
//! reminders, and ephemeral CoW snapshot reads for concurrent agents.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

struct WriteLockTable {
    held: HashMap<PathBuf, String>,
    assigned: HashMap<PathBuf, HashSet<String>>,
    published: HashMap<PathBuf, Arc<[u8]>>,
}

static TABLE: OnceLock<Mutex<WriteLockTable>> = OnceLock::new();

fn table() -> &'static Mutex<WriteLockTable> {
    TABLE.get_or_init(|| {
        Mutex::new(WriteLockTable {
            held: HashMap::new(),
            assigned: HashMap::new(),
            published: HashMap::new(),
        })
    })
}

fn unique_normalized_paths(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Vec<PathBuf> {
    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        let key = normalize_lock_path(path.as_ref());
        if seen.insert(key.clone()) {
            unique.push(key);
        }
    }
    unique
}

fn holder_conflict<'a>(table: &'a WriteLockTable, key: &Path, holder: &str) -> Option<&'a str> {
    if let Some(existing) = table.held.get(key)
        && existing != holder
    {
        return Some(existing.as_str());
    }
    None
}

fn lock_table() -> MutexGuard<'static, WriteLockTable> {
    table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Normalize a path so relative and absolute forms of the same file collide.
pub fn normalize_lock_path(path: &Path) -> PathBuf {
    if let Ok(canon) = dunce::canonicalize(path) {
        return canon;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if let Some(parent) = absolute.parent()
        && let Ok(parent_canon) = dunce::canonicalize(parent)
    {
        return match absolute.file_name() {
            Some(name) => parent_canon.join(name),
            None => parent_canon,
        };
    }
    dunce::simplified(&absolute).to_path_buf()
}

/// Why a write could not take the per-path lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHeldError {
    pub path: PathBuf,
    pub holder: String,
}

impl PathHeldError {
    /// Model-facing error. Names the holder and the file.
    pub fn message(&self) -> String {
        format!(
            "Cannot write {}: {} is already writing this file. \
             Tell that agent you need the file, or pick another path. Do not overwrite.",
            self.path.display(),
            self.holder
        )
    }
}

impl std::fmt::Display for PathHeldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for PathHeldError {}

/// RAII guard. The path is free again when this value is dropped.
#[derive(Debug)]
pub struct PerPathWriteGuard {
    path: PathBuf,
    holder: String,
    released: bool,
}

impl PerPathWriteGuard {
    fn release_in_place(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        let mut table = lock_table();
        if table
            .held
            .get(&self.path)
            .is_some_and(|held| held == &self.holder)
        {
            table.held.remove(&self.path);
            table.published.remove(&self.path);
        }
    }
}

impl Drop for PerPathWriteGuard {
    fn drop(&mut self) {
        self.release_in_place();
    }
}

/// Try to take the write lock for one path. Fails immediately when held.
pub fn try_acquire_write(path: &Path, holder: &str) -> Result<PerPathWriteGuard, PathHeldError> {
    let key = normalize_lock_path(path);
    let mut table = lock_table();
    if let Some(existing) = holder_conflict(&table, &key, holder) {
        return Err(PathHeldError {
            path: key,
            holder: existing.to_string(),
        });
    }
    if !table.published.contains_key(&key)
        && let Ok(bytes) = std::fs::read(&key)
    {
        table.published.insert(key.clone(), Arc::from(bytes));
    }
    table.held.insert(key.clone(), holder.to_string());
    Ok(PerPathWriteGuard {
        path: key,
        holder: holder.to_string(),
        released: false,
    })
}

/// Published pre-write CoW bytes while a writer holds `path`.
pub fn published_cow_snapshot(path: &Path) -> Option<Arc<[u8]>> {
    let key = normalize_lock_path(path);
    lock_table().published.get(&key).cloned()
}

/// In-flight exclusive write holds.
pub fn held() -> HashMap<PathBuf, String> {
    lock_table().held.clone()
}

/// RAII CoW snapshot. Dropping it does not block or unblock writers.
#[derive(Debug, Clone)]
pub struct PerPathReadGuard {
    path: PathBuf,
    bytes: Arc<[u8]>,
}

impl PerPathReadGuard {
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes.to_vec()
    }
}

/// CoW snapshot read. Ephemeral, many concurrent readers, never blocked by writers.
pub fn try_acquire_read(path: &Path) -> io::Result<PerPathReadGuard> {
    let key = normalize_lock_path(path);
    if let Some(bytes) = published_cow_snapshot(&key) {
        return Ok(PerPathReadGuard { path: key, bytes });
    }
    let disk = std::fs::read(&key)?;
    if let Some(bytes) = published_cow_snapshot(&key) {
        return Ok(PerPathReadGuard { path: key, bytes });
    }
    Ok(PerPathReadGuard {
        path: key,
        bytes: Arc::from(disk),
    })
}

/// Try to take the write lock for every path. All-or-nothing.
pub fn try_acquire_writes(
    paths: impl IntoIterator<Item = impl AsRef<Path>>,
    holder: &str,
) -> Result<Vec<PerPathWriteGuard>, PathHeldError> {
    let unique = unique_normalized_paths(paths);
    let mut guards = Vec::with_capacity(unique.len());
    for key in unique {
        let guard = try_acquire_write(&key, holder)?;
        guards.push(guard);
    }
    Ok(guards)
}

/// Soft-assign paths for a live subagent until [`release_holder`].
pub fn try_reserve_writes(paths: impl IntoIterator<Item = impl AsRef<Path>>, holder: &str) {
    let unique = unique_normalized_paths(paths);
    let mut table = lock_table();
    for key in unique {
        table
            .assigned
            .entry(key)
            .or_default()
            .insert(holder.to_string());
    }
}

/// Drop every spawn-time path assignment for this holder.
pub fn release_holder(holder: &str) {
    let mut table = lock_table();
    for holders in table.assigned.values_mut() {
        holders.remove(holder);
    }
    table.assigned.retain(|_, holders| !holders.is_empty());
}

/// Reminder text for other nested agents: which live L2s are assigned which paths.
pub fn format_soft_assignment_reminder(except_holder: Option<&str>) -> Option<String> {
    let table = lock_table();
    let mut by_holder: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    for (path, holders) in &table.assigned {
        for holder in holders {
            if except_holder.is_some_and(|id| id == holder) {
                continue;
            }
            by_holder.entry(holder.as_str()).or_default().push(path);
        }
    }
    if by_holder.is_empty() {
        return None;
    }
    let mut lines = Vec::with_capacity(by_holder.len());
    for (holder, mut paths) in by_holder {
        paths.sort();
        let listed = paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "L2 {holder} is assigned these paths: {listed}. Share is allowed. Exclusive write is one edit then release."
        ));
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn write_lock_fails_fast_and_releases_on_drop_while_cow_reads_succeed() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("shared.rs");
        std::fs::write(&path, "before\n").expect("write");

        let guard = try_acquire_write(&path, "l3-a").expect("acquire");
        let err = try_acquire_write(&path, "l3-b").expect_err("must collide");
        assert_eq!(err.holder, "l3-a");
        assert!(err.message().contains("l3-a"));

        let snap = try_acquire_read(&path).expect("cow read");
        assert_eq!(snap.as_bytes(), b"before\n");

        drop(guard);
        assert!(try_acquire_write(&path, "l3-b").is_ok());
    }

    #[test]
    fn soft_assignment_does_not_block_sibling_and_formats_reminder() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("soft.rs");
        std::fs::write(&path, "x\n").expect("write");
        let holder = format!("l2-soft-{}", path.display());
        try_reserve_writes([&path], &holder);
        let reminder = format_soft_assignment_reminder(Some("l2-other")).expect("reminder");
        assert!(reminder.contains(&holder));
        assert!(try_acquire_write(&path, "l2-other").is_ok());
        release_holder(&holder);
    }
}
