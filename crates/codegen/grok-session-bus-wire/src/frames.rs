//! Session-bus socket frames: 4-byte big-endian length, then TOON. Validate before field read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Maximum TOON payload bytes (64 KiB).
pub const MAX_MESSAGE_BYTES: usize = 65536;

/// Outcome of one length-prefixed frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedFrame {
    Validated { v: u32, kind: String },
    SkippedUnknownKind { kind: String },
}

/// Frame parse failures named by the session-bus tests.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("session bus frame is not TOON")]
    NotToon,
    #[error("session bus frame TOON is malformed")]
    MalformedToon,
    #[error("session bus frame version is not 1 (v={v:?})")]
    VersionNotOne { v: Option<u32> },
    #[error("session bus frame length {length} exceeds 65536 bytes")]
    Oversize { length: u32 },
}

/// Known 0015 event kinds. Anything else is skipped, not a parse error.
fn is_known_kind(kind: &str) -> bool {
    matches!(
        kind,
        "session.start"
            | "turn.start"
            | "turn.end"
            | "approval.needed"
            | "approval.resolved"
            | "error"
            | "goal.changed"
            | "plan.changed"
            | "idle"
            | "exit"
            | "gap"
            | "throttled"
            | "ping"
            | "l2.spawned"
            | "l2.report_written"
            | "l2.compacted"
            | "l3.spawned"
            | "l3.finished"
            | "resume_from"
            | "follow_up"
            | "exit.without_report"
    )
}

/// Parse one length-prefixed bus frame. Rejects oversize before reading the payload.
pub fn parse_socket_frame(bytes: &[u8]) -> Result<ParsedFrame, FrameError> {
    let Some((prefix, rest)) = bytes.split_at_checked(4) else {
        return Err(FrameError::MalformedToon);
    };
    let Ok(len_arr) = <[u8; 4]>::try_from(prefix) else {
        return Err(FrameError::MalformedToon);
    };
    let length = u32::from_be_bytes(len_arr);
    if (length as usize) > MAX_MESSAGE_BYTES {
        return Err(FrameError::Oversize { length });
    }
    let Some(payload) = rest.get(..length as usize) else {
        return Err(FrameError::MalformedToon);
    };
    let text = std::str::from_utf8(payload).map_err(|_| FrameError::MalformedToon)?;
    parse_toon_payload(text)
}

fn parse_toon_payload(text: &str) -> Result<ParsedFrame, FrameError> {
    let trimmed = text.trim_start();
    if let Some(first) = trimmed.as_bytes().first() {
        if *first == b'{' || *first == b'[' {
            return Err(FrameError::NotToon);
        }
    }
    let fields = parse_flat_toon_object(text)?;
    let v = match fields.get("v") {
        None => return Err(FrameError::VersionNotOne { v: None }),
        Some(raw) => match raw.parse::<u32>() {
            Ok(1) => 1,
            Ok(other) => return Err(FrameError::VersionNotOne { v: Some(other) }),
            Err(_) => return Err(FrameError::VersionNotOne { v: None }),
        },
    };
    let Some(kind) = fields.get("kind").cloned() else {
        return Err(FrameError::MalformedToon);
    };
    if is_known_kind(&kind) {
        Ok(ParsedFrame::Validated { v, kind })
    } else {
        Ok(ParsedFrame::SkippedUnknownKind { kind })
    }
}

/// Flat `key: value` TOON object. A line starting with `[` is not a valid object field.
fn parse_flat_toon_object(text: &str) -> Result<BTreeMap<String, String>, FrameError> {
    let mut fields = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            return Err(FrameError::MalformedToon);
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(FrameError::MalformedToon);
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(FrameError::MalformedToon);
        }
        fields.insert(key.to_owned(), value.trim().to_owned());
    }
    if fields.is_empty() {
        return Err(FrameError::MalformedToon);
    }
    Ok(fields)
}

/// Parsed connect frame. `client` is the stable client id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectFrame {
    pub client: String,
    pub client_label: Option<String>,
    pub client_identity_file: Option<String>,
}

/// Length-prefixed TOON connect frame.
#[must_use]
pub fn encode_connect_frame(client: &str) -> Vec<u8> {
    encode_connect_identity(client, None, None)
}

/// Connect with optional status-indicator label and identity-file path.
#[must_use]
pub fn encode_connect_identity(
    client_id: &str,
    client_label: Option<&str>,
    identity_file: Option<&str>,
) -> Vec<u8> {
    let mut payload = format!("v: 1\nkind: connect\nclient: {client_id}\n");
    if let Some(label) = client_label
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        payload.push_str("client_label: ");
        payload.push_str(&toon_line_value(label));
        payload.push('\n');
    }
    if let Some(file) = identity_file
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        payload.push_str("client_identity_file: ");
        payload.push_str(&toon_line_value(file));
        payload.push('\n');
    }
    length_prefixed(payload.as_bytes())
}

fn optional_toon_field(fields: &BTreeMap<String, String>, key: &str) -> Option<String> {
    fields
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Full connect frame, or None if this is not a valid connect.
#[must_use]
pub fn connect_from_frame(bytes: &[u8]) -> Option<ConnectFrame> {
    let fields = complete_toon_fields(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("connect") {
        return None;
    }
    let client = fields.get("client")?.trim();
    if client.is_empty() {
        return None;
    }
    Some(ConnectFrame {
        client: client.to_owned(),
        client_label: optional_toon_field(&fields, "client_label"),
        client_identity_file: optional_toon_field(&fields, "client_identity_file"),
    })
}

/// Client id from a connect frame, or None if this is not a valid connect.
#[must_use]
pub fn connect_client_from_frame(bytes: &[u8]) -> Option<String> {
    connect_from_frame(bytes).map(|frame| frame.client)
}

/// Length-prefixed TOON look request.
#[must_use]
pub fn encode_look_frame() -> Vec<u8> {
    length_prefixed(b"v: 1\nkind: look\n")
}

/// Length-prefixed TOON screen request.
#[must_use]
pub fn encode_screen_frame() -> Vec<u8> {
    encode_screen_frame_request(false, None)
}

/// Screen request with optional ANSI dump and PNG destination.
#[must_use]
pub fn encode_screen_frame_request(ansi: bool, png: Option<&Path>) -> Vec<u8> {
    let mut payload = String::from("v: 1\nkind: screen\n");
    if ansi {
        payload.push_str("ansi: true\n");
    }
    if let Some(path) = png {
        payload.push_str("png: ");
        payload.push_str(&toon_line_value(&path.display().to_string()));
        payload.push('\n');
    }
    length_prefixed(payload.as_bytes())
}

/// Length-prefixed TOON `kind: screen.subagent` request. Exact kind, not `kind: screen`.
#[must_use]
pub fn encode_screen_subagent_frame_request(
    request: &crate::screen_wire::ScreenRequest,
) -> Vec<u8> {
    let mut payload = String::from("v: 1\nkind: screen.subagent\n");
    if request.ansi {
        payload.push_str("ansi: true\n");
    }
    if let Some(path) = &request.png {
        payload.push_str("png: ");
        payload.push_str(&toon_line_value(&path.display().to_string()));
        payload.push('\n');
    }
    if request.ocr {
        payload.push_str("ocr: true\n");
    }
    if let Some(id) = &request.subagent {
        payload.push_str("subagent: ");
        payload.push_str(&toon_line_value(id));
        payload.push('\n');
    }
    length_prefixed(payload.as_bytes())
}

/// True when `bytes` is a complete look request frame.
#[must_use]
pub fn is_look_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "look")
}

/// True when `bytes` is a complete screen request frame.
#[must_use]
pub fn is_screen_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "screen")
}

/// True when `bytes` is a complete `kind: screen.subagent` request. Exact match only.
#[must_use]
pub fn is_screen_subagent_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "screen.subagent")
}

/// Optional `png:` path from a complete `kind: screen` frame.
#[must_use]
pub fn screen_png_from_frame(bytes: &[u8]) -> Option<PathBuf> {
    let fields = complete_toon_fields(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("screen") {
        return None;
    }
    optional_toon_field(&fields, "png").map(PathBuf::from)
}

/// Length-prefixed TOON look success.
#[must_use]
pub fn encode_look_ok_frame() -> Vec<u8> {
    length_prefixed(b"v: 1\nkind: look.ok\n")
}

/// Length-prefixed TOON screen success.
#[must_use]
pub fn encode_screen_ok_frame() -> Vec<u8> {
    length_prefixed(b"v: 1\nkind: screen.ok\nok: screen\n")
}

/// Length-prefixed TOON `kind: expect` with numbered needles.
#[must_use]
pub fn encode_expect_frame(needles: &[String]) -> Vec<u8> {
    let mut payload = format!("v: 1\nkind: expect\nn: {}\n", needles.len());
    for (i, needle) in needles.iter().enumerate() {
        payload.push_str(&format!("{i}: {}\n", toon_line_value(needle)));
    }
    length_prefixed(payload.as_bytes())
}

/// True when `bytes` is a complete expect request frame.
#[must_use]
pub fn is_expect_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "expect")
}

/// Length-prefixed TOON expect success.
#[must_use]
pub fn encode_expect_ok_frame() -> Vec<u8> {
    length_prefixed(b"v: 1\nkind: expect.ok\n")
}

/// True when `bytes` is a complete expect.ok reply frame.
#[must_use]
pub fn is_expect_ok_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "expect.ok")
}

/// Needles from a complete length-prefixed `kind: expect` frame.
#[must_use]
pub fn expect_needles_from_frame(bytes: &[u8]) -> Option<Vec<String>> {
    let fields = complete_toon_fields(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("expect") {
        return None;
    }
    let n = fields.get("n")?.parse::<usize>().ok()?;
    let mut needles = Vec::with_capacity(n);
    for i in 0..n {
        needles.push(fields.get(&i.to_string())?.clone());
    }
    Some(needles)
}

/// True when `bytes` is a complete look.ok reply frame.
#[must_use]
pub fn is_look_ok_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "look.ok")
}

/// True when `bytes` is a complete screen.ok reply frame.
#[must_use]
pub fn is_screen_ok_frame(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "screen.ok")
}

fn is_act_method(kind: &str) -> bool {
    matches!(
        kind,
        "type"
            | "key"
            | "touch"
            | "scroll"
            | "interject"
            | "queue"
            | "quit"
            | "press"
            | "pause"
            | "soft-stop"
            | "soft_stop"
            | "queue-send-now"
            | "queue-cancel"
            | "queue-edit"
            | "queue-move"
            | "queue-clear"
            | "cancel"
    )
}

fn toon_line_value(raw: &str) -> String {
    raw.replace(['\n', '\r'], " ")
}

fn wire_text_needs_escape(raw: &str) -> bool {
    let Some(first) = raw.chars().next() else {
        return false;
    };
    if first.is_whitespace() || raw.chars().next_back().is_some_and(char::is_whitespace) {
        return true;
    }
    raw.chars().any(|c| c == '\\' || c.is_control())
}

fn escape_wire_char(c: char, at_edge: bool) -> String {
    match c {
        '\\' => "\\\\".to_owned(),
        '\n' => "\\n".to_owned(),
        '\r' => "\\r".to_owned(),
        '\t' => "\\t".to_owned(),
        ' ' if at_edge => "\\s".to_owned(),
        c if c.is_control() => format!("\\u{{{:x}}}", u32::from(c)),
        c if at_edge && c.is_whitespace() => format!("\\u{{{:x}}}", u32::from(c)),
        c => c.to_string(),
    }
}

/// Encode a TOON field value so it stays on one line (`enc: esc1`).
#[must_use]
pub fn wire_text_encode(raw: &str) -> String {
    if !wire_text_needs_escape(raw) {
        return raw.to_owned();
    }
    let count = raw.chars().count();
    let mut out = String::with_capacity(raw.len() + 8);
    for (i, c) in raw.chars().enumerate() {
        out.push_str(&escape_wire_char(c, i == 0 || i + 1 == count));
    }
    out
}

fn decode_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut String) {
    if chars.peek() != Some(&'{') {
        out.push('\\');
        out.push('u');
        return;
    }
    chars.next();
    let mut hex = String::new();
    loop {
        match chars.next() {
            Some('}') => break,
            Some(h) => hex.push(h),
            None => {
                out.push_str("\\u{");
                out.push_str(&hex);
                return;
            }
        }
    }
    if let Ok(cp) = u32::from_str_radix(&hex, 16)
        && let Some(ch) = char::from_u32(cp)
    {
        out.push(ch);
        return;
    }
    out.push_str("\\u{");
    out.push_str(&hex);
    out.push('}');
}

/// Inverse of [`wire_text_encode`]. Used when the frame carries `enc: esc1`.
#[must_use]
pub fn wire_text_decode(encoded: &str) -> String {
    let mut out = String::with_capacity(encoded.len());
    let mut chars = encoded.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('s') => out.push(' '),
            Some('u') => decode_unicode_escape(&mut chars, &mut out),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// One typed act from a second-process `grok-oss bus type` (or key/touch/scroll).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActFrame {
    pub method: String,
    pub client: String,
    pub origin_id: String,
    pub text: String,
    /// Status-indicator display name. None when the wire omitted `client_label:`.
    pub client_label: Option<String>,
}

/// Length-prefixed TOON typed act. Same framing as connect and look.
#[must_use]
pub fn encode_act_frame(method: &str, client: &str, origin_id: &str, text: &str) -> Vec<u8> {
    encode_act_frame_labeled(method, client, origin_id, text, None)
}

/// Typed act with optional status-indicator `client_label:`.
#[must_use]
pub fn encode_act_frame_labeled(
    method: &str,
    client: &str,
    origin_id: &str,
    text: &str,
    client_label: Option<&str>,
) -> Vec<u8> {
    let method = toon_line_value(method);
    let client = toon_line_value(client);
    let origin_id = toon_line_value(origin_id);
    let label_line = client_label
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|label| format!("client_label: {}\n", toon_line_value(label)))
        .unwrap_or_default();
    let payload = if wire_text_needs_escape(text) {
        format!(
            "v: 1\nkind: {method}\nclient: {client}\n{label_line}origin_id: {origin_id}\nenc: esc1\ntext: {}\n",
            wire_text_encode(text)
        )
    } else {
        format!(
            "v: 1\nkind: {method}\nclient: {client}\n{label_line}origin_id: {origin_id}\ntext: {text}\n"
        )
    };
    length_prefixed(payload.as_bytes())
}

/// Parse a complete typed-act request frame.
#[must_use]
pub fn act_from_frame(bytes: &[u8]) -> Option<ActFrame> {
    let fields = complete_toon_fields(bytes)?;
    let method = fields.get("kind")?.trim();
    if !is_act_method(method) {
        return None;
    }
    let client = fields.get("client")?.trim();
    if client.is_empty() {
        return None;
    }
    let origin_id = fields.get("origin_id")?.trim();
    if origin_id.is_empty() {
        return None;
    }
    let raw = fields.get("text").map(String::as_str).unwrap_or("");
    let text = if fields.get("enc").map(String::as_str) == Some("esc1") {
        wire_text_decode(raw)
    } else {
        raw.to_owned()
    };
    Some(ActFrame {
        method: method.to_owned(),
        client: client.to_owned(),
        origin_id: origin_id.to_owned(),
        text,
        client_label: optional_toon_field(&fields, "client_label"),
    })
}

/// Length-prefixed TOON typed-act success.
#[must_use]
pub fn encode_act_ok_frame(method: &str) -> Vec<u8> {
    let method = toon_line_value(method);
    length_prefixed(format!("v: 1\nkind: {method}.ok\n").as_bytes())
}

/// Typed-act success with `effect:` and `complete:`.
#[must_use]
pub fn encode_act_ok_frame_with_status(method: &str, effect: &str, complete: bool) -> Vec<u8> {
    let method = toon_line_value(method);
    let effect = toon_line_value(effect);
    let complete = if complete { "true" } else { "false" };
    length_prefixed(
        format!("v: 1\nkind: {method}.ok\neffect: {effect}\ncomplete: {complete}\n").as_bytes(),
    )
}

/// True when `bytes` is a complete `{method}.ok` reply frame.
#[must_use]
pub fn is_act_ok_frame(bytes: &[u8], method: &str) -> bool {
    frame_kind_is(bytes, &format!("{method}.ok"))
}

/// Length-prefixed TOON typed-act refusal (`error: not_armed` and siblings).
#[must_use]
pub fn encode_act_error_frame(code: &str) -> Vec<u8> {
    let code = toon_line_value(code);
    length_prefixed(format!("v: 1\nkind: error\nerror: {code}\n").as_bytes())
}

/// Parse `error: <code>` from a complete typed-act error reply.
#[must_use]
pub fn act_error_code_from_frame(bytes: &[u8]) -> Option<String> {
    let fields = complete_toon_fields(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("error") {
        return None;
    }
    let code = fields.get("error")?.trim();
    if code.is_empty() {
        return None;
    }
    Some(code.to_owned())
}

/// Length-prefixed TOON transcript request. `since` is omitted when absent or empty.
#[must_use]
pub fn encode_transcript_frame(since: Option<&str>) -> Vec<u8> {
    let mut payload = String::from("v: 1\nkind: transcript\n");
    if let Some(since) = since.filter(|value| !value.is_empty()) {
        if wire_text_needs_escape(since) {
            payload.push_str("enc: esc1\n");
            payload.push_str("since: ");
            payload.push_str(&wire_text_encode(since));
            payload.push('\n');
        } else {
            payload.push_str("since: ");
            payload.push_str(since);
            payload.push('\n');
        }
    }
    length_prefixed(payload.as_bytes())
}

/// `since` from a complete transcript request. None when the field is absent or empty.
#[must_use]
pub fn transcript_since_from_frame(bytes: &[u8]) -> Option<String> {
    let fields = complete_toon_fields(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("transcript") {
        return None;
    }
    let raw = fields.get("since")?;
    if raw.is_empty() {
        return None;
    }
    let since = if fields.get("enc").map(String::as_str) == Some("esc1") {
        wire_text_decode(raw)
    } else {
        raw.clone()
    };
    if since.is_empty() { None } else { Some(since) }
}

fn complete_toon_fields(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    if bytes.len() < 4 {
        return None;
    }
    let length = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?);
    if length as usize > MAX_MESSAGE_BYTES {
        return None;
    }
    let payload = bytes.get(4..4 + length as usize)?;
    let text = std::str::from_utf8(payload).ok()?;
    let fields = parse_flat_toon_object(text).ok()?;
    let v = fields.get("v")?.parse::<u32>().ok()?;
    if v != 1 {
        return None;
    }
    Some(fields)
}

fn length_prefixed(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn frame_kind_is(bytes: &[u8], expected: &str) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    let Some(length) = bytes
        .get(..4)
        .and_then(|prefix| prefix.try_into().ok())
        .map(u32::from_be_bytes)
    else {
        return false;
    };
    if length as usize > MAX_MESSAGE_BYTES {
        return false;
    }
    let Some(payload) = bytes.get(4..4 + length as usize) else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(payload) else {
        return false;
    };
    let Ok(fields) = parse_flat_toon_object(text) else {
        return false;
    };
    let Some(v) = fields.get("v").and_then(|s| s.parse::<u32>().ok()) else {
        return false;
    };
    v == 1 && fields.get("kind").map(String::as_str) == Some(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_wire::ScreenRequest;

    #[test]
    fn connect_look_expect_and_act_round_trip() {
        let conn = encode_connect_frame("e2e");
        assert_eq!(connect_client_from_frame(&conn).as_deref(), Some("e2e"));

        let look = encode_look_frame();
        assert!(is_look_frame(&look));
        assert!(!is_look_ok_frame(&look));

        let needles = vec!["MARKER".to_owned(), "second".to_owned()];
        let expect = encode_expect_frame(&needles);
        assert!(is_expect_frame(&expect));
        assert_eq!(expect_needles_from_frame(&expect), Some(needles));

        let act = encode_act_frame("type", "e2e", "orig-1", "line1\nline2");
        let parsed = act_from_frame(&act).expect("act");
        assert_eq!(parsed.method, "type");
        assert_eq!(parsed.text, "line1\nline2");

        let ok = encode_act_ok_frame_with_status("quit", "tab_closed", true);
        assert!(is_act_ok_frame(&ok, "quit"));

        let err = encode_act_error_frame("not_armed");
        assert_eq!(
            act_error_code_from_frame(&err).as_deref(),
            Some("not_armed")
        );
    }

    #[test]
    fn screen_subagent_request_is_exact_kind() {
        let req = ScreenRequest {
            ansi: true,
            png: Some(PathBuf::from("/tmp/out.png")),
            subagent: Some("l3-child".into()),
            ocr: true,
        };
        let bytes = encode_screen_subagent_frame_request(&req);
        assert!(is_screen_subagent_frame(&bytes));
        assert!(!is_screen_frame(&bytes));
    }

    #[test]
    fn json_and_oversize_frames_are_rejected() {
        let json = br#"{"v":1,"kind":"idle"}"#;
        let mut frame = (json.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(json);
        assert!(matches!(
            parse_socket_frame(&frame),
            Err(FrameError::NotToon)
        ));

        let oversize = ((MAX_MESSAGE_BYTES as u32) + 1).to_be_bytes();
        assert!(matches!(
            parse_socket_frame(&oversize),
            Err(FrameError::Oversize { .. })
        ));
    }
}
