//! Model-facing lossy compaction payload: plain System/User/Assistant text.
//!
//! `prepare_conversation_for_summarization` keeps ToolResult so unsaved
//! findings survive. Lossy HTTP (family-switch, overflow ladder) cannot send
//! `function_call_output` to a new model family. This flatten copies those
//! bodies into user text without mutating the conversation payload.

use xai_grok_sampling_types::{ContentPart, ConversationItem};

/// Flatten items to System / User / Assistant with string content.
/// ToolResult bodies become user text so findings still reach the summarizer.
pub(crate) fn flatten_lossy_view(items: Vec<ConversationItem>) -> Vec<ConversationItem> {
    items.into_iter().filter_map(flatten_lossy_item).collect()
}

fn flatten_lossy_item(item: ConversationItem) -> Option<ConversationItem> {
    match item {
        ConversationItem::System(s) => Some(ConversationItem::System(s)),
        ConversationItem::User(mut u) => {
            let text = join_user_text(&u.content);
            u.content = vec![ContentPart::Text {
                text: std::sync::Arc::<str>::from(text),
            }];
            Some(ConversationItem::User(u))
        }
        ConversationItem::Assistant(mut a) => {
            if !a.tool_calls.is_empty() {
                let names: Vec<String> = a.tool_calls.iter().map(|tc| tc.name.clone()).collect();
                let tool_info = format!("\n[Called tools: {}]", names.join(", "));
                a.content = if a.content.is_empty() {
                    std::sync::Arc::<str>::from(tool_info)
                } else {
                    let mut s = String::with_capacity(a.content.len() + tool_info.len());
                    s.push_str(&a.content);
                    s.push_str(&tool_info);
                    std::sync::Arc::<str>::from(s)
                };
                a.tool_calls.clear();
            }
            Some(ConversationItem::Assistant(a))
        }
        ConversationItem::ToolResult(t) => Some(ConversationItem::user(format!(
            "[Tool result]\n{}",
            t.content
        ))),
        ConversationItem::BackendToolCall(_) | ConversationItem::Reasoning(_) => None,
    }
}

fn join_user_text(parts: &[ContentPart]) -> String {
    parts
        .iter()
        .map(|p| match p {
            ContentPart::Text { text } => text.as_ref(),
            ContentPart::Image { .. } => "[image]",
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use xai_chat_state::compaction_utils::prepare_conversation_for_summarization;
    use xai_grok_sampling_types::ToolCall;

    const FINDING: &str = "UNSAVED_FINDING_TOKEN";

    fn fixture() -> Vec<ConversationItem> {
        vec![
            ConversationItem::system("sys"),
            ConversationItem::user("hello"),
            ConversationItem::assistant_tool_calls(vec![ToolCall {
                id: std::sync::Arc::<str>::from("call_1"),
                name: "run_terminal_command".to_string(),
                arguments: std::sync::Arc::<str>::from(r#"{"command":"ls"}"#),
            }]),
            ConversationItem::tool_result("call_1", FINDING),
            ConversationItem::assistant("done"),
        ]
    }

    #[test]
    fn flatten_lossy_view_turns_tool_result_into_user_text() {
        let prepared = prepare_conversation_for_summarization(fixture());
        assert!(
            prepared
                .iter()
                .any(|m| matches!(m, ConversationItem::ToolResult(_))),
            "conversation payload must keep ToolResult"
        );
        let lossy = flatten_lossy_view(prepared);
        assert!(
            lossy.iter().all(|m| matches!(
                m,
                ConversationItem::System(_)
                    | ConversationItem::User(_)
                    | ConversationItem::Assistant(_)
            )),
            "lossy view must be plain System/User/Assistant"
        );
        assert!(
            !lossy
                .iter()
                .any(|m| matches!(m, ConversationItem::ToolResult(_))),
            "lossy view must not keep ToolResult items"
        );
        assert!(
            lossy.iter().any(|m| m.text_content().contains(FINDING)),
            "lossy view must carry the ToolResult body as text"
        );
        for item in &lossy {
            if let ConversationItem::Assistant(a) = item {
                assert!(
                    a.tool_calls.is_empty(),
                    "lossy assistant must not keep tool_calls"
                );
            }
            if let ConversationItem::User(u) = item {
                assert_eq!(
                    u.content.len(),
                    1,
                    "lossy user content must be a single text part"
                );
            }
        }
    }

    #[test]
    fn flatten_lossy_view_joins_user_parts_to_one_string() {
        let items = vec![ConversationItem::user_with_parts(vec![
            ContentPart::Text {
                text: std::sync::Arc::<str>::from("a"),
            },
            ContentPart::Text {
                text: std::sync::Arc::<str>::from("b"),
            },
        ])];
        let lossy = flatten_lossy_view(items);
        let ConversationItem::User(u) = at(&lossy, 0) else {
            panic!("expected user");
        };
        match u.content.as_slice() {
            [ContentPart::Text { text }] => assert_eq!(text.as_ref(), "a\nb"),
            other => panic!("expected one text part, got {other:?}"),
        }
    }

    fn at<T>(xs: &[T], i: usize) -> &T {
        let Some(x) = xs.get(i) else {
            panic!("expected index {i}, len {}", xs.len());
        };
        x
    }
}
