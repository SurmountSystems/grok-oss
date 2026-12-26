//! Read-only session-bus `screen` request: viewport size, rows, optional ANSI, optional PNG.
//!
//! `screen` does not need `[bus] allow_act`. It must not drain acts and must not grab
//! Wayland/X11. PNG output is an absolute path outside the git working tree.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::session_bus::config::load_bus_config;

/// PNG magic header (`\x89PNG\r\n\x1a\n`). Same bytes as
/// `xai_grok_pager_render::tui_screenshot::PNG_MAGIC` (tui_screenshot.rs:30).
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
    /// Empty `Some("")` is preserved so the dispatcher can return `invalid_subagent`.
    pub subagent: Option<String>,
}

impl ScreenRequest {
    /// Parse optional `ansi:` / `png:` / `subagent:` from a complete screen field map.
    #[must_use]
    pub fn from_toon_fields(fields: &BTreeMap<String, String>) -> Self {
        let ansi = matches!(
            fields.get("ansi").map(|value| value.trim()),
            Some("true") | Some("1") | Some("yes")
        );
        let png = fields
            .get("png")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let subagent = fields.get("subagent").map(|value| value.trim().to_owned());
        Self {
            ansi,
            png,
            subagent,
        }
    }
}

/// Painted TUI viewport supplied by the live session (not an OS screenshot).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenViewport {
    pub width: u16,
    pub height: u16,
    pub rows: Vec<String>,
    pub ansi: Option<String>,
    /// PNG bytes from `encode_ratatui_buffer_as_png` of the published Buffer.
    /// Filled on the TUI/pager side. Socket `--png` writes these bytes.
    pub png_bytes: Option<Vec<u8>>,
}

/// Session-bus `kind: screen.ok` / TOON `ok: screen` reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenReply {
    pub width: u16,
    pub height: u16,
    pub rows: Vec<String>,
    pub ansi: Option<String>,
    pub png: Option<PathBuf>,
    /// Echo of the requested nested id. Ordinary L1 `kind: screen` replies leave this `None`.
    pub subagent: Option<String>,
}

/// Failures from a screen snapshot (PNG path or write). Never `not_armed`.
#[derive(Debug)]
pub enum ScreenError {
    PngPath { message: String },
    PngWrite(io::Error),
}

impl ScreenError {
    /// Wire `error:` code. Missing `[bus] allow_act` is not a screen error.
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

fn encode_rgb8_png(pixels: &[u8], w: u32, h: u32) -> Result<Vec<u8>, ScreenError> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    encoder
        .write_image(pixels, w, h, ExtendedColorType::Rgb8)
        .map_err(|err| ScreenError::PngWrite(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    Ok(out)
}

/// Prefer PNG bytes encoded from the published ratatui Buffer on the TUI side.
/// Never a solid gray `vec![10u8; len]` rectangle.
fn encode_viewport_png_bytes(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    if let Some(bytes) = viewport.png_bytes.as_ref() {
        if bytes.starts_with(PNG_MAGIC) && bytes.len() > PNG_MAGIC.len() {
            return Ok(bytes.clone());
        }
    }
    encode_viewport_rows_as_png(viewport)
}

/// Fallback when the TUI has not stored Buffer PNG bytes: paint row glyphs as ink.
fn encode_viewport_rows_as_png(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    const CELL_W: u32 = 8;
    const CELL_H: u32 = 16;
    let cols = u32::from(viewport.width.max(1));
    let rows_n = u32::from(viewport.height.max(1));
    let w = cols.saturating_mul(CELL_W);
    let h = rows_n.saturating_mul(CELL_H);
    let mut pixels = vec![10u8; (w as usize).saturating_mul(h as usize).saturating_mul(3)];
    for (row_i, line) in viewport.rows.iter().enumerate() {
        let row_i = row_i as u32;
        if row_i >= rows_n {
            break;
        }
        for (col_i, ch) in line.chars().enumerate() {
            let col_i = col_i as u32;
            if col_i >= cols {
                break;
            }
            if ch.is_whitespace() {
                continue;
            }
            let origin_x = col_i.saturating_mul(CELL_W).saturating_add(2);
            let origin_y = row_i.saturating_mul(CELL_H).saturating_add(4);
            for y in origin_y..origin_y.saturating_add(8) {
                for x in origin_x..origin_x.saturating_add(4) {
                    let i = ((y.saturating_mul(w).saturating_add(x)).saturating_mul(3)) as usize;
                    if let Some(pixel) = pixels.get_mut(i..i.saturating_add(3)) {
                        pixel.copy_from_slice(&[220, 220, 220]);
                    }
                }
            }
        }
    }
    encode_rgb8_png(&pixels, w, h)
}

/// Encode the viewport as PNG bytes. Same PNG magic as tui_screenshot.rs:30.
pub fn encode_viewport_as_png(viewport: &ScreenViewport) -> Result<Vec<u8>, ScreenError> {
    encode_viewport_png_bytes(viewport)
}

/// Write a PNG of `viewport` to `path`. Path must already have passed [`refuse_repo_png_path`].
pub fn capture_viewport_to_png_file(
    viewport: &ScreenViewport,
    path: &Path,
) -> Result<PathBuf, ScreenError> {
    let bytes = encode_viewport_png_bytes(viewport)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ScreenError::PngWrite)?;
    }
    std::fs::write(path, &bytes).map_err(ScreenError::PngWrite)?;
    Ok(path.to_path_buf())
}

/// Read-only snapshot. Does not consult `[bus] allow_act`. Does not drain acts.
pub fn screen_snapshot(
    repo_root: &Path,
    request: &ScreenRequest,
    viewport: &ScreenViewport,
) -> Result<ScreenReply, ScreenError> {
    let mut reply = ScreenReply {
        width: viewport.width,
        height: viewport.height,
        rows: viewport.rows.clone(),
        ansi: None,
        png: None,
        subagent: request.subagent.clone(),
    };
    if request.ansi {
        reply.ansi = Some(
            viewport
                .ansi
                .clone()
                .unwrap_or_else(|| viewport.rows.join("\n")),
        );
    }
    if let Some(png) = request.png.as_ref() {
        let path = refuse_repo_png_path(png, repo_root)?;
        capture_viewport_to_png_file(viewport, &path)?;
        reply.png = Some(path);
    }
    Ok(reply)
}

/// `grok-oss bus screen`. Read method. Does not need `[bus] allow_act`.
pub fn screen_reply(
    grok_home: &Path,
    repo_root: &Path,
    request: &ScreenRequest,
    viewport: &ScreenViewport,
) -> Result<ScreenReply, ScreenError> {
    let cfg = load_bus_config(grok_home);
    let _allow_act = cfg.allow_act;
    let _readonly = cfg.readonly;
    screen_snapshot(repo_root, request, viewport)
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
    let encoded_rows = super::frames::wire_text_encode(&joined);
    if encoded_rows != joined {
        payload.push_str("enc: esc1\n");
    }
    payload.push_str("rows: ");
    payload.push_str(&encoded_rows);
    payload.push('\n');
    if let Some(ansi) = &reply.ansi {
        let encoded = super::frames::wire_text_encode(ansi);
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
            super::frames::wire_text_decode(raw)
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
    Some(ScreenReply {
        width,
        height,
        rows,
        ansi,
        png,
        subagent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toon_field<'a>(toon: &'a str, key: &str) -> Option<&'a str> {
        for line in toon.lines() {
            let line = line.trim();
            let Some((found, value)) = line.split_once(':') else {
                continue;
            };
            if found.trim() == key {
                return Some(value.trim());
            }
        }
        None
    }

    const CONTRACT: &str = "bus screen is a read method and does not need [bus] allow_act";

    fn unique_grok_home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-screen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir temp GROK_HOME");
        dir
    }

    fn write_act_disabled_config(grok_home: &Path) {
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nallow_act = false\nallow_approve = false\nreadonly = true\n",
        )
        .expect("write temp GROK_HOME config.toml");
    }

    fn sample_viewport() -> ScreenViewport {
        ScreenViewport {
            width: 8,
            height: 2,
            rows: vec!["screen".into(), String::new()],
            ansi: None,
            png_bytes: None,
        }
    }

    fn png_is_solid_rgb(bytes: &[u8], rgb: [u8; 3]) -> bool {
        let img = image::load_from_memory(bytes).expect("decode png");
        img.to_rgb8().pixels().all(|pixel| pixel.0 == rgb)
    }

    #[test]
    fn bus_screen_is_read_only_without_allow_act() {
        let grok_home = unique_grok_home();
        write_act_disabled_config(&grok_home);
        let cfg = load_bus_config(&grok_home);
        assert!(
            !cfg.allow_act && !cfg.allow_approve && cfg.readonly,
            "{CONTRACT}: fixture must leave act off"
        );
        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let reply = screen_reply(
            &grok_home,
            &repo_root,
            &ScreenRequest::default(),
            &sample_viewport(),
        )
        .expect("screen with allow_act = false");
        let toon = encode_screen_ok_toon(&reply);
        assert_eq!(
            toon_field(&toon, "ok"),
            Some(SCREEN_OK),
            "{CONTRACT}: allow_act = false still returns ok: screen"
        );
        assert_eq!(toon_field(&toon, "v"), Some("1"), "{CONTRACT}");
        assert_eq!(toon_field(&toon, "width"), Some("8"), "{CONTRACT}");
        assert_eq!(toon_field(&toon, "height"), Some("2"), "{CONTRACT}");
        let _ = std::fs::remove_dir_all(&grok_home);
    }

    #[test]
    fn bus_screen_png_magic_when_path_requested() {
        let repo_root = git_working_tree_root(Path::new(env!("CARGO_MANIFEST_DIR")));
        let path =
            std::env::temp_dir().join(format!("grok-oss-bus-screen-{}.png", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let request = ScreenRequest {
            ansi: false,
            png: Some(path.clone()),
            subagent: None,
        };
        let encoded = encode_viewport_as_png(&sample_viewport()).expect("encode png bytes");
        assert!(
            encoded.starts_with(PNG_MAGIC),
            "in-memory PNG must start with PNG_MAGIC from tui_screenshot.rs:30"
        );
        assert!(
            !png_is_solid_rgb(&encoded, [10, 10, 10]),
            "PNG must encode viewport cells, not a solid gray rectangle (vec![10u8; len])"
        );
        let reply = screen_snapshot(&repo_root, &request, &sample_viewport())
            .expect("write png outside repo");
        assert_eq!(reply.png.as_deref(), Some(path.as_path()));
        let bytes = std::fs::read(&path).expect("read written png");
        let _ = std::fs::remove_file(&path);
        assert!(
            bytes.starts_with(PNG_MAGIC),
            "PNG written to a path outside the git working tree must start with PNG_MAGIC from tui_screenshot.rs:30"
        );
        assert!(
            !png_is_solid_rgb(&bytes, [10, 10, 10]),
            "written PNG must encode viewport cells, not a solid gray rectangle (vec![10u8; len])"
        );
    }
}
