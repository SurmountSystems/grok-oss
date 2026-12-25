//! Process-wide environment and cwd isolation contract for xai-grok-shell tests (issue #324).
//!
//! Concurrent std::env::set_var / remove_var across threads races on glibc environ,
//! which can drop PATH or corrupt entries so later Command::new("git") / Command::new("sh")
//! spawns in worktree and user_identity tests fail with ENOENT. Mutating process cwd via
//! std::env::set_current_dir similarly races with parallel tests.

use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("read src dir");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn fn_name_from_line(trimmed: &str) -> Option<&str> {
    let rest = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub(super) "))
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    let rest = rest.strip_prefix("async ").unwrap_or(rest);
    let rest = rest.strip_prefix("unsafe ").unwrap_or(rest);
    let rest = rest.strip_prefix("fn ")?;
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    (end > 0).then_some(&rest[..end])
}

#[test]
fn no_parallel_test_mutates_process_env_or_cwd() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    files.sort();

    let mut cwd_hits = Vec::new();
    let mut unserialized_env_tests = Vec::new();

    for file in files {
        if file.file_name().and_then(|n| n.to_str()) == Some("env_isolation_tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("read source file");
        let rel = file
            .strip_prefix(&src_dir)
            .unwrap_or(&file)
            .display()
            .to_string();
        let lines: Vec<&str> = text.lines().collect();

        let mut fns: Vec<(usize, String, bool, bool)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if let Some(name) = fn_name_from_line(trimmed) {
                let mut is_test = false;
                let mut has_serial = false;
                let start = i.saturating_sub(15);
                for attr_line in lines[start..i].iter().rev() {
                    let s = attr_line.trim();
                    if s.starts_with("#[") {
                        if s.contains("test]") || s.contains("::test") {
                            is_test = true;
                        }
                        if s.contains("serial") {
                            has_serial = true;
                        }
                    } else if s.starts_with("///") || s.is_empty() {
                        continue;
                    } else {
                        break;
                    }
                }
                fns.push((i, name.to_owned(), is_test, has_serial));
            }
        }

        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if trimmed.contains("set_current_dir(") {
                cwd_hits.push(format!("{rel}:{}: {trimmed}", i + 1));
            }
            let mutates_env = trimmed.contains("set_var(")
                || trimmed.contains("remove_var(")
                || trimmed.contains("EnvGuard::set(")
                || trimmed.contains("EnvGuard::unset(");
            if mutates_env
                && let Some((fn_idx, fn_name, is_test, has_serial)) =
                    fns.iter().rev().find(|(idx, _, _, _)| *idx <= i)
                && *is_test
                && !*has_serial
            {
                let entry = format!("{rel}:{}: {fn_name}", fn_idx + 1);
                if !unserialized_env_tests.contains(&entry) {
                    unserialized_env_tests.push(entry);
                }
            }
        }
    }

    assert!(
        cwd_hits.is_empty(),
        "tests must not mutate process-wide cwd with set_current_dir (issue #324):\n{}",
        cwd_hits.join("\n")
    );
    assert!(
        unserialized_env_tests.is_empty(),
        "tests that mutate process env must hold #[serial] so they cannot race on glibc environ with subprocess spawns (issue #324):\n{}",
        unserialized_env_tests.join("\n")
    );
}
