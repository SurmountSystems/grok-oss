//! Registered-docs pin for the session-bus TOON command reference (Step 9 S10).
//!
//! Live registrar is `USER_GUIDE` in `src/docs.rs` (extract writes `NN-*.md` from
//! that table). Enroll `28-session-bus.md` with a direct `include_str!` like
//! `27-grok-clone.md` so gazelle sees the path. This test is red until that
//! sibling of `17-sessions.md` exists with the required section order, including
//! Stream F look `--depth`, wait `--state` / `--timeout`, plan ULID fallback,
//! and MCP look depth / subagents objects / wait state (no new MCP tool names).
//! Worked `look --depth 2` and `subagents` TOON examples must include a concrete
//! L3 descendant row plus a `bg_commands` table, not only an L2-shaped template.
//! Stream E: every registered command mentions `--format` and `--verbosity`,
//! and `look` / `subagents` also mention `--depth`. Quiet/full fields, JSON
//! shape, newline keep, live transcript turns, and error codes `text_too_large`,
//! `transcript_too_large`, and `unknown_turn` must stay documented.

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
    "screen",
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
    "text_too_large",
    "transcript_too_large",
    "look_too_large",
    "unknown_turn",
    "no_session",
    "no_transcript",
];

/// CLI `grok-oss bus` verbs plus MCP `bus_wait`. Each must name `--format` and
/// `--verbosity` on one line. `look` and `subagents` also name `--depth`.
const FORMAT_VERBOSITY_COMMANDS: &[&str] = &[
    "connect",
    "disconnect",
    "sessions",
    "resolve",
    "look",
    "screen",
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

/// Only these two registered commands take `--depth`.
const DEPTH_COMMANDS: &[&str] = &["look", "subagents"];

/// Look `state` tokens, including Stream F `children_running`.
const LOOK_STATE_TOKENS: &[&str] = &[
    "idle",
    "thinking",
    "tool_running",
    "plan_ready",
    "children_running",
];

/// CLI `--depth` 1 / 2 and `bus subagents` descendant table header.
const DESCENDANTS_TOON_HEADER: &str = "descendants[<n>]{id,layer,parent,state,tool,elapsed}:";

/// Concrete or template descendants header keys (worked examples use `descendants[2]{...}`).
const DESCENDANTS_TOON_KEYS: &str = "{id,layer,parent,state,tool,elapsed}:";

/// Background command table header (same CLI `--depth` 1 / 2 and `bus subagents`).
const BG_COMMANDS_TOON_HEADER: &str = "bg_commands[<n>]{owner,command,elapsed}:";

/// Concrete or template bg_commands header keys (worked examples use `bg_commands[1]{...}`).
const BG_COMMANDS_TOON_KEYS: &str = "{owner,command,elapsed}:";

/// Frozen L3 descendant template row. Elapsed is whole seconds.
const L3_DESCENDANT_TEMPLATE_ROW: &str = "<id>,L3,<parent>,thinking,<tool>,12";

/// TOON layer cell for an L3 descendant row (not prose "L2 and L3").
const L3_LAYER_CELL: &str = ",L3,";

/// Lines of prose immediately above a fence that still count as "near" the TOON.
const TOON_EXAMPLE_NEAR_PREFIX_LINES: usize = 8;

/// `bus subagents` nested-socket note after `n:` and both tables.
const NESTED_NO_SOCKET_NOTE: &str = "note: nested L2 and L3 agents have no socket of their own";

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

fn contains_in_order(haystack: &str, needles: &[&str]) -> bool {
    let mut from = 0usize;
    for needle in needles {
        let rest = haystack.get(from..).unwrap_or("");
        match rest.find(needle) {
            Some(rel) => from += rel + needle.len(),
            None => return false,
        }
    }
    true
}

/// Opening ``` fences in `markdown`, each with up to `prefix_lines` of prose above.
fn fenced_blocks_with_prefix(markdown: &str, prefix_lines: usize) -> Vec<(String, String)> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("```") {
            let open = i;
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                body.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let prefix_start = open.saturating_sub(prefix_lines);
            out.push((lines[prefix_start..open].join("\n"), body.join("\n")));
            continue;
        }
        i += 1;
    }
    out
}

/// `look --depth 2` or `grok-oss bus look --depth 2`, including `bus look SESSION --depth 2`.
/// Markdown table rows that mention both `look` and `--depth 2` in notes do not count.
fn haystack_has_look_depth_2_command(haystack: &str) -> bool {
    haystack.contains("look --depth 2")
        || haystack.contains("grok-oss bus look --depth 2")
        || haystack.lines().any(|line| {
            let t = line.trim();
            if t.starts_with('|') {
                return false;
            }
            t.contains("--depth 2")
                && (t.contains("bus look") || t.contains("look --depth 2") || t.contains("`look`"))
        })
}

fn haystack_has_subagents_example_command(haystack: &str) -> bool {
    haystack.contains("grok-oss bus subagents") || haystack.contains("ok: subagents")
}

/// Concrete descendant row: `id,L3,parent,state,tool,elapsed` (elapsed whole seconds).
fn line_is_concrete_l3_descendant_row(line: &str) -> bool {
    let t = line.trim();
    if t.contains('<') || t.contains('>') {
        return false;
    }
    let parts: Vec<&str> = t.split(',').map(str::trim).collect();
    let elapsed = parts.last().copied().unwrap_or("");
    parts.len() >= 6
        && parts[1] == "L3"
        && elapsed.chars().all(|c| c.is_ascii_digit())
        && !elapsed.is_empty()
}

fn fence_has_l3_descendants_and_bg_commands(body: &str) -> bool {
    body.lines().any(line_is_concrete_l3_descendant_row)
        && contains_in_order(
            body,
            &[
                "descendants[",
                DESCENDANTS_TOON_KEYS,
                L3_LAYER_CELL,
                "bg_commands[",
                BG_COMMANDS_TOON_KEYS,
            ],
        )
}

fn fence_is_look_depth2_l3_example(prefix: &str, body: &str) -> bool {
    let near = format!("{prefix}\n{body}");
    haystack_has_look_depth_2_command(&near) && fence_has_l3_descendants_and_bg_commands(body)
}

fn fence_is_subagents_l3_example(prefix: &str, body: &str) -> bool {
    let near = format!("{prefix}\n{body}");
    haystack_has_subagents_example_command(&near) && fence_has_l3_descendants_and_bg_commands(body)
}

/// One line names the command token plus `--format` and `--verbosity`.
/// `look` and `subagents` must also name `--depth` on that line.
fn command_mentions_output_options(haystack: &str, verb: &str, depth: bool) {
    let token = format!("`{verb}`");
    let found = haystack.lines().any(|line| {
        line.contains(&token)
            && line.contains("--format")
            && line.contains("--verbosity")
            && (!depth || line.contains("--depth"))
    });
    assert!(
        found,
        "registered command `{verb}` must mention `--format` and `--verbosity`{} on one line",
        if depth { " and `--depth`" } else { "" }
    );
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
            "Ctrl+Shift+B",
            "takes control back",
            "clears the status bar",
            "bus disconnect NAME",
            "/disconnect",
            "/connect-session",
        ],
        "Connect an elephant.",
    );

    assert!(
        elephant_body.contains("Ctrl+Shift+B"),
        "Connect an elephant. must document Ctrl+Shift+B takeback"
    );
    assert!(
        elephant_body.contains("/disconnect"),
        "Connect an elephant. must document `/disconnect`"
    );
    assert!(
        elephant_body.contains("grok-oss bus disconnect")
            || disconnect_body.contains("grok-oss bus disconnect"),
        "Connect an elephant. takeback must document `grok-oss bus disconnect`"
    );
    assert!(
        !elephant_body.contains("same key twice within 2 seconds"),
        "Connect an elephant. must not require same key twice within 2 seconds"
    );

    assert!(
        collapsed_no_ticks(&elephant_body).contains("neveredit~/.grok/config.toml"),
        "Connect an elephant. must say never edit ~/.grok/config.toml"
    );
    assert!(
        elephant_body.contains("v: 1"),
        "Connect an elephant. must include example TOON replies"
    );

    // Stream F: look --depth, wait --state/--timeout, plan ULID, MCP fields.
    // Last ## heading and allow_act-before-allow_approve stay required above.
    for token in LOOK_STATE_TOKENS {
        let marked = format!("`{token}`");
        assert!(
            rest_body.contains(&marked) || rest_body.contains(*token),
            "rest-of-verbs look state tokens must include `{token}` \
             (idle, thinking, tool_running, plan_ready, children_running). \
             `children_running` is valid even without --depth"
        );
    }

    assert!(
        rest_body.contains("--depth"),
        "rest-of-verbs must document CLI `grok-oss bus look --depth N` \
         (flag `depth`, default 0)"
    );
    assert!(
        rest_body.contains("--depth 1"),
        "rest-of-verbs must document look `--depth 1` (L2 rows plus running \
         background shell commands for the L1 and those L2s)"
    );
    assert!(
        rest_body.contains("--depth 2"),
        "rest-of-verbs must document look `--depth 2` (L2 and L3 rows plus \
         running background shell commands for the L1 and those descendants)"
    );
    assert!(
        rest_body.contains("children_running"),
        "rest-of-verbs must name look state token `children_running`"
    );
    assert!(
        rest_body.contains("even without --depth") || rest_body.contains("without --depth"),
        "rest-of-verbs must say look state may be children_running even without --depth"
    );
    assert!(
        rest_body.contains("depth 0")
            || rest_body.contains("default 0")
            || rest_body.contains("no --depth")
            || rest_body.contains("without --depth"),
        "CLI look with no --depth / depth 0 must omit the descendants table \
         and the background command table"
    );
    assert!(
        rest_body.contains("omits")
            || rest_body.contains("does not print")
            || rest_body.contains("no descendants table"),
        "default look (no --depth / depth 0) does not print a descendants table \
         and does not print a background command table"
    );

    assert!(
        rest_body.contains(DESCENDANTS_TOON_HEADER),
        "rest-of-verbs must document descendant rows with keys id, layer, parent, \
         state, tool, elapsed as `{DESCENDANTS_TOON_HEADER}`"
    );
    assert!(
        rest_body.contains(BG_COMMANDS_TOON_HEADER),
        "rest-of-verbs must document background command rows with keys owner, \
         command, elapsed as `{BG_COMMANDS_TOON_HEADER}`"
    );
    assert!(
        rest_body.contains("elapsed"),
        "descendant and bg_commands tables must name field `elapsed`"
    );
    assert!(
        rest_body.contains("whole seconds"),
        "elapsed column is whole seconds"
    );
    assert!(
        rest_body.contains(NESTED_NO_SOCKET_NOTE),
        "bus subagents must print `{NESTED_NO_SOCKET_NOTE}` after n: and both tables"
    );

    assert!(
        rest_body.contains("--state"),
        "rest-of-verbs must document CLI `grok-oss bus wait --state` (flag `state`)"
    );
    assert!(
        rest_body.contains("--timeout"),
        "rest-of-verbs must document CLI `grok-oss bus wait --timeout` (field `timeout`)"
    );
    assert!(
        rest_body.contains("timeout"),
        "rest-of-verbs must name wait field `timeout`"
    );
    assert!(
        rest_body.contains("60 seconds"),
        "default wait timeout stays 60 seconds"
    );

    assert!(
        rest_body.contains("plan.md"),
        "rest-of-verbs must document `grok-oss bus plan` reading existing plan.md"
    );
    assert!(
        rest_body.contains("plan-<ULID>.md")
            || rest_body.contains("plan-<ulid>.md")
            || rest_body.contains("plan-<26 Crockford ULID>.md"),
        "rest-of-verbs must document `grok-oss bus plan` falling back to the newest \
         plan-<ULID>.md (26 Crockford ULID by ULID string / time order; do not mint)"
    );
    assert!(
        rest_body.contains("ULID") || rest_body.contains("ulid") || rest_body.contains("Crockford"),
        "plan fallback must name ULID (26 Crockford characters)"
    );

    let rest_collapsed = collapsed_no_ticks(&rest_body);
    assert!(
        rest_collapsed.contains("mcplook") && rest_body.contains("depth"),
        "rest-of-verbs must document MCP look depth (optional JSON number, default 0; \
         no new MCP tool names). Depth 0 omits both tables; depth 1 / 2 include the \
         same descendant and background command objects the CLI prints"
    );
    assert!(
        rest_body.contains("JSON number") || rest_collapsed.contains("jsonnumber"),
        "MCP look depth is an optional JSON number (default 0)"
    );
    assert!(
        rest_collapsed.contains("mcpsubagents")
            && (rest_body.contains("objects") || rest_body.contains("array of objects")),
        "rest-of-verbs must document MCP subagents objects (array of objects with \
         id, layer, parent, state, tool, elapsed, plus bg_commands as an array of \
         objects with owner, command, elapsed)"
    );
    assert!(
        (rest_collapsed.contains("mcpwait") || rest_collapsed.contains("mcpbus_wait"))
            && rest_body.contains("state"),
        "rest-of-verbs must document MCP wait state (optional string `state` on \
         bus_wait; same look-state wait as the CLI; no new MCP tool names)"
    );
    assert!(
        rest_body.contains("optional string") || rest_collapsed.contains("optionalstring"),
        "MCP wait / bus_wait `state` is an optional string"
    );

    // Stream F depth-2 worked examples: look --depth 2 and subagents must show
    // a concrete L3 descendant row plus a bg_commands table, not only the L2
    // template (`<id>,L2,<parent>,tool_running,<tool>,570`).
    assert!(
        rest_body.contains(L3_LAYER_CELL),
        "rest-of-verbs must include an L3 descendant TOON row with layer cell \
         `{L3_LAYER_CELL}` (frozen template `{L3_DESCENDANT_TEMPLATE_ROW}` and/or \
         a concrete id,L3,parent,state,tool,elapsed row). Elapsed is whole seconds. \
         Prose 'L2 and L3' is not a descendant row"
    );

    let fences = fenced_blocks_with_prefix(&rest_body, TOON_EXAMPLE_NEAR_PREFIX_LINES);
    let look_depth2 = fences.iter().enumerate().find_map(|(idx, (prefix, body))| {
        fence_is_look_depth2_l3_example(prefix, body).then_some(idx)
    });
    assert!(
        look_depth2.is_some(),
        "rest-of-verbs must include a worked `look --depth 2` (or \
         `grok-oss bus look --depth 2`) TOON example near a descendants table \
         `{DESCENDANTS_TOON_HEADER}` / `descendants[<n>]{{id,layer,parent,state,tool,elapsed}}:` \
         that has a concrete L3 row (`{L3_LAYER_CELL}`, not only an L2-shaped \
         template) and a `bg_commands` table `{BG_COMMANDS_TOON_HEADER}`. \
         `grok-oss bus look SESSION --depth 2` inside the fence is the same command"
    );

    let subagents_l3 = fences.iter().enumerate().find_map(|(idx, (prefix, body))| {
        fence_is_subagents_l3_example(prefix, body).then_some(idx)
    });
    assert!(
        subagents_l3.is_some(),
        "rest-of-verbs must include a `subagents` TOON example (`grok-oss bus \
         subagents` / `ok: subagents`) with the same tables: descendants including \
         a concrete L3 row (`{L3_LAYER_CELL}`) plus `{BG_COMMANDS_TOON_HEADER}` / \
         `bg_commands[<n>]{{owner,command,elapsed}}:`"
    );

    let look_idx = look_depth2.expect("look --depth 2 L3 example fence");
    let sub_idx = subagents_l3.expect("subagents L3 example fence");
    assert_ne!(
        look_idx, sub_idx,
        "worked `look --depth 2` L3 example and `subagents` L3 example must be \
         separate TOON blocks"
    );

    let look_body = &fences[look_idx].1;
    require_in_order(
        look_body,
        &[
            "descendants[",
            DESCENDANTS_TOON_KEYS,
            L3_LAYER_CELL,
            "bg_commands[",
            BG_COMMANDS_TOON_KEYS,
        ],
        "look --depth 2 worked TOON",
    );
    let sub_body = &fences[sub_idx].1;
    require_in_order(
        sub_body,
        &[
            "descendants[",
            DESCENDANTS_TOON_KEYS,
            L3_LAYER_CELL,
            "bg_commands[",
            BG_COMMANDS_TOON_KEYS,
        ],
        "subagents worked TOON",
    );

    // Stream E: every registered command names --format / --verbosity, and
    // look / subagents also name --depth. Quiet/full, JSON, reminder strip,
    // newline keep, and live transcript turns stay documented.
    for verb in REST_VERBS {
        assert!(
            FORMAT_VERBOSITY_COMMANDS.contains(verb),
            "REST_VERBS `{verb}` must stay in FORMAT_VERBOSITY_COMMANDS"
        );
    }
    for verb in FORMAT_VERBOSITY_COMMANDS {
        command_mentions_output_options(&content, verb, DEPTH_COMMANDS.contains(verb));
    }
    assert!(
        connect_body.contains("--format") && connect_body.contains("--verbosity"),
        "Connect section must document `--format` and `--verbosity`"
    );
    assert!(
        disconnect_body.contains("--format") && disconnect_body.contains("--verbosity"),
        "Disconnect section must document `--format` and `--verbosity`"
    );
    assert!(
        rest_body.contains("Look default is 0") && rest_body.contains("Subagents default is 2"),
        "look `--depth` default is 0 and subagents `--depth` default is 2"
    );
    assert!(
        rest_body.contains("Every other bus command takes format and verbosity only"),
        "every bus command other than look and subagents takes format and verbosity only"
    );

    require_in_order(
        &rest_body,
        &[
            "Quiet is a projection of what normal prints",
            "`sessions`: `id`",
            "`look`: `state`, turn ids, descendant ids with `layer` and `state`",
            "`subagents`: `id`, `layer`, `state`",
            "`transcript`: turn ids",
            "`plan`: plan path only",
            "`wait`: `ok` or `error` only",
            "`owns`: `layer` and `write_set`",
            "`resolve`: the resolved session id",
            "`subscribe`: `seq`",
            "`events_since`: `seq` and the event seq numbers",
            "`type`, `key`, `touch`, `interject`, `queue`, `connect`, `disconnect`, `scroll`, `approve`, `deny`: `ok` or `error` only",
            "`score` and `expect`: the verdict only",
        ],
        "quiet projection",
    );
    require_in_order(
        &rest_body,
        &[
            "full-length turn text",
            "started_at",
            "todos",
            "dirty_files",
            "Full `resolve`",
            "`subscribe`",
            "`owns`",
            "`wait`",
            "`events_since`",
            "exactly what normal prints",
        ],
        "full fields",
    );
    require_in_order(
        &rest_body,
        &[
            "one object",
            "same fields and rows",
            "valid JSON",
            "same error code",
        ],
        "JSON shape",
    );
    require_in_order(
        &rest_body,
        &[
            "Look turns no longer show",
            "<system-reminder>",
            "not a turn",
        ],
        "look reminder strip",
    );
    require_in_order(
        &rest_body,
        &["type --stdin", "interject", "queue", "keep newlines"],
        "type/interject/queue keep newlines",
    );
    require_in_order(
        &rest_body,
        &[
            "Empty `--since` returns every turn",
            "unknown_turn",
            "instead of `n: 0`",
        ],
        "transcript live turns",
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
