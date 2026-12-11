//! `grok-oss bus owns PATH`: the layer that holds the write set for that path.

use super::listen::{SessionLayer, live_meta, owns_over_socket, socket_path};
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
    let write_paths = if let Some(meta) = live_meta(request.session_id) {
        meta.write_paths
    } else {
        match owns_over_socket(request.xdg_runtime_dir, request.session_id) {
            Ok(paths) => paths,
            Err(_) => {
                if socket_path(request.xdg_runtime_dir, request.session_id).exists() {
                    return Err(OwnsError::NoOwner {
                        session_id: request.session_id.to_owned(),
                        path: request.path.display().to_string(),
                    });
                }
                return Err(OwnsError::NoSession {
                    session_id: request.session_id.to_owned(),
                });
            }
        }
    };
    let Some(key) = request.path.to_str() else {
        return Err(OwnsError::NoOwner {
            session_id: request.session_id.to_owned(),
            path: request.path.display().to_string(),
        });
    };
    write_paths
        .get(key)
        .copied()
        .ok_or_else(|| OwnsError::NoOwner {
            session_id: request.session_id.to_owned(),
            path: key.to_owned(),
        })
}
