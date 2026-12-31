//! Source contracts that used to live as justfile `#!/usr/bin/env bash`
//! recipes that only grepped justfile/flake. Isolated crate tests skip when
//! the repo root is not next to this crate (crane helperSrc). Quality
//! workspace nextest from the full tree proves these.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn repo_root() -> Option<PathBuf> {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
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

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn recipe_starts(line: &str, name: &str) -> bool {
    let t = line.trim_end();
    let Some(rest) = t.strip_prefix(name) else {
        return false;
    };
    rest.is_empty()
        || rest.starts_with(':')
        || rest.starts_with(' ')
        || rest.starts_with('\t')
        || rest.starts_with('*')
        || rest.starts_with('+')
}

fn looks_like_recipe_header(line: &str) -> bool {
    let t = line.trim_end();
    if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
        return false;
    }
    if t.starts_with(' ') || t.starts_with('\t') {
        return false;
    }
    let name = t.split([':', ' ', '\t']).next().unwrap_or("");
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && t.contains(':')
}

fn recipe_body(justfile: &str, name: &str) -> String {
    let mut out = String::new();
    let mut taking = false;
    for line in justfile.lines() {
        if taking {
            let t = line.trim_end();
            // Unindented non-empty lines are the next recipe, a [attribute],
            // or a comment that documents the next recipe. Blank lines stay
            // in the body (just shebang recipes use them between functions).
            if !t.is_empty() && !line.starts_with(' ') && !line.starts_with('\t') {
                break;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if recipe_starts(line, name) && looks_like_recipe_header(line) {
            taking = true;
            out.push_str(line);
            out.push('\n');
        }
    }
    assert!(taking, "justfile must define recipe {name}");
    out
}

fn recipe_defined(justfile: &str, name: &str) -> bool {
    justfile
        .lines()
        .any(|line| recipe_starts(line, name) && looks_like_recipe_header(line))
}

fn recipe_has_attr_before(justfile: &str, name: &str, attr: &str) -> bool {
    let mut saw = false;
    for line in justfile.lines() {
        let t = line.trim();
        if t == attr {
            saw = true;
            continue;
        }
        if recipe_starts(line, name) && looks_like_recipe_header(line) {
            return saw;
        }
        if looks_like_recipe_header(line) {
            saw = false;
        }
    }
    false
}

fn quality_src(root: &Path) -> String {
    let mut s = read(root, "flake.nix");
    s.push('\n');
    s.push_str(&read(root, "flake/workspace-quality.nix"));
    s.push('\n');
    s.push_str(&read(root, "flake/workspace-named-test.nix"));
    s
}

fn assert_jobs_helper_pins_80(src: &str, where_: &str) {
    assert!(
        src.contains("NIX_BUILD_CORES:-80"),
        "{where_} must default cargoJobs from NIX_BUILD_CORES to 80:\n{src}"
    );
    assert!(
        src.contains("cargoJobs=80"),
        "{where_} must fall back and pin cargoJobs to 80:\n{src}"
    );
    assert!(
        src.contains("\"$cargoJobs\" -gt 80")
            || src.contains("cargoJobs\" -gt 80")
            || src.contains("\"${cargoJobs}\" -gt 80"),
        "{where_}: when NIX_BUILD_CORES is greater than 80, cargo jobs stay capped at 80:\n{src}"
    );
    assert!(
        src.contains("\"$cargoJobs\" -le 80")
            || src.contains("cargoJobs\" -le 80")
            || src.contains("\"${cargoJobs}\" -le 80"),
        "{where_}: when NIX_BUILD_CORES is 80 or less (including 0, 1, and 2 through 79), cargo jobs must become 80:\n{src}"
    );
    assert!(
        (src.contains("\"$linkJobs\" -gt 80")
            || src.contains("linkJobs\" -gt 80")
            || src.contains("\"${linkJobs}\" -gt 80"))
            && src.contains("linkJobs=80"),
        "{where_} must cap linkJobs at 80:\n{src}"
    );
}

fn quality_gate_build_phase(quality_nix: &str) -> &str {
    let quality_block = quality_nix
        .split("workspace-cargo-quality = craneLib.mkCargoDerivation")
        .nth(1)
        .expect("flake/workspace-quality.nix must define workspace-cargo-quality");
    let start = quality_block
        .find("buildPhaseCargoCommand = ''")
        .expect("workspace-cargo-quality must set buildPhaseCargoCommand");
    let rest = &quality_block[start..];
    let end = rest
        .find("'';")
        .expect("workspace-cargo-quality buildPhaseCargoCommand must close");
    &rest[..end]
}

fn must_contain_at(hay: &str, needle: &str, what: &str) -> usize {
    hay.find(needle)
        .unwrap_or_else(|| panic!("quality buildPhase must include {what}: {needle}\n{hay}"))
}

fn skip_or_root() -> Option<PathBuf> {
    match repo_root() {
        Some(r) => Some(r),
        None => {
            eprintln!(
                "skipping justfile contracts: repo root not next to crate (isolated helperSrc)"
            );
            None
        }
    }
}

fn toml_bracket_list<'a>(src: &'a str, key: &str) -> &'a str {
    let start = src
        .find(key)
        .unwrap_or_else(|| panic!("Cargo.toml must contain {key}"));
    let rest = &src[start..];
    let open = rest
        .find('[')
        .unwrap_or_else(|| panic!("{key} must be a list"));
    let close = rest[open..]
        .find(']')
        .unwrap_or_else(|| panic!("{key} list must close"));
    &rest[open..=open + close]
}

fn toml_table_body(src: &str, name: &str) -> Option<String> {
    let header = format!("[{name}]");
    let header_sp = format!("{header} ");
    let mut taking = false;
    let mut out = String::new();
    for line in src.lines() {
        let t = line.trim();
        if taking {
            if t.starts_with('[') {
                break;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if t == header || t.starts_with(&header_sp) {
            taking = true;
        }
    }
    taking.then_some(out)
}

fn toml_key_is_false(body: &str, key: &str) -> bool {
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        let t = t.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        if k.trim() == key && v.trim() == "false" {
            return true;
        }
    }
    false
}

fn workspace_member_dirs(root: &Path, workspace_toml: &str) -> Vec<PathBuf> {
    let list = toml_bracket_list(workspace_toml, "members =");
    let inner = list.trim().trim_start_matches('[').trim_end_matches(']');
    let mut out = Vec::new();
    for part in inner.split(',') {
        let t = part.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let t = t.split('#').next().unwrap_or("").trim();
        let t = t.trim_matches('"').trim();
        if t.is_empty() {
            continue;
        }
        out.push(root.join(t));
    }
    out
}

fn lib_src_dir(crate_dir: &Path, manifest: &str) -> PathBuf {
    let Some(body) = toml_table_body(manifest, "lib") else {
        return crate_dir.join("src");
    };
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        let t = t.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        if k.trim() != "path" {
            continue;
        }
        let path = v.trim().trim_matches('"');
        if path.is_empty() {
            continue;
        }
        let full = crate_dir.join(path);
        if let Some(parent) = full.parent() {
            return parent.to_path_buf();
        }
    }
    crate_dir.join("src")
}

fn walk_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.path());
    for ent in ents {
        let p = ent.path();
        let name = ent.file_name();
        if p.is_dir() {
            if name == "target" || name == ".git" {
                continue;
            }
            walk_rs_files(&p, out);
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

fn strip_line_doc(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("///") {
        if rest.starts_with('/') {
            return None;
        }
        return Some(rest.strip_prefix(' ').unwrap_or(rest));
    }
    if let Some(rest) = trimmed.strip_prefix("//!") {
        return Some(rest.strip_prefix(' ').unwrap_or(rest));
    }
    None
}

fn strip_block_doc_open(trimmed: &str) -> Option<(&str, bool)> {
    if trimmed.starts_with("/***") {
        return None;
    }
    let rest = if let Some(r) = trimmed.strip_prefix("/**") {
        r
    } else {
        trimmed.strip_prefix("/*!")?
    };
    if let Some(idx) = rest.find("*/") {
        Some((rest[..idx].trim(), true))
    } else {
        Some((rest, false))
    }
}

fn push_block_doc_line(cur: &mut String, line: &str) {
    let t = line.trim_start();
    let t = t
        .strip_prefix('*')
        .map(|r| r.strip_prefix(' ').unwrap_or(r))
        .unwrap_or(t);
    cur.push_str(t);
    cur.push('\n');
}

fn rust_source_doc_markdown_blocks(src: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut cur = String::new();
    let mut in_block_doc = false;
    let flush = |cur: &mut String, blocks: &mut Vec<String>| {
        if !cur.is_empty() {
            blocks.push(std::mem::take(cur));
        }
    };
    for line in src.lines() {
        if in_block_doc {
            if let Some(idx) = line.find("*/") {
                push_block_doc_line(&mut cur, &line[..idx]);
                in_block_doc = false;
                flush(&mut cur, &mut blocks);
            } else {
                push_block_doc_line(&mut cur, line);
            }
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(rest) = strip_line_doc(trimmed) {
            cur.push_str(rest);
            cur.push('\n');
            continue;
        }
        if let Some((body, closed)) = strip_block_doc_open(trimmed) {
            in_block_doc = !closed;
            push_block_doc_line(&mut cur, body);
            if closed {
                flush(&mut cur, &mut blocks);
            }
            continue;
        }
        flush(&mut cur, &mut blocks);
    }
    flush(&mut cur, &mut blocks);
    blocks
}

fn rustdoc_info_tokens(info: &str) -> Vec<String> {
    info.split(|c: char| c == ',' || c.is_whitespace())
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect()
}

fn is_rustdoc_fence_attr(tok: &str) -> bool {
    matches!(
        tok,
        "ignore"
            | "should_panic"
            | "no_run"
            | "compile_fail"
            | "test_harness"
            | "standalone_crate"
            | "rust"
    ) || tok.starts_with("edition")
        || tok.starts_with("ignore-")
        || tok.starts_with("custom")
}

fn rustdoc_fence_is_runnable(info: &str) -> bool {
    let tokens = rustdoc_info_tokens(info);
    if let Some(first) = tokens.first() {
        if !is_rustdoc_fence_attr(first) {
            return false;
        }
    }
    for t in &tokens {
        if t == "ignore" || t.starts_with("ignore-") || t == "no_run" || t == "compile_fail" {
            return false;
        }
    }
    true
}

fn fence_marker(trimmed: &str) -> Option<(char, usize, &str)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let n = trimmed.chars().take_while(|c| *c == ch).count();
    if n < 3 {
        return None;
    }
    Some((ch, n, trimmed[n..].trim()))
}

fn markdown_runnable_rustdoc_fence_infos(md: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_fence: Option<(char, usize, bool, String)> = None;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if let Some((ch, n, runnable, info)) = in_fence.as_ref() {
            if let Some((close_ch, close_n, rest)) = fence_marker(trimmed) {
                if close_ch == *ch && close_n >= *n && rest.is_empty() {
                    if *runnable {
                        out.push(info.clone());
                    }
                    in_fence = None;
                    continue;
                }
            }
            continue;
        }
        if let Some((ch, n, info)) = fence_marker(trimmed) {
            in_fence = Some((ch, n, rustdoc_fence_is_runnable(info), info.to_string()));
        }
    }
    if let Some((_, _, true, info)) = in_fence {
        out.push(info);
    }
    out
}

fn rust_source_has_runnable_rustdoc_fence(src: &str) -> bool {
    rust_source_doc_markdown_blocks(src)
        .iter()
        .any(|md| !markdown_runnable_rustdoc_fence_infos(md).is_empty())
}

fn non_comment_lines(src: &str) -> Vec<&str> {
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

fn rustdocflags_mold_assignment(line: &str) -> bool {
    line.contains(r#"RUSTDOCFLAGS="-C link-arg=-fuse-ld=mold""#)
        || line.contains(r#"RUSTDOCFLAGS = "-C link-arg=-fuse-ld=mold""#)
}

fn rustdocflags_mold_next_to_rustflags(src: &str, where_: &str) {
    const MOLD: &str = "-C link-arg=-fuse-ld=mold";
    let lines: Vec<&str> = src.lines().collect();
    let mut found = false;
    for (i, line) in lines.iter().enumerate() {
        if !line.contains("RUSTDOCFLAGS") || !line.contains(MOLD) {
            continue;
        }
        found = true;
        assert!(
            rustdocflags_mold_assignment(line),
            "{where_} must set RUSTDOCFLAGS={MOLD:?} (quoted):\n{line}"
        );
        let lo = i.saturating_sub(3);
        let hi = (i + 3).min(lines.len().saturating_sub(1));
        let window = lines[lo..=hi].join("\n");
        assert!(
            window.contains("RUSTFLAGS") && window.contains(MOLD),
            "{where_} must export RUSTDOCFLAGS={MOLD:?} next to RUSTFLAGS:\n{window}"
        );
    }
    assert!(
        found,
        "{where_} must export RUSTDOCFLAGS=\"{MOLD}\" next to RUSTFLAGS"
    );
}

fn quality_doctest_command_line<'a>(src: &'a str, where_: &str) -> &'a str {
    let hits: Vec<&str> = src
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.starts_with('#')
                && !l.starts_with("echo ")
                && !l.starts_with("echo\t")
                && l.contains("cargo test")
                && l.contains("--doc")
        })
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "{where_} must run one cargo test --doc command, not {n}: {hits:?}",
        n = hits.len()
    );
    hits[0]
}

fn records_phase_wall(src: &str, phase: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    let p = phase.to_ascii_lowercase();
    if lower.contains(&format!("{p}_wall")) || lower.contains(&format!("wall_{p}")) {
        return true;
    }
    src.lines().any(|line| {
        let l = line.to_ascii_lowercase();
        l.contains("echo")
            && l.contains(&p)
            && (l.contains("wall=") || l.contains("wall:") || l.contains(" wall"))
    })
}

fn measures_wall_clock(src: &str) -> bool {
    src.contains("date +%s")
        || src.contains("EPOCHSECONDS")
        || src.contains("EPOCHREALTIME")
        || src.contains("$SECONDS")
        || src.contains("${SECONDS}")
}

#[test]
fn grep_only_justfile_contract_recipes_are_gone() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    for name in [
        "test-check-remote-quotes-quality-attr:",
        "test-test-remote-is-force-remote-nix:",
        "test-test-remote-runs-tests-not-no-run:",
        "test-check-remote-exports-nix-sshopts:",
    ] {
        assert!(
            !just.contains(name),
            "grep-only just recipe {name} must move into grok-nix-helper tests"
        );
        let extra = just
            .lines()
            .find(|l| l.starts_with("test-extra:"))
            .unwrap_or("");
        let slug = name.trim_end_matches(':');
        assert!(
            !extra.contains(slug),
            "test-extra must not list deleted grep-only recipe {slug}"
        );
    }
}

#[test]
fn just_test_clippy_lints_all_targets() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let clippy = recipe_body(&just, "test-clippy");
    assert!(
        clippy.contains("cargo clippy --workspace --all-targets --locked -- -D warnings"),
        "just test-clippy must lint --all-targets:\n{clippy}"
    );
    assert!(
        !clippy.contains("--manifest-path crates/codegen/cargo-mem-guard/Cargo.toml")
            && !clippy.contains("--manifest-path crates/codegen/grok-nix-helper/Cargo.toml"),
        "just test-clippy must not clippy members via --manifest-path; --workspace covers them:\n{clippy}"
    );
    assert!(
        !(clippy.contains("--lib --bins") && !clippy.contains("--all-targets")),
        "just test-clippy must not lint only --lib --bins:\n{clippy}"
    );
    let targets = recipe_body(&just, "test-clippy-targets");
    assert!(
        targets.contains("--all-targets"),
        "just test-clippy-targets must pass --all-targets:\n{targets}"
    );
}

#[test]
fn check_remote_quotes_quality_attr_and_nix_retry_uses_argv() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    assert!(
        remote.contains("GROK_NIX_FORCE_REMOTE=1"),
        "check-remote must set GROK_NIX_FORCE_REMOTE=1:\n{remote}"
    );
    assert!(
        remote.contains("git ls-files -z --cached --others --exclude-standard"),
        "check-remote must copy tracked and untracked source and skip gitignored paths:\n{remote}"
    );
    assert!(
        remote.contains("rsync -a --delete --exclude target"),
        "check-remote must rsync the filtered source and must not upload a Nix source archive:\n{remote}"
    );
    assert!(
        remote.contains("/home/nixbuilder/grok-oss-src"),
        "check-remote must build from the synced tree on the builder:\n{remote}"
    );
    assert!(
        !remote.contains("path:${snapshot}#workspace-cargo-quality"),
        "check-remote must not nix-build the local snapshot over ssh-ng:\n{remote}"
    );
    assert!(
        !remote.contains("#workspace-cargo-quality") && !remote.contains("nix build"),
        "check-remote must not nix-build #workspace-cargo-quality:\n{remote}"
    );
    assert!(
        remote.contains("CARGO_TARGET_DIR=/home/nixbuilder/grok-oss-target"),
        "check-remote must keep incremental cargo output on the builder:\n{remote}"
    );
    assert!(
        remote.contains("CARGO_INCREMENTAL=1"),
        "check-remote must set CARGO_INCREMENTAL=1:\n{remote}"
    );
    assert!(
        remote.contains("export NIX_ENFORCE_PURITY=0"),
        "check-remote must turn off the Nix linker purity check so objects can live outside a Nix build directory:\n{remote}"
    );
    assert!(
        !remote.contains("grok-oss-unwrapped-link"),
        "check-remote must keep the Nix cc wrapper so the link can open Scrt1.o:\n{remote}"
    );
    assert!(
        remote.contains("mkdir -p /home/nixbuilder/grok-oss-target"),
        "check-remote must create the builder target directory outside the synced tree:\n{remote}"
    );
    assert!(
        !remote.contains("zstd"),
        "check-remote must not zstd a cargo target:\n{remote}"
    );
    for line in remote.lines() {
        let t = line.trim();
        if t.starts_with('#') || !t.contains("rsync") {
            continue;
        }
        assert!(
            !t.contains("grok-oss-target"),
            "check-remote must not rsync the persistent target directory:\n{t}"
        );
        let mentions_target =
            t.contains(" target") || t.contains("/target") || t.contains("target/");
        if mentions_target {
            assert!(
                t.contains("--exclude target"),
                "check-remote must not rsync a target directory:\n{t}"
            );
        }
    }
    let fmt_at = remote
        .find("cargo fmt --all -- --check")
        .expect("check-remote fmt");
    let clippy_at = remote
        .find("cargo check --profile \"$CARGO_PROFILE\" --jobs \"$CARGO_BUILD_JOBS\" --workspace --all-targets --locked")
        .expect("check-remote clippy");
    let nextest_at = remote
        .find("cargo nextest run --workspace --locked")
        .expect("check-remote nextest");
    let doc_at = remote
        .find("workspace_run_make_jobserver cargo test --doc --locked")
        .expect("check-remote doctests");
    assert!(
        fmt_at < clippy_at && clippy_at < nextest_at && nextest_at < doc_at,
        "check-remote order is fmt, clippy, nextest, doctests:\n{remote}"
    );
    assert!(
        remote.contains("RUSTC_WORKSPACE_WRAPPER"),
        "check-remote clippy must set RUSTC_WORKSPACE_WRAPPER:\n{remote}"
    );
    assert!(
        remote.contains("nix develop 'path:/home/nixbuilder/grok-oss-src'"),
        "check-remote must take cargo, rustc, clippy, and nextest from the builder dev shell:\n{remote}"
    );
    assert!(
        !remote.contains("just ci")
            && !remote.contains("just test")
            && !remote.contains("just cargo-ci"),
        "check-remote must not run host just ci/test/cargo-ci:\n{remote}"
    );
    let retry = recipe_body(&just, "nix_retry");
    assert!(
        retry.contains("\"$@\""),
        "nix_retry must exec argv as \"$@\":\n{retry}"
    );
    let code = retry
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code.contains("grok_helper") && !code.contains("grok_nix_helper_bin"),
        "nix_retry must not trampoline through grok_helper / grok_nix_helper_bin:\n{retry}"
    );
    assert!(
        !code.contains("{{ cmd }}") && !code.contains("{{cmd}}"),
        "nix_retry must not interpolate {{{{ cmd }}}} into bash:\n{retry}"
    );
    assert!(
        !code.contains("set --"),
        "nix_retry must not set -- the machines line over \"$@\":\n{retry}"
    );
    assert!(
        just.contains("[positional-arguments]"),
        "justfile must use [positional-arguments] for argv trampolines"
    );
    let mut saw_pos = false;
    let mut found = false;
    for line in just.lines() {
        let t = line.trim();
        if t == "[positional-arguments]" {
            saw_pos = true;
            continue;
        }
        if recipe_starts(line, "nix_retry") {
            found = saw_pos;
            break;
        }
        if looks_like_recipe_header(line) {
            saw_pos = false;
        }
    }
    assert!(
        found,
        "nix_retry must set [positional-arguments] so \"$@\" is the command words"
    );
}

#[test]
fn check_remote_prints_quality_receipt_on_cache_hit() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    assert!(
        remote.contains("/home/nixbuilder/grok-oss-target/quality-summary.txt"),
        "check-remote must write and print the builder quality receipt:\n{remote}"
    );
    assert!(
        remote.contains("Summary ["),
        "check-remote receipt must include the nextest Summary line:\n{remote}"
    );
    assert!(
        remote.contains("just check-remote: nextest Summary line missing"),
        "check-remote must exit 2 when the nextest Summary line is missing:\n{remote}"
    );
    assert!(
        !remote.contains("--print-out-paths") && !remote.contains("nix store cat"),
        "check-remote must not nix-build or nix store cat the quality receipt:\n{remote}"
    );
    let quality = read(&root, "flake/workspace-quality.nix");
    assert!(
        quality.contains("quality-summary.txt") && quality.contains("Summary ["),
        "workspace-cargo-quality must write a nextest Summary receipt into $out"
    );
    assert!(
        quality.contains("pkgs.ripgrep"),
        "workspace-cargo-quality must put ripgrep on PATH so rg can find the nextest Summary line"
    );
    assert!(
        quality.contains("2>&1") && quality.contains("tee"),
        "workspace-cargo-quality must tee nextest stderr into nextest.log; Summary is not on stdout"
    );
}

fn assert_install_remote_path_flake_gc_root(install: &str) {
    assert!(
        install.contains("require_remote_builder"),
        "just install must call require_remote_builder:\n{install}"
    );
    assert!(
        install.contains("GROK_NIX_OUT_LINK"),
        "just install must set GROK_NIX_OUT_LINK:\n{install}"
    );
    assert!(
        install.contains("#grok-oss-remote"),
        "just install must build #grok-oss-remote:\n{install}"
    );
    assert!(
        install.contains("XDG_STATE_HOME") && install.contains(".local/state}/grok-oss"),
        "just install must pin the GC root under XDG_STATE_HOME / .local/state}}/grok-oss:\n{install}"
    );
    assert!(
        install.contains("grok-oss.prev"),
        "just install must back up grok-oss.prev:\n{install}"
    );
    assert!(
        install.contains(".grok-oss-wrapped"),
        "just install must check .grok-oss-wrapped rather than stripping the wrapper:\n{install}"
    );
    assert!(
        !install.contains("strip --strip-unneeded"),
        "just install must not strip the wrapProgram wrapper:\n{install}"
    );
    assert!(
        !install.contains("cargo build --release"),
        "just install must not cargo build --release:\n{install}"
    );
    assert!(
        !install.contains("?rev="),
        "just install must not pass ?rev= (that drops dirty staged files):\n{install}"
    );
    assert!(
        install.contains("/home/nixbuilder/grok-oss-src"),
        "just install must rsync into /home/nixbuilder/grok-oss-src:\n{install}"
    );
    assert!(
        install.contains("path:/home/nixbuilder/grok-oss-src#grok-oss-remote"),
        "just install must build path:/home/nixbuilder/grok-oss-src#grok-oss-remote:\n{install}"
    );
    assert!(
        install.contains(".grok-git-sha"),
        "just install must write .grok-git-sha:\n{install}"
    );
    assert!(
        install.contains("git rev-parse --short=12 HEAD"),
        "just install must stamp .grok-git-sha from git rev-parse --short=12 HEAD:\n{install}"
    );
    assert!(
        !install.contains(".git/"),
        "just install must not copy .git/:\n{install}"
    );
    assert!(
        !install.contains("grok-oss-install-src"),
        "just install must not rsync into grok-oss-install-src:\n{install}"
    );
    assert!(
        !install.contains("git+file"),
        "just install must not use a git+file flake URI:\n{install}"
    );
    assert!(
        install.contains("git ls-files -z --cached --others --exclude-standard"),
        "just install must snapshot with git ls-files -z --cached --others --exclude-standard:\n{install}"
    );
    assert!(
        install.contains("nix copy --from"),
        "just install must nix copy --from the builder store:\n{install}"
    );
    assert!(
        install.contains("--print-out-paths"),
        "just install must pass --print-out-paths on the remote nix build:\n{install}"
    );
    assert!(
        install.contains("nix-store --add-root"),
        "just install must pin the copied path with nix-store --add-root:\n{install}"
    );
    let install_code: String = install
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !install_code.contains("nix_retry"),
        "just install must not call nix_retry:\n{install}"
    );
    assert!(
        !install_code.contains("GROK_NIX_FORCE_REMOTE=1"),
        "just install must not set GROK_NIX_FORCE_REMOTE=1:\n{install}"
    );
}

#[test]
fn just_install_does_not_cargo_install_ripgrep() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    assert!(
        !(install.contains("cargo install") && install.contains("ripgrep")),
        "just install does not cargo-install ripgrep:\n{install}"
    );
    assert!(
        !install.contains("GROK_TOOLS_BUNDLE_RG_PATH")
            && !install.contains("GROK_SHELL_BUNDLE_RG_PATH")
            && !install.contains("target/bundle-rg"),
        "just install must not point GROK_TOOLS_BUNDLE_RG_PATH at a sidecar rg:\n{install}"
    );
    assert_install_remote_path_flake_gc_root(&install);
    assert!(
        !install.contains("github.com/BurntSushi"),
        "just install must not curl GitHub for ripgrep:\n{install}"
    );
}

#[test]
fn just_install_builds_remote_path_flake_without_git_and_pins_gc_root() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    assert_install_remote_path_flake_gc_root(&install);
}

#[test]
fn just_install_builds_on_builder_over_ssh_and_copies_only_the_output() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    let install_code: String = install
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let remote = recipe_body(&just, "check-remote");

    assert!(
        !install_code.contains("nix_retry"),
        "just install must not call nix_retry:\n{install}"
    );
    assert!(
        !install_code.contains("GROK_NIX_FORCE_REMOTE=1"),
        "just install must not set GROK_NIX_FORCE_REMOTE=1:\n{install}"
    );
    assert!(
        install.contains("nix copy --from"),
        "just install must nix copy --from the builder store:\n{install}"
    );
    assert!(
        install.contains("/home/nixbuilder/grok-oss-src"),
        "just install must rsync into /home/nixbuilder/grok-oss-src:\n{install}"
    );
    assert_install_remote_path_flake_gc_root(&install);

    assert!(
        install.contains("just require_remote_builder"),
        "just install must call just require_remote_builder:\n{install}"
    );
    assert!(
        install.contains(
            r#"GROK_NIX_OUT_LINK="${XDG_STATE_HOME:-$HOME/.local/state}/grok-oss/grok-oss-remote""#
        ) && install.contains(r#"mkdir -p "$(dirname -- "${GROK_NIX_OUT_LINK}")""#),
        "just install must set GROK_NIX_OUT_LINK under XDG_STATE_HOME / .local/state/grok-oss and mkdir -p its directory:\n{install}"
    );
    assert!(
        install.contains("GROK_NIX_BUILDERS_FILE")
            && install.contains(
                r#"extra_ssh="-o UserKnownHostsFile=${known_hosts} -o StrictHostKeyChecking=yes""#
            )
            && install.contains(r#"export NIX_SSHOPTS="${NIX_SSHOPTS} ${extra_ssh}""#)
            && install.contains(r#"export NIX_SSHOPTS="${extra_ssh}""#),
        "just install must use the same NIX_SSHOPTS known_hosts options as check-remote:\n{install}"
    );
    assert!(
        remote.contains(
            r#"extra_ssh="-o UserKnownHostsFile=${known_hosts} -o StrictHostKeyChecking=yes""#
        ) && remote.contains(r#"awk '$1 ~ /^ssh-ng:/ { print $1; exit }'"#),
        "check-remote still owns the NIX_SSHOPTS and machines-file ssh destination that install must match:\n{remote}"
    );
    assert!(
        install.contains(r#"awk '$1 ~ /^ssh-ng:/ { print $1; exit }'"#)
            && install.contains("store_uri")
            && install.contains("ssh_spec")
            && (install.contains(r#"${builder_field#ssh-ng://}"#)
                || install.contains(r#"${store_uri#ssh-ng://}"#)
                || install.contains(r#"${ssh_spec#ssh-ng://}"#)),
        "just install must take the machines-file ssh destination from the first ssh-ng:// field:\n{install}"
    );
    assert!(
        !install_code.contains(r#"store_uri="${store_uri%%\?*}"#),
        "just install must keep the ssh-ng query string on store_uri for nix copy:\n{install}"
    );
    assert!(
        install.contains("git ls-files -z --cached --others --exclude-standard")
            && install.contains("rsync -a --from0 --delete-missing-args --files-from=-")
            && install.contains(r#"trap 'rm -rf "$snapshot"' EXIT"#),
        "just install must snapshot tracked and untracked files like check-remote:\n{install}"
    );
    assert!(
        !install.contains(".git/")
            && !install.contains("git+file")
            && !install.contains("grok-oss-install-src"),
        "just install must not copy .git/, must not use git+file, and must not rsync grok-oss-install-src:\n{install}"
    );
    assert!(
        install.contains(r#"find "$snapshot" -type d -name target"#) && install.contains("exit 2"),
        "just install must exit 2 if the snapshot still contains a directory named target:\n{install}"
    );
    assert!(
        install.contains(r#"${snapshot}/.grok-git-sha"#)
            && install.contains("git rev-parse --short=12 HEAD")
            && install.contains("unknown"),
        "just install must write ${{snapshot}}/.grok-git-sha from git rev-parse --short=12 HEAD, or unknown if that fails:\n{install}"
    );
    for line in install.lines() {
        let t = line.trim();
        if t.starts_with('#') || !t.contains(".grok-git-sha") {
            continue;
        }
        assert!(
            t.contains(r#"${snapshot}/.grok-git-sha"#),
            "just install must write .grok-git-sha only inside the snapshot temp dir:\n{t}"
        );
    }
    let target_at = install
        .find(r#"find "$snapshot" -type d -name target"#)
        .expect("just install must name the snapshot target guard");
    let sha_at = install
        .find(r#"${snapshot}/.grok-git-sha"#)
        .expect("just install must write ${snapshot}/.grok-git-sha");
    let remote_rsync_at = install
        .find(r#"${ssh_spec}:${remote_src}/"#)
        .expect("just install must rsync the snapshot to ${ssh_spec}:${remote_src}/");
    assert!(
        target_at < sha_at && sha_at < remote_rsync_at,
        "just install must write ${{snapshot}}/.grok-git-sha after the target guard and before the rsync to ${{remote_src}}:\n{install}"
    );
    assert!(
        install.contains(r#"remote_src="/home/nixbuilder/grok-oss-src""#)
            && !install.contains("grok-oss-install-src"),
        "just install remote_src is /home/nixbuilder/grok-oss-src, not grok-oss-install-src:\n{install}"
    );
    assert!(
        install.contains(r#"ssh -o BatchMode=yes ${NIX_SSHOPTS}"#)
            && install.contains("mkdir -p")
            && install.contains("rsync -a --delete --exclude target")
            && install.contains(r#"-e "ssh -o BatchMode=yes ${NIX_SSHOPTS}""#),
        "just install must ssh mkdir -p then rsync -a --delete --exclude target the snapshot to grok-oss-src:\n{install}"
    );
    assert!(
        install.contains(
            r#"nix build --cores $(just builder_cores) --out-link /home/nixbuilder/grok-oss-gcroots/grok-oss-remote --print-out-paths 'path:/home/nixbuilder/grok-oss-src#grok-oss-remote'"#
        ) && install.contains(r#"ssh -o BatchMode=yes ${NIX_SSHOPTS}"#),
        "just install must ssh nix build with NIX_SSHOPTS, just builder_cores, --out-link /home/nixbuilder/grok-oss-gcroots/grok-oss-remote --print-out-paths path:/home/nixbuilder/grok-oss-src#grok-oss-remote:\n{install}"
    );
    assert!(
        install.contains("out_path")
            && install.contains("/nix/store/")
            && (install.contains("exactly one")
                || install.contains("grep -c")
                || install.contains("wc -l")),
        "just install must fail unless the remote build prints exactly one /nix/store output path into out_path:\n{install}"
    );
    assert!(
        install.contains(r#"nix copy --from "${store_uri}""#)
            && install.contains("--no-check-sigs")
            && install.to_ascii_lowercase().contains("signature"),
        "just install must nix copy --from store_uri, then retry once with --no-check-sigs only on a signature-check failure:\n{install}"
    );
    let first_copy = install
        .lines()
        .map(str::trim)
        .find(|line| !line.starts_with('#') && line.contains("nix copy --from"));
    assert!(
        first_copy.is_some_and(|line| !line.contains("--no-check-sigs")),
        "just install first nix copy must require signatures:\n{install}"
    );
    assert!(
        install.contains(r#"nix-store --add-root "${GROK_NIX_OUT_LINK}" --realise "${out_path}""#),
        "just install must nix-store --add-root GROK_NIX_OUT_LINK --realise out_path:\n{install}"
    );

    let print_at = install
        .find("--print-out-paths")
        .expect("just install remote nix build must pass --print-out-paths");
    let copy_at = install
        .find("nix copy --from")
        .expect("just install must nix copy --from the builder");
    let root_at = install
        .find("nix-store --add-root")
        .expect("just install must nix-store --add-root");
    let prev_at = install
        .find("grok-oss.prev")
        .expect("just install must name grok-oss.prev");
    let wrap_at = install
        .find("install -Dm755")
        .expect("just install must install -Dm755 the wrapProgram wrapper");
    assert!(
        print_at < copy_at && copy_at < root_at && root_at < prev_at && prev_at < wrap_at,
        "just install order is remote build, nix copy --from, nix-store --add-root, grok-oss.prev, then wrapProgram so a remote failure leaves grok-oss.prev untouched:\n{install}"
    );
    assert!(
        install.contains(r#"${GROK_NIX_OUT_LINK}/bin/grok-oss"#)
            && install.contains("cp -p")
            && install.contains("grok-oss.prev")
            && install.contains("ln -sfn")
            && install.contains(".local/bin/grok-oss")
            && install.contains("--version")
            && install.contains(r#"file "${wrapped}""#)
            && install.contains(".grok-oss-wrapped"),
        "just install must keep wrapProgram: require GROK_NIX_OUT_LINK/bin/grok-oss, cp -p grok-oss.prev, install -Dm755, ln -sfn ~/.local/bin/grok-oss, --version, file on .grok-oss-wrapped:\n{install}"
    );
    assert!(
        !install_code.contains("cargo build --release")
            && !install_code.contains("strip --strip-unneeded")
            && !install_code.contains("?rev=")
            && !install_code.contains("--option builders")
            && !install_code.contains("--option max-jobs 0")
            && !install_code.contains("--option fallback false"),
        "just install must not contain ?rev=, cargo build --release, strip --strip-unneeded, --option builders, --option max-jobs 0, or --option fallback false:\n{install}"
    );
    for line in install.lines() {
        let t = line.trim();
        if t.starts_with('#') || !t.contains("path:") {
            continue;
        }
        assert!(
            t.contains("ssh")
                && t.contains("nix build")
                && t.contains("path:/home/nixbuilder/grok-oss-src#grok-oss-remote"),
            "path: appears only inside the remote ssh nix build line:\n{t}"
        );
    }
    assert!(
        !install.contains("git+file://${abs}") && !install.contains("git+file"),
        "just install must not build git+file://${{abs}} and must not use git+file at all:\n{install}"
    );
    for line in install.lines() {
        let t = line.trim();
        if t.starts_with('#') || !t.contains("echo") {
            continue;
        }
        assert!(
            !t.contains("${ssh_spec}")
                && !t.contains("${store_uri}")
                && !t.contains("${builder_field}"),
            "just install must not print the builders destination:\n{t}"
        );
    }
    let install_nix = recipe_body(&just, "install-nix");
    assert!(
        install_nix.contains("just install")
            && !install_nix.contains("nix_retry")
            && !install_nix.contains("path:"),
        "install-nix stays just install:\n{install_nix}"
    );
}

#[test]
fn install_pins_remote_gc_root_on_builder() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    let install_code: String = install
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let creates_gcroots = install_code.lines().any(|line| {
        let t = line.trim();
        t.contains("ssh") && t.contains("mkdir") && t.contains("/home/nixbuilder/grok-oss-gcroots")
    });
    assert!(
        creates_gcroots,
        "just install must create /home/nixbuilder/grok-oss-gcroots on the builder:\n{install}"
    );
    let remote_out_link = install_code.lines().any(|line| {
        let t = line.trim();
        t.contains("ssh")
            && t.contains("nix build")
            && t.contains("--out-link /home/nixbuilder/grok-oss-gcroots/grok-oss-remote")
            && t.contains("--print-out-paths")
    });
    assert!(
        remote_out_link,
        "just install remote nix build must use --out-link /home/nixbuilder/grok-oss-gcroots/grok-oss-remote and --print-out-paths:\n{install}"
    );
    let remote_nix_no_link = install_code.lines().any(|line| {
        let t = line.trim();
        t.contains("nix build") && t.contains("--no-link")
    });
    assert!(
        !remote_nix_no_link,
        "just install remote nix build must not pass --no-link:\n{install}"
    );
    assert!(
        install.contains("out_path")
            && install.contains("/nix/store/")
            && (install.contains("exactly one")
                || install.contains("grep -c")
                || install.contains("wc -l")),
        "just install must fail unless the remote build prints exactly one /nix/store output path into out_path:\n{install}"
    );
    assert!(
        install.contains(r#"nix-store --add-root "${GROK_NIX_OUT_LINK}" --realise "${out_path}""#)
            && install.contains(
                r#"GROK_NIX_OUT_LINK="${XDG_STATE_HOME:-$HOME/.local/state}/grok-oss/grok-oss-remote""#
            ),
        "horizon nix-store --add-root under GROK_NIX_OUT_LINK stays:\n{install}"
    );
}

#[test]
fn gc_remote_is_manual_post_merge_recipe() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    assert!(
        recipe_defined(&just, "gc-remote"),
        "justfile must define recipe gc-remote"
    );
    let gc = recipe_body(&just, "gc-remote");
    let gc_code: String = gc
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let removes_builder_roots = gc_code.lines().any(|line| {
        let t = line.trim();
        t.contains("ssh") && t.contains("/home/nixbuilder/grok-oss-gcroots/*")
    });
    assert!(
        removes_builder_roots,
        "gc-remote must remove /home/nixbuilder/grok-oss-gcroots/* on the builder:\n{gc}"
    );
    let collects = gc_code
        .lines()
        .any(|line| line.trim().contains("nix-collect-garbage"));
    assert!(collects, "gc-remote must run nix-collect-garbage:\n{gc}");
    let remote = recipe_body(&just, "check-remote");
    let remote_code: String = remote
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !remote_code.contains("gc-remote"),
        "check-remote must not call gc-remote:\n{remote}"
    );
    let install = recipe_body(&just, "install");
    let install_code: String = install
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !install_code.contains("gc-remote"),
        "install must not call gc-remote:\n{install}"
    );
}

#[test]
fn justfile_nix_retry_and_install_have_no_hardcoded_cores_64() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let retry = recipe_body(&just, "nix_retry");
    let install = recipe_body(&just, "install");
    assert!(
        !retry.contains("--cores 64"),
        "nix_retry recipe body must not hardcode --cores 64:\n{retry}"
    );
    assert!(
        !install.contains("--cores 64"),
        "just install recipe body must not hardcode --cores 64:\n{install}"
    );
    assert!(
        retry.contains(r#"extra+=(--cores "$(just builder_cores)")"#),
        "nix_retry GROK_NIX_FORCE_REMOTE=1 must extra+=(--cores \"$(just builder_cores)\"):\n{retry}"
    );
    assert!(
        retry.contains("just builder_cores"),
        "nix_retry must call just builder_cores, not grok-nix-helper:\n{retry}"
    );
    assert!(
        install.contains("just builder_cores"),
        "just install must call just builder_cores:\n{install}"
    );
    assert!(
        recipe_defined(&just, "builder_cores"),
        "justfile must define recipe builder_cores"
    );
    assert!(
        recipe_has_attr_before(&just, "builder_cores", "[private]"),
        "builder_cores must be a private just recipe"
    );
    let cores = recipe_body(&just, "builder_cores");
    recipe_must_not_nix_build_helper("builder_cores", &cores);
    let cores_code: String = cores
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !cores_code.contains("grok_helper")
            && !cores_code.contains("grok_nix_helper_bin")
            && !cores_code.contains("grok-nix-helper"),
        "builder_cores is just, not grok-nix-helper:\n{cores}"
    );
    assert!(
        cores.contains("GROK_NIX_BUILDERS_FILE") && cores.contains(".config/nix/machines"),
        "builder_cores must read GROK_NIX_BUILDERS_FILE or $HOME/.config/nix/machines:\n{cores}"
    );
    assert!(
        cores.contains("$1 ~ /^ssh-ng:") && cores.contains("print $4") && cores.contains("exit"),
        "builder_cores must take column 4 of the first ssh-ng:// machines line:\n{cores}"
    );
    assert!(
        cores.contains("^[1-9][0-9]*$"),
        "builder_cores column 4 must match ^[1-9][0-9]*$:\n{cores}"
    );
    assert!(
        cores.contains(r#"printf '%s\n'"#),
        "builder_cores stdout is that integer and a newline:\n{cores}"
    );
    assert!(
        cores.contains(
            "builder_cores: the first ssh-ng line in the machines file has no positive integer in column 4 (max-jobs)."
        ) && cores.contains("exit 2"),
        "builder_cores must exit 2 with that column-4 miss message:\n{cores}"
    );
    assert!(
        retry.contains(r#"if [[ -z "${GROK_NIX_OUT_LINK:-}" ]]; then"#)
            && retry.contains(r#"extra+=(--store "${store_uri}")"#),
        "GROK_NIX_OUT_LINK still omits --store so nix copies into the local store:\n{retry}"
    );
    assert!(
        retry.contains(r#"if [[ -n "${GROK_NIX_OUT_LINK:-}" ]]; then"#)
            && retry.contains(r#"extra+=(--out-link "${GROK_NIX_OUT_LINK}")"#)
            && retry.contains(r#"extra+=(--no-link)"#),
        "GROK_NIX_OUT_LINK still omits automatic --no-link and passes --out-link:\n{retry}"
    );
    recipe_must_not_nix_build_helper("nix_retry", &retry);
    let retry_code: String = retry
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !retry_code.contains("grok_helper") && !retry_code.contains("grok_nix_helper_bin"),
        "nix_retry still must not locate grok-nix-helper:\n{retry}"
    );
    let out_link_test = recipe_body(&just, "test-nix-retry-out-link-copies-to-local-store");
    assert!(
        out_link_test
            .contains("GROK_NIX_OUT_LINK must omit --store so nix copies into the local store.")
            && out_link_test.contains("GROK_NIX_OUT_LINK must omit automatic --no-link.")
            && out_link_test.contains("expected --out-link on the dummy nix argv:")
            && out_link_test.contains("--out-link value must be GROK_NIX_OUT_LINK."),
        "test-nix-retry-out-link-copies-to-local-store stays: omit --store, omit automatic --no-link, pass --out-link:\n{out_link_test}"
    );
}

#[test]
fn grok_oss_nix_reads_grok_git_sha_file_when_present() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    assert!(
        grok.contains(".grok-git-sha"),
        "flake/grok-oss.nix must read .grok-git-sha when that file is present:\n{grok}"
    );
    assert!(
        grok.contains("builtins.readFile") || grok.contains("lib.strings.trim"),
        "flake/grok-oss.nix must use builtins.readFile or lib.strings.trim for .grok-git-sha:\n{grok}"
    );
    assert!(
        grok.contains(r#"self.shortRev or self.dirtyShortRev or "unknown""#),
        "flake/grok-oss.nix must keep the contiguous fallback self.shortRev or self.dirtyShortRev or \"unknown\":\n{grok}"
    );
}

#[test]
fn grok_oss_grep_is_embedded_rust_not_a_sidecar_rg() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let tools = read(&root, "crates/codegen/xai-grok-tools/build.rs");
    let shell = read(&root, "crates/codegen/xai-grok-shell/build.rs");
    let grep_mod = read(
        &root,
        "crates/codegen/xai-grok-tools/src/implementations/grok_build/grep/mod.rs",
    );
    for (name, src) in [
        ("xai-grok-tools/build.rs", tools.as_str()),
        ("xai-grok-shell/build.rs", shell.as_str()),
    ] {
        assert!(
            !src.contains("cargo_install_ripgrep")
                && !(src.contains("arg(\"ripgrep\")") && src.contains("--bin")),
            "grok-oss grep is embedded Rust, not a sidecar rg ({name})"
        );
        assert!(
            !src.contains("github.com/BurntSushi/ripgrep/releases")
                && !src.contains("ripgrep/releases/download"),
            "{name} must not download a GitHub musl ripgrep tarball"
        );
    }
    assert!(
        grep_mod.contains("embedded::search_to_rg_stdout")
            && !grep_mod.contains("Command::new(rg_exec)"),
        "grok-oss grep is embedded Rust, not a sidecar rg"
    );
}

#[test]
fn install_recipe_does_not_download_github_musl_fd_tarball() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    assert!(
        !install.contains("github.com/sharkdp")
            && !install.contains("fd/releases/download")
            && !install.contains("fd-v"),
        "bundled fd is cargo-built from the fd-find crate; GitHub musl tarball is not the install path:\n{install}"
    );
}

#[test]
fn tools_build_rs_cargo_build_fd_from_crate_not_github_musl_tarball() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let tools = read(&root, "crates/codegen/xai-grok-tools/build.rs");
    assert!(
        tools.contains("cargo")
            && tools.contains("install")
            && tools.contains("fd-find")
            && tools.contains("--bin")
            && tools.contains("fd"),
        "bundled fd is cargo-built from the fd-find crate; GitHub musl tarball is not the install path"
    );
    assert!(
        !tools.contains("github.com/sharkdp/fd/releases")
            && !tools.contains("fd/releases/download"),
        "xai-grok-tools/build.rs must not download a GitHub musl fd tarball"
    );
    assert!(
        !tools.contains("GROK_TOOLS_FD_TARGET=x86_64-unknown-linux-musl")
            && !tools.contains("x86_64-unknown-linux-musl"),
        "xai-grok-tools/build.rs must not default GROK_TOOLS_FD_TARGET to musl"
    );
}

#[test]
fn nix_retry_flake_meta_and_check_remote_do_not_require_helper_binary() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let retry = recipe_body(&just, "nix_retry");
    let meta = recipe_body(&just, "flake-meta");
    let remote = recipe_body(&just, "check-remote");
    recipe_must_not_nix_build_helper("nix_retry", &retry);
    recipe_must_not_nix_build_helper("flake-meta", &meta);
    recipe_must_not_nix_build_helper("check-remote", &remote);
    for (name, body) in [
        ("nix_retry", retry.as_str()),
        ("flake-meta", meta.as_str()),
        ("check-remote", remote.as_str()),
    ] {
        let code = body
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("grok_helper") && !code.contains("grok_nix_helper_bin"),
            "{name} must not require grok_nix_helper_bin for flake metadata / nix_retry:\n{body}"
        );
    }
    assert!(
        meta.contains("just nix_retry"),
        "flake-meta must call just nix_retry (not a helper trampoline):\n{meta}"
    );
    assert!(
        !remote.contains("just flake-meta")
            && !remote.contains("just nix_retry nix flake metadata"),
        "check-remote must not run flake metadata through nix_retry on this laptop:\n{remote}"
    );
    let rsync_at = remote
        .find("rsync -a --delete --exclude target")
        .expect("check-remote rsync");
    let meta_at = remote
        .find("nix flake metadata 'path:${remote_src}'")
        .expect("check-remote flake metadata on the builder");
    assert!(
        rsync_at < meta_at,
        "check-remote flake metadata runs on the builder after rsync:\n{remote}"
    );
    assert!(
        retry.contains("\"$@\"")
            && retry.contains("--cores")
            && retry.contains("just builder_cores")
            && retry.contains("max-jobs")
            && retry.contains("Diff in ")
            && retry.contains("failed to start SSH connection")
            && retry.contains("ld returned 137"),
        "nix_retry live body must keep argv exec, force-remote cores from just builder_cores, fail-fast on quality/SSH, and retry linker SIGKILL:\n{retry}"
    );
    let ld_pos = retry.find("ld returned 137").unwrap_or(usize::MAX);
    let compile_pos = retry.find("error: could not compile").unwrap_or(0);
    assert!(
        ld_pos < compile_pos,
        "nix_retry must classify ld returned 137 before error: could not compile:\n{retry}"
    );
    let extra = recipe_body(&just, "test-extra");
    assert!(
        extra.contains("test-nix-retry-does-not-require-helper-binary"),
        "test-extra must run the runtime helper-free nix_retry check:\n{extra}"
    );
    assert!(
        extra.contains("test-nix-retry-linker-sigkill-retries"),
        "test-extra must run the linker SIGKILL retry check:\n{extra}"
    );
}

#[test]
fn check_remote_exports_nix_sshopts_with_known_hosts() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    assert!(
        remote.contains("NIX_SSHOPTS"),
        "check-remote must export NIX_SSHOPTS:\n{remote}"
    );
    assert!(
        remote.contains("UserKnownHostsFile"),
        "check-remote NIX_SSHOPTS must use UserKnownHostsFile:\n{remote}"
    );
    assert!(
        remote.contains("GROK_NIX_KNOWN_HOSTS") || remote.contains(".ssh/known_hosts"),
        "check-remote must point at this account's known_hosts:\n{remote}"
    );
    assert!(
        !remote.contains("StrictHostKeyChecking=no"),
        "check-remote must not set StrictHostKeyChecking=no:\n{remote}"
    );
}

#[test]
fn github_actions_must_not_call_remote_gates() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let gha = read(&root, ".github/workflows/ci.yml");
    assert!(
        !gha.contains("check-remote"),
        "GitHub Actions must not call check-remote"
    );
    assert!(
        !gha.contains("test-remote") && !gha.contains("cargo-remote"),
        "GitHub Actions must not call test-remote or cargo-remote"
    );
    assert!(
        !gha.contains("workspace-cargo-named-test"),
        "GitHub Actions must not realize workspace-cargo-named-test"
    );
    let just = read(&root, "justfile");
    assert!(
        just.contains("check-remote:"),
        "just check-remote must stay as the backup gate"
    );
}

#[test]
fn just_ci_stays_local() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let ci = recipe_body(&just, "ci");
    assert!(
        ci.contains("just test"),
        "just ci must still run local just test:\n{ci}"
    );
    assert!(
        !ci.contains("require_remote_builder"),
        "just ci must stay local (no require_remote_builder):\n{ci}"
    );
}

#[test]
fn just_check_local_is_cargo_only_and_does_not_nix() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let local = recipe_body(&just, "check-local");
    let header = local.lines().next().unwrap_or("");
    assert!(
        header.trim() == "check-local:",
        "just check-local must be its own cargo recipe, not an alias of just check:\n{local}"
    );
    assert!(
        local.contains("cargo fmt --all -- --check"),
        "just check-local must run cargo fmt --all -- --check:\n{local}"
    );
    assert!(
        local.contains("cargo clippy --workspace --all-targets --locked -- -D warnings"),
        "just check-local clippy must pass -- -D warnings so unused-assignments is a hard error:\n{local}"
    );
    assert!(
        local.contains("cargo nextest run --workspace --locked"),
        "just check-local must run cargo nextest run --workspace --locked:\n{local}"
    );
    assert!(
        local.contains("cargo test --doc --locked --jobs")
            && local.contains("grok_helper doctest-crates")
            && local.contains("unset MAKEFLAGS")
            && !local.contains("cargo test --workspace --doc")
            && !local.contains("cargo test --doc --workspace"),
        "just check-local must run cargo test --doc --locked -p from grok_helper doctest-crates after unset MAKEFLAGS:\n{local}"
    );
    let fmt_at = local
        .find("cargo fmt --all -- --check")
        .expect("fmt command");
    let clippy_at = local
        .find("cargo clippy --workspace --all-targets --locked")
        .expect("clippy command");
    let nextest_at = local
        .find("cargo nextest run --workspace --locked")
        .expect("nextest command");
    let doc_at = local
        .find("cargo test --doc --locked --jobs")
        .expect("doctest command");
    assert!(
        fmt_at < clippy_at && clippy_at < nextest_at && nextest_at < doc_at,
        "just check-local must run fmt, then clippy, then nextest, then doctest:\n{local}"
    );
    assert!(
        local.contains("CARGO_LINK_JOBS")
            && local.contains("-gt 4")
            && local.contains("--build-jobs"),
        "just check-local must cap nextest compile/link jobs at 4:\n{local}"
    );
    let forbidden = [
        "flake-meta",
        "nix_retry",
        "nix build",
        "check-remote",
        "test-remote",
        "cargo-remote",
        "require_remote_builder",
        "mem-guard",
        "GROK_NIX_FORCE_REMOTE",
        "cargo-ci",
    ];
    for needle in forbidden {
        assert!(
            !local.contains(needle),
            "just check-local must not contain {needle}:\n{local}"
        );
    }
    let lower = local.to_ascii_lowercase();
    assert!(
        !lower.contains("nix"),
        "just check-local must not mention nix:\n{local}"
    );
    let check = recipe_body(&just, "check");
    let check_header = check.lines().next().unwrap_or("");
    assert!(
        check_header.trim() == "check: ci",
        "just check must keep working as the same Nix gate as just ci:\n{check}"
    );
}

#[test]
fn workspace_quality_source_matches_just_test() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let quality = quality_src(&root);
    let quality_nix = read(&root, "flake/workspace-quality.nix");
    let named_nix = read(&root, "flake/workspace-named-test.nix");
    let just = read(&root, "justfile");
    let check_remote = recipe_body(&just, "check-remote");
    let test_remote = recipe_body(&just, "test-remote");
    let artifacts_block = quality_nix
        .split("workspaceCargoArtifacts = craneLib.buildDepsOnly")
        .nth(1)
        .unwrap_or("");
    let quality_block = quality_nix
        .split("workspace-cargo-quality = craneLib.mkCargoDerivation")
        .nth(1)
        .unwrap_or("");
    assert!(
        quality.contains("clippy-driver"),
        "workspace-cargo-quality must lint with clippy-driver"
    );
    assert!(
        quality.contains("RUSTC_WORKSPACE_WRAPPER"),
        "quality must set RUSTC_WORKSPACE_WRAPPER to clippy-driver"
    );
    assert!(
        quality.contains("CLIPPY_ARGS"),
        "quality must set CLIPPY_ARGS so clippy-driver denies warnings"
    );
    assert!(
        quality.contains("-D__CLIPPY_HACKERY__warnings") || quality.contains("CLIPPY_ARGS="),
        "CLIPPY_ARGS must deny warnings"
    );
    assert!(
        quality.contains(
            "check --profile \"$CARGO_PROFILE\" --jobs \"$CARGO_BUILD_JOBS\" --workspace --all-targets --locked"
        ),
        "quality clippy cargo check must be --workspace --all-targets"
    );
    assert!(
        !(quality.contains("--workspace --lib --bins") && !quality.contains("--all-targets")),
        "quality must not lint only --lib --bins without --all-targets"
    );
    assert!(
        !quality.contains("cargo clippy --"),
        "quality must not invoke cargo clippy (external dispatcher)"
    );
    assert!(
        quality.contains("workspace_run_make_jobserver cargo check"),
        "clippy-as-check must be wrapped: workspace_run_make_jobserver cargo check (not an unused helper next to a bare cargo check)"
    );
    assert!(
        quality.contains("workspace_run_make_jobserver"),
        "quality must run clippy under workspace_run_make_jobserver"
    );
    assert!(
        quality.contains("make -j\"$CARGO_BUILD_JOBS\""),
        "jobserver helper must run make -j\"$CARGO_BUILD_JOBS\""
    );
    assert!(
        quality.contains("nextest run --workspace --locked"),
        "quality must run cargo nextest run --workspace --locked"
    );
    assert!(
        quality.contains("--build-jobs \"$CARGO_LINK_JOBS\""),
        "quality nextest compile/link must pass --build-jobs \"$CARGO_LINK_JOBS\" (cap 80 parallel mold links)"
    );
    assert!(
        quality_nix.contains("CARGO_BUILD_JOBS = \"80\""),
        "flake/workspace-quality.nix must set CARGO_BUILD_JOBS = \"80\""
    );
    assert!(
        quality_block.contains("CARGO_BUILD_JOBS = \"80\""),
        "workspace-cargo-quality must set CARGO_BUILD_JOBS = \"80\""
    );
    assert!(
        artifacts_block.contains("CARGO_BUILD_JOBS = \"80\""),
        "workspaceCargoArtifacts (quality-deps) must set CARGO_BUILD_JOBS = \"80\""
    );
    assert!(
        named_nix.contains("CARGO_BUILD_JOBS = \"80\""),
        "flake/workspace-named-test.nix must set CARGO_BUILD_JOBS = \"80\""
    );
    assert!(
        !quality_nix.contains("CARGO_BUILD_JOBS = \"64\""),
        "flake/workspace-quality.nix must not keep CARGO_BUILD_JOBS = \"64\""
    );
    assert!(
        !named_nix.contains("CARGO_BUILD_JOBS = \"64\""),
        "flake/workspace-named-test.nix must not keep CARGO_BUILD_JOBS = \"64\""
    );
    assert!(
        !quality.contains("CARGO_BUILD_JOBS = \"32\""),
        "quality / artifacts / named-test owned by this helper must not keep CARGO_BUILD_JOBS = \"32\""
    );
    // link jobs are 80 because the nix-daemon MemoryMax on surmount-1 is 192G.
    assert!(
        quality.contains("CARGO_LINK_JOBS") && quality.contains("\"$linkJobs\" -gt 80"),
        "quality must cap CARGO_LINK_JOBS at 80 (nix-daemon MemoryMax on surmount-1 is 192G):\n{quality}"
    );
    assert!(
        !quality.contains("--no-run"),
        "workspace-cargo-quality must not be compile-only"
    );
    assert!(
        quality.contains("workspace_run_make_jobserver cargo test --doc")
            && quality.contains("grok-nix-helper doctest-crates")
            && !quality.contains("cargo test --workspace --doc"),
        "quality must run cargo test --doc -p from grok-nix-helper doctest-crates (not --workspace --doc)"
    );
    assert!(
        !quality.contains("crates/codegen/cargo-mem-guard/Cargo.toml")
            && !quality.contains("crates/codegen/grok-nix-helper/Cargo.toml"),
        "quality must not cargo check/test members via --manifest-path; --workspace covers them"
    );
    assert!(
        quality.contains("cargo-nextest"),
        "quality must put cargo-nextest on the derivation PATH"
    );
    assert!(
        quality.contains("preferLocalBuild = false"),
        "flake must set preferLocalBuild = false on the cargo quality derivation"
    );
    assert!(
        quality.contains("surmount-remote"),
        "workspace rustc must require surmount-remote"
    );
    assert!(
        quality.contains("CARGO_PROFILE = \"dev\""),
        "workspace-cargo-quality must set CARGO_PROFILE = \"dev\""
    );
    assert!(
        quality.contains("enableParallelBuilding = true"),
        "workspace-cargo-quality must set enableParallelBuilding = true"
    );
    assert!(
        quality.contains("NIX_BUILD_CORES"),
        "cargo --jobs must be taken from NIX_BUILD_CORES"
    );
    assert!(
        quality.contains("unset MAKEFLAGS MFLAGS CARGO_MAKEFLAGS"),
        "must unset MAKEFLAGS MFLAGS CARGO_MAKEFLAGS so a 1-token jobserver cannot ignore cargo --jobs"
    );
    assert!(
        quality.contains("env -u MAKEFLAGS")
            && quality.contains("-u CARGO_MAKEFLAGS")
            && quality.contains("-u MFLAGS"),
        "make recipe must env -u MAKEFLAGS -u MFLAGS -u CARGO_MAKEFLAGS so cargo owns --jobs \"$CARGO_BUILD_JOBS\" (does not join make's jobserver)"
    );
    assert!(
        quality.contains("env -u MAKEFLAGS -u MFLAGS -u CARGO_MAKEFLAGS nice -n 19"),
        "make recipe must drop the inherited jobserver, then nice -n 19, then cargo: +env -u MAKEFLAGS -u MFLAGS -u CARGO_MAKEFLAGS nice -n 19 cargo"
    );
    for line in quality.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        assert!(
            !t.contains("cargo --jobs"),
            "cargo 1.97 has no global --jobs; put --jobs after the subcommand: {t}"
        );
    }
    assert!(
        !quality.contains("floor=\"${CARGO_BUILD_JOBS"),
        "do not floor cargo jobs from CARGO_BUILD_JOBS"
    );
    assert!(
        !quality.contains("\"$cargoJobs\" -lt 2") && !quality.contains("cargoJobs\" -lt 2"),
        "old promotion-only-for-0-or-1 must go; 2 through 79 must not remain cargo jobs"
    );
    assert!(
        !quality.contains("\"$cargoJobs\" -le 32")
            && !quality.contains("cargoJobs\" -le 32")
            && !quality.contains("\"$cargoJobs\" -gt 32")
            && !quality.contains("cargoJobs\" -gt 32"),
        "do not leave a 32 cargo-jobs floor or cap in this helper"
    );
    assert!(
        quality.contains("\"$cargoJobs\" -le 80") || quality.contains("cargoJobs\" -le 80"),
        "when NIX_BUILD_CORES is 80 or less (including 0, 1, and 2 through 79), cargo jobs must become 80"
    );
    assert!(
        quality.contains("\"$cargoJobs\" -gt 80") || quality.contains("cargoJobs\" -gt 80"),
        "when NIX_BUILD_CORES is greater than 80, cargo jobs stay capped at 80"
    );
    assert_jobs_helper_pins_80(&quality_nix, "workspaceCargoJobsFromCores");
    assert_jobs_helper_pins_80(&check_remote, "check-remote builder script");
    assert_jobs_helper_pins_80(&test_remote, "test-remote builder script");
    assert!(
        !quality.contains("-j1") && !quality.contains("--jobs 1"),
        "quality clippy/jobserver must not pass -j1 / --jobs 1"
    );
    assert!(
        !quality.lines().any(|line| {
            let t = line.trim();
            !t.starts_with('#') && t.contains("for ") && t.contains(" in ") && t.contains("; do")
        }),
        "quality must not loop crates with for ... in ...; do"
    );
    for line in quality.lines() {
        let t = line.trim();
        if t.starts_with('#') || t.starts_with("echo ") || t.starts_with("printf ") {
            continue;
        }
        let is_cargo = t.contains("cargo fmt")
            || t.contains("cargo check")
            || t.contains("cargo build")
            || t.contains("cargo test")
            || t.contains("cargo nextest")
            || t.contains("nextest run");
        if !is_cargo {
            continue;
        }
        let via_helper = t.contains("workspace_run_make_jobserver");
        assert!(
            t.contains("nice -n 19") || via_helper,
            "quality cargo line must be nice -n 19 or go through the helper that prefixes nice: {t}"
        );
    }
}

#[test]
fn workspace_quality_fmt_then_clippy_then_nextest_and_helper_tests() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let quality_nix = read(&root, "flake/workspace-quality.nix");
    let phase = quality_gate_build_phase(&quality_nix);
    let fmt = must_contain_at(phase, "cargo fmt --all -- --check", "fmt first");
    let wrap = must_contain_at(
        phase,
        "export RUSTC_WORKSPACE_WRAPPER=",
        "clippy-driver wrapper before clippy",
    );
    let ws_clippy = must_contain_at(
        phase,
        "workspace_run_make_jobserver cargo check --profile \"$CARGO_PROFILE\" --jobs \"$CARGO_BUILD_JOBS\" --workspace --all-targets --locked",
        "workspace clippy-as-check --all-targets under workspace_run_make_jobserver",
    );
    let unwrap = must_contain_at(
        phase,
        "unset RUSTC_WORKSPACE_WRAPPER",
        "unset clippy wrapper after workspace clippy",
    );
    let nextest = must_contain_at(
        phase,
        "nextest run --workspace --locked",
        "workspace nextest after clippy",
    );
    let doctest = must_contain_at(
        phase,
        "workspace_run_make_jobserver cargo test --doc",
        "doctests after nextest",
    );
    assert!(
        !phase.contains("--manifest-path crates/codegen/cargo-mem-guard/Cargo.toml")
            && !phase.contains("--manifest-path crates/codegen/grok-nix-helper/Cargo.toml"),
        "quality must not cargo check/test members via --manifest-path; --workspace clippy and nextest cover them:\n{phase}"
    );
    assert!(
        fmt < wrap
            && wrap < ws_clippy
            && ws_clippy < unwrap
            && unwrap < nextest
            && nextest < doctest,
        "quality order must be fmt, then workspace clippy --all-targets, then nextest, then doctests; got fmt={fmt} wrap={wrap} ws={ws_clippy} unwrap={unwrap} nextest={nextest} doc={doctest}\n{phase}"
    );

    let just = read(&root, "justfile");
    let test_recipe = recipe_body(&just, "test");
    let header = test_recipe
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches('#')
        .trim();
    assert!(
        header.contains("test: test-fmt test-clippy test-unit test-doc")
            && !header.contains("test-mem-guard")
            && !header.contains("test-grok-nix-helper"),
        "just test must stay fmt, clippy, nextest, doctests (workspace nextest covers member crate tests):\n{test_recipe}"
    );
    let clippy = recipe_body(&just, "test-clippy");
    assert!(
        clippy.contains("cargo clippy --workspace --all-targets --locked"),
        "just test-clippy must lint the workspace --all-targets:\n{clippy}"
    );
    assert!(
        !clippy.contains("--manifest-path"),
        "just test-clippy must not lint members via --manifest-path:\n{clippy}"
    );

    let named_nix = read(&root, "flake/workspace-named-test.nix");
    assert!(
        !named_nix.contains("crates/codegen/grok-nix-helper/Cargo.toml")
            && !named_nix.contains("crates/codegen/cargo-mem-guard/Cargo.toml"),
        "named-test is one cargo kind, not a late helper cargo test after workspace clippy:\n{named_nix}"
    );
}

#[test]
fn workspace_quality_deps_cargo_check_stays_locked() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let quality = read(&root, "flake/workspace-quality.nix");
    assert!(
        quality.contains(
            "cargo check --profile \"$CARGO_PROFILE\" --jobs \"$CARGO_BUILD_JOBS\" --locked --all-targets"
        ),
        "workspace-cargo-quality-deps must cargo check --locked --all-targets"
    );
    assert!(
        quality.contains(
            "cargo build --profile \"$CARGO_PROFILE\" --jobs \"$CARGO_BUILD_JOBS\" --locked"
        ),
        "workspace-cargo-quality-deps must cargo build --locked"
    );
    for line in quality.lines() {
        let t = line.trim();
        if t.starts_with('#') || t.starts_with("echo ") || t.starts_with("printf ") {
            continue;
        }
        let is_cargo = t.contains("cargo check")
            || t.contains("cargo build")
            || t.contains("cargo test")
            || t.contains("nextest run");
        if !is_cargo {
            continue;
        }
        assert!(
            t.contains("--locked"),
            "quality cargo check/build/test/nextest must keep --locked (do not drop it to go green): {t}"
        );
    }
}

#[test]
fn workspace_root_members_include_cargo_mem_guard_and_grok_nix_helper() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let manifest = read(&root, "Cargo.toml");
    assert!(
        !manifest.contains("exclude ="),
        "workspace must not exclude crates; cargo-mem-guard and grok-nix-helper are members:\n{manifest}"
    );
    let members = toml_bracket_list(&manifest, "members =");
    assert!(
        members.contains("crates/codegen/cargo-mem-guard"),
        "cargo-mem-guard must be a workspace member:\n{members}"
    );
    assert!(
        members.contains("crates/codegen/grok-nix-helper"),
        "grok-nix-helper must be a workspace member:\n{members}"
    );
    for rel in [
        "crates/codegen/cargo-mem-guard/Cargo.toml",
        "crates/codegen/grok-nix-helper/Cargo.toml",
    ] {
        let crate_manifest = read(&root, rel);
        assert!(
            !crate_manifest.contains("[workspace]"),
            "{rel} must not declare a nested [workspace]; it is a member:\n{crate_manifest}"
        );
        assert!(
            crate_manifest.contains("edition.workspace = true"),
            "{rel} must inherit workspace.package edition:\n{crate_manifest}"
        );
        assert!(
            crate_manifest.contains("[lints]")
                && crate_manifest
                    .split("[lints]")
                    .nth(1)
                    .is_some_and(|s| s.contains("workspace = true")),
            "{rel} must inherit workspace lints:\n{crate_manifest}"
        );
    }
    let lock = read(&root, "Cargo.lock");
    assert!(
        lock.contains("name = \"grok-nix-helper\""),
        "one workspace Cargo.lock must list grok-nix-helper"
    );
    assert!(
        lock.contains("name = \"cargo-mem-guard\""),
        "one workspace Cargo.lock must list cargo-mem-guard"
    );
    assert!(
        !root
            .join("crates/codegen/grok-nix-helper/Cargo.lock")
            .is_file(),
        "grok-nix-helper must not keep a crate-local Cargo.lock"
    );
    assert!(
        !root
            .join("crates/codegen/cargo-mem-guard/Cargo.lock")
            .is_file(),
        "cargo-mem-guard must not keep a crate-local Cargo.lock"
    );
}

#[test]
fn workspace_must_not_path_vendor_audit_crates() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let manifest = read(&root, "Cargo.toml");
    for needle in [
        "third_party/bm25",
        "third_party/rhai",
        "third_party/syntect",
        "third_party/pdf_oxide",
        "third_party/ttf-parser",
        "third_party/async-openai",
        "third_party/chacha20",
    ] {
        assert!(
            !manifest.contains(needle),
            "workspace must not path-vendor {needle}:\n{manifest}"
        );
    }
    assert!(
        !root.join("third_party/bm25").exists(),
        "third_party/bm25 must not exist"
    );
    assert!(
        !root.join("third_party/rhai").exists(),
        "third_party/rhai must not exist"
    );
    assert!(
        !root.join("third_party/syntect").exists(),
        "third_party/syntect must not exist"
    );
    assert!(
        !root.join("third_party/pdf_oxide").exists(),
        "third_party/pdf_oxide must not exist"
    );
    assert!(
        !root.join("third_party/ttf-parser").exists(),
        "third_party/ttf-parser must not exist"
    );
    assert!(
        !root.join("third_party/async-openai").exists(),
        "third_party/async-openai must not exist"
    );
}

#[test]
fn workspace_lockfile_has_no_yanked_aes_chacha20_spin() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let manifest = read(&root, "Cargo.toml");
    assert!(
        !manifest.contains("third_party/chacha20")
            && !manifest.contains("RustCrypto/stream-ciphers")
            && !manifest.contains("git = \"https://github.com/rustls/rustls\"")
            && !manifest.contains("git = \"https://github.com/yfedoseev/office_oxide\""),
        "chacha20 0.10.2 and rustls 0.23.49 come from the crates.io index. office_oxide 0.1.17 is the crates.io release named on 2026-11-15, ahead of that delay. None of them is a git pin or a path copy:\n{manifest}"
    );
    let lock = read(&root, "Cargo.lock");
    for (name, version) in [
        ("aes", "0.9.0"),
        ("chacha20", "0.10.0"),
        ("chacha20", "0.10.1"),
        ("spin", "0.9.8"),
        ("spin", "0.10.0"),
    ] {
        let present = lock.split("[[package]]").any(|pkg| {
            pkg.lines()
                .any(|line| line.trim() == format!("name = \"{name}\""))
                && pkg
                    .lines()
                    .any(|line| line.trim() == format!("version = \"{version}\""))
        });
        assert!(!present, "Cargo.lock must not list yanked {name} {version}");
    }
    let registry = "source = \"registry+https://github.com/rust-lang/crates.io-index\"";
    for (name, version) in [
        ("chacha20", "0.10.2"),
        ("rustls", "0.23.49"),
        ("office_oxide", "0.1.17"),
    ] {
        let pkg = lock.split("[[package]]").find(|pkg| {
            pkg.lines()
                .any(|line| line.trim() == format!("name = \"{name}\""))
                && pkg
                    .lines()
                    .any(|line| line.trim() == format!("version = \"{version}\""))
        });
        let pkg = pkg.unwrap_or_else(|| panic!("Cargo.lock must list {name} {version}"));
        assert!(
            pkg.contains(registry) && !pkg.contains("git+"),
            "lockfile {name} {version} must be the registry source, not a git pin:\n{pkg}"
        );
    }
}

#[test]
fn workspace_lockfile_has_no_unmaintained_smartstring() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let manifest = read(&root, "Cargo.toml");
    assert!(
        !manifest.contains("third_party/rhai"),
        "workspace must not path-vendor rhai:\n{manifest}"
    );
}

#[test]
fn isolated_crane_package_src_does_not_load_parent_workspace() {
    let Some(root) = skip_or_root() else {
        return;
    };
    for rel in ["flake/cargo-mem-guard.nix", "flake/grok-nix-helper.nix"] {
        let src = read(&root, rel);
        assert!(
            src.contains("lib.fileset.toSource"),
            "{rel} must keep a fileset root so crane does not load the parent workspace Cargo.toml:\n{src}"
        );
        assert!(
            !src.contains("../Cargo.lock"),
            "{rel} must not vendor the monorepo Cargo.lock:\n{src}"
        );
    }
}

#[test]
fn grok_oss_package_sandbox_keeps_cargo_jobs_two() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    assert!(
        grok.contains("CARGO_BUILD_JOBS = \"2\""),
        "commonArgs / grok-oss must keep CARGO_BUILD_JOBS = \"2\" for the local/GHA package sandbox"
    );
    assert!(
        grok.contains("GROK_GIT_SHA")
            || read(&root, "flake.nix")
                .contains("GROK_GIT_SHA = self.shortRev or self.dirtyShortRev or \"unknown\""),
        "grok-oss still needs GROK_GIT_SHA from shortRev/dirtyShortRev"
    );
}

#[test]
fn workspace_artifacts_drop_git_sha_quality_keeps_it() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let quality = read(&root, "flake/workspace-quality.nix");
    assert!(
        quality.contains("removeAttrs commonArgs") && quality.contains("GROK_GIT_SHA"),
        "workspaceCargoArtifacts must drop GROK_GIT_SHA via removeAttrs commonArgs"
    );
    let artifacts_block = quality
        .split("workspaceCargoArtifacts = craneLib.buildDepsOnly")
        .nth(1)
        .unwrap_or("");
    let quality_block = quality
        .split("workspace-cargo-quality = craneLib.mkCargoDerivation")
        .nth(1)
        .unwrap_or("");
    assert!(
        artifacts_block.contains("removeAttrs commonArgs"),
        "workspaceCargoArtifacts must drop GROK_GIT_SHA"
    );
    assert!(
        !quality_block.contains("removeAttrs commonArgs"),
        "workspace-cargo-quality compiles pager-bin and must keep GROK_GIT_SHA"
    );
}

/// One `name =` let-binding. A later sibling is not part of this block.
fn split_named_block<'a>(src: &'a str, start: &str) -> &'a str {
    let Some(after) = src.split(start).nth(1) else {
        return "";
    };
    let mut offset = 0;
    for (i, line) in after.lines().enumerate() {
        if i > 0 {
            if let Some(rest) = line.strip_prefix("  ") {
                if !rest.starts_with(' ') {
                    if let Some((name, _)) = rest.split_once(" = ") {
                        if !name.is_empty()
                            && name
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                        {
                            return &after[..offset];
                        }
                    }
                }
            }
        }
        offset += line.len();
        if offset < after.len() {
            offset += 1;
        }
    }
    after
}

#[test]
fn cargo_artifacts_and_remote_drop_git_sha_packages_keep_it() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let drop_sha = "lib.removeAttrs commonArgs [ \"GROK_GIT_SHA\" ]";
    let artifacts = split_named_block(&grok, "cargoArtifacts = craneLib.buildDepsOnly");
    let artifacts_remote =
        split_named_block(&grok, "cargoArtifactsRemote = craneLib.buildDepsOnly");
    let pkg = split_named_block(&grok, "grok-oss = craneLib.buildPackage");
    let pkg_remote = split_named_block(&grok, "grok-oss-remote-bin = craneLib.buildPackage");
    assert!(
        artifacts.contains(drop_sha)
            && artifacts_remote.contains(drop_sha)
            && pkg_remote.contains(drop_sha),
        "cargoArtifacts, cargoArtifactsRemote, and grok-oss-remote-bin must drop GROK_GIT_SHA via lib.removeAttrs commonArgs [ \"GROK_GIT_SHA\" ]:\nartifacts:{artifacts}\nremote:{artifacts_remote}\npkg_remote:{pkg_remote}"
    );
    assert!(
        !pkg.contains("removeAttrs commonArgs"),
        "grok-oss keeps GROK_GIT_SHA and must not removeAttrs commonArgs:\n{pkg}"
    );
}

#[test]
fn grok_oss_remote_skips_check_and_uses_full_remote_codegen() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let pkg_remote = split_named_block(&grok, "grok-oss-remote-bin = craneLib.buildPackage");
    let artifacts_remote =
        split_named_block(&grok, "cargoArtifactsRemote = craneLib.buildDepsOnly");
    let pkg = split_named_block(&grok, "grok-oss = craneLib.buildPackage");
    let artifacts = split_named_block(&grok, "cargoArtifacts = craneLib.buildDepsOnly");
    assert!(
        pkg_remote.contains("doCheck = false")
            && pkg_remote.contains("CARGO_INCREMENTAL = \"0\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\""),
        "grok-oss-remote-bin must set doCheck = false, CARGO_INCREMENTAL = \"0\", CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\", and CARGO_PROFILE_RELEASE_STRIP = \"symbols\":\n{pkg_remote}"
    );
    assert!(
        artifacts_remote.contains("CARGO_INCREMENTAL = \"0\"")
            && artifacts_remote.contains("CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"")
            && artifacts_remote.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\""),
        "cargoArtifactsRemote must set CARGO_INCREMENTAL = \"0\", CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\", and CARGO_PROFILE_RELEASE_STRIP = \"symbols\":\n{artifacts_remote}"
    );
    assert!(
        pkg_remote.contains("CARGO_BUILD_JOBS = \"80\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_LTO = \"off\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_OPT_LEVEL = \"3\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_TRIM_PATHS = \"all\"")
            && pkg_remote.contains("MOLD_JOBS = \"80\"")
            && pkg_remote.contains("RUSTFLAGS = remoteSpeedRustflags")
            && artifacts_remote.contains("CARGO_BUILD_JOBS = \"80\"")
            && artifacts_remote.contains("CARGO_PROFILE_RELEASE_LTO = \"off\"")
            && artifacts_remote.contains("CARGO_PROFILE_RELEASE_OPT_LEVEL = \"3\"")
            && artifacts_remote.contains("CARGO_PROFILE_RELEASE_TRIM_PATHS = \"all\"")
            && artifacts_remote.contains("MOLD_JOBS = \"80\"")
            && artifacts_remote.contains("RUSTFLAGS = remoteSpeedRustflags"),
        "remote drvs must set CARGO_BUILD_JOBS=80, LTO off, opt-level 3, trim-paths all, MOLD_JOBS 80, remoteSpeedRustflags:\npkg_remote:{pkg_remote}\nartifacts_remote:{artifacts_remote}"
    );
    assert!(
        grok.contains("remoteSpeedRustflags")
            && grok.contains("-C link-arg=-fuse-ld=mold")
            && grok.contains("-C link-arg=-Wl,--threads=80")
            && !grok.contains("embed-metadata"),
        "grok-oss.nix must define remoteSpeedRustflags with mold --threads=80 and must not contain embed-metadata"
    );
    assert!(
        !pkg.contains("doCheck = false"),
        "local grok-oss must not set doCheck = false:\n{pkg}"
    );
    assert!(
        grok.contains("CARGO_BUILD_JOBS = \"2\""),
        "commonArgs / grok-oss must keep CARGO_BUILD_JOBS = \"2\" for the local/GHA package sandbox"
    );
    assert!(
        !pkg.contains("CARGO_BUILD_JOBS = \"80\"")
            && !artifacts.contains("CARGO_BUILD_JOBS = \"80\""),
        "local grok-oss and local cargoArtifacts must not set CARGO_BUILD_JOBS = \"80\":\npkg:{pkg}\nartifacts:{artifacts}"
    );
    // Operator-named alignment: both remote blocks must set
    // CARGO_PROFILE_RELEASE_STRIP = "symbols". The fingerprint log had no
    // Cargo dirty: lines; rustc -C strip=symbols ran 1345 times on third-party
    // crates after unpacking cargoArtifactsRemote that lacked STRIP.
    assert!(
        artifacts_remote.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\"")
            && pkg_remote.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\""),
        "CARGO_PROFILE_RELEASE_STRIP = \"symbols\" is required on both cargoArtifactsRemote and grok-oss-remote-bin:\nartifacts_remote:{artifacts_remote}\npkg_remote:{pkg_remote}"
    );
    assert!(
        !pkg.contains("CARGO_INCREMENTAL = \"0\"")
            && !pkg.contains("CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"")
            && !pkg.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\"")
            && !pkg.contains("RUSTFLAGS = remoteSpeedRustflags")
            && !artifacts.contains("CARGO_INCREMENTAL = \"0\"")
            && !artifacts.contains("CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"")
            && !artifacts.contains("CARGO_PROFILE_RELEASE_STRIP = \"symbols\"")
            && !artifacts.contains("RUSTFLAGS = remoteSpeedRustflags"),
        "remote codegen, strip, and remoteSpeedRustflags stay off local grok-oss and local cargoArtifacts:\npkg:{pkg}\nartifacts:{artifacts}"
    );
}

#[test]
fn cargo_artifacts_remote_and_grok_oss_remote_share_fingerprint_profile_env() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let artifacts_remote =
        split_named_block(&grok, "cargoArtifactsRemote = craneLib.buildDepsOnly");
    let pkg_remote = split_named_block(&grok, "grok-oss-remote-bin = craneLib.buildPackage");
    let keys = [
        "CARGO_BUILD_JOBS = \"80\"",
        "CARGO_INCREMENTAL = \"0\"",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"",
        "CARGO_PROFILE_RELEASE_LTO = \"off\"",
        "CARGO_PROFILE_RELEASE_OPT_LEVEL = \"3\"",
        "CARGO_PROFILE_RELEASE_TRIM_PATHS = \"all\"",
        "CARGO_PROFILE_RELEASE_STRIP = \"symbols\"",
        "MOLD_JOBS = \"80\"",
        "RUSTFLAGS = remoteSpeedRustflags",
    ];
    for key in keys {
        assert!(
            artifacts_remote.contains(key) && pkg_remote.contains(key),
            "cargoArtifactsRemote and grok-oss-remote-bin must share fingerprint profile env {key}:\nartifacts_remote:{artifacts_remote}\npkg_remote:{pkg_remote}"
        );
    }
    assert!(
        artifacts_remote.contains("lib.removeAttrs commonArgs [ \"GROK_GIT_SHA\" ]"),
        "cargoArtifactsRemote must still drop GROK_GIT_SHA via lib.removeAttrs commonArgs [ \"GROK_GIT_SHA\" ]:\n{artifacts_remote}"
    );
}

#[test]
fn deps_profile_release_strip_matches_package() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let artifacts_remote =
        split_named_block(&grok, "cargoArtifactsRemote = craneLib.buildDepsOnly");
    let pkg_remote = split_named_block(&grok, "grok-oss-remote-bin = craneLib.buildPackage");
    let strip = "CARGO_PROFILE_RELEASE_STRIP = \"symbols\"";
    // Operator-named alignment from the fingerprint log (rustc -C strip=symbols
    // 1345 times on third-party crates; drv-env STRIP mismatch). Not fitting a
    // test to code.
    assert!(
        artifacts_remote.contains(strip) && pkg_remote.contains(strip),
        "cargoArtifactsRemote STRIP must match grok-oss-remote-bin STRIP ({strip}):\nartifacts_remote:{artifacts_remote}\npkg_remote:{pkg_remote}"
    );
}

#[test]
fn package_profile_release_strip_is_none() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let pkg = split_named_block(&grok, "grok-oss = craneLib.buildPackage");
    let artifacts = split_named_block(&grok, "cargoArtifacts = craneLib.buildDepsOnly");
    // Local grok-oss / cargoArtifacts leave CARGO_PROFILE_RELEASE_STRIP unset
    // (Cargo default none). Remote STRIP stays on the two remote blocks only.
    assert!(
        !pkg.contains("CARGO_PROFILE_RELEASE_STRIP")
            && !artifacts.contains("CARGO_PROFILE_RELEASE_STRIP"),
        "local grok-oss and local cargoArtifacts must leave CARGO_PROFILE_RELEASE_STRIP unset (Cargo default none):\npkg:{pkg}\nartifacts:{artifacts}"
    );
}

/// `.git` / `target` / `.grok-git-sha` named as a hash exclude, not rsync snapshot.
fn check_remote_hash_excludes(src: &str, name: &str) -> bool {
    src.lines().any(|line| {
        let t = line.trim();
        if t.starts_with('#') || t.contains("rsync") {
            return false;
        }
        if !(t.contains("prune")
            || t.contains("--exclude")
            || t.contains("-name ")
            || t.contains("-name\t"))
        {
            return false;
        }
        let mut rest = t;
        while let Some(idx) = rest.find(name) {
            let after = rest.as_bytes().get(idx + name.len()).copied();
            let boundary = match after {
                None => true,
                Some(b) => !b.is_ascii_alphanumeric() && b != b'_' && b != b'-' && b != b'.',
            };
            if boundary {
                return true;
            }
            rest = &rest[idx + 1..];
        }
        false
    })
}

#[test]
fn grok_oss_remote_decouples_git_sha_from_rust_compilation() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let grok = read(&root, "flake/grok-oss.nix");
    let drop_sha = "lib.removeAttrs commonArgs [ \"GROK_GIT_SHA\" ]";
    let remote_bin = split_named_block(&grok, "grok-oss-remote-bin = craneLib.buildPackage");
    let wrapper = split_named_block(&grok, "grok-oss-remote = pkgs.runCommand");
    assert!(
        grok.contains("grok-oss-remote-bin = craneLib.buildPackage"),
        "flake/grok-oss.nix must define grok-oss-remote-bin = craneLib.buildPackage:\n{grok}"
    );
    assert!(
        remote_bin.contains(drop_sha),
        "grok-oss-remote-bin must compile with {drop_sha} so GROK_GIT_SHA is not a rustc env:\n{remote_bin}"
    );
    let speed = [
        "CARGO_BUILD_JOBS = \"80\"",
        "doCheck = false",
        "CARGO_INCREMENTAL = \"0\"",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS = \"80\"",
        "CARGO_PROFILE_RELEASE_LTO = \"off\"",
        "CARGO_PROFILE_RELEASE_OPT_LEVEL = \"3\"",
        "CARGO_PROFILE_RELEASE_TRIM_PATHS = \"all\"",
        "CARGO_PROFILE_RELEASE_STRIP = \"symbols\"",
        "MOLD_JOBS = \"80\"",
        "RUSTFLAGS = remoteSpeedRustflags",
    ];
    for key in speed {
        assert!(
            remote_bin.contains(key),
            "grok-oss-remote-bin must keep 80-core remote speed flag {key}:\n{remote_bin}"
        );
    }
    assert!(
        grok.contains("grok-oss-remote = pkgs.runCommand")
            && !grok.contains("grok-oss-remote = craneLib.buildPackage"),
        "grok-oss-remote must be a thin pkgs.runCommand wrapper, not craneLib.buildPackage:\n{grok}"
    );
    assert!(
        wrapper.contains("makeWrapper") && wrapper.contains("${grok-oss-remote-bin}/bin/grok-oss"),
        "grok-oss-remote must wrap ${{grok-oss-remote-bin}}/bin/grok-oss via makeWrapper:\n{wrapper}"
    );
    assert!(
        wrapper.contains("$out/bin/.grok-oss-wrapped"),
        "grok-oss-remote must symlink $out/bin/.grok-oss-wrapped:\n{wrapper}"
    );
    assert!(
        wrapper.contains("--set GROK_INSTALLED_GIT_SHA")
            && wrapper.contains("GROK_TESSERACT_BIN")
            && wrapper.contains("TESSDATA_PREFIX")
            && wrapper.contains("LD_LIBRARY_PATH"),
        "grok-oss-remote must --set GROK_INSTALLED_GIT_SHA, GROK_TESSERACT_BIN, TESSDATA_PREFIX, and LD_LIBRARY_PATH:\n{wrapper}"
    );
    assert!(
        wrapper.contains("GROK_GIT_SHA = commonArgs.GROK_GIT_SHA;"),
        "grok-oss-remote must keep GROK_GIT_SHA = commonArgs.GROK_GIT_SHA;:\n{wrapper}"
    );
}

#[test]
fn check_remote_caches_green_receipt_by_source_content_hash_with_force_bypass() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    let cache_dir = "/home/nixbuilder/grok-oss-target/check-remote-cache";
    assert!(
        remote.contains(cache_dir),
        "check-remote must use {cache_dir}:\n{remote}"
    );
    let hashed = remote.contains("sha256sum")
        || remote.contains("nix-hash")
        || remote.contains("nix hash ")
        || remote.contains("openssl dgst");
    assert!(
        hashed && remote.contains("/home/nixbuilder/grok-oss-src"),
        "check-remote must hash /home/nixbuilder/grok-oss-src (sha256sum or nix-hash):\n{remote}"
    );
    for name in [".git", "target", ".grok-git-sha"] {
        assert!(
            check_remote_hash_excludes(&remote, name),
            "check-remote must exclude {name} when hashing /home/nixbuilder/grok-oss-src:\n{remote}"
        );
    }
    let force = remote.contains("GROK_CHECK_REMOTE_FORCE=1")
        || (remote.contains("GROK_CHECK_REMOTE_FORCE")
            && (remote.contains("== \"1\"")
                || remote.contains("= \"1\"")
                || remote.contains("!= \"1\"")
                || remote.contains("== 1")
                || remote.contains("!= 1")));
    assert!(
        force,
        "check-remote must support GROK_CHECK_REMOTE_FORCE=1 bypass:\n{remote}"
    );
    assert!(
        remote.contains("cache_hit=1")
            && remote.contains("cache_key")
            && remote.contains("cached_at_utc"),
        "check-remote must print a cache-hit banner (cache_hit=1, cache_key, cached_at_utc):\n{remote}"
    );
    let cache_hit_at = remote
        .find("cache_hit=1")
        .expect("cache_hit=1 after the banner assert");
    let nextest_at = remote
        .find("cargo nextest run --workspace --locked")
        .expect("check-remote must run cargo nextest run --workspace --locked");
    assert!(
        cache_hit_at < nextest_at,
        "cache-hit banner must run before nextest so a hit can exit 0 without re-running nextest:\n{remote}"
    );
    let hit_lo = cache_hit_at.saturating_sub(500);
    let hit_hi = cache_hit_at.saturating_add(500).min(remote.len());
    let hit_window = &remote[hit_lo..hit_hi];
    assert!(
        hit_window.contains("exit 0"),
        "cache hit must exit 0 without re-running nextest:\n{hit_window}"
    );
    let after_nextest = &remote[nextest_at..];
    let atomic = after_nextest.lines().any(|line| {
        let t = line.trim();
        !t.starts_with('#')
            && (t.contains("mv -f")
                || t.contains("mv --")
                || t.starts_with("mv ")
                || t.contains(" mv "))
    });
    assert!(
        atomic,
        "check-remote must write the cache receipt atomically (mv) only after a green pass:\n{after_nextest}"
    );
}

#[test]
fn just_install_does_not_enable_ssh_compression() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    let remote = recipe_body(&just, "check-remote");
    let extra_ssh_known_hosts =
        r#"extra_ssh="-o UserKnownHostsFile=${known_hosts} -o StrictHostKeyChecking=yes""#;
    let install_code: String = install
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !install_code.lines().any(|line| {
            let t = line.trim();
            t.contains("-o Compression=yes")
                && (t.contains("extra_ssh") || t.contains("NIX_SSHOPTS"))
        }),
        "just install extra_ssh / NIX_SSHOPTS must not contain -o Compression=yes:\n{install}"
    );
    assert!(
        install.contains(extra_ssh_known_hosts),
        "just install must keep extra_ssh=\"-o UserKnownHostsFile=${{known_hosts}} -o StrictHostKeyChecking=yes\":\n{install}"
    );
    assert!(
        install.contains("nix copy --from")
            && install.contains("--no-check-sigs")
            && install.contains("nix-store --add-root")
            && install.contains("grok-oss.prev")
            && install.contains("wrapProgram"),
        "just install must keep nix copy --from, --no-check-sigs, nix-store --add-root, grok-oss.prev, and wrapProgram:\n{install}"
    );
    assert!(
        remote.contains(extra_ssh_known_hosts) && !remote.contains("Compression=yes"),
        "check-remote extra_ssh stays known_hosts and StrictHostKeyChecking only:\n{remote}"
    );
}

#[test]
fn named_remote_cargo_source_contracts() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let named = recipe_body(&just, "remote_named_cargo");
    let test_body = recipe_body(&just, "test-remote");
    let cargo_body = recipe_body(&just, "cargo-remote");
    let test_code: String = test_body
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !test_code.contains("grok_helper")
            && !test_code.contains("grok_nix_helper_bin")
            && !test_code.contains("remote-named-cargo"),
        "test-remote must not call grok_helper, grok_nix_helper_bin, or remote-named-cargo:\n{test_body}"
    );
    assert!(
        test_code.contains("\"${remote_args[@]}\""),
        "test-remote must pass the filter to nextest:\n{test_body}"
    );
    assert!(
        test_code.contains("-p|--package|--package=*"),
        "test-remote must detect -p, --package, or --package=:\n{test_body}"
    );
    assert!(
        test_code.contains("workspace_args=()")
            && test_code.contains("workspace_args=(--workspace)"),
        "test-remote must drop --workspace for a package filter and keep it otherwise:\n{test_body}"
    );
    assert!(
        test_code.contains("cargo nextest run \"${workspace_args[@]}\" --locked --build-jobs"),
        "test-remote nextest must take --workspace only from workspace_args:\n{test_body}"
    );
    let nextest_lines: Vec<&str> = test_code
        .lines()
        .filter(|line| line.contains("cargo nextest run"))
        .collect();
    assert_eq!(
        nextest_lines.len(),
        1,
        "test-remote runs one nextest job, not several copies: {nextest_lines:?}"
    );
    assert!(
        !nextest_lines[0].contains("--workspace"),
        "test-remote must not glue --workspace onto the nextest line: {}",
        nextest_lines[0]
    );
    assert!(
        !test_code.contains("cargo fmt") && !test_code.contains("cargo test --workspace --doc"),
        "test-remote must not run the unfiltered quality suite:\n{test_body}"
    );
    assert!(
        cargo_body.contains("remote-named-cargo"),
        "cargo-remote must invoke grok-nix-helper remote-named-cargo:\n{cargo_body}"
    );
    assert!(
        !named.contains("just ci") && !named.contains("just test"),
        "named remote cargo must not run host just ci/test:\n{named}"
    );
    let helper = read(
        &root,
        "crates/codegen/grok-nix-helper/src/remote_named_cargo.rs",
    );
    assert!(
        helper.contains("GROK_NIX_FORCE_REMOTE"),
        "remote-named-cargo helper must set GROK_NIX_FORCE_REMOTE"
    );
    assert!(
        helper.contains("require_remote_builder"),
        "remote-named-cargo helper must invoke require_remote_builder"
    );
    assert!(
        helper.contains("--impure"),
        "nix build must pass --impure so builtins.getEnv sees the filter"
    );
    assert!(
        helper.contains(".#workspace-cargo-named-test"),
        "helper must nix build .#workspace-cargo-named-test as one argv word"
    );
    assert!(
        helper.contains("GROK_REMOTE_TEST_ARGS"),
        "must export GROK_REMOTE_TEST_ARGS for flake getEnv"
    );
    assert!(
        helper.contains("GROK_REMOTE_CARGO_KIND"),
        "must export GROK_REMOTE_CARGO_KIND"
    );
    assert!(
        helper.contains("--no-run"),
        "helper must reject --no-run for test/nextest"
    );
    let flake = quality_src(&root);
    assert!(
        flake.contains("workspace-cargo-named-test"),
        "flake must define workspace-cargo-named-test"
    );
    assert!(
        flake.contains("cargo test --locked"),
        "named-test must run cargo test --locked"
    );
    assert!(
        flake.contains("nextest run --locked"),
        "named-test must be able to run cargo nextest run --locked"
    );
    let named_nix = read(&root, "flake/workspace-named-test.nix");
    assert!(
        named_nix.contains("--build-jobs \"$CARGO_LINK_JOBS\""),
        "named-test nextest compile/link must pass --build-jobs \"$CARGO_LINK_JOBS\":\n{named_nix}"
    );
    assert!(
        named_nix.contains("clippy-driver") && named_nix.contains("cargo build"),
        "named-test must support clippy-driver lint and cargo build kinds"
    );
    assert!(
        !named_nix.contains("--no-run"),
        "workspace-cargo-named-test must not be compile-only"
    );
    assert!(
        named_nix.contains("preferLocalBuild = false"),
        "named-test must set preferLocalBuild = false"
    );
    assert!(
        named_nix.contains("surmount-remote"),
        "named-test must require surmount-remote"
    );
    assert!(
        named_nix.contains("builtins.getEnv \"GROK_REMOTE_TEST_ARGS\""),
        "named-test must read GROK_REMOTE_TEST_ARGS via builtins.getEnv"
    );
    assert!(
        named_nix.contains("workspaceCargoArtifacts"),
        "named-test must reuse workspaceCargoArtifacts"
    );
    let clippy_kind = named_nix
        .split("clippy)")
        .nth(1)
        .and_then(|s| s.split("build)").next())
        .unwrap_or("");
    assert!(
        clippy_kind.contains("--all-targets"),
        "named-test clippy kind must cargo check --all-targets:\n{clippy_kind}"
    );
}

/// Product helper source only. Unit tests may name a forbidden SSH option in a
/// negative assert; that is not the preflight setting it.
fn rust_production_src(src: &str) -> &str {
    match src.find("#[cfg(test)]") {
        Some(i) => &src[..i],
        None => src,
    }
}

fn recipe_must_not_nix_build_helper(name: &str, body: &str) {
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        if t.contains("nix build") && t.contains("grok-nix-helper") {
            panic!("{name} must not nix-build grok-nix-helper:\n{line}\n{body}");
        }
        if t.contains(".#grok-nix-helper") {
            panic!("{name} must not realize .#grok-nix-helper:\n{line}\n{body}");
        }
    }
}

fn recipe_exports_preflight_label_before_require(body: &str, label: &str, recipe: &str) {
    let export = format!(r#"export GROK_REMOTE_PREFLIGHT_LABEL="{label}""#);
    let export_pos = body.find(&export).unwrap_or(usize::MAX);
    let req_pos = body
        .find("just require_remote_builder")
        .unwrap_or(usize::MAX);
    assert!(
        export_pos < req_pos,
        "{recipe} must export GROK_REMOTE_PREFLIGHT_LABEL=\"{label}\" before just require_remote_builder:\n{body}"
    );
}

#[test]
fn require_remote_builder_is_justfile_preflight_without_helper() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let body = recipe_body(&just, "require_remote_builder");
    recipe_must_not_nix_build_helper("require_remote_builder", &body);
    assert!(
        !body.contains("grok_helper") && !body.contains("grok_nix_helper_bin"),
        "require_remote_builder must be justfile/uname/SSH preflight, not a grok-nix-helper trampoline:\n{body}"
    );
    assert!(
        body.contains("GROK_NIX_REMOTE_SYSTEM_FEATURES"),
        "require_remote_builder must accept an injected daemon feature list:\n{body}"
    );
    assert!(
        body.contains("ssh-keygen") && body.contains("GROK_NIX_KNOWN_HOSTS"),
        "require_remote_builder must check this account's known_hosts with ssh-keygen:\n{body}"
    );
    assert!(
        body.contains("surmount-remote"),
        "require_remote_builder must require surmount-remote:\n{body}"
    );
    assert!(
        !body.contains("StrictHostKeyChecking=no"),
        "require_remote_builder must not set StrictHostKeyChecking=no:\n{body}"
    );
    assert!(
        just.contains("check-remote:") && just.contains("require_remote_builder"),
        "check-remote must invoke require_remote_builder"
    );
    let same_path = recipe_body(&just, "test-check-remote-preflight-same-path-as-nix-ssh");
    let daemon = recipe_body(&just, "test-check-remote-preflight-remote-daemon-features");
    for (name, probe) in [
        (
            "test-check-remote-preflight-same-path-as-nix-ssh",
            same_path.as_str(),
        ),
        (
            "test-check-remote-preflight-remote-daemon-features",
            daemon.as_str(),
        ),
    ] {
        assert!(
            !probe.contains("recipe_body"),
            "{name} must not grep the require_remote_builder body; source contracts are justfile_contracts + helper .rs:\n{probe}"
        );
    }
    let helper = read(
        &root,
        "crates/codegen/grok-nix-helper/src/require_remote_builder.rs",
    );
    let helper_prod = rust_production_src(&helper);
    assert!(
        helper_prod.contains("GROK_NIX_REMOTE_SYSTEM_FEATURES")
            || helper_prod.contains("remote_system_features"),
        "require-remote-builder must accept an injected daemon feature list"
    );
    assert!(
        helper_prod.contains("surmount-remote"),
        "require-remote-builder must require surmount-remote"
    );
    assert!(
        helper_prod.contains("StrictHostKeyChecking=yes"),
        "require-remote-builder must keep host-key checks on:\n{helper_prod}"
    );
    assert!(
        !helper_prod.contains("StrictHostKeyChecking=no"),
        "require-remote-builder must not set StrictHostKeyChecking=no:\n{helper_prod}"
    );
}

#[test]
fn require_remote_builder_success_banners_use_recipe_label() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let body = recipe_body(&just, "require_remote_builder");
    assert!(
        body.contains("GROK_REMOTE_PREFLIGHT_LABEL"),
        "require_remote_builder must read GROK_REMOTE_PREFLIGHT_LABEL:\n{body}"
    );
    assert!(
        body.contains(r#"echo "==> ${label}: using builders file ${file}""#),
        "success banner for the builders file must use the recipe label prefix:\n{body}"
    );
    assert!(
        body.contains(
            r#"echo "==> ${label}: NIX_SSHOPTS uses this account's known_hosts (host-key checks stay on)""#
        ),
        "success banner for NIX_SSHOPTS must use the recipe label prefix:\n{body}"
    );
    assert!(
        body.contains(
            r#"echo "==> ${label}: rustc, clippy, and nextest run on the builder. This laptop does not run them. The builder must list surmount-remote.""#
        ),
        "success banner for rustc/clippy/nextest must use the recipe label prefix:\n{body}"
    );
    for line in body.lines() {
        let t = line.trim();
        if t.contains("echo ")
            && t.contains(">&2")
            && t.contains("just check-remote")
            && !t.contains("${label}")
        {
            panic!(
                "failure text must not hardcode just check-remote (install and test-remote must not be branded as check-remote):\n{t}\n{body}"
            );
        }
    }
    let helper = read(
        &root,
        "crates/codegen/grok-nix-helper/src/require_remote_builder.rs",
    );
    let helper_prod = rust_production_src(&helper);
    assert!(
        helper_prod.contains("GROK_REMOTE_PREFLIGHT_LABEL") && helper_prod.contains("{label}"),
        "helper require-remote-builder must read GROK_REMOTE_PREFLIGHT_LABEL and print the recipe label:\n{helper_prod}"
    );
}

#[test]
fn just_install_exports_install_preflight_label() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let install = recipe_body(&just, "install");
    recipe_exports_preflight_label_before_require(&install, "just install", "just install");
}

#[test]
fn just_check_remote_exports_check_remote_preflight_label() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    recipe_exports_preflight_label_before_require(
        &remote,
        "just check-remote",
        "just check-remote",
    );
}

#[test]
fn just_test_remote_exports_test_remote_preflight_label() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "test-remote");
    recipe_exports_preflight_label_before_require(&remote, "just test-remote", "just test-remote");
}

#[test]
fn require_remote_builder_emits_grok_oss_target_only_for_check_remote() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let body = recipe_body(&just, "require_remote_builder");
    let gate = r#"[[ "${label}" == "just check-remote" ]]"#;
    let gate_pos = body.find(gate).unwrap_or(usize::MAX);
    let src_pos = body.find("grok-oss-src").unwrap_or(usize::MAX);
    let target_pos = body.find("grok-oss-target").unwrap_or(usize::MAX);
    let quality_pos = body.find("quality derivation").unwrap_or(usize::MAX);
    assert!(
        gate_pos < src_pos && gate_pos < target_pos && gate_pos < quality_pos,
        "grok-oss-src / grok-oss-target / quality-derivation success lines must emit only when the label is just check-remote:\n{body}"
    );
    assert!(
        body.contains("source is rsynced to /home/nixbuilder/grok-oss-src")
            && body.contains("Incremental cargo output stays at /home/nixbuilder/grok-oss-target")
            && body.contains("does not realize the quality derivation"),
        "check-remote-only success lines must still name grok-oss-src, grok-oss-target, and the quality derivation:\n{body}"
    );
    let after_gate = &body[gate_pos..];
    assert!(
        after_gate.contains("grok-oss-src")
            && after_gate.contains("grok-oss-target")
            && after_gate.contains("quality derivation"),
        "gated block must contain the grok-oss-src / grok-oss-target / quality-derivation success lines:\n{after_gate}"
    );
}

#[test]
fn require_remote_builder_unset_label_defaults_to_check_remote() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let body = recipe_body(&just, "require_remote_builder");
    assert!(
        body.contains("${GROK_REMOTE_PREFLIGHT_LABEL:-just check-remote}"),
        "unset GROK_REMOTE_PREFLIGHT_LABEL must default to just check-remote so direct just require_remote_builder calls keep current success banners:\n{body}"
    );
    let same_path = recipe_body(&just, "test-check-remote-preflight-same-path-as-nix-ssh");
    let daemon = recipe_body(&just, "test-check-remote-preflight-remote-daemon-features");
    let dest = recipe_body(
        &just,
        "test-require-remote-builder-ssh-destination-from-machines-file",
    );
    for (name, probe) in [
        (
            "test-check-remote-preflight-same-path-as-nix-ssh",
            same_path.as_str(),
        ),
        (
            "test-check-remote-preflight-remote-daemon-features",
            daemon.as_str(),
        ),
        (
            "test-require-remote-builder-ssh-destination-from-machines-file",
            dest.as_str(),
        ),
    ] {
        assert!(
            !probe.contains("GROK_REMOTE_PREFLIGHT_LABEL"),
            "{name} must call just require_remote_builder without GROK_REMOTE_PREFLIGHT_LABEL so the unset default stays just check-remote:\n{probe}"
        );
    }
    let helper = read(
        &root,
        "crates/codegen/grok-nix-helper/src/require_remote_builder.rs",
    );
    let helper_prod = rust_production_src(&helper);
    assert!(
        helper_prod.contains("GROK_REMOTE_PREFLIGHT_LABEL")
            && helper_prod.contains("{label}")
            && helper_prod.contains(r#""just check-remote""#),
        "helper require-remote-builder must default an unset GROK_REMOTE_PREFLIGHT_LABEL to just check-remote:\n{helper_prod}"
    );
}

#[test]
fn check_remote_and_require_remote_builder_do_not_nix_build_helper() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    let req = recipe_body(&just, "require_remote_builder");
    recipe_must_not_nix_build_helper("check-remote", &remote);
    recipe_must_not_nix_build_helper("require_remote_builder", &req);
    assert!(
        !req.contains("grok_helper") && !req.contains("grok_nix_helper_bin"),
        "require_remote_builder must not locate grok-nix-helper:\n{req}"
    );
    assert!(
        remote.contains("just require_remote_builder"),
        "check-remote must still invoke require_remote_builder:\n{remote}"
    );
}

#[test]
fn require_system_and_current_system_do_not_require_helper_binary() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let require = recipe_body(&just, "require_system");
    let current = recipe_body(&just, "current_system");
    for (name, body) in [
        ("require_system", require.as_str()),
        ("current_system", current.as_str()),
    ] {
        assert!(
            !body.contains("grok_helper")
                && !body.contains("grok_nix_helper_bin")
                && !body.contains("grok-nix-helper"),
            "{name} must not require a prebuilt grok-nix-helper (CI_SYSTEM or uname in the justfile):\n{body}"
        );
        assert!(
            !body.contains("nix-current-system.sh"),
            "{name} must not reintroduce scripts/nix-current-system.sh:\n{body}"
        );
    }
    assert!(
        current.contains("CI_SYSTEM") && current.contains("uname"),
        "current_system must map CI_SYSTEM or uname without the helper:\n{current}"
    );
    assert!(
        require.contains("just current_system")
            || (require.contains("CI_SYSTEM") && require.contains("uname")),
        "require_system must use the justfile uname/CI_SYSTEM path, not the helper:\n{require}"
    );
    assert!(
        require.contains("^[a-zA-Z0-9_]+-[a-zA-Z0-9_]+$") || require.contains("a-zA-Z0-9_"),
        "require_system must refuse unsafe CI_SYSTEM interpolation:\n{require}"
    );
    let system_line = just
        .lines()
        .find(|l| l.starts_with("system :="))
        .unwrap_or("");
    for needle in [
        "Linux-x86_64",
        "x86_64-linux",
        "Linux-aarch64|Linux-arm64",
        "aarch64-linux",
        "Darwin-x86_64",
        "x86_64-darwin",
        "Darwin-arm64",
        "aarch64-darwin",
    ] {
        assert!(
            system_line.contains(needle) && current.contains(needle),
            "parse-time system := and current_system must share uname map needle {needle}:\n{system_line}\n{current}"
        );
    }
}

#[test]
fn grok_helper_does_not_exec_empty_helper_path() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let helper = recipe_body(&just, "grok_helper");
    assert!(
        !helper.contains("exec \"$(just grok_nix_helper_bin)\""),
        "grok_helper must not exec a command substitution of grok_nix_helper_bin (empty path becomes exec: : not found):\n{helper}"
    );
    assert!(
        helper.contains("helper=") && helper.contains("grok_nix_helper_bin"),
        "grok_helper must assign the path from grok_nix_helper_bin before exec:\n{helper}"
    );
    assert!(
        helper.contains("-z") || helper.contains("empty"),
        "grok_helper must refuse an empty helper path:\n{helper}"
    );
    assert!(
        helper.contains("grok-nix-helper"),
        "grok_helper must fail loud with the helper name, not exec: : not found:\n{helper}"
    );
    assert!(
        helper.contains("exec \"${helper}\"") || helper.contains("exec \"$helper\""),
        "grok_helper must exec the assigned helper path:\n{helper}"
    );
    assert!(
        !just.contains("exec \"$(just grok_nix_helper_bin)\""),
        "no recipe may exec grok_nix_helper_bin via command substitution (empty path is exec: : not found)"
    );
}

#[test]
fn grok_nix_helper_bin_locate_order_does_not_cargo_on_force_remote() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let bin = recipe_body(&just, "grok_nix_helper_bin");
    assert!(
        bin.contains("GROK_NIX_HELPER") && bin.contains("command -v grok-nix-helper"),
        "grok_nix_helper_bin must locate GROK_NIX_HELPER then PATH:\n{bin}"
    );
    assert!(
        bin.contains("result/bin/grok-nix-helper")
            && bin.contains("target/release/grok-nix-helper")
            && bin.contains("target/debug/grok-nix-helper"),
        "grok_nix_helper_bin locate order is GROK_NIX_HELPER, PATH, result/bin, crate target:\n{bin}"
    );
    assert!(
        !bin.contains("cargo build") && !bin.contains("cargo run") && !bin.contains("cargo test"),
        "grok_nix_helper_bin must not cargo/rustc the helper on this laptop:\n{bin}"
    );
    recipe_must_not_nix_build_helper("grok_nix_helper_bin", &bin);
    assert!(
        !bin.contains("GROK_NIX_FORCE_REMOTE"),
        "GROK_NIX_FORCE_REMOTE must not nix-build the helper; locate GROK_NIX_HELPER, PATH, result/bin, crate target only:\n{bin}"
    );
    assert!(
        !bin.contains("nix shell .#grok-nix-helper"),
        "do not tell the operator to nix shell / realize the helper first:\n{bin}"
    );
    for line in bin.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        assert!(
            !t.contains("nix build"),
            "grok_nix_helper_bin must not nix-build (later recipes locate only):\n{line}"
        );
    }
}

#[test]
fn check_remote_exports_force_remote_before_require_remote_builder() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    let force_pos = remote.find("GROK_NIX_FORCE_REMOTE=1").unwrap_or(usize::MAX);
    let req_pos = remote.find("require_remote_builder").unwrap_or(usize::MAX);
    assert!(
        force_pos < req_pos,
        "check-remote must export GROK_NIX_FORCE_REMOTE=1 before require_remote_builder so later nix_retry is force-remote (preflight itself does not nix-build the helper):\n{remote}"
    );
    assert!(
        remote.contains("just require_system") && remote.contains("just require_remote_builder"),
        "check-remote must still invoke require_system and require_remote_builder:\n{remote}"
    );
    for name in ["cargo-remote", "test-remote"] {
        let body = recipe_body(&just, name);
        assert!(
            body.contains("GROK_NIX_FORCE_REMOTE=1"),
            "{name} already force-remotes; export GROK_NIX_FORCE_REMOTE=1 before locating the helper:\n{body}"
        );
        assert!(
            !body.contains("exec \"$(just grok_nix_helper_bin)\""),
            "{name} must not exec grok_nix_helper_bin via command substitution:\n{body}"
        );
    }
}

#[test]
fn just_update_refreshes_workspace_and_flake_locks() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let update = recipe_body(&just, "update");
    let ws = must_contain_at(
        &update,
        "cargo update --manifest-path Cargo.toml",
        "just update workspace Cargo.lock",
    );
    let flake = must_contain_at(&update, "nix flake update", "just update flake.lock");
    assert!(
        !update.contains("crates/codegen/cargo-mem-guard/Cargo.toml")
            && !update.contains("crates/codegen/grok-nix-helper/Cargo.toml"),
        "just update must refresh one workspace lock, not crate-local locks:\n{update}"
    );
    assert!(
        ws < flake,
        "just update order is workspace Cargo.lock, then flake.lock:\n{update}"
    );
    let code = update
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code.contains("check-remote")
            && !code.contains("cargo build")
            && !code.contains("cargo test")
            && !code.contains("cargo check")
            && !code.contains("rustc"),
        "just update must not compile and must not run just check-remote:\n{update}"
    );
}

/// Nixpkgs deprecates `stdenv.isLinux` / `stdenv.isDarwin`. Evaluation
/// prints those warnings unless flake modules use `stdenv.hostPlatform`.
fn flake_nix_paths(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.join("flake.nix")];
    for dir in ["flake", "packaging/nixos"] {
        let d = root.join(dir);
        let Ok(rd) = fs::read_dir(&d) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "nix"))
            .collect();
        files.sort();
        out.extend(files);
    }
    out
}

fn production_nix_line(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && !t.starts_with('#')
}

#[test]
fn flake_modules_use_stdenv_host_platform_not_deprecated_stdenv_is_os() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let mut hits = Vec::new();
    let mut saw_host_linux = false;
    let mut saw_host_darwin = false;
    for path in flake_nix_paths(&root) {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let src = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        if src.contains("stdenv.hostPlatform.isLinux") {
            saw_host_linux = true;
        }
        if src.contains("stdenv.hostPlatform.isDarwin") {
            saw_host_darwin = true;
        }
        for (i, line) in src.lines().enumerate() {
            if !production_nix_line(line) {
                continue;
            }
            if line.contains("stdenv.isLinux") || line.contains("stdenv.isDarwin") {
                hits.push(format!("{rel}:{}:{line}", i + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "flake and Nix modules must use stdenv.hostPlatform.isLinux / stdenv.hostPlatform.isDarwin, not deprecated stdenv.isLinux / stdenv.isDarwin (evaluation warning):\n{}",
        hits.join("\n")
    );
    assert!(
        saw_host_linux,
        "flake modules still need at least one stdenv.hostPlatform.isLinux (Linux mold/dbus)"
    );
    assert!(
        saw_host_darwin,
        "flake modules still need at least one stdenv.hostPlatform.isDarwin (Darwin frameworks)"
    );
}

/// Specification 0016 clause 4.10. A long build is one job, at nice 19,
/// and that job is not wrapped in a five-minute timeout.
#[test]
fn long_build_is_one_nice_19_job_and_is_not_terminated_early() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    for name in ["check-remote", "test-remote"] {
        let body = recipe_body(&just, name);
        let nextest: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#') && line.contains("cargo nextest run"))
            .collect();
        assert_eq!(
            nextest.len(),
            1,
            "{name} runs one nextest job, not several copies: {nextest:?}"
        );
        assert!(
            nextest[0].contains("nice -n 19"),
            "{name} nextest runs at nice 19: {}",
            nextest[0]
        );
        assert!(
            !nextest[0].contains("timeout"),
            "{name} nextest line does not terminate the job early: {}",
            nextest[0]
        );
        assert!(
            !body.contains("timeout 5m") && !body.contains("timeout 300"),
            "{name} must not kill the remote job at five minutes"
        );
    }
}

#[test]
fn ci_tools_keeps_rsync_on_hermetic_path() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let ci = read(&root, "flake/ci-shell.nix");
    let tools = ci
        .split("ci-tools = pkgs.buildEnv")
        .nth(1)
        .expect("flake/ci-shell.nix must define ci-tools");
    let paths = tools
        .split("paths =")
        .nth(1)
        .expect("ci-tools must set paths");
    let block = paths
        .split("pathsToLink")
        .next()
        .expect("ci-tools paths must end before pathsToLink");
    assert!(
        block.contains("pkgs.rsync"),
        "ci-tools must include rsync so CI_LOW_MEM hermetic-path can spawn the files-from sender:\n{block}"
    );
    assert!(
        block.contains("pkgs.git"),
        "ci-tools must keep git on the hermetic PATH:\n{block}"
    );
    let quality = read(&root, "flake/workspace-quality.nix");
    assert!(
        quality.contains("pkgs.rsync"),
        "workspace-cargo-quality must include rsync so remote nextest can spawn the files-from sender"
    );
}

#[test]
fn rustdoc_fence_runnable_means_not_ignore_no_run_compile_fail() {
    assert!(
        rustdoc_fence_is_runnable(""),
        "unlabeled rustdoc fences are rust and runnable"
    );
    assert!(rustdoc_fence_is_runnable("rust"), "```rust is runnable");
    assert!(
        rustdoc_fence_is_runnable("should_panic"),
        "should_panic still executes"
    );
    assert!(
        rustdoc_fence_is_runnable("edition2024"),
        "edition tags still execute"
    );
    assert!(
        !rustdoc_fence_is_runnable("ignore"),
        "```ignore is not runnable"
    );
    assert!(
        !rustdoc_fence_is_runnable("rust,ignore"),
        "```rust,ignore is not runnable"
    );
    assert!(
        !rustdoc_fence_is_runnable("no_run"),
        "```no_run is not runnable"
    );
    assert!(
        !rustdoc_fence_is_runnable("compile_fail"),
        "```compile_fail is not runnable"
    );
    assert!(
        !rustdoc_fence_is_runnable("text"),
        "non-rust fences are not rustdoc tests"
    );
    assert!(
        !rustdoc_fence_is_runnable("python"),
        "non-rust fences are not rustdoc tests"
    );
    let hidden = "```rust\n# use std::collections::HashMap;\nlet m = HashMap::new();\n```\n";
    assert!(
        !markdown_runnable_rustdoc_fence_infos(hidden).is_empty(),
        "hidden # setup still counts as a runnable rustdoc fence"
    );
    let src = "/// ```\n/// let x = 1;\n/// ```\nfn f() {}\n";
    assert!(
        rust_source_has_runnable_rustdoc_fence(src),
        "line doc unlabeled fences are runnable"
    );
    let ignored = "//! ```rust,ignore\n//! let x = 1;\n//! ```\n";
    assert!(
        !rust_source_has_runnable_rustdoc_fence(ignored),
        "ignore fences in rustdoc must not count"
    );
}

#[test]
fn doctest_false_library_crates_must_not_contain_runnable_rustdoc_fences() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let workspace = read(&root, "Cargo.toml");
    let members = workspace_member_dirs(&root, &workspace);
    assert!(
        !members.is_empty(),
        "workspace Cargo.toml members list must not be empty"
    );
    let mut hits = Vec::new();
    for dir in members {
        let manifest_path = dir.join("Cargo.toml");
        let manifest = fs::read_to_string(&manifest_path).unwrap_or_else(|e| {
            panic!(
                "workspace member must have Cargo.toml at {}: {e}",
                manifest_path.display()
            )
        });
        let Some(lib) = toml_table_body(&manifest, "lib") else {
            continue;
        };
        if !toml_key_is_false(&lib, "doctest") {
            continue;
        }
        let src_dir = lib_src_dir(&dir, &manifest);
        let mut files = Vec::new();
        walk_rs_files(&src_dir, &mut files);
        for file in files {
            let src = fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            if rust_source_has_runnable_rustdoc_fence(&src) {
                hits.push(format!(
                    "{} (doctest = false) has a runnable rustdoc fence in {}",
                    dir.strip_prefix(&root).unwrap_or(&dir).display(),
                    file.strip_prefix(&root).unwrap_or(&file).display()
                ));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "library crates with doctest = false must not contain a runnable rustdoc fence (cargo test --doc would execute unlabeled/rust fences; ignore / no_run / compile_fail do not count; hidden # setup still counts):\n{}",
        hits.join("\n")
    );
}

#[test]
fn check_remote_and_workspace_quality_export_rustdocflags_mold_next_to_rustflags() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    rustdocflags_mold_next_to_rustflags(&remote, "just check-remote");
    let quality = read(&root, "flake/workspace-quality.nix");
    rustdocflags_mold_next_to_rustflags(&quality, "flake/workspace-quality.nix");
}

#[test]
fn check_local_adds_mold_to_rustdocflags_only_when_rustflags_already_uses_mold() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let local = recipe_body(&just, "check-local");
    let code = non_comment_lines(&local);
    let mold = "-C link-arg=-fuse-ld=mold";
    let doc_i = code
        .iter()
        .position(|l| l.contains("RUSTDOCFLAGS") && l.contains(mold));
    let doc_i = doc_i.unwrap_or_else(|| {
        panic!(
            "just check-local must add {mold:?} to RUSTDOCFLAGS when RUSTFLAGS already uses mold:\n{local}"
        )
    });
    let before = code[..doc_i].join("\n");
    assert!(
        before.contains("RUSTFLAGS")
            && before.contains("mold")
            && (before.contains("if ")
                || before.contains("case ")
                || before.contains("[[")
                || before.contains("[ ")),
        "just check-local must add mold to RUSTDOCFLAGS only when RUSTFLAGS already uses mold:\n{local}"
    );
    let lower = local.to_ascii_lowercase();
    assert!(
        !lower.contains("nix"),
        "just check-local must not mention nix:\n{local}"
    );
}

#[test]
fn quality_summary_records_wall_times_for_fmt_clippy_nextest_and_doctests() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    let quality = read(&root, "flake/workspace-quality.nix");
    let phase = quality_gate_build_phase(&quality);
    for (src, where_) in [
        (remote.as_str(), "just check-remote quality body"),
        (phase, "flake/workspace-quality.nix quality body"),
    ] {
        assert!(
            src.contains("quality-summary.txt"),
            "{where_} must write quality-summary.txt"
        );
        assert!(
            measures_wall_clock(src),
            "{where_} must measure wall time (date +%s, EPOCHSECONDS, or SECONDS)"
        );
        for phase_name in ["fmt", "clippy", "nextest", "doctest"] {
            assert!(
                records_phase_wall(src, phase_name),
                "{where_} must record a wall time for {phase_name} in the quality-summary.txt writer"
            );
        }
    }
}

#[test]
fn check_remote_and_workspace_quality_doctests_use_cargo_build_jobs_not_link_jobs() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let remote = recipe_body(&just, "check-remote");
    let quality = read(&root, "flake/workspace-quality.nix");
    let phase = quality_gate_build_phase(&quality);
    for (src, where_) in [
        (remote.as_str(), "just check-remote"),
        (phase, "flake/workspace-quality.nix"),
    ] {
        let line = quality_doctest_command_line(src, where_);
        assert!(
            line.contains("--jobs \"$CARGO_BUILD_JOBS\""),
            "{where_} doctests must pass --jobs \"$CARGO_BUILD_JOBS\": {line}"
        );
        assert!(
            !line.contains("CARGO_LINK_JOBS"),
            "{where_} doctests must not pass CARGO_LINK_JOBS: {line}"
        );
    }
}

#[test]
fn committed_doctest_crate_list_equals_crates_with_doctests() {
    let Some(root) = repo_root() else {
        return;
    };
    let scanned = match crate::doctest_crates::crates_with_doctests(&root) {
        Ok(v) => v,
        Err(e) => panic!("crates_with_doctests: {e}"),
    };
    let list = root.join(crate::doctest_crates::COMMITTED_LIST_REL);
    if let Err(e) = crate::doctest_crates::compare_scan_to_list_file(&scanned, &list) {
        panic!("{e}");
    }
}

fn quoted_inner_heredoc(justfile: &str, delimiter: &str) -> String {
    let open = format!("<<-'{delimiter}'");
    let start = justfile.find(&open).unwrap_or_else(|| {
        panic!("justfile must open quoted inner heredoc {delimiter} with {open}")
    });
    let after_open = &justfile[start + open.len()..];
    let body = after_open
        .strip_prefix('\n')
        .or_else(|| after_open.strip_prefix("\r\n"))
        .unwrap_or(after_open);
    let mut out = String::new();
    for line in body.lines() {
        if line.trim() == delimiter {
            assert!(
                !out.is_empty(),
                "{delimiter} quoted inner heredoc body must not be empty"
            );
            return out;
        }
        out.push_str(line.trim_start_matches('\t'));
        out.push('\n');
    }
    panic!("justfile must close quoted inner heredoc {delimiter}")
}

fn overlay_setup_script(inner: &str, delimiter: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    let mut seen = false;
    for line in inner.lines() {
        let t = line.trim();
        if !seen {
            out.push_str(line);
            out.push('\n');
            if t.starts_with("if ") && t.contains("SANDBOX") {
                seen = true;
                depth = 1;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        match t.split_whitespace().next().unwrap_or("") {
            "if" => depth += 1,
            "fi" => {
                depth -= 1;
                if depth == 0 {
                    return out;
                }
            }
            _ => {}
        }
    }
    panic!("{delimiter} inner heredoc must contain a SANDBOX overlay if-block:\n{inner}")
}

fn remote_run_script_name(delimiter: &str) -> &'static str {
    match delimiter {
        "GROK_CHECK_REMOTE_QUALITY" => "run-quality.sh",
        "GROK_TEST_REMOTE_RUN" => "run-test-remote.sh",
        other => panic!("unknown remote overlay delimiter {other}"),
    }
}

fn toml_key_value_block(body: &str, key: &str) -> Option<String> {
    let mut collecting: Option<String> = None;
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        let t = t.split('#').next().unwrap_or("").trim();
        if let Some(acc) = collecting.as_mut() {
            acc.push(' ');
            acc.push_str(t);
            if t.contains('}') {
                return Some(acc.clone());
            }
            continue;
        }
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let v = v.trim();
        if v.starts_with('{') && !v.contains('}') {
            collecting = Some(v.to_string());
            continue;
        }
        return Some(v.to_string());
    }
    collecting
}

fn inline_table_get(table: &str, key: &str) -> Option<String> {
    let inner = table.trim().trim_start_matches('{').trim_end_matches('}');
    for part in inner.split(',') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        if k.trim() == key {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn assert_slow_timeout_kills_hung_tests(body: &str, profile: &str) {
    let retries = toml_key_value_block(body, "retries").unwrap_or_else(|| {
        panic!("{profile} must keep existing retries {{ backoff = \"fixed\", count = 1, delay = \"1s\", jitter = false }}:\n{body}")
    });
    assert!(
        retries.contains("backoff = \"fixed\"")
            && retries.contains("count = 1")
            && retries.contains("delay = \"1s\"")
            && retries.contains("jitter = false"),
        "{profile} must keep existing retries {{ backoff = \"fixed\", count = 1, delay = \"1s\", jitter = false }}:\n{retries}"
    );
    let slow = toml_key_value_block(body, "slow-timeout").unwrap_or_else(|| {
        panic!(
            "{profile} must set slow-timeout = {{ period = \"60s\", terminate-after = 5, grace-period = \"10s\", on-timeout = \"fail\" }}:\n{body}"
        )
    });
    assert_eq!(
        inline_table_get(&slow, "period").as_deref(),
        Some("\"60s\""),
        "{profile} slow-timeout period must be \"60s\":\n{slow}"
    );
    assert_eq!(
        inline_table_get(&slow, "terminate-after").as_deref(),
        Some("5"),
        "{profile} slow-timeout terminate-after must be 5:\n{slow}"
    );
    assert_eq!(
        inline_table_get(&slow, "grace-period").as_deref(),
        Some("\"10s\""),
        "{profile} slow-timeout grace-period must be \"10s\":\n{slow}"
    );
    assert_eq!(
        inline_table_get(&slow, "on-timeout").as_deref(),
        Some("\"fail\""),
        "{profile} slow-timeout on-timeout must be \"fail\":\n{slow}"
    );
}

fn assert_unique_overlay_setup(inner: &str, delimiter: &str) {
    assert!(
        inner.contains("mktemp -d /home/nixbuilder/grok-oss-target/etc-overlay.XXXXXX"),
        "{delimiter} must mktemp a unique overlay under grok-oss-target:\n{inner}"
    );
    assert!(
        inner.contains("trap cleanup EXIT"),
        "{delimiter} must trap cleanup EXIT:\n{inner}"
    );
    assert!(
        inner.contains("trap 'exit 129' HUP"),
        "{delimiter} must trap HUP as exit 129:\n{inner}"
    );
    assert!(
        inner.contains("trap 'exit 130' INT"),
        "{delimiter} must trap INT as exit 130:\n{inner}"
    );
    assert!(
        inner.contains("trap 'exit 143' TERM"),
        "{delimiter} must trap TERM as exit 143:\n{inner}"
    );
    assert!(
        !inner.contains("exec bwrap"),
        "{delimiter} must not exec bwrap (background, wait, then clear sandbox_pid):\n{inner}"
    );
    assert!(
        inner.contains("sandbox_pid=\"\""),
        "{delimiter} must clear sandbox_pid so EXIT cleanup does not signal a finished process:\n{inner}"
    );
    assert!(
        inner.contains("if [[ ! -r \"${src}\" ]]")
            && inner.contains("cp -L")
            && inner.contains("${etc_copy}/hosts"),
        "{delimiter} must keep the /etc copy loop (skip unreadable entries, copy hosts as a regular file):\n{inner}"
    );
}

const BWRAP_STUB: &str = r#"#!/usr/bin/env bash
set -eu
etc_copy=""
prev=""
for a in "$@"; do
  if [[ "${prev}" == "--bind" ]]; then
    etc_copy="${a}"
    break
  fi
  prev="${a}"
done
mkdir -p "${BWRAP_STUB_DIR}"
printf '%s\n' "${etc_copy}" > "${BWRAP_STUB_DIR}/etc_copy"
printf '%s\n' "$$" > "${BWRAP_STUB_DIR}/pid"
mode="${BWRAP_STUB_MODE:-exit0}"
case "${mode}" in
  hold)
    while [[ ! -f "${BWRAP_STUB_DIR}/release" ]]; do
      sleep 0.05
    done
    exit 0
    ;;
  exit7)
    exit 7
    ;;
  ignore-term)
    trap '' TERM
    while [[ ! -f "${BWRAP_STUB_DIR}/release" ]]; do
      sleep 0.05
    done
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#;

struct OverlayWork {
    root: PathBuf,
    target: PathBuf,
    src: PathBuf,
    fake_etc: PathBuf,
    bin: PathBuf,
    sentinel: PathBuf,
}

impl OverlayWork {
    fn new(tag: &str, with_hosts: bool) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = env::temp_dir().join(format!(
            "grok-nix-helper-overlay-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let target = root.join("target");
        let src = root.join("src");
        let fake_etc = root.join("fake-etc");
        let bin = root.join("bin");
        let sentinel = target.join("etc-overlay.other-invocation");
        fs::create_dir_all(&target).unwrap_or_else(|e| panic!("mkdir {}: {e}", target.display()));
        fs::create_dir_all(&src).unwrap_or_else(|e| panic!("mkdir {}: {e}", src.display()));
        fs::create_dir_all(&fake_etc)
            .unwrap_or_else(|e| panic!("mkdir {}: {e}", fake_etc.display()));
        fs::create_dir_all(&bin).unwrap_or_else(|e| panic!("mkdir {}: {e}", bin.display()));
        fs::create_dir_all(&sentinel)
            .unwrap_or_else(|e| panic!("mkdir {}: {e}", sentinel.display()));
        fs::write(sentinel.join("keep"), b"keep\n")
            .unwrap_or_else(|e| panic!("write sentinel: {e}"));
        fs::write(fake_etc.join("passwd"), b"root:x:0:0:root:/root:/bin/sh\n")
            .unwrap_or_else(|e| panic!("write fake passwd: {e}"));
        if with_hosts {
            fs::write(fake_etc.join("hosts"), b"127.0.0.1 localhost\n")
                .unwrap_or_else(|e| panic!("write fake hosts: {e}"));
        }
        let bwrap = bin.join("bwrap");
        fs::write(&bwrap, BWRAP_STUB).unwrap_or_else(|e| panic!("write bwrap stub: {e}"));
        let mut perms = fs::metadata(&bwrap)
            .unwrap_or_else(|e| panic!("stat bwrap stub: {e}"))
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bwrap, perms).unwrap_or_else(|e| panic!("chmod bwrap stub: {e}"));
        Self {
            root,
            target,
            src,
            fake_etc,
            bin,
            sentinel,
        }
    }
}

impl Drop for OverlayWork {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn id(&self) -> u32 {
        self.child.as_ref().map(Child::id).unwrap_or(0)
    }

    fn wait_timeout(&mut self, timeout: Duration) -> Option<ExitStatus> {
        wait_with_timeout(self.child.as_mut()?, timeout)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn rewrite_overlay_paths(script: &str, work: &OverlayWork) -> String {
    let target = work.target.to_str().expect("utf-8 overlay target");
    let src = work.src.to_str().expect("utf-8 overlay src");
    let fake_etc = work.fake_etc.to_str().expect("utf-8 fake-etc");
    let passwd = work.fake_etc.join("passwd");
    let hosts = work.fake_etc.join("hosts");
    // Do not blanket-replace "/etc": that also rewrites etc-overlay.
    script
        .replace("/home/nixbuilder/grok-oss-target", target)
        .replace("/home/nixbuilder/grok-oss-src", src)
        .replace("/etc/passwd", passwd.to_str().expect("utf-8 fake passwd"))
        .replace("/etc/hosts", hosts.to_str().expect("utf-8 fake hosts"))
        .replace("find /etc ", &format!("find {fake_etc} "))
        .replace("${src#/etc/}", &format!("${{src#{fake_etc}/}}"))
}

fn spawn_overlay(
    work: &OverlayWork,
    rewritten: &str,
    script_name: &str,
    stub_dir: &Path,
    mode: &str,
) -> ChildGuard {
    fs::create_dir_all(stub_dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", stub_dir.display()));
    let script_path = work.target.join(script_name);
    fs::write(&script_path, rewritten)
        .unwrap_or_else(|e| panic!("write {}: {e}", script_path.display()));
    let stdout =
        fs::File::create(stub_dir.join("stdout")).unwrap_or_else(|e| panic!("create stdout: {e}"));
    let stderr =
        fs::File::create(stub_dir.join("stderr")).unwrap_or_else(|e| panic!("create stderr: {e}"));
    let mut path = work.bin.clone().into_os_string();
    path.push(":");
    if let Some(old) = env::var_os("PATH") {
        path.push(old);
    }
    let child = Command::new("bash")
        .arg(&script_path)
        .env("PATH", path)
        .env("BWRAP_STUB_DIR", stub_dir)
        .env("BWRAP_STUB_MODE", mode)
        .env_remove("GROK_CHECK_REMOTE_SANDBOX")
        .env_remove("GROK_TEST_REMOTE_SANDBOX")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap_or_else(|e| panic!("spawn overlay setup: {e}"));
    ChildGuard::new(child)
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Some(st),
            Ok(None) => {}
            Err(e) => panic!("wait overlay setup: {e}"),
        }
        if start.elapsed() >= timeout {
            return None;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_for_file(path: &Path, timeout: Duration) -> String {
    let start = Instant::now();
    loop {
        if let Ok(s) = fs::read_to_string(path) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        if start.elapsed() >= timeout {
            panic!("timed out waiting for {}", path.display());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn send_sigterm(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn slurp(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn etc_overlay_entries(target: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(target)
        .unwrap_or_else(|e| panic!("read {}: {e}", target.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("etc-overlay"))
        })
        .collect();
    v.sort();
    v
}

fn assert_sentinel_kept(work: &OverlayWork, what: &str) {
    assert!(
        work.sentinel.join("keep").is_file(),
        "{what} must not remove another invocation's overlay directory {}",
        work.sentinel.display()
    );
}

fn assert_status_code(status: Option<ExitStatus>, want: i32, stub_dir: &Path, what: &str) {
    let stdout = slurp(&stub_dir.join("stdout"));
    let stderr = slurp(&stub_dir.join("stderr"));
    let Some(st) = status else {
        panic!("{what} timed out (want exit {want}); stdout={stdout} stderr={stderr}");
    };
    assert_eq!(
        st.code(),
        Some(want),
        "{what} must exit {want}, got {st:?}; stdout={stdout} stderr={stderr}"
    );
}

fn assert_only_sentinel_overlays(work: &OverlayWork, what: &str) {
    let entries = etc_overlay_entries(&work.target);
    assert_eq!(
        entries,
        vec![work.sentinel.clone()],
        "{what} must remove that invocation's overlay and leave the other invocation's directory; leftover={entries:?}"
    );
    assert_sentinel_kept(work, what);
}

#[test]
fn remote_recipes_use_unique_etc_overlay_dirs() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    for delimiter in ["GROK_CHECK_REMOTE_QUALITY", "GROK_TEST_REMOTE_RUN"] {
        let inner = quoted_inner_heredoc(&just, delimiter);
        assert_unique_overlay_setup(&inner, delimiter);
    }
}

#[test]
fn nextest_profiles_terminate_hung_tests() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let src = read(&root, ".config/nextest.toml");
    let default_body = toml_table_body(&src, "profile.default")
        .unwrap_or_else(|| panic!(".config/nextest.toml must contain [profile.default]:\n{src}"));
    let ci_body = toml_table_body(&src, "profile.ci")
        .unwrap_or_else(|| panic!(".config/nextest.toml must contain [profile.ci]:\n{src}"));
    assert_eq!(
        toml_key_value_block(&default_body, "fail-fast").as_deref(),
        Some("false"),
        "profile.default must keep fail-fast = false:\n{default_body}"
    );
    assert_eq!(
        toml_key_value_block(&ci_body, "fail-fast").as_deref(),
        Some("true"),
        "profile.ci must keep fail-fast = true:\n{ci_body}"
    );
    assert_slow_timeout_kills_hung_tests(&default_body, "profile.default");
    assert_slow_timeout_kills_hung_tests(&ci_body, "profile.ci");
}

#[test]
fn remote_etc_overlay_concurrent_runs_are_isolated() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    let quality = quoted_inner_heredoc(&just, "GROK_CHECK_REMOTE_QUALITY");
    let test_remote = quoted_inner_heredoc(&just, "GROK_TEST_REMOTE_RUN");
    let work = OverlayWork::new("concurrent", true);
    let quality_script = rewrite_overlay_paths(
        &overlay_setup_script(&quality, "GROK_CHECK_REMOTE_QUALITY"),
        &work,
    );
    let test_script = rewrite_overlay_paths(
        &overlay_setup_script(&test_remote, "GROK_TEST_REMOTE_RUN"),
        &work,
    );
    let stub_a = work.root.join("stub-a");
    let stub_b = work.root.join("stub-b");
    let mut a = spawn_overlay(
        &work,
        &quality_script,
        remote_run_script_name("GROK_CHECK_REMOTE_QUALITY"),
        &stub_a,
        "hold",
    );
    let mut b = spawn_overlay(
        &work,
        &test_script,
        remote_run_script_name("GROK_TEST_REMOTE_RUN"),
        &stub_b,
        "hold",
    );
    let path_a = wait_for_file(&stub_a.join("etc_copy"), Duration::from_secs(8));
    let path_b = wait_for_file(&stub_b.join("etc_copy"), Duration::from_secs(8));
    let dir_a = PathBuf::from(&path_a);
    let dir_b = PathBuf::from(&path_b);
    let stdout_a = slurp(&stub_a.join("stdout"));
    let stderr_a = slurp(&stub_a.join("stderr"));
    let stdout_b = slurp(&stub_b.join("stdout"));
    let stderr_b = slurp(&stub_b.join("stderr"));
    assert_ne!(
        dir_a, dir_b,
        "concurrent check-remote and test-remote overlay dirs must be distinct; a={path_a} b={path_b}; stdout_a={stdout_a} stderr_a={stderr_a} stdout_b={stdout_b} stderr_b={stderr_b}"
    );
    assert!(
        dir_a.is_dir() && dir_b.is_dir(),
        "both overlay directories must remain present until the holds end; a={path_a} exists={} b={path_b} exists={}",
        dir_a.is_dir(),
        dir_b.is_dir()
    );
    fs::write(stub_a.join("release"), b"").unwrap();
    fs::write(stub_b.join("release"), b"").unwrap();
    let st_a = a.wait_timeout(Duration::from_secs(8));
    let st_b = b.wait_timeout(Duration::from_secs(8));
    assert_status_code(st_a, 0, &stub_a, "held check-remote overlay setup");
    assert_status_code(st_b, 0, &stub_b, "held test-remote overlay setup");
}

#[test]
fn remote_etc_overlay_cleanup_preserves_exit_status() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    for delimiter in ["GROK_CHECK_REMOTE_QUALITY", "GROK_TEST_REMOTE_RUN"] {
        let inner = quoted_inner_heredoc(&just, delimiter);
        let setup = overlay_setup_script(&inner, delimiter);
        let script_name = remote_run_script_name(delimiter);

        let success = OverlayWork::new(&format!("{delimiter}-success"), true);
        let rewritten = rewrite_overlay_paths(&setup, &success);
        let stub = success.root.join("stub");
        let mut child = spawn_overlay(&success, &rewritten, script_name, &stub, "exit0");
        let overlay = PathBuf::from(wait_for_file(
            &stub.join("etc_copy"),
            Duration::from_secs(8),
        ));
        let st = child.wait_timeout(Duration::from_secs(8));
        assert_status_code(st, 0, &stub, &format!("{delimiter} success"));
        assert!(
            !overlay.exists(),
            "{delimiter} success must remove that invocation's overlay {}",
            overlay.display()
        );
        assert_only_sentinel_overlays(&success, &format!("{delimiter} success"));

        let hosts_fail = OverlayWork::new(&format!("{delimiter}-hosts"), false);
        let rewritten = rewrite_overlay_paths(&setup, &hosts_fail);
        let stub = hosts_fail.root.join("stub");
        let mut child = spawn_overlay(&hosts_fail, &rewritten, script_name, &stub, "exit0");
        let st = child.wait_timeout(Duration::from_secs(8));
        let stdout = slurp(&stub.join("stdout"));
        let stderr = slurp(&stub.join("stderr"));
        let Some(st) = st else {
            panic!(
                "{delimiter} early hosts-copy failure timed out; stdout={stdout} stderr={stderr}"
            );
        };
        assert_ne!(
            st.code(),
            Some(0),
            "{delimiter} early hosts-copy failure must exit nonzero, got {st:?}; stdout={stdout} stderr={stderr}"
        );
        assert_only_sentinel_overlays(
            &hosts_fail,
            &format!("{delimiter} early hosts-copy failure"),
        );

        let exit7 = OverlayWork::new(&format!("{delimiter}-exit7"), true);
        let rewritten = rewrite_overlay_paths(&setup, &exit7);
        let stub = exit7.root.join("stub");
        let mut child = spawn_overlay(&exit7, &rewritten, script_name, &stub, "exit7");
        let overlay = PathBuf::from(wait_for_file(
            &stub.join("etc_copy"),
            Duration::from_secs(8),
        ));
        let st = child.wait_timeout(Duration::from_secs(8));
        assert_status_code(st, 7, &stub, &format!("{delimiter} bwrap exit 7"));
        assert!(
            !overlay.exists(),
            "{delimiter} bwrap exit 7 must remove that invocation's overlay {}",
            overlay.display()
        );
        assert_only_sentinel_overlays(&exit7, &format!("{delimiter} bwrap exit 7"));

        let term = OverlayWork::new(&format!("{delimiter}-term"), true);
        let rewritten = rewrite_overlay_paths(&setup, &term);
        let stub = term.root.join("stub");
        let mut child = spawn_overlay(&term, &rewritten, script_name, &stub, "hold");
        let overlay = PathBuf::from(wait_for_file(
            &stub.join("etc_copy"),
            Duration::from_secs(8),
        ));
        let _ = wait_for_file(&stub.join("pid"), Duration::from_secs(8));
        let started = Instant::now();
        send_sigterm(child.id());
        let st = child.wait_timeout(Duration::from_secs(6));
        let elapsed = started.elapsed();
        assert_status_code(
            st,
            143,
            &stub,
            &format!("{delimiter} SIGTERM of the inner script"),
        );
        assert!(
            elapsed < Duration::from_millis(1500),
            "{delimiter} cleanup must poll kill -0 every 0.1s and must not sleep a fixed two seconds before reaping a sandbox that already exited: {elapsed:?}"
        );
        assert!(
            !overlay.exists(),
            "{delimiter} SIGTERM of the inner script must remove that invocation's overlay {}",
            overlay.display()
        );
        assert_only_sentinel_overlays(&term, &format!("{delimiter} SIGTERM of the inner script"));

        let ignore = OverlayWork::new(&format!("{delimiter}-ignore"), true);
        let rewritten = rewrite_overlay_paths(&setup, &ignore);
        let stub = ignore.root.join("stub");
        let mut child = spawn_overlay(&ignore, &rewritten, script_name, &stub, "ignore-term");
        let overlay = PathBuf::from(wait_for_file(
            &stub.join("etc_copy"),
            Duration::from_secs(8),
        ));
        let stub_pid: u32 = wait_for_file(&stub.join("pid"), Duration::from_secs(8))
            .parse()
            .unwrap_or_else(|e| panic!("parse stub pid: {e}"));
        let started = Instant::now();
        send_sigterm(child.id());
        let mut alive_during_poll = false;
        let mut saw_alive_after_half_second = false;
        let mut dead_after_poll = false;
        let mut status = None;
        loop {
            let elapsed = started.elapsed();
            let alive = pid_alive(stub_pid);
            if elapsed >= Duration::from_millis(400) && elapsed <= Duration::from_millis(900) {
                if alive {
                    saw_alive_after_half_second = true;
                }
                alive_during_poll |= alive;
            }
            if elapsed >= Duration::from_millis(2200) && !alive {
                dead_after_poll = true;
            }
            if let Some(st) = child.wait_timeout(Duration::from_millis(50)) {
                status = Some(st);
                if !pid_alive(stub_pid) && elapsed >= Duration::from_millis(1500) {
                    dead_after_poll = true;
                }
                break;
            }
            if elapsed >= Duration::from_secs(6) {
                break;
            }
        }
        assert!(
            saw_alive_after_half_second || alive_during_poll,
            "{delimiter} cleanup must not SIGKILL until the 2-second poll shows the sandbox still running (stub pid {stub_pid})"
        );
        assert!(
            dead_after_poll,
            "{delimiter} cleanup must SIGKILL only if the sandbox PID is still running after the 2-second poll, then wait (stub pid {stub_pid} still alive={})",
            pid_alive(stub_pid)
        );
        assert_status_code(
            status,
            143,
            &stub,
            &format!("{delimiter} SIGTERM-ignoring stub"),
        );
        assert!(
            !overlay.exists(),
            "{delimiter} SIGTERM-ignoring stub must remove that invocation's overlay {}",
            overlay.display()
        );
        assert_only_sentinel_overlays(&ignore, &format!("{delimiter} SIGTERM-ignoring stub"));
        assert_sentinel_kept(&ignore, &format!("{delimiter} SIGTERM-ignoring stub"));
    }
}

fn justfile_non_comment_code(body: &str) -> String {
    let mut out = String::new();
    for line in body.lines() {
        let t = line.trim_start();
        if t.starts_with('#') {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn toon_quote_field(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn sudax_eyes_toon(rows: &str, ocr: &str) -> String {
    let quoted_rows = toon_quote_field(rows);
    let quoted_ocr = toon_quote_field(ocr);
    let quoted_ansi = toon_quote_field(rows);
    format!(
        "v: 1\nwidth: 80\nheight: 24\nrows: {quoted_rows}\nansi: {quoted_ansi}\nocr: {quoted_ocr}\nok: screen\n"
    )
}

fn sudax_eyes_recipe_script(justfile: &str, root: &Path) -> String {
    let body = recipe_body(justfile, "sudax-eyes");
    let mut script = String::new();
    let mut started = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if !started {
            if trimmed.starts_with("#!") {
                started = true;
            } else {
                continue;
            }
        }
        let content = line.strip_prefix("    ").unwrap_or(trimmed);
        script.push_str(content);
        script.push('\n');
    }
    assert!(
        started && script.contains("set -euo pipefail"),
        "sudax-eyes recipe must be a bash shebang body"
    );
    script.replace("{{ justfile_directory() }}", &root.display().to_string())
}

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|e| panic!("mkdir {}: {e}", parent.display()));
    }
    fs::write(path, contents).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    let mut perms = fs::metadata(path)
        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap_or_else(|e| panic!("chmod {}: {e}", path.display()));
}

struct SudaxEyesRun {
    work: PathBuf,
    out_dir: PathBuf,
    status: Option<ExitStatus>,
    stdout: String,
    stderr: String,
}

impl Drop for SudaxEyesRun {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work);
    }
}

impl SudaxEyesRun {
    fn code(&self) -> Option<i32> {
        self.status.and_then(|st| st.code())
    }

    fn saved_ocr(&self) -> String {
        slurp(&self.out_dir.join("ocr.txt"))
    }
}

fn run_sudax_eyes_with_stub(root: &Path, tag: &str, rows: &str, ocr: &str) -> SudaxEyesRun {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = env::temp_dir().join(format!("sudax-eyes-{tag}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    let bin_dir = work.join("bin");
    let out_dir = work.join("out");
    fs::create_dir_all(&bin_dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", bin_dir.display()));
    fs::create_dir_all(&out_dir).unwrap_or_else(|e| panic!("mkdir {}: {e}", out_dir.display()));
    let stub = bin_dir.join("grok-oss");
    let toon = sudax_eyes_toon(rows, ocr);
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
png=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --png)
      png="${{2:-}}"
      shift 2
      ;;
    *)
      shift
      ;;
  esac
done
if [[ -n "${{png}}" ]]; then
  printf 'PNG' > "${{png}}"
fi
cat <<'GROK_OSS_TOON'
{toon}
GROK_OSS_TOON
"#
    );
    write_executable(&stub, &script);
    let justfile = read(root, "justfile");
    let recipe_path = work.join("sudax-eyes.sh");
    write_executable(&recipe_path, &sudax_eyes_recipe_script(&justfile, root));
    let stdout_path = work.join("stdout");
    let stderr_path = work.join("stderr");
    let stdout = fs::File::create(&stdout_path)
        .unwrap_or_else(|e| panic!("create {}: {e}", stdout_path.display()));
    let stderr = fs::File::create(&stderr_path)
        .unwrap_or_else(|e| panic!("create {}: {e}", stderr_path.display()));
    let child = Command::new("bash")
        .arg(&recipe_path)
        .arg(&out_dir)
        .current_dir(root)
        .env("GROK_OSS_BIN", &stub)
        .env("GROK_SKIP_EDIT_VERIFY", "1")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap_or_else(|e| panic!("spawn sudax-eyes recipe: {e}"));
    let mut guard = ChildGuard::new(child);
    let status = guard.wait_timeout(Duration::from_secs(20));
    SudaxEyesRun {
        work,
        out_dir,
        status,
        stdout: slurp(&stdout_path),
        stderr: slurp(&stderr_path),
    }
}

fn assert_sudax_eyes_garbage_fail(run: &SudaxEyesRun, what: &str) {
    let Some(st) = run.status else {
        panic!(
            "{what} timed out; stdout={} stderr={}",
            run.stdout, run.stderr
        );
    };
    assert_eq!(
        st.code(),
        Some(1),
        "{what}; status={st:?} stdout={} stderr={}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.contains("garbage=yes") || run.stderr.contains("garbage"),
        "{what} must report garbage OCR; stdout={} stderr={}",
        run.stdout,
        run.stderr
    );
    assert!(
        !run.saved_ocr().is_empty(),
        "{what} must still write ocr.txt before exit 1; stdout={} stderr={}",
        run.stdout,
        run.stderr
    );
}

/// Live HE-13 OCR (saved `ocr.txt`) plus 2 of 5 landmarks and 8 percent row
/// overlap must not make `just sudax-eyes` exit 0. The first OCR line is
/// HE-13 garbage. Chat body can still contain Surmount, grok-oss, 128K, and
/// check-remote. MB-13 chrome and Lo erokoss footer garbage also fail.
#[test]
fn sudax_eyes_fails_on_saved_he13_garbage_ocr_txt() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    assert!(
        recipe_defined(&just, "sudax-eyes"),
        "justfile must define recipe sudax-eyes"
    );
    let body = recipe_body(&just, "sudax-eyes");
    let code = justfile_non_comment_code(&body);
    assert!(
        !code.contains("landmark_hits}\" -lt 2"),
        "just sudax-eyes must not pass OCR with only 2 of 5 landmarks:\n{body}"
    );
    assert!(
        code.contains("head") && code.contains("HB-13"),
        "just sudax-eyes must require HB-13 on the first OCR line so HE-13 chrome garbage fails:\n{body}"
    );
    assert!(
        !code.contains("overlap_pct}\" -lt 8"),
        "just sudax-eyes must not treat 8 percent row overlap as enough:\n{body}"
    );
    assert!(
        code.contains("overlap_pct}\" -lt 30"),
        "just sudax-eyes must require at least 30 percent row overlap when rows have tokens:\n{body}"
    );
    assert!(
        code.contains("exit 1"),
        "just sudax-eyes must exit 1 when OCR is garbage; nonempty is not enough:\n{body}"
    );

    let he13_ocr = concat!(
        "HE-13 1PSURMOUNTGROK-BUILD 142K  2S6K  LIMITS 128 u  SURMOUNT s TASKS 171  aLin\n",
        "TESSERACT INPUT NHOW TREATS LIME AS INKs USES INK-ROW BANDSE AND A HYPHENS\n",
        "DIGIT WHITELIST HAMED TESTS RECOVERED HE-138 GROK-OSS8 128Ks SURMOUNTHE\n",
        "AND JUST CHECK-REMOTE ON SURMOUNT-2 QUOTED RED 2 TESTS RUN 8 PASSEDN 2\n",
        "Lo erokoss [a]\n"
    );
    let he13_rows = concat!(
        " HB-13 ~/P/surmount/grok-build      142K / 256K │ limits 12% │ Surmount │ tasks 1/1 │ [L1]\n",
        "Tesseract input now treats lime as ink, uses ink-row bands, and a hyphen\n",
        "digit whitelist. Named tests recovered HB-13, grok-oss, 128K, Surmount,\n",
        "and just check-remote on surmount-2. Quoted red 2 tests run 0 passed, 2\n",
        "Grok OSS [a]\n"
    );
    let he13 = run_sudax_eyes_with_stub(&root, "he13", he13_rows, he13_ocr);
    assert_sudax_eyes_garbage_fail(
        &he13,
        "just sudax-eyes must not exit 0 on saved HE-13 garbage OCR (2 of 5 landmarks plus 8 percent row overlap is not a pass)",
    );
    assert!(
        he13.saved_ocr().contains("HE-13"),
        "saved HE-13 garbage OCR must still land in ocr.txt; ocr={}",
        he13.saved_ocr()
    );

    let two_of_five_ocr = "Surmount grok-oss\n";
    let two_of_five_rows = concat!(
        "aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp qqq rrr ",
        "sss ttt uuu vvv www Surmount grok-oss\n"
    );
    let two = run_sudax_eyes_with_stub(&root, "two5", two_of_five_rows, two_of_five_ocr);
    assert_sudax_eyes_garbage_fail(
        &two,
        "just sudax-eyes must not exit 0 on saved HE-13 garbage OCR (2 of 5 landmarks plus 8 percent row overlap is not a pass)",
    );

    let mb13_ocr = concat!(
        "MB-13 ~/P/surmount/grok-build 251K / 256K | limits 15 |  Surmount | tasks 3/3 | [LL]\n",
        "GROK-OSS 128K check-remote Surmount body\n",
        "Lo erokoss [a]\n"
    );
    let mb13_rows = concat!(
        " HB-13 ~/P/surmount/grok-build       251K / 256K │ limits 1% │ Surmount │ tasks 3/3 │ [L1]\n",
        "grok-oss 128K check-remote Surmount body\n",
        "Grok OSS [a]\n"
    );
    let mb13 = run_sudax_eyes_with_stub(&root, "mb13", mb13_rows, mb13_ocr);
    assert_sudax_eyes_garbage_fail(
        &mb13,
        "just sudax-eyes must not exit 0 on MB-13 chrome garbage OCR (Lo erokoss footer is not a pass)",
    );

    let lo_ocr = concat!(
        "Lo erokoss [a]\n",
        "GROK-OSS8 128Ks SURMOUNT CHECK-REMOTE\n"
    );
    let lo_rows = concat!(
        " HB-13 ~/P/surmount/grok-build       251K / 256K │ limits 1% │ Surmount │ tasks 3/3 │ [L1]\n",
        "grok-oss 128K check-remote Surmount body\n",
        "Grok OSS [a]\n"
    );
    let lo = run_sudax_eyes_with_stub(&root, "loer", lo_rows, lo_ocr);
    assert_sudax_eyes_garbage_fail(
        &lo,
        "just sudax-eyes must not exit 0 on Lo erokoss first-line garbage OCR",
    );
}

fn painted_251k_rows() -> &'static str {
    concat!(
        " HB-13 ~/P/surmount/grok-build       251K / 256K │ limits 1% │ Surmount │ tasks 3/3 │ [L1]\n",
        "check-remote footer grok-build limits tasks\n"
    )
}

/// Context counter must match the painted screen (`rows.txt` / ansi), not a
/// hardcoded 128K landmark. OCR that reads 251K on a 251K / 256K screen may
/// pass that landmark; OCR that reads 128K or 243K on that screen must fail.
/// Do not treat a copy of the full expected screen as the OCR fixture.
#[test]
fn sudax_eyes_compares_context_counter_with_actual_screen() {
    let Some(root) = skip_or_root() else {
        return;
    };
    let just = read(&root, "justfile");
    assert!(
        recipe_defined(&just, "sudax-eyes"),
        "justfile must define recipe sudax-eyes"
    );
    let body = recipe_body(&just, "sudax-eyes");
    let code = justfile_non_comment_code(&body);
    let rows = painted_251k_rows();
    let matching_ocr = concat!(
        "HB-13 ~/P/surmount/grok-build 251K / 256K limits 1% Surmount tasks 3/3 [L1]\n",
        "grok-oss check-remote footer grok-build limits tasks\n"
    );
    let matching = run_sudax_eyes_with_stub(&root, "c251", rows, matching_ocr);
    let Some(match_st) = matching.status else {
        panic!(
            "just sudax-eyes timed out on matching 251K OCR; stdout={} stderr={}",
            matching.stdout, matching.stderr
        );
    };
    assert_eq!(
        match_st.code(),
        Some(0),
        "just sudax-eyes must compare the context counter with the actual screen (251K) instead of requiring 128K; matching OCR must not be garbage; status={match_st:?} stdout={} stderr={}",
        matching.stdout,
        matching.stderr
    );
    assert!(
        matching.stdout.contains("garbage=no"),
        "just sudax-eyes must accept OCR that reads the painted 251K counter; stdout={} stderr={}",
        matching.stdout,
        matching.stderr
    );
    assert!(
        matching.saved_ocr().contains("251K"),
        "matching fixture OCR must keep the painted 251K counter, not a copied full screen; ocr={}",
        matching.saved_ocr()
    );
    assert!(
        !matching.saved_ocr().contains("128K"),
        "matching fixture must not smuggle a 128K landmark into OCR; ocr={}",
        matching.saved_ocr()
    );

    let ocr_128k = concat!(
        "HB-13 ~/P/surmount/grok-build 128K / 256K limits 1% Surmount tasks 3/3 [L1]\n",
        "grok-oss check-remote footer grok-build limits tasks\n"
    );
    let wrong_128 = run_sudax_eyes_with_stub(&root, "c128", rows, ocr_128k);
    assert_eq!(
        wrong_128.code(),
        Some(1),
        "just sudax-eyes must fail OCR that reads 128K when the screen is 251K / 256K; status={:?} stdout={} stderr={}",
        wrong_128.status,
        wrong_128.stdout,
        wrong_128.stderr
    );

    let ocr_243k = concat!(
        "HB-13 ~/P/surmount/grok-build 243K / 256K limits 1% Surmount tasks 3/3 [L1]\n",
        "grok-oss check-remote footer grok-build limits tasks\n"
    );
    let wrong_243 = run_sudax_eyes_with_stub(&root, "c243", rows, ocr_243k);
    assert_eq!(
        wrong_243.code(),
        Some(1),
        "just sudax-eyes must fail OCR that reads 243K when the screen is 251K / 256K; status={:?} stdout={} stderr={}",
        wrong_243.status,
        wrong_243.stdout,
        wrong_243.stderr
    );

    assert!(
        !code.contains("\"128K\"") && !code.contains("'128K'"),
        "just sudax-eyes must compare the context counter against the actual screen instead of requiring the fixed string 128K:\n{body}"
    );
    assert!(
        code.contains("rows_file") || code.contains("rows.txt"),
        "just sudax-eyes must score the context counter against screen rows, not a baked 128K landmark:\n{body}"
    );
}
