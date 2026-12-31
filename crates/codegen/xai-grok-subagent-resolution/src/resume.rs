//! Resume identity validation: ensures that a resumed subagent matches the source's identity fields (type, persona).
//!
//! Model is not an identity gate on resume.
//! The shell always inherits and pins the source model, and any caller-provided model override is silently ignored.
//!
//! Extracted from `xai-grok-shell/src/agent/subagent/` resume validation block.

use crate::types::ResumeSourceData;
pub use grok_subagent_core::resume::ResumeValidationError;

/// Resume contract: the resumed child inherits the source's raw transcript, tool state, and model. Model overrides are
/// not validated here; callers silently ignore them and pin the source model. Returns `Ok(())` if identity fields match,
/// or `Err(ResumeValidationError)` describing the first mismatch found.
pub fn validate_resume_identity(
    requested_type: &str,
    requested_persona: Option<&str>,
    source: &ResumeSourceData,
) -> Result<(), ResumeValidationError> {
    grok_subagent_core::resume::validate_resume_identity_fields(
        requested_type,
        requested_persona,
        &source.subagent_type,
        source.persona.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_source(
        subagent_type: &str,
        persona: Option<&str>,
        model_id: Option<&str>,
    ) -> ResumeSourceData {
        ResumeSourceData {
            subagent_id: "source-id".into(),
            subagent_type: subagent_type.into(),
            persona: persona.map(String::from),
            model_id: model_id.map(String::from),
            child_cwd: "/workspace".into(),
            worktree_path: None,
            snapshot_ref: None,
            child_session_id: "child-session".into(),
        }
    }

    // ── Matching cases ───────────────────────────────────────────

    #[test]
    fn matching_type_no_persona() {
        let source = make_source("general-purpose", None, None);
        let result = validate_resume_identity("general-purpose", None, &source);
        assert!(result.is_ok());
    }

    #[test]
    fn matching_type_and_persona() {
        let source = make_source("general-purpose", Some("implementer"), None);
        let result = validate_resume_identity("general-purpose", Some("implementer"), &source);
        assert!(result.is_ok());
    }

    #[test]
    fn no_persona_requested_source_has_persona() {
        // Not requesting a persona is always valid (no override means inherit)
        let source = make_source("general-purpose", Some("implementer"), None);
        let result = validate_resume_identity("general-purpose", None, &source);
        assert!(result.is_ok());
    }

    #[test]
    fn source_model_is_not_validated() {
        // Model is not an identity gate; source model is used only for pinning.
        let source = make_source("general-purpose", None, Some("grok-3"));
        let result = validate_resume_identity("general-purpose", None, &source);
        assert!(result.is_ok());
    }

    // ── Mismatching cases ────────────────────────────────────────

    #[test]
    fn type_mismatch_rejected() {
        let source = make_source("general-purpose", None, None);
        let result = validate_resume_identity("explore", None, &source);
        assert!(matches!(
            result,
            Err(ResumeValidationError::TypeMismatch { .. })
        ));
        let err = result.unwrap_err();
        assert!(err.to_string().contains("explore"));
        assert!(err.to_string().contains("general-purpose"));
    }

    #[test]
    fn persona_mismatch_rejected() {
        let source = make_source("general-purpose", Some("implementer"), None);
        let result = validate_resume_identity("general-purpose", Some("reviewer"), &source);
        assert!(matches!(
            result,
            Err(ResumeValidationError::PersonaMismatch { .. })
        ));
        let err = result.unwrap_err();
        assert!(err.to_string().contains("reviewer"));
    }

    #[test]
    fn persona_requested_but_source_had_none() {
        let source = make_source("general-purpose", None, None);
        let result = validate_resume_identity("general-purpose", Some("implementer"), &source);
        assert!(matches!(
            result,
            Err(ResumeValidationError::PersonaMismatch { .. })
        ));
    }

    // ── Validation order ─────────────────────────────────────────

    #[test]
    fn type_mismatch_checked_before_persona() {
        let source = make_source("general-purpose", Some("impl"), None);
        let result = validate_resume_identity("explore", Some("reviewer"), &source);
        assert!(matches!(
            result,
            Err(ResumeValidationError::TypeMismatch { .. })
        ));
    }
}
