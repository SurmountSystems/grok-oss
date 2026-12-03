//! Named schedule path onto the existing composer prompt queue.
//!
//! First-arg `queue` or `later`, or `/queue <slash>`, holds the command
//! instead of invoking it this turn. Not a second queue.

use super::command::CommandResult;
use agent_client_protocol::v1::schema as acp;

/// True when `token` is the named hold path (`queue` or `later`).
pub fn is_schedule_token(token: &str) -> bool {
    token.eq_ignore_ascii_case("queue") || token.eq_ignore_ascii_case("later")
}

/// Split a command's args into (hold this turn, remaining args).
pub fn split_schedule_token(args: &str) -> (bool, &str) {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return (false, "");
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((first, rest)) if is_schedule_token(first) => (true, rest.trim()),
        None if is_schedule_token(trimmed) => (true, ""),
        _ => (false, trimmed),
    }
}

fn first_slash_token(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or("")
}

/// `/compact` and `/compaction` share the compact drain path.
pub fn is_compact_slash(text: &str) -> bool {
    matches!(first_slash_token(text), "/compact" | "/compaction")
}

pub fn is_plan_slash(text: &str) -> bool {
    first_slash_token(text) == "/plan"
}

/// `/goal` is a shell builtin (GoalSet). A queued row must stay a goal
/// action after Send now, not an interjected composer string.
pub fn is_goal_slash(text: &str) -> bool {
    first_slash_token(text) == "/goal"
}

/// `/goal clear` dismisses without waiting on nested work. Not GoalSet.
pub fn is_goal_clear_slash(text: &str) -> bool {
    if !is_goal_slash(text) {
        return false;
    }
    text.trim()
        .strip_prefix("/goal")
        .map(|rest| rest.trim().eq_ignore_ascii_case("clear"))
        .unwrap_or(false)
}

pub fn compact_command_text(rest: &str) -> String {
    if rest.is_empty() {
        "/compact".to_string()
    } else {
        format!("/compact {rest}")
    }
}

pub fn plan_command_text(rest: &str) -> String {
    if rest.is_empty() {
        "/plan".to_string()
    } else {
        format!("/plan {rest}")
    }
}

/// Description after `/plan`, if any.
pub fn plan_description_from_command(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix("/plan").unwrap_or("").trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

/// `/plan` with extra Operator text is a plan-update turn (Operator send /
/// plan rewrite). Bare `/plan` exclusive-blocks nested implementers.
/// `/plan --soft` docks Isolated Preview. `queue` / `later` still hold.
/// `--soft` is not the queue hold token.
pub fn plan_slash_is_update_turn(text: &str) -> bool {
    if !is_plan_slash(text) {
        return false;
    }
    let Some(rest) = plan_description_from_command(text) else {
        return false;
    };
    let (hold, rest) = split_schedule_token(&rest);
    if hold {
        return false;
    }
    if rest == "--soft" {
        return false;
    }
    if let Some(after) = rest.strip_prefix("--soft")
        && after.starts_with(char::is_whitespace)
    {
        return false;
    }
    !rest.is_empty()
}

fn slash_name_and_rest(args: &str) -> Option<(&str, &str)> {
    let trimmed = args.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => Some((name, rest.trim())),
        None => Some((trimmed, "")),
    }
}

/// Hold a compact/plan command row (`QueueEntryKind::Command`).
pub fn queue_later_command(text: String) -> CommandResult {
    CommandResult::QueueLater {
        text,
        as_command: true,
        wire_blocks: None,
        display_as_skill: false,
    }
}

/// Hold a skill-inject row on the same composer prompt queue.
pub fn queue_later_skill(
    display_text: String,
    prompt_blocks: Vec<acp::ContentBlock>,
) -> CommandResult {
    CommandResult::QueueLater {
        text: display_text,
        as_command: false,
        wire_blocks: Some(prompt_blocks),
        display_as_skill: true,
    }
}

/// Parse `/queue` args into a hold, or `None` when args are empty (list the queue).
pub fn parse_queue_hold_args(args: &str) -> Result<Option<QueueHold>, String> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some((name, rest)) = slash_name_and_rest(trimmed) else {
        return Err("Can queue /compaction, /plan, /reports, or /finish.".to_string());
    };
    match name {
        "compact" | "compaction" => Ok(Some(QueueHold::Command(compact_command_text(rest)))),
        "plan" => Ok(Some(QueueHold::Command(plan_command_text(rest)))),
        "reports" => Ok(Some(QueueHold::Reports(rest.to_string()))),
        "finish" => Ok(Some(QueueHold::Finish(rest.to_string()))),
        other => Err(format!(
            "Can queue /compaction, /plan, /reports, or /finish. Got /{other}."
        )),
    }
}

/// A slash the operator asked `/queue` to hold.
pub enum QueueHold {
    Command(String),
    Reports(String),
    Finish(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_schedule_token_detects_queue_and_later() {
        assert_eq!(split_schedule_token("queue"), (true, ""));
        assert_eq!(split_schedule_token("later keep auth"), (true, "keep auth"));
        assert_eq!(split_schedule_token("keep auth"), (false, "keep auth"));
        assert_eq!(split_schedule_token(""), (false, ""));
    }

    /// Named contract: `--soft` is not the queue hold token.
    #[test]
    fn split_schedule_token_does_not_treat_soft_as_hold() {
        assert_eq!(split_schedule_token("--soft"), (false, "--soft"));
        assert_eq!(
            split_schedule_token("--soft add feature"),
            (false, "--soft add feature")
        );
        assert_eq!(split_schedule_token("queue --soft"), (true, "--soft"));
        assert_eq!(split_schedule_token("later --soft"), (true, "--soft"));
    }

    #[test]
    fn is_goal_slash_detects_queued_goal_body() {
        assert!(is_goal_slash(
            "/goal also now do a /goal to check everything remotely"
        ));
        assert!(is_goal_slash("/goal"));
        assert!(!is_goal_slash("/goals"));
        assert!(!is_goal_slash("goal check remotely"));
    }

    /// `/goal clear` dismisses without waiting on nested work.
    #[test]
    fn is_goal_clear_slash_is_only_the_clear_subcommand() {
        assert!(is_goal_clear_slash("/goal clear"));
        assert!(is_goal_clear_slash("  /goal  CLEAR  "));
        assert!(!is_goal_clear_slash("/goal"));
        assert!(!is_goal_clear_slash("/goal pause"));
        assert!(!is_goal_clear_slash(
            "/goal also now do a /goal to check everything remotely"
        ));
    }

    /// Operator: "/plan never submits, it just pulls up the stale plan."
    /// Extra Operator text after `/plan` is a plan-update turn. Bare `/plan`
    /// exclusive-blocks nested implementers. `/plan --soft` docks Isolated
    /// Preview.
    #[test]
    fn plan_slash_with_body_is_update_turn_bare_and_soft_are_not() {
        assert!(plan_slash_is_update_turn(
            "/plan update the plan with what was accomplished and all that remains please"
        ));
        assert!(!plan_slash_is_update_turn("/plan"));
        assert!(!plan_slash_is_update_turn("/plan   "));
        assert!(!plan_slash_is_update_turn("/plan --soft"));
        assert!(!plan_slash_is_update_turn("/plan --soft add feature"));
        assert!(!plan_slash_is_update_turn("/plan queue"));
        assert!(!plan_slash_is_update_turn("/plan later keep auth"));
        assert!(!plan_slash_is_update_turn("/view-plan"));
    }
}
