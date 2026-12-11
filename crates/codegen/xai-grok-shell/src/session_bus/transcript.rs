//! `grok-oss bus transcript --since TURN_ID`: later turns only, not the full session text.

use super::listen::live_meta;
use std::path::Path;

pub use super::listen::TranscriptTurn;

/// Inputs for `transcript`. Does not dump the full session text.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub since_turn_id: &'a str,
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
}

/// Turns strictly after `since_turn_id`. Not the full session text and not look's last three.
pub fn transcript(request: TranscriptRequest<'_>) -> Result<TranscriptSlice, TranscriptError> {
    let _ = request.grok_home;
    let _ = request.xdg_runtime_dir;
    let Some(meta) = live_meta(request.session_id) else {
        return Err(TranscriptError::NoSession {
            session_id: request.session_id.to_owned(),
        });
    };
    let Some(stored) = meta.transcript_turns else {
        return Err(TranscriptError::NoTranscript {
            session_id: request.session_id.to_owned(),
        });
    };
    let Some(cursor) = stored
        .iter()
        .position(|turn| turn.id == request.since_turn_id)
    else {
        return Err(TranscriptError::UnknownTurn {
            session_id: request.session_id.to_owned(),
            since_turn_id: request.since_turn_id.to_owned(),
        });
    };
    let turns = stored.into_iter().skip(cursor.saturating_add(1)).collect();
    Ok(TranscriptSlice { turns })
}
