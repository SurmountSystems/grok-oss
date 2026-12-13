//! Elide superseded plan-write arguments, and optionally old reasoning.
//!
//! The signature is `&mut [ConversationItem]`, so this mutates in place and
//! cannot drop items. Latest session plan write args stay verbatim
//! (`plan.md` or `plan-<ulid>.md`). `elide_old_reasoning` is a helper for
//! occupancy tests; the `build_request` copy must not rewrite older Reasoning
//! (KV-cache prefix, including `encrypted_content`).

use std::sync::Arc;

#[cfg(test)]
use xai_grok_sampling_types::rs;
use xai_grok_sampling_types::{ConversationItem, ToolCall};

use crate::types::PruningConfig;

/// Latest k reasoning siblings kept verbatim. Plan C2: k=1.
#[cfg(test)]
const KEEP_LATEST_REASONING_ITEMS: usize = 1;

/// Live marker substituted into superseded plan-write arguments.
/// HTML-comment metadata, not a copyable plan body.
pub const SUPERSEDED_PLAN_WRITE_PLACEHOLDER: &str = "<!-- grok-elided:superseded-plan-write -->";
/// Old copyable literal. Models pasted this as plan.md. The helper still
/// matches it after the live marker changes.
const LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED: &str = "[superseded plan write omitted]";
#[cfg(test)]
const ELIDED_REASONING_PLACEHOLDER: &str = "[old reasoning omitted]";

/// True when `text` contains the live superseded-plan-write marker or the
/// old copyable literal `[superseded plan write omitted]`.
pub fn contains_superseded_plan_placeholder(text: &str) -> bool {
    text.contains(SUPERSEDED_PLAN_WRITE_PLACEHOLDER)
        || text.contains(LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED)
}

/// Session plan file: basename `plan.md`, or `plan-` plus a 26-character
/// Crockford ULID plus `.md`. Same names as `plan_file_path_for`.
pub fn is_session_plan_file(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name == "plan.md" || is_plan_ulid_md(name)
}

fn is_plan_ulid_md(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("plan-") else {
        return false;
    };
    let Some(ulid) = rest.strip_suffix(".md") else {
        return false;
    };
    is_crockford_ulid(ulid)
}

/// Canonical ULID: 26 Crockford chars, no I/L/O/U. Uppercase, matching mint.
fn is_crockford_ulid(s: &str) -> bool {
    s.len() == 26
        && s.as_bytes().iter().all(|b| {
            matches!(
                b,
                b'0'..=b'9'
                    | b'A'..=b'H'
                    | b'J'
                    | b'K'
                    | b'M'
                    | b'N'
                    | b'P'..=b'T'
                    | b'V'..=b'Z'
            )
        })
}

/// Elide older `write` / `search_replace` args whose `file_path` is a session
/// plan file (`plan.md` or `plan-<ulid>.md`). Never elide the latest such
/// call. Does not rewrite Reasoning siblings.
pub(crate) fn elide_plan_args(conversation: &mut [ConversationItem], _config: &PruningConfig) {
    let latest_plan_write = latest_plan_write_loc(conversation);
    elide_superseded_plan_writes(conversation, latest_plan_write);
}

/// Plan-write elide plus older `Reasoning` (keep latest k=1). Occupancy helpers
/// and isolated reasoning tests use this; `build_request` uses [`elide_plan_args`].
#[cfg(test)]
pub(crate) fn elide_plan_args_and_reasoning(
    conversation: &mut [ConversationItem],
    config: &PruningConfig,
) {
    elide_plan_args(conversation, config);
    elide_old_reasoning(conversation);
}

#[cfg(test)]
fn elide_old_reasoning(conversation: &mut [ConversationItem]) {
    let mut kept_reasoning = 0usize;
    for item in conversation.iter_mut().rev() {
        let ConversationItem::Reasoning(reasoning) = item else {
            continue;
        };
        if kept_reasoning < KEEP_LATEST_REASONING_ITEMS {
            kept_reasoning = kept_reasoning.saturating_add(1);
            continue;
        }
        elide_reasoning_item(reasoning);
    }
}

fn latest_plan_write_loc(conversation: &[ConversationItem]) -> Option<(usize, usize)> {
    let mut latest = None;
    for (item_idx, item) in conversation.iter().enumerate() {
        let ConversationItem::Assistant(assistant) = item else {
            continue;
        };
        for (call_idx, call) in assistant.tool_calls.iter().enumerate() {
            if is_plan_write_call(call) {
                latest = Some((item_idx, call_idx));
            }
        }
    }
    latest
}

fn elide_superseded_plan_writes(
    conversation: &mut [ConversationItem],
    latest: Option<(usize, usize)>,
) {
    for (item_idx, item) in conversation.iter_mut().enumerate() {
        let ConversationItem::Assistant(assistant) = item else {
            continue;
        };
        for (call_idx, call) in assistant.tool_calls.iter_mut().enumerate() {
            if !is_plan_write_call(call) {
                continue;
            }
            if latest == Some((item_idx, call_idx)) {
                continue;
            }
            let elided = elide_plan_write_arguments(call.arguments.as_ref());
            call.arguments = elided;
        }
    }
}

fn is_plan_write_call(call: &ToolCall) -> bool {
    if !matches!(call.name.as_str(), "write" | "search_replace") {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(call.arguments.as_ref()) else {
        return false;
    };
    value
        .get("file_path")
        .and_then(|path| path.as_str())
        .is_some_and(is_session_plan_file)
}

fn elide_plan_write_arguments(arguments: &str) -> Arc<str> {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return Arc::<str>::from(SUPERSEDED_PLAN_WRITE_PLACEHOLDER);
    };
    let Some(object) = value.as_object_mut() else {
        return Arc::<str>::from(SUPERSEDED_PLAN_WRITE_PLACEHOLDER);
    };
    if object.contains_key("content") {
        object.insert(
            "content".to_string(),
            serde_json::Value::String(SUPERSEDED_PLAN_WRITE_PLACEHOLDER.to_string()),
        );
    }
    object.remove("old_string");
    object.remove("new_string");
    Arc::<str>::from(value.to_string())
}

#[cfg(test)]
fn elide_reasoning_item(item: &mut rs::ReasoningItem) {
    item.summary = vec![rs::SummaryPart::SummaryText(rs::SummaryTextContent {
        text: ELIDED_REASONING_PLACEHOLDER.to_string(),
    })];
    item.content = None;
    item.encrypted_content = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use xai_grok_sampling_types::{ConversationItem, ToolCall, reasoning_item_text, rs};

    const OLD_PLAN_BODY: &str = "PLAN_BODY_SUPERSEDED_v1_UNIQUE";
    const MID_PLAN_OLD: &str = "PLAN_SEARCH_OLD_UNIQUE";
    const MID_PLAN_NEW: &str = "PLAN_SEARCH_NEW_UNIQUE";
    const LATEST_PLAN_BODY: &str = "PLAN_BODY_LATEST_v2_UNIQUE";
    const OTHER_FILE_BODY: &str = "OTHER_FILE_BODY_UNIQUE";
    const SESSION_PLAN: &str = "/home/hunter/.grok/sessions/example/plan.md";
    const OTHER_FILE: &str = "/tmp/other.rs";
    const REASONING_OLD_A: &str = "REASONING_OLD_A_UNIQUE";
    const REASONING_OLD_B: &str = "REASONING_OLD_B_UNIQUE";
    const REASONING_LATEST: &str = "REASONING_LATEST_UNIQUE";
    const ENC_OLD_A: &str = "ENC_OLD_A_UNIQUE";
    const ENC_OLD_B: &str = "ENC_OLD_B_UNIQUE";
    const ENC_LATEST: &str = "ENC_LATEST_UNIQUE";

    fn write_call(id: &str, file_path: &str, content: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "write".to_string(),
            arguments: serde_json::json!({
                "file_path": file_path,
                "content": content,
            })
            .to_string()
            .into(),
        }
    }

    fn search_replace_call(
        id: &str,
        file_path: &str,
        old_string: &str,
        new_string: &str,
    ) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "search_replace".to_string(),
            arguments: serde_json::json!({
                "file_path": file_path,
                "old_string": old_string,
                "new_string": new_string,
            })
            .to_string()
            .into(),
        }
    }

    fn reasoning(id: &str, text: &str, encrypted: Option<&str>) -> ConversationItem {
        ConversationItem::Reasoning(rs::ReasoningItem {
            id: Some(id.to_string()),
            summary: vec![rs::SummaryPart::SummaryText(rs::SummaryTextContent {
                text: text.to_string(),
            })],
            content: None,
            encrypted_content: encrypted.map(str::to_owned),
            status: None,
        })
    }

    fn args_for(conversation: &[ConversationItem], call_id: &str) -> String {
        for item in conversation {
            let ConversationItem::Assistant(assistant) = item else {
                continue;
            };
            for call in &assistant.tool_calls {
                if call.id.as_ref() == call_id {
                    return call.arguments.to_string();
                }
            }
        }
        panic!("missing tool call {call_id}")
    }

    /// Issue 287: superseded `search_replace` JSON omits `old_string` and
    /// `new_string`, keeps `file_path`, and must not carry the live marker.
    fn assert_elided_search_replace_omits_old_and_new(args: &str) {
        let value: serde_json::Value =
            serde_json::from_str(args).expect("elided search_replace args stay JSON");
        let object = value
            .as_object()
            .expect("elided search_replace args stay a JSON object");
        assert!(
            object.contains_key("file_path"),
            "elided search_replace must keep file_path, got {args}"
        );
        for key in ["old_string", "new_string"] {
            assert!(
                !object.contains_key(key),
                "elided search_replace must omit {key} from JSON, got {args}"
            );
        }
        assert!(
            !args.contains(SUPERSEDED_PLAN_WRITE_PLACEHOLDER),
            "elided search_replace must not leave SUPERSEDED_PLAN_WRITE_PLACEHOLDER in old_string or new_string, got {args}"
        );
    }

    fn reasoning_parts(conversation: &[ConversationItem], id: &str) -> (String, Option<String>) {
        for item in conversation {
            let ConversationItem::Reasoning(r) = item else {
                continue;
            };
            if r.id.as_deref() == Some(id) {
                return (reasoning_item_text(r), r.encrypted_content.clone());
            }
        }
        panic!("missing reasoning item {id}")
    }

    /// Older `write` / `search_replace` args targeting `plan.md` lose the
    /// superseded body. A write of a different file is not a plan write.
    #[test]
    fn prune_elides_superseded_plan_write_args() {
        let mut conversation = vec![
            ConversationItem::user("revise the plan"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "w1",
                SESSION_PLAN,
                OLD_PLAN_BODY,
            )]),
            ConversationItem::tool_result("w1", "wrote plan.md"),
            ConversationItem::assistant_tool_calls(vec![search_replace_call(
                "sr1",
                SESSION_PLAN,
                MID_PLAN_OLD,
                MID_PLAN_NEW,
            )]),
            ConversationItem::tool_result("sr1", "patched plan.md"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "other",
                OTHER_FILE,
                OTHER_FILE_BODY,
            )]),
            ConversationItem::tool_result("other", "wrote other.rs"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "w2",
                SESSION_PLAN,
                LATEST_PLAN_BODY,
            )]),
            ConversationItem::tool_result("w2", "wrote plan.md latest"),
        ];
        elide_plan_args_and_reasoning(&mut conversation, &PruningConfig::default());

        let older_write = args_for(&conversation, "w1");
        assert!(
            !older_write.contains(OLD_PLAN_BODY),
            "superseded write args must drop the old plan body, got {older_write}"
        );
        assert!(
            older_write.contains("plan.md"),
            "elided write must still name plan.md, got {older_write}"
        );

        let older_replace = args_for(&conversation, "sr1");
        assert!(
            !older_replace.contains(MID_PLAN_OLD),
            "superseded search_replace old_string must be elided, got {older_replace}"
        );
        assert!(
            !older_replace.contains(MID_PLAN_NEW),
            "superseded search_replace new_string must be elided, got {older_replace}"
        );
        assert_elided_search_replace_omits_old_and_new(&older_replace);

        let other = args_for(&conversation, "other");
        assert!(
            other.contains(OTHER_FILE_BODY),
            "non-plan write args must stay, got {other}"
        );
    }

    /// The newest plan.md write (or the only one) keeps full arguments.
    #[test]
    fn prune_never_elides_latest_plan_write() {
        let mut only_latest = vec![
            ConversationItem::user("write the plan"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "only",
                SESSION_PLAN,
                LATEST_PLAN_BODY,
            )]),
            ConversationItem::tool_result("only", "wrote plan.md"),
        ];
        elide_plan_args_and_reasoning(&mut only_latest, &PruningConfig::default());
        let only_args = args_for(&only_latest, "only");
        assert!(
            only_args.contains(LATEST_PLAN_BODY),
            "the only plan write is the latest and must keep its body, got {only_args}"
        );

        let mut with_older = vec![
            ConversationItem::assistant_tool_calls(vec![write_call(
                "old",
                SESSION_PLAN,
                OLD_PLAN_BODY,
            )]),
            ConversationItem::assistant_tool_calls(vec![search_replace_call(
                "latest_sr",
                SESSION_PLAN,
                MID_PLAN_OLD,
                LATEST_PLAN_BODY,
            )]),
        ];
        elide_plan_args_and_reasoning(&mut with_older, &PruningConfig::default());
        let latest = args_for(&with_older, "latest_sr");
        assert!(
            latest.contains(LATEST_PLAN_BODY),
            "latest plan search_replace must keep new_string, got {latest}"
        );
        assert!(
            latest.contains(MID_PLAN_OLD),
            "latest plan search_replace must keep old_string, got {latest}"
        );
        let old = args_for(&with_older, "old");
        assert!(
            !old.contains(OLD_PLAN_BODY),
            "older plan write next to a later plan edit must still be elided, got {old}"
        );
    }

    /// Old `ConversationItem::Reasoning` siblings are elided; latest k=1 is kept.
    #[test]
    fn prune_elides_old_reasoning_items_keeps_latest_k() {
        let mut conversation = vec![
            ConversationItem::user("plan"),
            reasoning("r1", REASONING_OLD_A, Some(ENC_OLD_A)),
            ConversationItem::assistant("step 1"),
            reasoning("r2", REASONING_OLD_B, Some(ENC_OLD_B)),
            ConversationItem::assistant("step 2"),
            reasoning("r3", REASONING_LATEST, Some(ENC_LATEST)),
            ConversationItem::assistant("step 3"),
        ];
        elide_plan_args_and_reasoning(&mut conversation, &PruningConfig::default());

        let (text_a, enc_a) = reasoning_parts(&conversation, "r1");
        assert!(
            !text_a.contains(REASONING_OLD_A),
            "old reasoning r1 text must be elided, got {text_a}"
        );
        assert!(
            enc_a.as_deref() != Some(ENC_OLD_A),
            "old reasoning r1 encrypted_content must be elided, got {enc_a:?}"
        );

        let (text_b, enc_b) = reasoning_parts(&conversation, "r2");
        assert!(
            !text_b.contains(REASONING_OLD_B),
            "old reasoning r2 text must be elided, got {text_b}"
        );
        assert!(
            enc_b.as_deref() != Some(ENC_OLD_B),
            "old reasoning r2 encrypted_content must be elided, got {enc_b:?}"
        );

        let (text_latest, enc_latest) = reasoning_parts(&conversation, "r3");
        assert!(
            text_latest.contains(REASONING_LATEST),
            "latest k=1 reasoning must keep summary text, got {text_latest}"
        );
        assert_eq!(
            enc_latest.as_deref(),
            Some(ENC_LATEST),
            "latest k=1 reasoning must keep encrypted_content"
        );
        assert_eq!(
            conversation.len(),
            7,
            "elide mutates in place and must not drop sibling slots"
        );
    }

    /// Live marker must be HTML-comment metadata, not the old copyable body.
    #[test]
    fn superseded_plan_write_placeholder_is_html_comment_metadata_not_copyable_plan_body() {
        assert_ne!(
            SUPERSEDED_PLAN_WRITE_PLACEHOLDER, LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED,
            "live marker must not be the old copyable `[superseded plan write omitted]` literal"
        );
        assert!(
            SUPERSEDED_PLAN_WRITE_PLACEHOLDER.starts_with("<!--")
                && SUPERSEDED_PLAN_WRITE_PLACEHOLDER.ends_with("-->"),
            "live marker must be HTML-comment metadata, got {SUPERSEDED_PLAN_WRITE_PLACEHOLDER:?}"
        );
        assert_eq!(
            SUPERSEDED_PLAN_WRITE_PLACEHOLDER, "<!-- grok-elided:superseded-plan-write -->",
            "live marker must be the tagged elide comment, not file-like plan copy"
        );
        assert!(contains_superseded_plan_placeholder(
            SUPERSEDED_PLAN_WRITE_PLACEHOLDER
        ));
        assert!(contains_superseded_plan_placeholder(
            LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED
        ));
        assert!(contains_superseded_plan_placeholder(
            "prefix [superseded plan write omitted] suffix"
        ));
        assert!(contains_superseded_plan_placeholder(
            "<!-- grok-elided:superseded-plan-write -->"
        ));
        assert!(!contains_superseded_plan_placeholder(
            "# real plan\n1. Do the work\n"
        ));
    }

    /// Basename `plan.md` or `plan-<26 Crockford chars>.md` only.
    #[test]
    fn is_session_plan_file_matches_plan_md_and_plan_ulid_md() {
        const ULID: &str = "01M4EQ09QMP7BG3MK6TNEKNT9P";
        assert_eq!(ULID.len(), 26);
        assert!(is_session_plan_file("plan.md"));
        assert!(is_session_plan_file("/tmp/session/plan.md"));
        assert!(is_session_plan_file(r"C:\Users\x\.grok\sessions\s\plan.md"));
        assert!(
            is_session_plan_file(&format!("plan-{ULID}.md")),
            "plan-<ulid>.md is a session plan file"
        );
        assert!(
            is_session_plan_file(&format!("/tmp/session/plan-{ULID}.md")),
            "absolute plan-<ulid>.md is a session plan file"
        );
        assert!(
            is_session_plan_file(&format!(r"C:\tmp\plan-{ULID}.md")),
            "Windows plan-<ulid>.md is a session plan file"
        );
        assert!(
            !is_session_plan_file("plan-foo.md"),
            "is_session_plan_file must not match every plan-*.md"
        );
        assert!(!is_session_plan_file("plan-01M4EQ09QMP7BG3MK6TNEKNT9.md"));
        assert!(!is_session_plan_file("plan-01M4EQ09QMP7BG3MK6TNEKNT9PI.md"));
        assert!(
            !is_session_plan_file("plan-01M4EQ09QMP7BG3MK6TNEKNT9I.md"),
            "26 chars with I is not Crockford"
        );
        assert!(!is_session_plan_file("notes.md"));
        assert!(!is_session_plan_file("plan.md.bak"));
        assert!(!is_session_plan_file("notplan.md"));
        assert!(!is_session_plan_file(&format!("plan-{ULID}.txt")));
        assert!(!is_session_plan_file("PLAN.md"));
    }

    /// Elided args must not leave a pasteable plan body in content fields.
    #[test]
    fn prune_elided_plan_write_args_must_not_emit_copyable_superseded_plan_placeholder_literal() {
        let mut conversation = vec![
            ConversationItem::assistant_tool_calls(vec![write_call(
                "old",
                SESSION_PLAN,
                OLD_PLAN_BODY,
            )]),
            ConversationItem::assistant_tool_calls(vec![search_replace_call(
                "old_sr",
                SESSION_PLAN,
                MID_PLAN_OLD,
                MID_PLAN_NEW,
            )]),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "latest",
                SESSION_PLAN,
                LATEST_PLAN_BODY,
            )]),
        ];
        elide_plan_args_and_reasoning(&mut conversation, &PruningConfig::default());

        let older_write = args_for(&conversation, "old");
        assert!(
            !older_write.contains(OLD_PLAN_BODY),
            "superseded write must drop the old plan body, got {older_write}"
        );
        assert!(
            !older_write.contains(LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED),
            "elided write must not emit the old copyable `[superseded plan write omitted]` literal, got {older_write}"
        );
        let write_json: serde_json::Value =
            serde_json::from_str(&older_write).expect("elided write args stay JSON");
        let content = write_json
            .get("content")
            .and_then(|v| v.as_str())
            .expect("elided write keeps a content field");
        assert_eq!(
            content, SUPERSEDED_PLAN_WRITE_PLACEHOLDER,
            "elided write content must be the live metadata marker"
        );
        assert!(
            content.starts_with("<!--") && content.ends_with("-->"),
            "elided write content must be HTML-comment metadata, got {content:?}"
        );

        let older_replace = args_for(&conversation, "old_sr");
        assert!(
            !older_replace.contains(LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED),
            "elided search_replace must not emit the old copyable literal, got {older_replace}"
        );
        assert_elided_search_replace_omits_old_and_new(&older_replace);

        let latest = args_for(&conversation, "latest");
        assert!(
            latest.contains(LATEST_PLAN_BODY),
            "latest plan write must stay intact, got {latest}"
        );
    }

    /// `plan-<ulid>.md` uses the same elide as `plan.md`. Latest write stays.
    #[test]
    fn prune_elides_superseded_plan_ulid_write_args_and_keeps_latest_intact() {
        const ULID: &str = "01M4EQ09QMP7BG3MK6TNEKNT9P";
        let session_plan_ulid = format!("/tmp/session/plan-{ULID}.md");
        assert!(
            is_session_plan_file(&session_plan_ulid),
            "fixture must be a session plan file"
        );
        let mut conversation = vec![
            ConversationItem::user("revise the plan"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "w1",
                &session_plan_ulid,
                OLD_PLAN_BODY,
            )]),
            ConversationItem::tool_result("w1", "wrote plan-ulid.md"),
            ConversationItem::assistant_tool_calls(vec![search_replace_call(
                "sr1",
                &session_plan_ulid,
                MID_PLAN_OLD,
                MID_PLAN_NEW,
            )]),
            ConversationItem::tool_result("sr1", "patched plan-ulid.md"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "other",
                OTHER_FILE,
                OTHER_FILE_BODY,
            )]),
            ConversationItem::tool_result("other", "wrote other.rs"),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "w2",
                &session_plan_ulid,
                LATEST_PLAN_BODY,
            )]),
            ConversationItem::tool_result("w2", "wrote plan-ulid.md latest"),
        ];
        elide_plan_args_and_reasoning(&mut conversation, &PruningConfig::default());

        let older_write = args_for(&conversation, "w1");
        assert!(
            !older_write.contains(OLD_PLAN_BODY),
            "superseded plan-<ulid>.md write args must drop the old plan body, got {older_write}"
        );
        assert!(
            !older_write.contains(LEGACY_SUPERSEDED_PLAN_WRITE_OMITTED),
            "elided plan-<ulid>.md write must not emit the old copyable literal, got {older_write}"
        );
        assert!(
            older_write.contains(&format!("plan-{ULID}.md")),
            "elided write must still name plan-<ulid>.md, got {older_write}"
        );

        let older_replace = args_for(&conversation, "sr1");
        assert!(
            !older_replace.contains(MID_PLAN_OLD),
            "superseded plan-<ulid>.md search_replace old_string must be elided, got {older_replace}"
        );
        assert!(
            !older_replace.contains(MID_PLAN_NEW),
            "superseded plan-<ulid>.md search_replace new_string must be elided, got {older_replace}"
        );
        assert_elided_search_replace_omits_old_and_new(&older_replace);

        let other = args_for(&conversation, "other");
        assert!(
            other.contains(OTHER_FILE_BODY),
            "non-plan write args must stay, got {other}"
        );

        let latest = args_for(&conversation, "w2");
        assert!(
            latest.contains(LATEST_PLAN_BODY),
            "latest plan-<ulid>.md write must stay intact, got {latest}"
        );
    }

    /// Product `elide_plan_args` (not the test-only reasoning combo): superseded
    /// `search_replace` omits `old_string` and `new_string` so the live marker
    /// cannot sit in those fields for the model to copy.
    #[test]
    fn elide_plan_args_search_replace_does_not_leave_placeholder_in_old_or_new_string() {
        let mut conversation = vec![
            ConversationItem::assistant_tool_calls(vec![search_replace_call(
                "old_sr",
                SESSION_PLAN,
                MID_PLAN_OLD,
                MID_PLAN_NEW,
            )]),
            ConversationItem::assistant_tool_calls(vec![write_call(
                "latest",
                SESSION_PLAN,
                LATEST_PLAN_BODY,
            )]),
        ];
        elide_plan_args(&mut conversation, &PruningConfig::default());

        let older_replace = args_for(&conversation, "old_sr");
        assert_elided_search_replace_omits_old_and_new(&older_replace);
        let replace_json: serde_json::Value =
            serde_json::from_str(&older_replace).expect("elided search_replace args stay JSON");
        assert_eq!(
            replace_json.get("file_path").and_then(|v| v.as_str()),
            Some(SESSION_PLAN),
            "elided search_replace file_path must stay the session plan path, got {older_replace}"
        );

        let latest = args_for(&conversation, "latest");
        assert!(
            latest.contains(LATEST_PLAN_BODY),
            "latest plan write must stay intact, got {latest}"
        );
        assert!(
            !latest.contains(SUPERSEDED_PLAN_WRITE_PLACEHOLDER),
            "latest plan write must not be the live marker, got {latest}"
        );
    }
}
