//! What the `/rewind` picker shows for each rewind point.

use crate::session::user_message::extract_user_query;
use crate::util::truncate;

const PREVIEW_MAX_CHARS: usize = 60;

/// First non-empty line of the prompt, shortened to fit the picker. `None` if the prompt is blank.
pub fn rewind_prompt_preview(prompt: &str) -> Option<String> {
    let query = extract_user_query(prompt);
    let first_line = query.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first_line.chars().count() > PREVIEW_MAX_CHARS {
        Some(format!(
            "{}...",
            truncate(first_line, PREVIEW_MAX_CHARS - 3)
        ))
    } else {
        Some(first_line.to_owned())
    }
}

/// Empty when `ms` is out of jiff's timestamp range.
pub fn ms_to_rfc3339(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|ts| ts.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "rewind_preview_tests.rs"]
mod tests;
