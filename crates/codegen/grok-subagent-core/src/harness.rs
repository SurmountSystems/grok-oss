//! L1/L2/L3 harness for early L2 exit handling, soft help between live L1
//! sessions, post-restart resume checks, and structured failure feedback.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Seconds that still count as about a couple of minutes.
pub const EARLY_L2_EXIT_WINDOW_SECS: u64 = 180;

/// Tool-call count below this is few. Five or more is not few.
pub const EARLY_L2_FEW_TOOL_CALLS: u64 = 5;

/// Example resource an L1 may mention in a soft message.
pub const LIVE_CHECK_REMOTE_RESOURCE: &str = "a live just check-remote";

/// One JSON object per line under the target session directory.
pub const SOFT_MESSAGES_FILE: &str = "soft_messages.jsonl";

/// One JSON object per line under the session directory.
pub const HARNESS_FEEDBACK_FILE: &str = "harness_feedback.jsonl";

/// What L1 does when an L2 exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L2ExitAction {
    /// Resume that same L2 id. Not a new L2.
    ResumeSame { l2_id: String },
    /// The exit was not early and the L2 left a land report.
    Done,
    /// Another L2 for the same job. Not a resume of the same L2.
    SpawnDuplicate { l2_id: String },
}

/// One L1 row for the post-restart check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L1ResumeRow {
    pub session_id: String,
    pub resumed_gracefully: Option<bool>,
}

/// Help from one L1 session to another. Not a lock and not a kill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoftMessage {
    pub from_session: String,
    pub to_session: String,
    pub text: String,
    pub resource: String,
    #[serde(skip)]
    lock: bool,
    #[serde(skip)]
    kill: bool,
}

impl SoftMessage {
    /// Build a help message. The lock flag and the kill flag stay false.
    pub fn help(
        from_session: impl Into<String>,
        to_session: impl Into<String>,
        text: impl Into<String>,
        resource: impl Into<String>,
    ) -> Self {
        Self {
            from_session: from_session.into(),
            to_session: to_session.into(),
            text: text.into(),
            resource: resource.into(),
            lock: false,
            kill: false,
        }
    }

    /// Soft help is not a lock.
    pub fn is_lock(&self) -> bool {
        self.lock
    }

    /// Soft help is not a kill.
    pub fn is_kill(&self) -> bool {
        self.kill
    }
}

/// Which agent layer sent harness feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentLayer {
    L1,
    L2,
    L3,
}

/// What failed, in the words the harness stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HarnessFailure {
    EarlyExit,
    RepeatingSentence,
    MissingReport,
}

/// Feedback the harness can store from an L1, an L2, or an L3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessFeedback {
    pub layer: AgentLayer,
    pub failure: HarnessFailure,
}

/// True when the L2 exit is early.
pub fn early_l2_exit(
    elapsed_secs: u64,
    tool_calls: u64,
    has_land_report: bool,
    stopped_on_repeating_sentence: bool,
) -> bool {
    let in_window = elapsed_secs <= EARLY_L2_EXIT_WINDOW_SECS;
    let few_tool_calls = tool_calls < EARLY_L2_FEW_TOOL_CALLS;
    let thin_exit = few_tool_calls || !has_land_report || stopped_on_repeating_sentence;
    let landed_enough = has_land_report && !few_tool_calls;
    in_window && thin_exit && !landed_enough
}

/// Resume the same L2 when the exit is early or there is no land report.
pub fn l2_exit_action(
    l2_id: &str,
    elapsed_secs: u64,
    tool_calls: u64,
    has_land_report: bool,
    stopped_on_repeating_sentence: bool,
) -> L2ExitAction {
    let early = early_l2_exit(
        elapsed_secs,
        tool_calls,
        has_land_report,
        stopped_on_repeating_sentence,
    );
    if early || !has_land_report {
        L2ExitAction::ResumeSame {
            l2_id: l2_id.to_string(),
        }
    } else {
        L2ExitAction::Done
    }
}

/// True when `action` resumes `l2_id` and not some other id.
pub fn resumes_same_l2(action: &L2ExitAction, l2_id: &str) -> bool {
    matches!(action, L2ExitAction::ResumeSame { l2_id: resumed } if resumed == l2_id)
}

/// True when the action is [`L2ExitAction::Done`].
pub fn is_done(action: &L2ExitAction) -> bool {
    matches!(action, L2ExitAction::Done)
}

/// True when the action would start another L2 for the same job.
pub fn is_spawn_duplicate(action: &L2ExitAction) -> bool {
    matches!(action, L2ExitAction::SpawnDuplicate { .. })
}

/// Session ids in `active_sessions.json` under `root`, excluding `this_session`.
pub fn other_live_l1_session_ids(root: &Path, this_session: &str) -> io::Result<Vec<String>> {
    let text = fs::read_to_string(root.join("active_sessions.json"))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(json_to_io)?;
    let Some(rows) = value.as_array() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "active_sessions.json is not an array",
        ));
    };
    Ok(rows
        .iter()
        .filter_map(|row| {
            row.get("session_id")
                .and_then(|id| id.as_str())
                .map(str::to_string)
        })
        .filter(|id| id != this_session)
        .collect())
}

/// Path of the soft-message log under a session directory.
pub fn soft_messages_path(session_dir: &Path) -> PathBuf {
    session_dir.join(SOFT_MESSAGES_FILE)
}

/// Append one soft help line. Refuses a message whose lock flag or kill flag is set.
pub fn append_soft_message(session_dir: &Path, message: &SoftMessage) -> io::Result<()> {
    if message.is_lock() || message.is_kill() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a soft message is help, not a lock and not a kill",
        ));
    }
    append_jsonl_line(session_dir, SOFT_MESSAGES_FILE, message)
}

/// Read soft help lines back.
pub fn read_soft_messages(session_dir: &Path) -> io::Result<Vec<SoftMessage>> {
    read_jsonl(session_dir, SOFT_MESSAGES_FILE)
}

/// This post-restart check is allowed.
pub fn post_restart_check_is_allowed() -> bool {
    true
}

/// One soft help message for each other L1 that did not resume gracefully.
pub fn post_restart_help(this_l1: &L1ResumeRow, others: &[L1ResumeRow]) -> Vec<SoftMessage> {
    if !post_restart_check_is_allowed() {
        return Vec::new();
    }
    others
        .iter()
        .filter(|row| row.session_id != this_l1.session_id)
        .filter(|row| row.resumed_gracefully == Some(false))
        .map(|row| {
            SoftMessage::help(
                this_l1.session_id.clone(),
                row.session_id.clone(),
                format!(
                    "After a Grok OSS rebuild and process restart, this L1 is helping session {} resume.",
                    row.session_id
                ),
                "graceful resume",
            )
        })
        .collect()
}

/// Path of the harness feedback log under a session directory.
pub fn harness_feedback_path(session_dir: &Path) -> PathBuf {
    session_dir.join(HARNESS_FEEDBACK_FILE)
}

/// Build one feedback record. Layers are only L1, L2, and L3.
pub fn record_harness_feedback(layer: AgentLayer, failure: HarnessFailure) -> HarnessFeedback {
    HarnessFeedback { layer, failure }
}

/// Append one feedback line from an L1, an L2, or an L3.
pub fn append_harness_feedback(session_dir: &Path, feedback: &HarnessFeedback) -> io::Result<()> {
    append_jsonl_line(session_dir, HARNESS_FEEDBACK_FILE, feedback)
}

/// Read feedback lines back in append order.
pub fn read_harness_feedback(session_dir: &Path) -> io::Result<Vec<HarnessFeedback>> {
    read_jsonl(session_dir, HARNESS_FEEDBACK_FILE)
}

fn append_jsonl_line<T: Serialize>(
    session_dir: &Path,
    file_name: &str,
    value: &T,
) -> io::Result<()> {
    fs::create_dir_all(session_dir)?;
    let path = session_dir.join(file_name);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let line = serde_json::to_string(value).map_err(json_to_io)?;
    writeln!(file, "{line}")?;
    Ok(())
}

fn read_jsonl<T: DeserializeOwned>(session_dir: &Path, file_name: &str) -> io::Result<Vec<T>> {
    let text = fs::read_to_string(session_dir.join(file_name))?;
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        rows.push(serde_json::from_str(line).map_err(json_to_io)?);
    }
    Ok(rows)
}

fn json_to_io(error: serde_json::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn early_l2_exit_resumes_same_and_never_duplicates() {
        let action = l2_exit_action("l2-1", 45, 2, false, false);
        assert!(resumes_same_l2(&action, "l2-1"));
        assert!(!is_done(&action));
        assert!(!is_spawn_duplicate(&action));

        let done = l2_exit_action("l2-1", 300, 10, true, false);
        assert!(is_done(&done));
    }

    #[test]
    fn soft_messages_and_feedback_round_trip() {
        let dir = TempDir::new().expect("tempdir");
        let msg = SoftMessage::help("l1-a", "l1-b", "builder busy", LIVE_CHECK_REMOTE_RESOURCE);
        assert!(!msg.is_lock());
        assert!(!msg.is_kill());
        append_soft_message(dir.path(), &msg).expect("append soft");
        let msgs = read_soft_messages(dir.path()).expect("read soft");
        assert_eq!(msgs, vec![msg]);

        let fb = record_harness_feedback(AgentLayer::L2, HarnessFailure::MissingReport);
        append_harness_feedback(dir.path(), &fb).expect("append feedback");
        let rows = read_harness_feedback(dir.path()).expect("read feedback");
        assert_eq!(rows, vec![fb]);
    }
}
