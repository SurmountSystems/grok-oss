//! Red tests for session-bus `resolve_name` matchers.
//!
//! Owed outcome: `resolve_name` returns exactly one live session, or an
//! error that lists several matches, or not-found. Product matching is
//! not in the tree yet. These tests must fail until the impl lands.
//!
//! After `/rename`, the live registry title can lag until the next
//! session register, the next turn start, or a global pause toggle.
//! `generated_title` / `session_summary` come from `summary.json` and
//! can already hold the new name. The matcher must not pretend the
//! registry row is always current.

use xai_grok_shell::session_bus::resolve::{
    MatchedField, ResolveError, ResolveMatch, ResolveSession, resolve_name,
};

fn session(
    id: &str,
    registry_title: Option<&str>,
    generated_title: Option<&str>,
    session_summary: Option<&str>,
    cwd: &str,
) -> ResolveSession {
    ResolveSession {
        session_id: id.to_string(),
        registry_title: registry_title.map(str::to_string),
        generated_title: generated_title.map(str::to_string),
        session_summary: session_summary.map(str::to_string),
        cwd: cwd.to_string(),
    }
}

fn assert_hit(
    query: &str,
    sessions: &[ResolveSession],
    session_id: &str,
    field: MatchedField,
    value: &str,
) {
    let hit = resolve_name(query, sessions)
        .unwrap_or_else(|err| panic!("expected unique match for {query:?}, got {err:?}"));
    assert_eq!(
        hit,
        ResolveMatch {
            session_id: session_id.to_string(),
            matched_field: field,
            matched_value: value.to_string(),
        },
        "unique resolve for {query:?}"
    );
}

fn assert_ambiguous(
    query: &str,
    sessions: &[ResolveSession],
    expected: &[(&str, MatchedField, &str)],
) {
    let err = resolve_name(query, sessions).expect_err("several matches must error, not pick one");
    let listed = err.to_string();
    let ResolveError::Ambiguous {
        query: got_query,
        matches,
    } = &err
    else {
        panic!("expected Ambiguous for {query:?}, got {err:?}");
    };
    assert_eq!(got_query, query, "ambiguity error must echo the query");
    let got: Vec<(&str, MatchedField, &str)> = matches
        .iter()
        .map(|m| {
            (
                m.session_id.as_str(),
                m.matched_field,
                m.matched_value.as_str(),
            )
        })
        .collect();
    for (id, field, value) in expected {
        assert!(
            got.iter().any(|(got_id, got_field, got_value)| got_id == id
                && got_field == field
                && got_value == value),
            "ambiguity listing must include {id} {field:?} {value:?}, got {matches:?}"
        );
    }
    assert_eq!(
        matches.len(),
        expected.len(),
        "ambiguity listing length: {matches:?}"
    );
    for (id, _, _) in expected {
        assert!(
            listed.contains(id),
            "ambiguity Display must list {id}: {listed}"
        );
    }
}

/// Unique registry title matches ignoring letter case and surrounding
/// spaces. Two live sessions with that title is an error that lists both
/// ids and the field that matched. An exact session id match always wins
/// and is never ambiguous, even when titles also match the same string.
///
/// Bus `resolve NAME` also uses unique title prefix, then unique
/// substring, then session-id prefix when exact title does not hit
/// (plan elephant table). Several of those is the same listing error.
#[test]
fn bus_resolve_matches_title_case_insensitively_and_errors_on_ambiguity() {
    let alpha = session("sess-alpha", Some("Grok OSS"), None, None, "/tmp/alpha-cwd");
    let pager = session("sess-pager", Some("Pager"), None, None, "/tmp/pager-cwd");
    let unique = [alpha.clone(), pager.clone()];

    assert_hit(
        "GROK OSS",
        &unique,
        "sess-alpha",
        MatchedField::RegistryTitle,
        "Grok OSS",
    );
    assert_hit(
        "grok oss",
        &unique,
        "sess-alpha",
        MatchedField::RegistryTitle,
        "Grok OSS",
    );
    assert_hit(
        "  Grok OSS  ",
        &unique,
        "sess-alpha",
        MatchedField::RegistryTitle,
        "Grok OSS",
    );

    let bravo = session("sess-bravo", Some("grok oss"), None, None, "/tmp/bravo-cwd");
    let dup = [alpha.clone(), bravo.clone()];
    assert_ambiguous(
        "Grok OSS",
        &dup,
        &[
            ("sess-alpha", MatchedField::RegistryTitle, "Grok OSS"),
            ("sess-bravo", MatchedField::RegistryTitle, "grok oss"),
        ],
    );

    // Exact session id always wins and is never ambiguous (B1c addendum).
    // CLI connect-by-id is B1c; the matcher must accept id now.
    let id_and_dup_titles = [
        session(
            "sess-alpha",
            Some("sess-alpha"),
            None,
            None,
            "/tmp/alpha-cwd",
        ),
        session(
            "sess-bravo",
            Some("sess-alpha"),
            None,
            None,
            "/tmp/bravo-cwd",
        ),
    ];
    assert_hit(
        "sess-alpha",
        &id_and_dup_titles,
        "sess-alpha",
        MatchedField::SessionId,
        "sess-alpha",
    );

    let gold = session(
        "sess-gold",
        Some("Goldfish Alpha"),
        None,
        None,
        "/tmp/gold-cwd",
    );
    let other = session("sess-other", Some("Pager"), None, None, "/tmp/other-cwd");
    assert_hit(
        "goldfish",
        &[gold.clone(), other.clone()],
        "sess-gold",
        MatchedField::RegistryTitle,
        "Goldfish Alpha",
    );

    let goldberg = session("sess-berg", Some("Goldberg"), None, None, "/tmp/berg-cwd");
    assert_ambiguous(
        "gold",
        &[gold, goldberg],
        &[
            ("sess-gold", MatchedField::RegistryTitle, "Goldfish Alpha"),
            ("sess-berg", MatchedField::RegistryTitle, "Goldberg"),
        ],
    );

    let prefix_id = [
        session("sess-alpha", Some("Pager"), None, None, "/tmp/a"),
        session("sess-bravo", Some("Other"), None, None, "/tmp/b"),
    ];
    assert_hit(
        "sess-al",
        &prefix_id,
        "sess-alpha",
        MatchedField::SessionId,
        "sess-alpha",
    );

    let miss = resolve_name("no such session", &unique)
        .expect_err("an unmatched query must error, not succeed");
    assert!(
        matches!(miss, ResolveError::NotFound { .. }),
        "unmatched query must be NotFound, got {miss:?}"
    );
}

/// When the live registry title is missing or does not match, fall
/// through generated_title, then session_summary, then cwd basename.
/// Several sessions that match via those fields still error and list
/// them.
///
/// After `/rename`, `summary.json` can already hold the new
/// `generated_title` while the registry title is still the old name
/// until the next register, turn start, or global pause toggle.
#[test]
fn bus_resolve_falls_back_to_summary_generated_title_then_cwd_basename() {
    let generated_only = session(
        "sess-gen",
        None,
        Some("Generated Goldfish"),
        Some("ignored summary"),
        "/tmp/not-this",
    );
    assert_hit(
        "generated goldfish",
        std::slice::from_ref(&generated_only),
        "sess-gen",
        MatchedField::GeneratedTitle,
        "Generated Goldfish",
    );

    let summary_only = session(
        "sess-sum",
        None,
        None,
        Some("Summary Goldfish"),
        "/tmp/not-this",
    );
    assert_hit(
        "SUMMARY GOLDFISH",
        std::slice::from_ref(&summary_only),
        "sess-sum",
        MatchedField::SessionSummary,
        "Summary Goldfish",
    );

    let cwd_only = session("sess-cwd", None, None, None, "/tmp/bus-goldfish");
    assert_hit(
        "bus-goldfish",
        std::slice::from_ref(&cwd_only),
        "sess-cwd",
        MatchedField::CwdBasename,
        "bus-goldfish",
    );
    assert_hit(
        "BUS-GOLDFISH",
        std::slice::from_ref(&cwd_only),
        "sess-cwd",
        MatchedField::CwdBasename,
        "bus-goldfish",
    );

    let empty_registry_title = session(
        "sess-empty-title",
        Some(""),
        Some("From Generated"),
        None,
        "/tmp/empty-title",
    );
    assert_hit(
        "from generated",
        &[empty_registry_title],
        "sess-empty-title",
        MatchedField::GeneratedTitle,
        "From Generated",
    );

    let registry_misses = session(
        "sess-stale",
        Some("Old Name"),
        Some("New Name"),
        None,
        "/tmp/stale",
    );
    assert_hit(
        "new name",
        std::slice::from_ref(&registry_misses),
        "sess-stale",
        MatchedField::GeneratedTitle,
        "New Name",
    );
    assert_hit(
        "old name",
        std::slice::from_ref(&registry_misses),
        "sess-stale",
        MatchedField::RegistryTitle,
        "Old Name",
    );

    let both_title_fields = session(
        "sess-both",
        Some("Registry Hit"),
        Some("Registry Hit extra"),
        None,
        "/tmp/both",
    );
    assert_hit(
        "registry hit",
        &[both_title_fields],
        "sess-both",
        MatchedField::RegistryTitle,
        "Registry Hit",
    );

    let via_title = session(
        "sess-via-title",
        Some("Shared Name"),
        None,
        None,
        "/tmp/via-title",
    );
    let via_generated = session(
        "sess-via-generated",
        None,
        Some("Shared Name"),
        None,
        "/tmp/via-generated",
    );
    assert_ambiguous(
        "shared name",
        &[via_title, via_generated],
        &[
            ("sess-via-title", MatchedField::RegistryTitle, "Shared Name"),
            (
                "sess-via-generated",
                MatchedField::GeneratedTitle,
                "Shared Name",
            ),
        ],
    );
}

/// Exact session id match short-circuits titles. Same contract as the
/// id cases in `bus_resolve_matches_title_case_insensitively_and_errors_on_ambiguity`.
/// Plan Step 5 did not name this function. The matcher must still accept
/// id now (B1c addendum).
#[test]
fn bus_resolve_exact_session_id_always_wins_and_is_never_ambiguous() {
    let short = session("abc", Some("abcdef"), None, None, "/tmp/short");
    let longer = session("abcdef", Some("abc"), None, None, "/tmp/longer");
    assert_hit(
        "abc",
        &[short, longer],
        "abc",
        MatchedField::SessionId,
        "abc",
    );
}
