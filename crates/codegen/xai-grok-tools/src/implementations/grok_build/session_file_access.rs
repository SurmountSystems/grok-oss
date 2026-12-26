//! Per-session tracker of files this session has read, created, or successfully edited.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::types::resources::{SharedResources, resolve_model_path};

/// Canonical paths this session has read, created, or successfully edited.
#[derive(Default)]
pub struct SessionFileAccessTracker {
    /// Canonical paths this session has read, created, or successfully edited.
    accessed: HashSet<PathBuf>,
}

impl SessionFileAccessTracker {
    #[must_use]
    pub fn with_path(path: PathBuf) -> Self {
        let mut accessed = HashSet::new();
        accessed.insert(path);
        Self { accessed }
    }

    fn record(&mut self, path: PathBuf) {
        self.accessed.insert(path);
    }

    fn contains(&self, path: &Path) -> bool {
        self.accessed.contains(path)
    }
}

/// `resolve_model_path` then `try_canonicalize`, matching `search_replace`.
pub async fn canonical_tool_path(
    cwd: &Path,
    display_cwd: Option<&Path>,
    file_path: &str,
) -> PathBuf {
    let resolved = resolve_model_path(cwd, display_cwd, file_path);
    match crate::util::fs::try_canonicalize(&resolved).await {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match crate::util::try_resolve_unicode_filename(&resolved).await {
                Some(m) => m.resolved_path,
                None => resolved,
            }
        }
        Err(_) => resolved,
    }
}

pub async fn record_access(resources: &SharedResources, path: PathBuf) {
    let mut res = resources.lock().await;
    res.get_or_default::<SessionFileAccessTracker>()
        .record(path);
}

pub async fn has_access(resources: &SharedResources, path: &Path) -> bool {
    let mut res = resources.lock().await;
    res.get_or_default::<SessionFileAccessTracker>()
        .contains(path)
}
