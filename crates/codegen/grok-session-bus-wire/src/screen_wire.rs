//! Pure session-bus `screen` / `screen.subagent` wire types, path safety, and TOON codecs.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// PNG magic header (`\x89PNG\r\n\x1a\n`).
pub const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// TOON `ok:` value for a successful screen reply.
pub const SCREEN_OK: &str = "screen";

/// Session-bus `kind: screen` / `kind: screen.subagent` request body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenRequest {
    /// When true, include an ANSI dump of the painted viewport.
    pub ansi: bool,
    /// Absolute path outside the git working tree. When set, write a PNG there.
    pub png: Option<PathBuf>,
    /// Nested descendant id for `kind: screen.subagent`. Ordinary `kind: screen` is `None`.
    pub subagent: Option<String>,
    /// When true, include OCR text of the painted viewport.
    pub ocr: bool,
}

fn toon_bool_flag(fields: &BTreeMap<String, String>, key: &str) -> bool {
    matches!(
        fields.get(key).map(|value| value.trim()),
        Some("true") | Some("1") | Some("yes")
    )
}

impl ScreenRequest {
    /// Parse optional `ansi:` / `png:` / `subagent:` / `ocr:` from a complete screen field map.
    #[must_use]
    pub fn from_toon_fields(fields: &BTreeMap<String, String>) -> Self {
        let ansi = toon_bool_flag(fields, "ansi");
        let png = fields
            .get("png")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let subagent = fields.get("subagent").map(|value| value.trim().to_owned());
        let ocr = toon_bool_flag(fields, "ocr");
        Self {
            ansi,
            png,
            subagent,
            ocr,
        }
    }
}

/// Painted viewport supplied by a live session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenViewport {
    pub width: u16,
    pub height: u16,
    pub rows: Vec<String>,
    pub ansi: Option<String>,
    pub png_bytes: Option<Vec<u8>>,
    pub ocr: Option<String>,
}

/// Session-bus `kind: screen.ok` / TOON `ok: screen` reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenReply {
    pub width: u16,
    pub height: u16,
    pub rows: Vec<String>,
    pub ansi: Option<String>,
    pub png: Option<PathBuf>,
    pub subagent: Option<String>,
    pub ocr: Option<String>,
}

/// Failures from a screen snapshot (PNG path or write). Never `not_armed`.
#[derive(Debug)]
pub enum ScreenError {
    PngPath { message: String },
    PngWrite(io::Error),
}

impl ScreenError {
    /// Wire `error:` code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::PngPath { .. } => "png_path",
            Self::PngWrite(_) => "png_write",
        }
    }
}

impl std::fmt::Display for ScreenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PngPath { message } => write!(f, "{message}"),
            Self::PngWrite(err) => write!(f, "screen png write failed: {err}"),
        }
    }
}

impl std::error::Error for ScreenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::PngWrite(err) => Some(err),
            Self::PngPath { .. } => None,
        }
    }
}

/// Walk up from `start` until a `.git` entry is found. Used to refuse repo PNG paths.
#[must_use]
pub fn git_working_tree_root(start: &Path) -> PathBuf {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join(".git").exists() {
            return cur;
        }
        if !cur.pop() {
            return start.to_path_buf();
        }
    }
}

/// Refuse a PNG destination that is relative or under `repo_root`.
pub fn refuse_repo_png_path(png: &Path, repo_root: &Path) -> Result<PathBuf, ScreenError> {
    let message = "png path must be absolute and outside the git working tree".to_string();
    if !png.is_absolute() {
        return Err(ScreenError::PngPath { message });
    }
    let root = dunce::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let candidate = match dunce::canonicalize(png) {
        Ok(path) => path,
        Err(_) => match png.parent() {
            Some(parent) => {
                let parent_c = dunce::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                match png.file_name() {
                    Some(name) => parent_c.join(name),
                    None => parent_c,
                }
            }
            None => png.to_path_buf(),
        },
    };
    if candidate.starts_with(&root) {
        return Err(ScreenError::PngPath { message });
    }
    Ok(png.to_path_buf())
}

/// TOON body for `kind: screen.ok` (`v: 1`, `ok: screen`, width, height, rows).
#[must_use]
pub fn encode_screen_ok_toon(reply: &ScreenReply) -> String {
    let mut payload = String::from("v: 1\nkind: screen.ok\nok: screen\n");
    payload.push_str(&format!(
        "width: {}\nheight: {}\n",
        reply.width, reply.height
    ));
    let joined = reply.rows.join("\n");
    let encoded_rows = crate::frames::wire_text_encode(&joined);
    if encoded_rows != joined {
        payload.push_str("enc: esc1\n");
    }
    payload.push_str("rows: ");
    payload.push_str(&encoded_rows);
    payload.push('\n');
    if let Some(ansi) = &reply.ansi {
        let encoded = crate::frames::wire_text_encode(ansi);
        payload.push_str("ansi: ");
        payload.push_str(&encoded);
        payload.push('\n');
    }
    if let Some(png) = &reply.png {
        payload.push_str("png: ");
        payload.push_str(&png.display().to_string().replace(['\n', '\r'], " "));
        payload.push('\n');
    }
    if let Some(subagent) = &reply.subagent {
        payload.push_str("subagent: ");
        payload.push_str(&subagent.replace(['\n', '\r'], " "));
        payload.push('\n');
    }
    if let Some(ocr) = &reply.ocr {
        let encoded = crate::frames::wire_text_encode(ocr);
        payload.push_str("ocr: ");
        payload.push_str(&encoded);
        payload.push('\n');
    }
    payload
}

/// TOON body for `kind: screen` / `kind: screen.subagent` (no length prefix).
#[must_use]
pub fn encode_screen_request_toon(request: &ScreenRequest) -> String {
    let kind = if request.subagent.is_some() {
        "screen.subagent"
    } else {
        "screen"
    };
    let mut payload = format!("v: 1\nkind: {kind}\n");
    if request.ansi {
        payload.push_str("ansi: true\n");
    }
    if let Some(path) = &request.png {
        payload.push_str("png: ");
        payload.push_str(&path.display().to_string().replace(['\n', '\r'], " "));
        payload.push('\n');
    }
    if request.ocr {
        payload.push_str("ocr: true\n");
    }
    if let Some(id) = &request.subagent {
        payload.push_str("subagent: ");
        payload.push_str(&id.replace(['\n', '\r'], " "));
        payload.push('\n');
    }
    payload
}

/// Decode a `screen.ok` / `ok: screen` field map.
#[must_use]
pub fn screen_reply_from_toon_fields(fields: &BTreeMap<String, String>) -> Option<ScreenReply> {
    let kind = fields.get("kind").map(String::as_str);
    let ok = fields.get("ok").map(String::as_str);
    if kind != Some("screen.ok") && ok != Some(SCREEN_OK) {
        return None;
    }
    let enc = fields.get("enc").map(String::as_str) == Some("esc1");
    let decode = |raw: &str| {
        if enc {
            crate::frames::wire_text_decode(raw)
        } else {
            raw.to_owned()
        }
    };
    let width = fields
        .get("width")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let height = fields
        .get("height")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let rows_raw = fields.get("rows").cloned().unwrap_or_default();
    let rows_text = decode(&rows_raw);
    let rows = if rows_text.is_empty() {
        Vec::new()
    } else {
        rows_text.split('\n').map(str::to_owned).collect()
    };
    let ansi = fields.get("ansi").map(|value| decode(value));
    let png = fields
        .get("png")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let subagent = fields.get("subagent").map(|value| value.trim().to_owned());
    let ocr = fields.get("ocr").map(|value| decode(value));
    Some(ScreenReply {
        width,
        height,
        rows,
        ansi,
        png,
        subagent,
        ocr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn screen_reply_round_trips_through_toon_fields() {
        let reply = ScreenReply {
            width: 80,
            height: 24,
            rows: vec!["line 1".into(), "line 2".into()],
            ansi: None,
            png: Some(PathBuf::from("/tmp/screen.png")),
            subagent: Some("l2-a".into()),
            ocr: Some("OCR TEXT".into()),
        };
        let toon = encode_screen_ok_toon(&reply);
        let mut fields = BTreeMap::new();
        for line in toon.lines() {
            if let Some((k, v)) = line.split_once(':') {
                fields.insert(k.trim().to_owned(), v.trim().to_owned());
            }
        }
        let decoded = screen_reply_from_toon_fields(&fields).expect("decode");
        assert_eq!(decoded, reply);
    }

    #[test]
    fn refuse_repo_png_path_rejects_relative_and_inside_repo() {
        let repo = TempDir::new().expect("tempdir");
        let outside = TempDir::new().expect("outside");
        assert!(refuse_repo_png_path(Path::new("rel.png"), repo.path()).is_err());
        assert!(refuse_repo_png_path(&repo.path().join("shot.png"), repo.path()).is_err());
        assert!(refuse_repo_png_path(&outside.path().join("shot.png"), repo.path()).is_ok());
    }
}
