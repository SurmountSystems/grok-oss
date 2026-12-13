//! Request-copy prune: age by newer assistant steps (assistant messages and
//! backend tool-call steps), keep latest N tool results verbatim, hard-clear
//! or soft-trim older results, and soft-trim or hard-clear large user messages
//! that are not the current prompt. The latest session plan write (`plan.md`
//! or `plan-<ulid>.md`) is never dropped or hard-cleared. Reasoning items are
//! not rewritten here.

use std::sync::Arc;

use xai_grok_sampling_types::{ContentPart, ConversationItem, ToolCall, UserItem};

use crate::types::PruningConfig;

/// Placeholder inserted when a tool result is hard-cleared.
/// Shared with retained-conversation prune in `mutations.rs`.
pub(crate) const HARD_CLEAR_PLACEHOLDER: &str = "[Tool result omitted — too old]";

/// Placeholder inserted when a large user message is hard-cleared.
const USER_HARD_CLEAR_PLACEHOLDER: &str = "[User message omitted — too old]";

/// Separator inserted between head and tail in soft-trimmed results.
const SOFT_TRIM_SEPARATOR: &str = "\n\n[…trimmed…]\n\n";

/// Check whether pruning should run based on context utilization.
///
/// Returns `true` when `total_tokens` exceeds 50% of `context_window`.
pub(crate) fn should_prune(total_tokens: u64, context_window: std::num::NonZeroU64) -> bool {
    total_tokens > context_window.get() / 2
}

/// Prune old, large tool results and large older user messages in place.
///
/// Age is the count of newer assistant steps (`Assistant` and `BackendToolCall`),
/// not `User` items, so a single user turn that spans many tool steps still ages.
/// `keep_last_n_turns` is the number of newest tool results left verbatim.
/// Reasoning items and the current user prompt (no newer assistant step) stay
/// verbatim. Large user messages that already have a newer assistant step are
/// soft-trimmed or hard-cleared the same way old tool results are.
pub(crate) fn prune_conversation(conversation: &mut [ConversationItem], config: &PruningConfig) {
    if !config.enabled {
        return;
    }

    let latest_plan_write_id =
        latest_session_plan_md_write_tool_call_id(conversation).map(Arc::<str>::from);

    let mut assistant_step_age: usize = 0;
    let mut tool_results_from_end: usize = 0;

    for item in conversation.iter_mut().rev() {
        if is_assistant_step(item) {
            assistant_step_age += 1;
            continue;
        }

        if let ConversationItem::User(user) = item {
            prune_large_older_user_message(user, assistant_step_age, config);
            continue;
        }

        let ConversationItem::ToolResult(tool_result) = item else {
            continue;
        };

        tool_results_from_end += 1;

        // Keep the latest N tool results verbatim.
        if tool_results_from_end <= config.keep_last_n_turns {
            continue;
        }

        // Latest session plan write stays, even outside keep-N.
        if latest_plan_write_id
            .as_deref()
            .is_some_and(|id| id == tool_result.tool_call_id)
        {
            continue;
        }

        // Hard clear: assistant-step age reached the threshold inside this turn.
        if assistant_step_age >= config.hard_clear_age_turns {
            if tool_result.content.as_ref() != HARD_CLEAR_PLACEHOLDER {
                tool_result.content = Arc::<str>::from(HARD_CLEAR_PLACEHOLDER);
            }
            continue;
        }

        // Soft trim: large tool results → keep head + tail.
        let content_len = tool_result.content.chars().count();
        if content_len > config.soft_trim_threshold {
            let head = safe_char_slice(&tool_result.content, 0, config.soft_trim_head);
            let tail = safe_char_slice_tail(&tool_result.content, config.soft_trim_tail);
            tool_result.content = Arc::<str>::from(format!("{head}{SOFT_TRIM_SEPARATOR}{tail}"));
        }
    }
}

fn user_text_char_len(parts: &[ContentPart]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            ContentPart::Text { text } => text.chars().count(),
            ContentPart::Image { .. } => 0,
        })
        .sum()
}

fn user_text_concat(parts: &[ContentPart]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.as_ref()),
            ContentPart::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn replace_user_text_keep_images(parts: &mut Vec<ContentPart>, text: String) {
    let images: Vec<ContentPart> = parts
        .iter()
        .filter(|part| matches!(part, ContentPart::Image { .. }))
        .cloned()
        .collect();
    let mut next = Vec::with_capacity(images.len() + 1);
    next.push(ContentPart::Text {
        text: Arc::from(text),
    });
    next.extend(images);
    *parts = next;
}

/// Soft-trim or hard-clear a large user message that is not the current prompt.
///
/// `assistant_step_age == 0` means this user item is the live prompt (nothing
/// newer from the assistant), so it stays verbatim even when huge.
fn prune_large_older_user_message(
    user: &mut UserItem,
    assistant_step_age: usize,
    config: &PruningConfig,
) {
    if assistant_step_age == 0 {
        return;
    }
    let content_len = user_text_char_len(&user.content);
    if content_len <= config.soft_trim_threshold {
        return;
    }
    if assistant_step_age >= config.hard_clear_age_turns {
        replace_user_text_keep_images(&mut user.content, USER_HARD_CLEAR_PLACEHOLDER.to_string());
        return;
    }
    let original = user_text_concat(&user.content);
    let trimmed = format!(
        "{}{}{}",
        safe_char_slice(&original, 0, config.soft_trim_head),
        SOFT_TRIM_SEPARATOR,
        safe_char_slice_tail(&original, config.soft_trim_tail)
    );
    replace_user_text_keep_images(&mut user.content, trimmed);
}

fn is_assistant_step(item: &ConversationItem) -> bool {
    matches!(
        item,
        ConversationItem::Assistant(_) | ConversationItem::BackendToolCall(_)
    )
}

fn latest_session_plan_md_write_tool_call_id(conversation: &[ConversationItem]) -> Option<&str> {
    conversation.iter().rev().find_map(|item| {
        let ConversationItem::Assistant(asst) = item else {
            return None;
        };
        asst.tool_calls
            .iter()
            .rev()
            .find_map(|call| is_session_plan_md_write(call).then_some(call.id.as_ref()))
    })
}

fn is_session_plan_md_write(call: &ToolCall) -> bool {
    if call.name != "write" && call.name != "search_replace" {
        return false;
    }
    session_plan_md_path_in_arguments(&call.arguments)
}

fn session_plan_md_path_in_arguments(arguments: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments) else {
        return false;
    };
    ["file_path", "path", "filePath"].iter().any(|key| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .is_some_and(crate::is_session_plan_file)
    })
}

fn safe_char_slice(s: &str, start: usize, count: usize) -> String {
    s.chars().skip(start).take(count).collect()
}

fn safe_char_slice_tail(s: &str, count: usize) -> String {
    let total = s.chars().count();
    if count >= total {
        return s.to_string();
    }
    s.chars().skip(total - count).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_prune_gating() {
        use std::num::NonZeroU64;
        let cw = NonZeroU64::new(10000).unwrap();
        assert!(!should_prune(1000, cw)); // 10%
        assert!(should_prune(6000, cw)); // 60%
        assert!(!should_prune(5000, cw)); // 50% exact (> not >=)
    }

    #[test]
    fn prune_disabled_is_noop() {
        let mut conv = vec![ConversationItem::tool_result("c1", "x".repeat(10_000))];
        let config = PruningConfig {
            enabled: false,
            ..Default::default()
        };
        prune_conversation(&mut conv, &config);
        let [ConversationItem::ToolResult(tr)] = conv.as_slice() else {
            panic!("expected one tool result: {conv:?}")
        };
        assert_eq!(tr.content.len(), 10_000);
    }

    fn tool_call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: std::sync::Arc::<str>::from(id),
            name: name.to_string(),
            arguments: std::sync::Arc::<str>::from(arguments),
        }
    }

    fn assistant_read(id: &str) -> ConversationItem {
        ConversationItem::assistant_tool_calls(vec![tool_call(
            id,
            "read_file",
            r#"{"file_path":"x"}"#,
        )])
    }

    fn assistant_plan_write_at(id: &str, file_path: &str) -> ConversationItem {
        ConversationItem::assistant_tool_calls(vec![tool_call(
            id,
            "write",
            &format!(r##"{{"file_path":"{file_path}","content":"# plan"}}"##),
        )])
    }

    fn assistant_plan_write(id: &str) -> ConversationItem {
        assistant_plan_write_at(id, "/tmp/session/plan.md")
    }

    /// One user prompt, then `count` assistant-step / tool-result pairs.
    fn one_user_turn_read_results(count: usize, content: &str) -> Vec<ConversationItem> {
        let mut conv = vec![ConversationItem::user("revise the plan")];
        for i in 0..count {
            let id = format!("call_{i}");
            conv.push(assistant_read(&id));
            conv.push(ConversationItem::tool_result(&id, content.to_string()));
        }
        conv
    }

    fn tool_contents(conv: &[ConversationItem]) -> Vec<&str> {
        conv.iter()
            .filter_map(|item| match item {
                ConversationItem::ToolResult(tr) => Some(tr.content.as_ref()),
                _ => None,
            })
            .collect()
    }

    /// Age is newer assistant steps, not User items: one user turn still prunes old results.
    #[test]
    fn prune_ages_tool_results_by_position_when_one_user_turn_spans_session() {
        let payload = "y".repeat(500);
        let mut conv = one_user_turn_read_results(8, &payload);
        let config = PruningConfig {
            enabled: true,
            keep_last_n_turns: 3,
            soft_trim_threshold: 100,
            soft_trim_head: 10,
            soft_trim_tail: 10,
            hard_clear_age_turns: 10,
        };
        prune_conversation(&mut conv, &config);
        let contents = tool_contents(&conv);
        assert_eq!(contents.len(), 8);
        let oldest = contents.first().copied().expect("oldest tool result");
        assert_ne!(
            oldest,
            payload.as_str(),
            "one user turn spanning many assistant steps must age the oldest tool result; User-item age 0 must not protect it"
        );
        assert!(
            oldest == HARD_CLEAR_PLACEHOLDER || oldest.contains("[…trimmed…]"),
            "oldest result must be hard-cleared or soft-trimmed, got {oldest:?}"
        );
    }

    /// Latest `keep_last_n_turns` tool results stay verbatim; the next older one does not.
    #[test]
    fn prune_keeps_latest_n_tool_results_verbatim() {
        let payload = "z".repeat(500);
        let mut conv = one_user_turn_read_results(8, &payload);
        let config = PruningConfig {
            enabled: true,
            keep_last_n_turns: 3,
            soft_trim_threshold: 100,
            soft_trim_head: 10,
            soft_trim_tail: 10,
            hard_clear_age_turns: 10,
        };
        prune_conversation(&mut conv, &config);
        let contents = tool_contents(&conv);
        assert_eq!(contents.len(), 8);
        for kept in contents.iter().rev().take(3) {
            assert_eq!(
                *kept,
                payload.as_str(),
                "latest 3 tool results must stay verbatim"
            );
        }
        let fourth_from_end = contents
            .iter()
            .rev()
            .nth(3)
            .copied()
            .expect("4th-newest tool result");
        assert_ne!(
            fourth_from_end,
            payload.as_str(),
            "the 4th-newest tool result is outside keep-N=3 and must not stay verbatim"
        );
    }

    /// Assistant-step age reaching `hard_clear_age_turns` hard-clears inside one user turn.
    #[test]
    fn prune_hard_clears_old_results_inside_single_turn() {
        let payload = "w".repeat(500);
        let mut conv = one_user_turn_read_results(12, &payload);
        let config = PruningConfig {
            enabled: true,
            keep_last_n_turns: 3,
            soft_trim_threshold: 100,
            soft_trim_head: 10,
            soft_trim_tail: 10,
            hard_clear_age_turns: 5,
        };
        prune_conversation(&mut conv, &config);
        let contents = tool_contents(&conv);
        assert_eq!(contents.len(), 12);
        assert_eq!(
            contents.first().copied(),
            Some(HARD_CLEAR_PLACEHOLDER),
            "oldest result inside one user turn must hard-clear once assistant-step age reaches hard_clear_age_turns"
        );
        for kept in contents.iter().rev().take(3) {
            assert_eq!(
                *kept,
                payload.as_str(),
                "keep-N=3 must still leave the latest 3 results verbatim"
            );
        }
    }

    /// Latest session `plan.md` write is not hard-cleared even when older than keep-N.
    #[test]
    fn prune_keeps_latest_session_plan_md_write() {
        let payload = "p".repeat(500);
        let old_plan = "old-plan-body".repeat(40);
        let latest_plan = "latest-plan-body".repeat(40);
        let mut conv = vec![ConversationItem::user("stay in plan mode")];
        conv.push(assistant_plan_write("plan_old"));
        conv.push(ConversationItem::tool_result("plan_old", old_plan.clone()));
        conv.push(assistant_plan_write("plan_latest"));
        conv.push(ConversationItem::tool_result(
            "plan_latest",
            latest_plan.clone(),
        ));
        for i in 0..12 {
            let id = format!("call_{i}");
            conv.push(assistant_read(&id));
            conv.push(ConversationItem::tool_result(&id, payload.clone()));
        }
        let config = PruningConfig {
            enabled: true,
            keep_last_n_turns: 3,
            soft_trim_threshold: 100,
            soft_trim_head: 10,
            soft_trim_tail: 10,
            hard_clear_age_turns: 5,
        };
        prune_conversation(&mut conv, &config);
        let contents = tool_contents(&conv);
        assert_eq!(contents.len(), 14);
        assert_eq!(
            contents.first().copied(),
            Some(HARD_CLEAR_PLACEHOLDER),
            "superseded plan.md write must hard-clear when assistant-step age is past the threshold"
        );
        assert_eq!(
            contents.get(1).copied(),
            Some(latest_plan.as_str()),
            "latest session plan.md write must stay verbatim"
        );
    }

    /// Latest session `plan-<ulid>.md` write is not hard-cleared even when older than keep-N.
    #[test]
    fn prune_keeps_latest_session_plan_ulid_write() {
        const ULID: &str = "01M4EQ09QMP7BG3MK6TNEKNT9P";
        let plan_ulid = format!("/tmp/session/plan-{ULID}.md");
        assert!(
            crate::is_session_plan_file(&plan_ulid),
            "fixture must be a session plan file"
        );
        let payload = "p".repeat(500);
        let old_plan = "old-plan-body".repeat(40);
        let latest_plan = "latest-plan-body".repeat(40);
        let mut conv = vec![ConversationItem::user("stay in plan mode")];
        conv.push(assistant_plan_write_at("plan_old", &plan_ulid));
        conv.push(ConversationItem::tool_result("plan_old", old_plan.clone()));
        conv.push(assistant_plan_write_at("plan_latest", &plan_ulid));
        conv.push(ConversationItem::tool_result(
            "plan_latest",
            latest_plan.clone(),
        ));
        for i in 0..12 {
            let id = format!("call_{i}");
            conv.push(assistant_read(&id));
            conv.push(ConversationItem::tool_result(&id, payload.clone()));
        }
        let config = PruningConfig {
            enabled: true,
            keep_last_n_turns: 3,
            soft_trim_threshold: 100,
            soft_trim_head: 10,
            soft_trim_tail: 10,
            hard_clear_age_turns: 5,
        };
        prune_conversation(&mut conv, &config);
        let contents = tool_contents(&conv);
        assert_eq!(contents.len(), 14);
        assert_eq!(
            contents.first().copied(),
            Some(HARD_CLEAR_PLACEHOLDER),
            "superseded plan-<ulid>.md write must hard-clear when assistant-step age is past the threshold"
        );
        assert_eq!(
            contents.get(1).copied(),
            Some(latest_plan.as_str()),
            "latest session plan-<ulid>.md write must stay verbatim"
        );
    }

    fn user_text(item: &ConversationItem) -> String {
        item.text_content()
    }

    #[test]
    fn prune_soft_trims_large_older_user_messages() {
        let pad = "P".repeat(20_000);
        let mut conv = vec![
            ConversationItem::user("Write the plan."),
            ConversationItem::user(pad.clone()),
            assistant_read("c1"),
            ConversationItem::tool_result("c1", "ok"),
        ];
        prune_conversation(&mut conv, &PruningConfig::default());
        let first = conv.first().expect("first user");
        assert_eq!(user_text(first), "Write the plan.");
        let trimmed = user_text(conv.get(1).expect("pad user"));
        assert!(
            trimmed.contains("[…trimmed…]"),
            "large older user message must be soft-trimmed, got {trimmed:?}"
        );
        assert!(
            trimmed.len() < pad.len(),
            "trimmed user message must be smaller than the occupancy pad"
        );
    }

    #[test]
    fn prune_keeps_current_user_prompt_verbatim() {
        let pad = "P".repeat(20_000);
        let mut conv = vec![
            assistant_read("c1"),
            ConversationItem::tool_result("c1", "ok"),
            ConversationItem::user(pad.clone()),
        ];
        prune_conversation(&mut conv, &PruningConfig::default());
        let live = conv.get(2).expect("live user prompt");
        assert_eq!(
            user_text(live).len(),
            pad.len(),
            "the live user prompt (no newer assistant step) stays verbatim"
        );
    }

    #[test]
    fn prune_hard_clears_large_user_past_hard_clear_age() {
        let mut conv = vec![ConversationItem::user("P".repeat(20_000))];
        for i in 0..12 {
            let id = format!("c{i}");
            conv.push(assistant_read(&id));
            conv.push(ConversationItem::tool_result(&id, "ok"));
        }
        prune_conversation(&mut conv, &PruningConfig::default());
        let oldest = conv.first().expect("oldest user");
        assert_eq!(user_text(oldest), USER_HARD_CLEAR_PLACEHOLDER);
    }

    #[test]
    fn prune_leaves_reasoning_items_intact() {
        let encrypted = "R".repeat(8_000);
        let mut conv = vec![
            ConversationItem::user("Write the plan."),
            ConversationItem::Reasoning(xai_grok_sampling_types::rs::ReasoningItem {
                id: Some("rsn".to_string()),
                summary: vec![],
                content: None,
                encrypted_content: Some(encrypted.clone()),
                status: None,
            }),
            assistant_read("c1"),
            ConversationItem::tool_result("c1", "T".repeat(1_000)),
        ];
        prune_conversation(&mut conv, &PruningConfig::default());
        match conv.get(1) {
            Some(ConversationItem::Reasoning(r)) => {
                assert_eq!(r.encrypted_content.as_deref(), Some(encrypted.as_str()));
            }
            other => panic!("reasoning item must stay a Reasoning item, got {other:?}"),
        }
    }
}
