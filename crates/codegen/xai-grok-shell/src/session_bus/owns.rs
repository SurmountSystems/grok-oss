//! `grok-oss bus owns PATH`: the layer that holds the write set for that path.

use super::listen::{SessionLayer, live_meta};
use std::path::Path;

/// Inputs for `owns`. Write-set lookup, not look `dirty_files`.
#[derive(Debug, Clone, Copy)]
pub struct OwnsRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub path: &'a Path,
}

/// Owns failures.
#[derive(Debug, thiserror::Error)]
pub enum OwnsError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
    #[error("no write-set owner for {path} in {session_id}")]
    NoOwner { session_id: String, path: String },
}

/// Layer that holds `path` in its write set. Look dirty files are not ownership.
pub fn owns(request: OwnsRequest<'_>) -> Result<SessionLayer, OwnsError> {
    let _ = request.grok_home;
    let _ = request.xdg_runtime_dir;
    let Some(meta) = live_meta(request.session_id) else {
        return Err(OwnsError::NoSession {
            session_id: request.session_id.to_owned(),
        });
    };
    let Some(key) = request.path.to_str() else {
        return Err(OwnsError::NoOwner {
            session_id: request.session_id.to_owned(),
            path: request.path.display().to_string(),
        });
    };
    let Some(layer) = meta.write_paths.get(key).copied() else {
        return Err(OwnsError::NoOwner {
            session_id: request.session_id.to_owned(),
            path: key.to_owned(),
        });
    };
    Ok(layer)
}
