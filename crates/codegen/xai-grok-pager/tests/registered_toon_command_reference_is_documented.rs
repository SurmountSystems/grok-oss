//! Registered-docs pin for the session-bus TOON command reference (Step 9 S10).
//!
//! Live registrar is `USER_GUIDE` in `src/docs.rs` (extract writes `NN-*.md` from
//! that table). Enroll `28-session-bus.md` with a direct `include_str!` like
//! `27-grok-clone.md` so gazelle sees the path. This test is red until that
//! sibling of `17-sessions.md` exists with the required section order.

use xai_grok_pager::docs::USER_GUIDE;

/// Next managed user-guide number after `27-grok-clone.md`.
const TOON_COMMAND_REFERENCE: &str = "28-session-bus.md";

/// B1c addendum item 4 example `sessions` reply (two same-titled rows).
const B1C_SESSIONS_TOON: &str = "\
v: 1
sessions[2]{id,title,act_armed,binary_version,binary_built_at}:
  01JFOLDSESSION00000000000000,Grok OSS,false,1.0.44-c37ac0b8,2026-12-09T12:00:00Z
  01JFNEWSESSION00000000000000,Grok OSS,false,1.0.45-5e2ca35c,2026-12-10T18:00:00Z";

/// B1c addendum item 4 matching `connect <id>` reply (newer `binary_built_at`).
const B1C_CONNECT_TOON: &str = "\
v: 1
id: 01JFNEWSESSION00000000000000
act_armed: true
connected_client: elephant";

const REST_VERBS: &[&str] = &[
    "sessions",
    "resolve",
    "look",
    "expect",
    "score",
    "subagents",
    "transcript",
    "owns",
    "subscribe",
    "events_since",
    "bus_wait",
    "type",
    "key",
    "touch",
    "scroll",
    "interject",
    "queue",
    "wait",
    "plan",
    "approve",
    "deny",
];

const ERROR_CODES: &[&str] = &[
    "not_found",
    "ambiguous",
    "act_disabled",
    "not_armed",
    "preempted",
    "readonly",
    "peer_rejected",
    "bad_frame",
    "withheld",
];

fn user_guide_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("docs")
        .join("user-guide")
}

fn norm_heading(heading: &str) -> String {
    heading
        .trim()
        .trim_matches('`')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn is_connect_heading(heading: &str) -> bool {
    let n = norm_heading(heading);
    if n.starts_with("connect an elephant") {
        return false;
    }
    n == "connect" || n.starts_with("connect ") || n.contains("bus connect")
}

fn is_disconnect_heading(heading: &str) -> bool {
    let n = norm_heading(heading);
    n == "disconnect" || n.starts_with("disconnect") || n.contains("bus disconnect")
}

fn is_errors_heading(heading: &str) -> bool {
    let n = norm_heading(heading);
    n == "errors" || n == "error codes" || n.starts_with("error")
}

fn level2_headings(markdown: &str) -> Vec<(usize, String)> {
    markdown
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let rest = line.strip_prefix("## ")?;
            if rest.starts_with('#') {
                return None;
            }
            Some((i, rest.trim().to_string()))
        })
        .collect()
}

fn join_lines(lines: &[&str], start: usize, end: usize) -> String {
    let end = end.min(lines.len());
    let start = start.min(end);
    lines.get(start..end).unwrap_or(&[]).join("\n")
}

fn require_in_order(haystack: &str, needles: &[&str], where_: &str) {
    let mut from = 0usize;
    let mut previous = "<start of section>";
    for needle in needles {
        let rest = haystack.get(from..).unwrap_or("");
        match rest.find(needle) {
            Some(rel) => {
                from += rel + needle.len();
                previous = needle;
            }
            None => panic!(
                "{where_}: missing `{needle}` after `{previous}`. \
                 Section order is connect, disconnect, rest of verbs, errors, \
                 then \"Connect an elephant.\" Copy B1c addendum item 4 TOON \
                 examples exactly."
            ),
        }
    }
}

fn collapsed_no_ticks(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '`')
        .collect::<String>()
        .to_ascii_lowercase()
}

#[test]
fn registered_toon_command_reference_is_documented() {
    let guide_dir = user_guide_dir();
    let sessions = guide_dir.join("17-sessions.md");
    assert!(
        sessions.is_file(),
        "17-sessions.md must exist so the TOON command reference can sit next to it"
    );

    let path = guide_dir.join(TOON_COMMAND_REFERENCE);
    assert!(
        path.is_file(),
        "missing {}; write the TOON command reference next to 17-sessions.md \
         (same docs/user-guide family, next managed number after 27-grok-clone.md)",
        path.display()
    );

    let content = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("failed to read {}: {e}", path.display());
    });
    assert!(
        content.starts_with('#'),
        "{TOON_COMMAND_REFERENCE} must start with a markdown header"
    );

    let enrolled = USER_GUIDE
        .iter()
        .find(|d| d.filename == TOON_COMMAND_REFERENCE);
    let enrolled = enrolled.unwrap_or_else(|| {
        panic!(
            "{TOON_COMMAND_REFERENCE} must be enrolled in USER_GUIDE in \
             crates/codegen/xai-grok-pager/src/docs.rs (direct include_str! like \
             27-grok-clone.md so gazelle sees the path)"
        )
    });
    assert_eq!(
        enrolled.content, content,
        "USER_GUIDE content for {TOON_COMMAND_REFERENCE} must match the on-disk file"
    );
    assert!(
        enrolled.title.contains("TOON") || enrolled.title.contains("Session Bus"),
        "USER_GUIDE title for {TOON_COMMAND_REFERENCE} must name the TOON command \
         reference or Session Bus, found {:?}",
        enrolled.title
    );

    let lines: Vec<&str> = content.lines().collect();
    let headings = level2_headings(&content);
    assert!(
        headings.len() >= 5,
        "{TOON_COMMAND_REFERENCE} needs ## headings in order: Connect, Disconnect, \
         rest of verbs, Errors, then \"Connect an elephant.\" (found {})",
        headings.len()
    );

    let first = headings
        .first()
        .expect("TOON command reference needs a first ## heading");
    assert!(
        is_connect_heading(&first.1),
        "first ## heading must be Connect, found {:?}",
        first.1
    );

    let second = headings
        .get(1)
        .expect("TOON command reference needs a Disconnect ## heading");
    assert!(
        is_disconnect_heading(&second.1),
        "second ## heading must be Disconnect, found {:?}",
        second.1
    );

    let last = headings
        .last()
        .expect("TOON command reference needs a last ## heading");
    assert_eq!(
        last.1, "Connect an elephant.",
        "last ## heading must be exactly \"Connect an elephant.\""
    );

    let errors = headings
        .get(headings.len() - 2)
        .expect("TOON command reference needs an Errors ## heading before the elephant");
    assert!(
        is_errors_heading(&errors.1),
        "second-to-last ## heading must be Errors, found {:?}",
        errors.1
    );

    let rest_heading = headings.get(2).expect(
        "TOON command reference must document the rest of the verbs between \
         Disconnect and Errors",
    );
    assert!(
        !is_errors_heading(&rest_heading.1) && !is_connect_heading(&rest_heading.1),
        "third ## heading must start the rest of the verbs, found {:?}",
        rest_heading.1
    );

    let connect_body = join_lines(&lines, first.0 + 1, second.0);
    let disconnect_body = join_lines(&lines, second.0 + 1, rest_heading.0);
    let rest_body = join_lines(&lines, rest_heading.0, errors.0);
    let errors_body = join_lines(&lines, errors.0 + 1, last.0);
    let elephant_body = join_lines(&lines, last.0 + 1, lines.len());

    assert!(
        connect_body.contains("grok-oss bus connect"),
        "Connect section must document `grok-oss bus connect`"
    );
    assert!(
        connect_body.contains("--client"),
        "Connect section must document `--client`"
    );
    assert!(
        disconnect_body.contains("grok-oss bus disconnect"),
        "Disconnect section must document `grok-oss bus disconnect`"
    );

    for verb in REST_VERBS {
        let token = format!("`{verb}`");
        assert!(
            rest_body.contains(&token),
            "rest-of-verbs section (between Disconnect and Errors) must document {token}"
        );
    }

    for code in ERROR_CODES {
        let token = format!("`{code}`");
        assert!(
            errors_body.contains(&token),
            "Errors section must document {token}"
        );
    }

    require_in_order(
        &elephant_body,
        &[
            "[bus]",
            "allow_act = true",
            "allow_approve = true",
            "bus sessions",
            "uses its own name",
            "Grok OSS",
            "binary_built_at",
            "asks the operator",
            B1C_SESSIONS_TOON,
            B1C_CONNECT_TOON,
            "bus connect NAME --client NAME",
            "GROK_BUS_CLIENT",
            "status bar",
            "magenta",
            "◉ <client>",
            "500 ms",
            "same key twice within 2 seconds",
            "takes control back",
            "clears the status bar",
            "bus disconnect NAME",
            "/connect-session",
        ],
        "Connect an elephant.",
    );

    assert!(
        collapsed_no_ticks(&elephant_body).contains("neveredit~/.grok/config.toml"),
        "Connect an elephant. must say never edit ~/.grok/config.toml"
    );
    assert!(
        elephant_body.contains("v: 1"),
        "Connect an elephant. must include example TOON replies"
    );
}

#[test]
fn session_bus_guide_does_not_say_connecting_is_the_arm() {
    const GUIDE: &str = include_str!("../docs/user-guide/28-session-bus.md");
    assert!(
        !GUIDE.contains("Connecting is the arm"),
        "28-session-bus.md must not say Connecting is the arm"
    );
    let last = GUIDE
        .lines()
        .rfind(|line| line.starts_with("## "))
        .expect("28-session-bus.md has a ## heading");
    assert_eq!(
        last, "## Connect an elephant.",
        "last ## heading must stay exactly Connect an elephant."
    );
}
