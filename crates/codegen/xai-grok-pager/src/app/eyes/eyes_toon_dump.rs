//! TOON dumps for `grok-oss eyes` look, score, and later OCR prints.
//!
//! Encoding goes through [`xai_grok_tools::util::toon`] (the `json_to_toon`
//! helper). A look does not call the model. SuperGrok is a paid product.

use serde_json::Value;

use super::SessionUiState;

const LOOK_LINE_CAP: usize = 10;

/// Encode JSON as TOON through `xai_grok_tools::util::toon`.
/// At most ten logical rows. Look, score, and later OCR prints use this.
pub fn json_to_toon_dump(json: &Value) -> String {
    let encoded = match xai_grok_tools::util::toon::encode(json) {
        Ok(toon) => toon,
        Err(_) => return String::new(),
    };
    cap_logical_rows(&encoded, LOOK_LINE_CAP)
}

fn cap_logical_rows(toon: &str, cap: usize) -> String {
    toon.lines()
        .filter(|line| !line.is_empty())
        .take(cap)
        .collect::<Vec<_>>()
        .join("\n")
}

fn encode_row(key: &str, value: Value) -> Option<String> {
    let mut map = serde_json::Map::new();
    map.insert(key.to_string(), value);
    let dump = json_to_toon_dump(&Value::Object(map));
    dump.lines()
        .next()
        .map(str::to_string)
        .filter(|line| !line.is_empty())
}

fn push_row(lines: &mut Vec<String>, key: &str, value: Value) {
    if lines.len() >= LOOK_LINE_CAP {
        return;
    }
    if let Some(line) = encode_row(key, value) {
        lines.push(line);
    }
}

/// Short TOON list: status, composer text and focus, each queued prompt, and the last few transcript lines.
/// At most ten logical rows. Not a cell grid. Not a JSON dump.
pub fn short_toon_look(session: &impl SessionUiState) -> String {
    let mut lines = Vec::new();
    push_row(
        &mut lines,
        "status",
        Value::String(super::one_line(&session.status_text())),
    );
    if session.is_pty_simulation() {
        push_row(&mut lines, "simulation", Value::Bool(true));
    }
    push_row(
        &mut lines,
        "composer",
        Value::String(super::one_line(&session.composer_text())),
    );
    push_row(
        &mut lines,
        "composer_focused",
        Value::Bool(session.composer_focused()),
    );
    push_row(
        &mut lines,
        "composer_caret",
        Value::Bool(session.composer_caret()),
    );
    for text in session.queued_prompts() {
        if lines.len() >= LOOK_LINE_CAP {
            break;
        }
        push_row(&mut lines, "queue", Value::String(super::one_line(&text)));
    }
    if lines.len() < LOOK_LINE_CAP {
        for text in session.transcript_lines() {
            if lines.len() >= LOOK_LINE_CAP {
                break;
            }
            let flat = super::one_line(&text);
            if flat.is_empty() {
                continue;
            }
            push_row(&mut lines, "transcript", Value::String(flat));
        }
    }
    if lines.len() < LOOK_LINE_CAP {
        if let Some(text) = session.plan_line() {
            let flat = super::one_line(&text);
            if !flat.is_empty() {
                push_row(&mut lines, "plan", Value::String(flat));
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct PackedLookSession;

    impl SessionUiState for PackedLookSession {
        fn status_text(&self) -> String {
            "Idle".to_string()
        }

        fn composer_text(&self) -> String {
            "hello".to_string()
        }

        fn composer_focused(&self) -> bool {
            true
        }

        fn queued_prompts(&self) -> Vec<String> {
            vec![
                "prompt-one".to_string(),
                "prompt-two".to_string(),
                "prompt-three".to_string(),
            ]
        }

        fn transcript_lines(&self) -> Vec<String> {
            (1..=20).map(|n| format!("filler line {n}")).collect()
        }

        fn plan_line(&self) -> Option<String> {
            Some("plan body that must not overflow the cap".to_string())
        }
    }

    /// Look stdout is TOON through `xai_grok_tools::util::toon` and still at most ten logical rows.
    /// A look does not call the model.
    #[test]
    fn look_stdout_is_toon_and_at_most_ten_logical_rows() {
        const CONTRACT: &str = "Look stdout is TOON through xai_grok_tools::util::toon (the json_to_toon helper) and still at most ten logical rows. A look does not call the model.";
        let look = short_toon_look(&PackedLookSession);
        let logical_rows = look.lines().filter(|line| !line.is_empty()).count();
        assert!(
            logical_rows <= 10,
            "{CONTRACT} got {logical_rows} logical rows: {look}"
        );
        let trimmed = look.trim_start();
        assert!(
            !trimmed.starts_with('{'),
            "{CONTRACT} look stdout was a JSON object dump: {look}"
        );
        assert!(
            !trimmed.starts_with('['),
            "{CONTRACT} look stdout was a JSON array dump: {look}"
        );
        assert!(
            look.contains("status:"),
            "{CONTRACT} missing status row: {look}"
        );
        assert!(
            look.contains("composer:"),
            "{CONTRACT} missing composer row: {look}"
        );
        for line in look.lines().filter(|line| !line.is_empty()) {
            assert!(
                line.contains(':'),
                "{CONTRACT} a look row is not TOON key: value: {line}"
            );
            assert!(
                !line.trim_start().starts_with('{'),
                "{CONTRACT} a look row is JSON: {line}"
            );
        }
        let queue_json = json!({"queue": "prompt-one"});
        let queue_toon = xai_grok_tools::util::toon::encode(&queue_json)
            .expect("json_to_toon helper encodes a queue row");
        assert_eq!(
            queue_toon.lines().count(),
            1,
            "a single-key TOON row is one logical row: {queue_toon}"
        );
        assert!(
            look.lines().any(|line| line == queue_toon),
            "{CONTRACT} queue row must be the json_to_toon helper output. look={look} expected={queue_toon}"
        );
        assert!(
            look.lines().count() <= 10,
            "{CONTRACT} physical lines also stay at most ten: {look}"
        );
    }

    #[test]
    fn json_to_toon_dump_matches_the_json_to_toon_helper_and_caps_at_ten_logical_rows() {
        const CONTRACT: &str = "Score and later OCR prints use TOON through xai_grok_tools::util::toon and stay at most ten logical rows.";
        let small = json!({"status": "Idle", "composer": "hello"});
        let dump = json_to_toon_dump(&small);
        let helper = xai_grok_tools::util::toon::encode(&small)
            .expect("json_to_toon helper encodes the dump");
        assert_eq!(dump, helper, "{CONTRACT}");
        assert!(
            !dump.trim_start().starts_with('{'),
            "{CONTRACT} dump was JSON: {dump}"
        );

        let mut many = serde_json::Map::new();
        for n in 1..=15 {
            many.insert(format!("row{n}"), Value::String(format!("value {n}")));
        }
        let capped = json_to_toon_dump(&Value::Object(many));
        let logical_rows = capped.lines().filter(|line| !line.is_empty()).count();
        assert!(
            logical_rows <= 10,
            "{CONTRACT} got {logical_rows} logical rows: {capped}"
        );
        assert!(
            !capped.trim_start().starts_with('{'),
            "{CONTRACT} dump was JSON: {capped}"
        );
    }
}
