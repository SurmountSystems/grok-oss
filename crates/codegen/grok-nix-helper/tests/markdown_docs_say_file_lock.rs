//! Standing-docs contract: operator-facing Markdown says "file lock".
//! The File lock rule passages in AGENTS.md and FORK.md may still name
//! the forbidden word so they can teach it. `flock(1)` / `flock(2)` and
//! backticked identifiers stay.

macro_rules! repo_md {
    ($($rel:literal),* $(,)?) => {
        &[$( ($rel, include_str!(concat!("../../../../", $rel))) ),*]
    };
}

const FORK: &str = include_str!("../../../../FORK.md");
const AGENTS: &str = include_str!("../../../../AGENTS.md");
const RESIDUAL: &str = include_str!("../../../../RESIDUAL.md");
const UPSTREAM_FILTERS: &str = include_str!("../../../../doc/dev/upstream-regression-filters.md");

const DOC_DEV: &[(&str, &str)] = repo_md![
    "doc/dev/campaigns/interject-todos-closed-2026-07.md",
    "doc/dev/campaigns/operator-orchestration-2026-07.md",
    "doc/dev/research/ascii-scrub-assistant-2026-07-26.md",
    "doc/dev/research/btw-copy-followup-plan-trigger-2026-07-26.md",
    "doc/dev/research/ci-doctor-cmd-fail-2026-07-24.md",
    "doc/dev/research/ci-fail-30138899040-2026-07-24.md",
    "doc/dev/research/ci-fail-30138899040-fix-2026-07-24.md",
    "doc/dev/research/ci-fail-30139839732-python3-hermetic-2026-07-24.md",
    "doc/dev/research/cleared-todos-archive-2026-07-25.md",
    "doc/dev/research/console-team-business-usage-meter-2026-07-30.md",
    "doc/dev/research/ecma-doge-ansi8-2026-07-26.md",
    "doc/dev/research/execute-plan-no-worktree-2026-07-24.md",
    "doc/dev/research/flake-hermeticity-fix-2026-07-24.md",
    "doc/dev/research/flake-hermeticity-inventory-2026-07-24.md",
    "doc/dev/research/flake-hermeticity-path-probe-sites-2026-07-24.md",
    "doc/dev/research/flake-hermeticity-path-trace-2026-07-24.md",
    "doc/dev/research/fork-paths-hardening-2026-07-24.md",
    "doc/dev/research/git-recon-skill-created-2026-07-24.md",
    "doc/dev/research/host-skills-process-pin-2026-07-24.md",
    "doc/dev/research/local-ci-equivalence-docs-2026-07-24.md",
    "doc/dev/research/notes-channel-2026-07-24.md",
    "doc/dev/research/plan-approve-comment-related-ux-2026-07-24.md",
    "doc/dev/research/plan-approve-flush-fix-2026-07-24.md",
    "doc/dev/research/plan-approve-swallows-comment-2026-07-24.md",
    "doc/dev/research/plan-modal-softer-park-2026-07-26.md",
    "doc/dev/research/plan-pending-hijack-fix-2026-07-24.md",
    "doc/dev/research/process-docs-landed-2026-07-24.md",
    "doc/dev/research/process-pin-targets-2026-07-24.md",
    "doc/dev/research/python-to-rust-tools-2026-07-26.md",
    "doc/dev/research/queue-hold-background-subagents-2026-07-24.md",
    "doc/dev/research/recon-status-script-2026-07-24.md",
    "doc/dev/research/secure-key-failover-2026-07-26.md",
    "doc/dev/research/skill-pin-core-strategy-2026-07-24.md",
    "doc/dev/research/skill-pin-orchestrators-2026-07-24.md",
    "doc/dev/research/skill-pin-plan-review-design-2026-07-24.md",
    "doc/dev/research/skill-pin-user-guide-2026-07-24.md",
    "doc/dev/research/skills-survive-upstream-recon-2026-07-24.md",
    "doc/dev/research/skill-subagent-pin-inventory-2026-07-24.md",
    "doc/dev/research/skill-subagent-pin-source-text-2026-07-24.md",
    "doc/dev/research/task-tracking-worktree-plan-inventory-2026-07-24.md",
    "doc/dev/research/task-worktree-pins-2026-07-24.md",
    "doc/dev/research/todo-levels-product-2026-07-24.md",
    "doc/dev/research/todo-progress-fib-2026-07-26.md",
    "doc/dev/research/tools-self-improve-survival-2026-07-24.md",
    "doc/dev/research/trailing-ws-strip-2026-07-26.md",
    "doc/dev/research/udax-json-toon-2026-07-26.md",
    "doc/dev/research/ui-hide-header-ansi8-2026-07-26.md",
    "doc/dev/research/ulid-helper-2026-07-25.md",
    "doc/dev/research/usage-jsonl-2026-07-25.md",
    "doc/dev/research/where-skills-come-from-2026-07-24.md",
    "doc/dev/research/workflow-skill-git-recon-inventory-2026-07-24.md",
    "doc/dev/specs/doge-pure-8-colour-2026-07-26.md",
    "doc/dev/upstream-regression-filters.md",
];

/// Copied from `plans/bus-eyes-hardening.md` line 21. Spec 0016 is only
/// ever called Structured Hierarchical Subagents.
const OLD_0016_NICKNAME: &str = "Flock of Shepherds";

const NEEDLE: &[u8] = b"flock";

fn is_word_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn mask_inline_ticks(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_tick = false;
    for c in line.chars() {
        if c == '`' {
            in_tick = !in_tick;
            out.push(' ');
            continue;
        }
        if in_tick {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn allowed_syscall_or_command(lower: &str, start: usize, after: usize) -> bool {
    if start >= 6 && lower.as_bytes()[start - 6..start] == *b"libc::" {
        return true;
    }
    let rest = &lower[after..];
    rest.starts_with("(1)")
        || rest.starts_with("(2)")
        || rest.starts_with('(')
        || rest.starts_with(" command")
}

fn line_has_bare_word(line: &str) -> bool {
    let masked = mask_inline_ticks(line);
    let lower = masked.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + NEEDLE.len() <= bytes.len() {
        if &bytes[i..i + NEEDLE.len()] == NEEDLE {
            let before_ok = i == 0 || !is_word_char(bytes[i - 1]);
            let after = i + NEEDLE.len();
            let after_ok = after >= bytes.len() || !is_word_char(bytes[after]);
            if before_ok && after_ok && !allowed_syscall_or_command(&lower, i, after) {
                return true;
            }
            i = after;
            continue;
        }
        i += 1;
    }
    false
}

/// Drop the `### File lock` teaching section (matched by heading text, not line number).
fn without_file_lock_rule_section(text: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.trim() == "### File lock" {
            skipping = true;
            continue;
        }
        if skipping && line.starts_with("### ") {
            skipping = false;
        }
        if skipping {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn bare_hits(path: &str, text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let mut in_fence = false;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if line_has_bare_word(line) {
            hits.push(format!("{}:{}: {line}", path, idx + 1));
        }
    }
    hits
}

fn comment_lines(src: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for (idx, line) in src.lines().enumerate() {
        let n = idx + 1;
        let trimmed = line.trim_start();
        if in_block {
            out.push((n, line.to_string()));
            if trimmed.contains("*/") {
                in_block = false;
            }
            continue;
        }
        if trimmed.starts_with("/*") {
            out.push((n, line.to_string()));
            if !trimmed.contains("*/") {
                in_block = true;
            }
            continue;
        }
        if trimmed.starts_with("//") {
            out.push((n, line.to_string()));
            continue;
        }
        if let Some(slash) = line.find("//") {
            let before = &line[..slash];
            if before.ends_with(':') {
                continue;
            }
            out.push((n, line[slash..].to_string()));
        }
    }
    out
}

fn repo_root() -> Option<std::path::PathBuf> {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for _ in 0..8 {
        if p.join("justfile").is_file() && p.join("flake.nix").is_file() {
            return Some(p);
        }
        if !p.pop() {
            break;
        }
    }
    None
}

fn tracked(ext: &str) -> Option<Vec<std::path::PathBuf>> {
    let root = repo_root()?;
    let out = std::process::Command::new("git")
        .args(["ls-files", "-z", &format!("*.{ext}")])
        .current_dir(&root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        out.stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .filter_map(|p| String::from_utf8(p.to_vec()).ok())
            .map(|rel| root.join(rel))
            .collect(),
    )
}

fn fork_check_remote_window(fork: &str) -> &str {
    let start = fork
        .find("**`just check-remote`**")
        .expect("FORK.md two-host check-remote table row");
    let rest = &fork[start..];
    let end = rest
        .find("3b-remote-check")
        .map(|e| e + "3b-remote-check".len())
        .unwrap_or(rest.len().min(12000));
    &rest[..end]
}

#[test]
fn markdown_docs_do_not_say_the_bare_word_flock_outside_the_agents_rule_passage() {
    let fork_hits = bare_hits("FORK.md", &without_file_lock_rule_section(FORK));
    assert!(
        fork_hits.is_empty(),
        "FORK.md still has the bare word in running prose:\n{}",
        fork_hits.join("\n")
    );

    let agents_hits = bare_hits("AGENTS.md", &without_file_lock_rule_section(AGENTS));
    assert!(
        agents_hits.is_empty(),
        "AGENTS.md still has the bare word outside the File lock rule passage:\n{}",
        agents_hits.join("\n")
    );

    let residual_hits = bare_hits("RESIDUAL.md", RESIDUAL);
    assert!(
        residual_hits.is_empty(),
        "RESIDUAL.md still has the bare word:\n{}",
        residual_hits.join("\n")
    );

    let mut doc_hits = Vec::new();
    for (path, text) in DOC_DEV {
        doc_hits.extend(bare_hits(path, text));
    }
    assert!(
        doc_hits.is_empty(),
        "doc/dev Markdown still has the bare word:\n{}",
        doc_hits.join("\n")
    );

    let check_remote = fork_check_remote_window(FORK);
    assert!(
        check_remote.contains("file lock"),
        "file lock must appear in FORK.md around the two-host check-remote section"
    );

    let agents_rule = AGENTS
        .split("### File lock")
        .nth(1)
        .and_then(|rest| rest.split("### ").next())
        .expect("AGENTS.md File lock rule passage");
    assert!(
        agents_rule.contains("file lock"),
        "file lock must appear in AGENTS.md next to the rule passage"
    );

    assert!(
        RESIDUAL.contains("file lock"),
        "file lock must appear in RESIDUAL.md notes"
    );

    assert!(
        UPSTREAM_FILTERS.contains("file lock"),
        "file lock must appear in doc/dev/upstream-regression-filters.md"
    );
}

#[test]
fn markdown_prose_never_uses_the_bare_word_flock() {
    let Some(files) = tracked("md") else {
        eprintln!("skipping tracked Markdown walk: repo root not next to crate");
        return;
    };
    let mut hits = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("read {}: {e}", path.display());
        });
        let rel = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown.md");
        let body = if rel == "AGENTS.md" || rel == "FORK.md" {
            without_file_lock_rule_section(&text)
        } else {
            text
        };
        let label = path.to_string_lossy();
        hits.extend(bare_hits(&label, &body));
    }
    assert!(
        hits.is_empty(),
        "tracked Markdown still has the bare word outside backticks, flock(1)/flock(2), and the File lock rule passages:\n{}",
        hits.join("\n")
    );
}

#[test]
fn rust_comments_never_use_the_bare_word_flock() {
    let Some(files) = tracked("rs") else {
        eprintln!("skipping tracked Rust walk: repo root not next to crate");
        return;
    };
    let mut hits = Vec::new();
    for path in files {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "advisory_lock.rs" || name == "flock.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("read {}: {e}", path.display());
        });
        let label = path.to_string_lossy();
        for (n, comment) in comment_lines(&text) {
            if line_has_bare_word(&comment) {
                hits.push(format!("{label}:{n}: {comment}"));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "tracked Rust comments still have the bare word outside backticks and flock(1)/flock(2):\n{}",
        hits.join("\n")
    );
}

#[test]
fn markdown_never_uses_the_old_0016_nickname() {
    let Some(files) = tracked("md") else {
        eprintln!("skipping nickname walk: repo root not next to crate");
        return;
    };
    let mut hits = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("read {}: {e}", path.display());
        });
        for (idx, line) in text.lines().enumerate() {
            if line.contains(OLD_0016_NICKNAME) {
                hits.push(format!("{}:{}: {line}", path.display(), idx + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "spec 0016 informal nickname still appears; spec 0016 is only ever called Structured Hierarchical Subagents:\n{}",
        hits.join("\n")
    );
}
