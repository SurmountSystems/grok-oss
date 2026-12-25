//! `grok-oss bus transcript --since TURN_ID`: later turns only, not the full session text.
//! `--child ID` reads that nested agent's turns, not the L1 dump.

use super::listen::{
    live_meta, sanitize_transcript_turns, transcript_over_socket, turns_after_since,
};
use std::path::Path;

pub use super::listen::TranscriptTurn;

/// Inputs for `transcript`. Does not dump the full session text.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub since_turn_id: &'a str,
    /// Nested agent id for `bus transcript --child`. `None` reads the L1 dump.
    pub child: Option<&'a str>,
}

impl<'a> Default for TranscriptRequest<'a> {
    fn default() -> Self {
        Self {
            xdg_runtime_dir: Path::new(""),
            grok_home: Path::new(""),
            session_id: "",
            since_turn_id: "",
            child: None,
        }
    }
}

/// Turns after `since_turn_id`. Does not include the cursor or earlier history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSlice {
    pub turns: Vec<TranscriptTurn>,
}

/// Transcript failures.
#[derive(Debug, thiserror::Error)]
pub enum TranscriptError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
    #[error("no transcript for {session_id}")]
    NoTranscript { session_id: String },
    #[error("unknown transcript cursor {since_turn_id} for {session_id}")]
    UnknownTurn {
        session_id: String,
        since_turn_id: String,
    },
    #[error("transcript reply for {session_id} is over 65536 bytes")]
    TooLarge { session_id: String },
}

impl TranscriptError {
    /// Wire `error:` code for the four transcript failures.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoSession { .. } => "no_session",
            Self::NoTranscript { .. } => "no_transcript",
            Self::UnknownTurn { .. } => "unknown_turn",
            Self::TooLarge { .. } => "transcript_too_large",
        }
    }
}

/// Turns strictly after `since_turn_id`. Empty since is every turn.
///
/// live_meta cuts here. The socket path is already cut by the listener.
/// `--child` reads `child_transcript_turns` on that L1 live meta.
pub fn transcript(request: TranscriptRequest<'_>) -> Result<TranscriptSlice, TranscriptError> {
    let _ = request.grok_home;
    let unknown = || TranscriptError::UnknownTurn {
        session_id: request.session_id.to_owned(),
        since_turn_id: request.since_turn_id.to_owned(),
    };
    let child = request.child.filter(|id| !id.is_empty());
    if let Some(meta) = live_meta(request.session_id) {
        let stored = match child {
            Some(child) => meta
                .child_transcript_turns
                .get(child)
                .cloned()
                .ok_or_else(|| TranscriptError::NoTranscript {
                    session_id: child.to_owned(),
                })?,
            None => meta
                .transcript_turns
                .ok_or_else(|| TranscriptError::NoTranscript {
                    session_id: request.session_id.to_owned(),
                })?,
        };
        let sanitized = sanitize_transcript_turns(&stored);
        let turns = transcript_from_stored(sanitized, request.since_turn_id, false)
            .map_err(|()| unknown())?;
        return Ok(TranscriptSlice { turns });
    }
    if let Some(child) = child {
        return Err(TranscriptError::NoTranscript {
            session_id: child.to_owned(),
        });
    }
    let stored = stored_transcript_turns(
        request.xdg_runtime_dir,
        request.session_id,
        request.since_turn_id,
    )?;
    let turns =
        transcript_from_stored(stored, request.since_turn_id, true).map_err(|()| unknown())?;
    Ok(TranscriptSlice { turns })
}

/// Socket-fetched turns. The listener already applied `since_turn_id`.
pub(crate) fn stored_transcript_turns(
    xdg_runtime_dir: &Path,
    session_id: &str,
    since_turn_id: &str,
) -> Result<Vec<TranscriptTurn>, TranscriptError> {
    let since = if since_turn_id.is_empty() {
        None
    } else {
        Some(since_turn_id)
    };
    transcript_over_socket(xdg_runtime_dir, session_id, since)
}

/// Cut stored turns unless the list is already sliced (`already_cut`).
///
/// Empty `since_turn_id` returns every turn. A known id returns turns strictly
/// after it. An unknown non-empty id is `Err(())` (mapped to `UnknownTurn`).
pub(crate) fn transcript_from_stored(
    turns: Vec<TranscriptTurn>,
    since_turn_id: &str,
    already_cut: bool,
) -> Result<Vec<TranscriptTurn>, ()> {
    if already_cut {
        return Ok(turns);
    }
    if since_turn_id.is_empty() {
        return Ok(turns);
    }
    turns_after_since(&turns, since_turn_id)
}
