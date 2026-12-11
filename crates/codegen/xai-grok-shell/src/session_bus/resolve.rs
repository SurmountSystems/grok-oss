//! Pure session-bus name matchers (`grok-oss bus resolve NAME`).
//!
//! Input is a query plus matcher rows assembled from the live registry
//! (`xai_grok_active_sessions::ActiveSession`) and on-disk `summary.json`
//! title fields. This type is not a second registry.
//!
//! After `/rename`, the live registry `title` can still hold the old name
//! until the next session register, the next turn start, or a global pause
//! toggle copies `summary.json` into the registry. There is no heartbeat
//! interval. `generated_title` and `session_summary` come from
//! `summary.json` and can already hold the new name while the registry
//! row lags. Querying the new name hits [`MatchedField::GeneratedTitle`];
//! querying the old name still hits [`MatchedField::RegistryTitle`].
//!
//! Match order: exact session id (always wins, never ambiguous); then
//! case-insensitive exact title-like fields; then unique prefix; then
//! unique substring; then unique session-id prefix. Title-like field
//! order is registry title, `generated_title`, `session_summary`, cwd
//! basename. Empty registry title falls through. Several matching
//! sessions is [`ResolveError::Ambiguous`] listing each id, field, and
//! value. This matcher does not apply `--resume` sole-manual-wins or
//! cwd-only resume scope.

use std::fmt;
use std::path::Path;

/// One live session the matcher may consider.
///
/// Fill `session_id`, `registry_title`, and `cwd` from
/// `ActiveSession`. Fill `generated_title` and `session_summary` from
/// that session's `summary.json`. Do not invent a parallel registry file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveSession {
    pub session_id: String,
    /// Live registry `ActiveSession.title`.
    ///
    /// After `/rename`, this can lag until the next session register, the
    /// next turn start, or a global pause toggle. See the module docs.
    pub registry_title: Option<String>,
    /// `summary.json` `generated_title`.
    pub generated_title: Option<String>,
    /// `summary.json` `session_summary`.
    pub session_summary: Option<String>,
    /// Live registry `ActiveSession.cwd`. The matcher uses the basename.
    pub cwd: String,
}

/// Which field produced a hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedField {
    SessionId,
    RegistryTitle,
    GeneratedTitle,
    SessionSummary,
    CwdBasename,
}

impl fmt::Display for MatchedField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::SessionId => "session id",
            Self::RegistryTitle => "registry title",
            Self::GeneratedTitle => "generated_title",
            Self::SessionSummary => "session_summary",
            Self::CwdBasename => "cwd basename",
        })
    }
}

/// One resolved session, or one row in an ambiguity listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveMatch {
    pub session_id: String,
    pub matched_field: MatchedField,
    pub matched_value: String,
}

/// No unique live session for the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    NotFound {
        query: String,
    },
    Ambiguous {
        query: String,
        matches: Vec<ResolveMatch>,
    },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { query } => {
                write!(f, "no live session matched {query:?}")
            }
            Self::Ambiguous { query, matches } => {
                write!(f, "several live sessions matched {query:?}:")?;
                for m in matches {
                    write!(
                        f,
                        "\n  {}  {}  {:?}",
                        m.session_id, m.matched_field, m.matched_value
                    )?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Resolve `query` to exactly one live session.
///
/// Exact session id always wins and is never ambiguous, even when the
/// query is also a title on other rows or a prefix of a longer id. Title
/// match is case-insensitive and ignores surrounding spaces. Field order
/// is registry title, then generated_title, then session_summary, then
/// cwd basename. After exact title, unique prefix, then unique substring,
/// then unique session-id prefix. Several matching sessions is
/// [`ResolveError::Ambiguous`] listing ids and the field that matched.
pub fn resolve_name(
    query: &str,
    sessions: &[ResolveSession],
) -> Result<ResolveMatch, ResolveError> {
    let needle = query.trim();
    if needle.is_empty() {
        return Err(ResolveError::NotFound {
            query: query.to_string(),
        });
    }

    if let Some(session) = sessions.iter().find(|s| s.session_id == needle) {
        return Ok(ResolveMatch {
            session_id: session.session_id.clone(),
            matched_field: MatchedField::SessionId,
            matched_value: session.session_id.clone(),
        });
    }

    let needle_key = needle.to_lowercase();
    for kind in [
        TitleMatchKind::Exact,
        TitleMatchKind::Prefix,
        TitleMatchKind::Substring,
    ] {
        if let Some(result) = unique_or_ambiguous(
            query,
            sessions
                .iter()
                .filter_map(|session| best_title_match(session, &needle_key, kind))
                .collect(),
        ) {
            return result;
        }
    }

    unique_or_ambiguous(
        query,
        sessions
            .iter()
            .filter_map(|session| session_id_prefix_match(session, &needle_key))
            .collect(),
    )
    .unwrap_or_else(|| {
        Err(ResolveError::NotFound {
            query: query.to_string(),
        })
    })
}

#[derive(Clone, Copy)]
enum TitleMatchKind {
    Exact,
    Prefix,
    Substring,
}

fn unique_or_ambiguous(
    query: &str,
    mut matches: Vec<ResolveMatch>,
) -> Option<Result<ResolveMatch, ResolveError>> {
    match matches.len() {
        0 => None,
        1 => matches.pop().map(Ok),
        _ => Some(Err(ResolveError::Ambiguous {
            query: query.to_string(),
            matches,
        })),
    }
}

fn best_title_match(
    session: &ResolveSession,
    needle_key: &str,
    kind: TitleMatchKind,
) -> Option<ResolveMatch> {
    for (matched_field, matched_value) in title_fields(session) {
        if field_matches(kind, needle_key, matched_value) {
            return Some(ResolveMatch {
                session_id: session.session_id.clone(),
                matched_field,
                matched_value: matched_value.to_string(),
            });
        }
    }
    None
}

fn session_id_prefix_match(session: &ResolveSession, needle_key: &str) -> Option<ResolveMatch> {
    if session.session_id.to_lowercase().starts_with(needle_key) {
        Some(ResolveMatch {
            session_id: session.session_id.clone(),
            matched_field: MatchedField::SessionId,
            matched_value: session.session_id.clone(),
        })
    } else {
        None
    }
}

fn title_fields(session: &ResolveSession) -> Vec<(MatchedField, &str)> {
    let mut fields = Vec::with_capacity(4);
    push_nonempty(
        &mut fields,
        MatchedField::RegistryTitle,
        session.registry_title.as_deref(),
    );
    push_nonempty(
        &mut fields,
        MatchedField::GeneratedTitle,
        session.generated_title.as_deref(),
    );
    push_nonempty(
        &mut fields,
        MatchedField::SessionSummary,
        session.session_summary.as_deref(),
    );
    let basename = Path::new(&session.cwd)
        .file_name()
        .and_then(|name| name.to_str());
    push_nonempty(&mut fields, MatchedField::CwdBasename, basename);
    fields
}

fn push_nonempty<'a>(
    fields: &mut Vec<(MatchedField, &'a str)>,
    field: MatchedField,
    value: Option<&'a str>,
) {
    if let Some(value) = value {
        if !value.trim().is_empty() {
            fields.push((field, value));
        }
    }
}

fn field_matches(kind: TitleMatchKind, needle_key: &str, value: &str) -> bool {
    let haystack = value.trim().to_lowercase();
    match kind {
        TitleMatchKind::Exact => haystack == needle_key,
        TitleMatchKind::Prefix => haystack.starts_with(needle_key),
        TitleMatchKind::Substring => haystack.contains(needle_key),
    }
}
