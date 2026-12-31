use std::path::PathBuf;

use crate::resume::ResumeValidationError;
pub use grok_subagent_core::resume::{ContextSource, EffectiveRuntimeConfig};

/// Data about a completed source subagent, needed to validate a resume and to spawn the resumed child.
#[derive(Debug, Clone)]
pub struct ResumeSourceData {
    /// Source subagent ID.
    pub subagent_id: String,
    /// Source subagent type (e.g. "general-purpose", "explore").
    /// Used by `validate_resume_identity` to check type match.
    pub subagent_type: String,
    /// Source subagent persona, if any.
    /// Used by `validate_resume_identity` to check persona match.
    pub persona: Option<String>,
    /// Effective model ID used by the source child session.
    /// The shell pins this model on resume; a model override on resume is silently ignored rather than rejected.
    pub model_id: Option<String>,
    /// Effective cwd the source child used.
    /// The shell uses it to reconstruct `SessionInfo` so the raw transcript continues and the worktree can be reused.
    pub child_cwd: String,
    /// Worktree path if the source used `isolation=worktree`.
    /// The shell reuses this directory when resuming a worktree-isolated child.
    pub worktree_path: Option<PathBuf>,
    /// Durable git ref holding a snapshot of the source worktree's working state, set when the worktree was snapshotted at completion.
    /// The shell uses it to recreate a deleted worktree directory on resume.
    pub snapshot_ref: Option<String>,
    /// The child session ID of the source subagent.
    /// The shell uses it to locate the source's session directory and copy the raw transcript (`copy_session_data_sync`).
    pub child_session_id: String,
}

impl From<xai_grok_tools::implementations::grok_build::task::types::SubagentResumeSource>
    for ResumeSourceData
{
    fn from(
        source: xai_grok_tools::implementations::grok_build::task::types::SubagentResumeSource,
    ) -> Self {
        ResumeSourceData {
            subagent_id: source.subagent_id,
            subagent_type: source.subagent_type,
            persona: source.persona,
            model_id: source.model_id,
            child_cwd: source.child_cwd,
            worktree_path: source.worktree_path.map(PathBuf::from),
            snapshot_ref: source.snapshot_ref,
            child_session_id: source.child_session_id,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ResolutionError {
    /// No production or session CLI definition has this name.
    #[error("unknown subagent type \"{subagent_type}\"; available: {available:?}")]
    Unknown {
        subagent_type: String,
        available: Vec<String>,
    },

    /// The definition exists but is disabled by the session toggle.
    #[error("subagent \"{subagent_type}\" is disabled")]
    Disabled { subagent_type: String },

    /// The parent session restricts which child types may run.
    #[error("subagent \"{subagent_type}\" is not allowed; allowed: {allowed:?}")]
    NotAllowed {
        subagent_type: String,
        allowed: Vec<String>,
    },

    /// Persona was explicitly requested but could not be resolved.
    #[error("persona resolution failed: {0}")]
    PersonaResolution(String),

    /// Resume identity validation failed.
    #[error("resume validation failed: {0}")]
    ResumeValidation(#[from] ResumeValidationError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_error_persona_display() {
        let err = ResolutionError::PersonaResolution("persona \"x\" not found".into());
        assert_eq!(
            err.to_string(),
            "persona resolution failed: persona \"x\" not found",
        );
    }

    #[test]
    fn resolution_error_resume_from_typed_error() {
        let typed = ResumeValidationError::TypeMismatch {
            requested: "explore".into(),
            source_value: "general-purpose".into(),
        };
        let err = ResolutionError::from(typed);
        let msg = err.to_string();
        assert!(msg.contains("resume validation failed"));
        assert!(msg.contains("explore"));
        assert!(msg.contains("general-purpose"));
    }
}
