//! Pure subagent context source, effective runtime config, and resume identity validation.

use std::path::PathBuf;

/// How the child session's initial context was bootstrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextSource {
    /// Fresh session with no inherited history.
    New,
    /// Resumed from a previously completed peer subagent.
    Resumed,
}

/// Resolved effective runtime configuration for a child agent.
///
/// Precedence: explicit spawn-time override > role default > persona default > parent inheritance (None).
#[derive(Debug, Clone, Default)]
pub struct EffectiveRuntimeConfig {
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub capability_mode: Option<xai_tool_types::SubagentCapabilityMode>,
    pub persona: Option<String>,
    pub persona_instructions: Option<String>,
    pub role_prompt: Option<String>,
    pub role_prompt_warning: Option<String>,
    pub role_name: Option<String>,
    pub persona_error: Option<String>,
    pub isolation: xai_tool_types::SubagentIsolationMode,
}

/// Pure ACP-free source subagent specification for resume validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeSourceSpec {
    pub subagent_id: String,
    pub subagent_type: String,
    pub persona: Option<String>,
    pub model_id: Option<String>,
    pub child_cwd: String,
    pub worktree_path: Option<PathBuf>,
    pub snapshot_ref: Option<String>,
    pub child_session_id: String,
}

/// Resume identity validation errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResumeValidationError {
    /// The requested subagent_type differs from the source's type.
    #[error(
        "Cannot resume with subagent_type '{requested}': source subagent was '{source_value}'. \
         Resumed sessions must use the same subagent type as the source."
    )]
    TypeMismatch {
        requested: String,
        source_value: String,
    },

    /// The requested persona differs from the source's persona.
    #[error(
        "Cannot resume with persona '{requested}': source subagent used {source_value:?}. \
         Resumed sessions must use the same persona as the source."
    )]
    PersonaMismatch {
        requested: String,
        source_value: Option<String>,
    },
}

/// Validate resume identity fields directly without requiring a wrapper struct.
pub fn validate_resume_identity_fields(
    requested_type: &str,
    requested_persona: Option<&str>,
    source_type: &str,
    source_persona: Option<&str>,
) -> Result<(), ResumeValidationError> {
    if requested_type != source_type {
        return Err(ResumeValidationError::TypeMismatch {
            requested: requested_type.to_string(),
            source_value: source_type.to_string(),
        });
    }

    if let Some(persona) = requested_persona
        && source_persona != Some(persona)
    {
        return Err(ResumeValidationError::PersonaMismatch {
            requested: persona.to_string(),
            source_value: source_persona.map(str::to_owned),
        });
    }

    Ok(())
}

/// Validate resume identity against a [`ResumeSourceSpec`].
pub fn validate_resume_identity_spec(
    requested_type: &str,
    requested_persona: Option<&str>,
    source: &ResumeSourceSpec,
) -> Result<(), ResumeValidationError> {
    validate_resume_identity_fields(
        requested_type,
        requested_persona,
        &source.subagent_type,
        source.persona.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_validation_checks_type_then_persona() {
        assert!(validate_resume_identity_fields("explore", None, "explore", Some("p")).is_ok());
        assert!(matches!(
            validate_resume_identity_fields("explore", Some("a"), "general-purpose", Some("b")),
            Err(ResumeValidationError::TypeMismatch { .. })
        ));
        assert!(matches!(
            validate_resume_identity_fields("explore", Some("a"), "explore", Some("b")),
            Err(ResumeValidationError::PersonaMismatch { .. })
        ));
    }
}
