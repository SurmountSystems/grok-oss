//! Elide superseded plan-write arguments, and optionally old reasoning.
//!
//! The signature is `&mut [ConversationItem]`, so this mutates in place and
//! cannot drop items. Latest plan.md write args stay verbatim.
//! `elide_old_reasoning` is a helper for occupancy tests; the `build_request`
//! copy must not rewrite older Reasoning (KV-cache prefix, including
//! `encrypted_content`).

use std::sync::Arc;

#[cfg(test)]
use xai_grok_sampling_types::rs;
use xai_grok_sampling_types::{ConversationItem, ToolCall};

use crate::types::PruningConfig;

/// Latest k reasoning siblings kept verbatim. Plan C2: k=1.
#[cfg(test)]
const KEEP_LATEST_REASONING_ITEMS: usize = 1;

const SUPERSEDED_PLAN_WRITE_PLACEHOLDER: &str = "[superseded plan write omitted]";
#[cfg(test)]
const ELIDED_REASONING_PLACEHOLDER: &str = "[old reasoning omitted]";

/// Elide older `write` / `search_replace` args whose `file_path` is `plan.md`.
/// Never elide the latest such call. Does not rewrite Reasoning siblings.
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
        .is_some_and(path_is_plan_md)
}

fn path_is_plan_md(path: &str) -> bool {
    path.rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name == "plan.md")
}

fn elide_plan_write_arguments(arguments: &str) -> Arc<str> {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return Arc::<str>::from(SUPERSEDED_PLAN_WRITE_PLACEHOLDER);
    };
    let Some(object) = value.as_object_mut() else {
        return Arc::<str>::from(SUPERSEDED_PLAN_WRITE_PLACEHOLDER);
    };
    for key in ["content", "old_string", "new_string"] {
        if object.contains_key(key) {
            object.insert(
                key.to_string(),
                serde_json::Value::String(SUPERSEDED_PLAN_WRITE_PLACEHOLDER.to_string()),
            );
        }
    }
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
}
