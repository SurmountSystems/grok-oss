//! Refuse ACP file-tool and shell writes under a project workspace `.grok/` directory.
//!
//! `grok_home()` (`$GROK_HOME`, else `$HOME/.grok`) stays writable. Reports live
//! under `~/.agents/reports/`. Live plans live under `~/.agents/plans/`. This
//! parse guard is independent of the frozen `Workspace boundary:` prompt line.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const MAX_SYMLINKS: usize = 32;

/// Refuse a write under `<workspace>/.grok/` unless the resolved path is `grok_home()`.
pub fn refuse_write_if_workspace_dot_grok(path: &Path, workspace_root: &Path) -> Option<String> {
    let resolved_path = resolve_write_path(path, workspace_root);
    let grok_home = resolve_components(&xai_dirs::grok_home());
    if path_is_under(&resolved_path, &grok_home) {
        return None;
    }
    let workspace_dot_grok = resolve_write_path(Path::new(".grok"), workspace_root);
    if path_is_under(&resolved_path, &workspace_dot_grok) {
        return Some(format!(
            "Refused: do not create or write <workspace>/.grok/ ({}). Reports live under ~/.agents/reports/. Live plans live under ~/.agents/plans/. Do not create project-root .grok/ for reports, plans, or scratch.",
            resolved_path.display()
        ));
    }
    None
}

/// Refuse a shell command that would write or delete under `<workspace>/.grok/`.
///
/// Redirects (`>`, `>>`, including glued `echo x>.grok/bar`), `rm` (including
/// a `command` prefix), and write destinations of `tee`, `cp`, `mv`, `touch`,
/// `mkdir`, and `install` under workspace `.grok/` are refused unless the
/// resolved path is `grok_home()`. Independent of the frozen
/// `Workspace boundary:` prompt line in `task.rs`.
pub fn try_parse_workspace_dot_grok_refuse(command: &str, cwd: &Path) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens = simple_tokens(trimmed);
    if let Some(msg) = first_dot_grok_redirect_refuse(&tokens, cwd) {
        return Some(msg);
    }
    let mut start = 0;
    for i in 0..=tokens.len() {
        let is_sep = i == tokens.len()
            || matches!(
                tokens.get(i).expect("index out of bounds").as_str(),
                "&&" | "||" | ";" | "|"
            );
        if is_sep {
            if let Some(msg) =
                refuse_write_statement(tokens.get(start..i).expect("index out of bounds"), cwd)
            {
                return Some(msg);
            }
            start = i + 1;
        }
    }
    None
}

fn first_dot_grok_redirect_refuse(tokens: &[String], cwd: &Path) -> Option<String> {
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens.get(i).expect("index out of bounds").as_str();
        let target = if matches!(t, ">" | ">>" | "1>" | "2>" | "&>" | "1>>" | "2>>") {
            tokens.get(i + 1).map(|s| s.as_str())
        } else if let Some(rest) = t.strip_prefix(">>") {
            Some(rest).filter(|s| !s.is_empty())
        } else if let Some(rest) = t.strip_prefix('>') {
            Some(rest).filter(|s| !s.is_empty() && !rest.starts_with('>'))
        } else {
            None
        };
        if let Some(raw) = target.filter(|s| !s.is_empty()) {
            if let Some(msg) = refuse_write_if_workspace_dot_grok(Path::new(raw), cwd) {
                return Some(msg);
            }
        }
        i += 1;
    }
    None
}

enum OperandPolicy {
    Any,
    Last,
}

fn refuse_write_statement(stmt: &[String], cwd: &Path) -> Option<String> {
    let mut i = skip_command_prefix(stmt, 0);
    if i >= stmt.len() {
        return None;
    }
    let cmd = file_name(stmt.get(i).expect("index out of bounds"));
    let policy = match cmd {
        "rm" | "tee" | "touch" | "mkdir" => OperandPolicy::Any,
        "cp" | "mv" | "install" => OperandPolicy::Last,
        _ => return None,
    };
    i += 1;
    refuse_write_operands(stmt.get(i..).expect("index out of bounds"), cwd, policy)
}

fn refuse_write_operands(args: &[String], cwd: &Path, policy: OperandPolicy) -> Option<String> {
    let mut operands = Vec::new();
    let mut i = 0;
    let mut target_dir = None;
    while i < args.len() {
        let t = args.get(i).expect("index out of bounds").as_str();
        if t == "--" {
            for t in args.get(i + 1..).expect("index out of bounds") {
                operands.push(t.as_str());
            }
            break;
        }
        if matches!(t, "-t" | "--target-directory") {
            target_dir = args.get(i + 1).map(String::as_str);
            i += 2;
            continue;
        }
        if let Some(dir) = t.strip_prefix("--target-directory=") {
            target_dir = Some(dir);
            i += 1;
            continue;
        }
        if t.starts_with('-') {
            i += 1;
            continue;
        }
        operands.push(t);
        i += 1;
    }
    if let Some(dir) = target_dir {
        if let Some(msg) = refuse_write_if_workspace_dot_grok(Path::new(dir), cwd) {
            return Some(msg);
        }
    }
    match policy {
        OperandPolicy::Any => {
            for t in operands {
                if let Some(msg) = refuse_write_if_workspace_dot_grok(Path::new(t), cwd) {
                    return Some(msg);
                }
            }
            None
        }
        OperandPolicy::Last => operands
            .last()
            .and_then(|t| refuse_write_if_workspace_dot_grok(Path::new(t), cwd)),
    }
}

fn skip_command_prefix(stmt: &[String], mut i: usize) -> usize {
    i = skip_env_prefix(stmt, i);
    if i < stmt.len() && file_name(stmt.get(i).expect("index out of bounds")) == "command" {
        i += 1;
        while i < stmt.len() {
            let t = stmt.get(i).expect("index out of bounds").as_str();
            if t == "--" {
                i += 1;
                break;
            }
            if t.starts_with('-') {
                i += 1;
                continue;
            }
            break;
        }
    }
    i
}

fn skip_env_prefix(stmt: &[String], mut i: usize) -> usize {
    while i < stmt.len() && is_env_assign(stmt.get(i).expect("index out of bounds")) {
        i += 1;
    }
    if i < stmt.len() && file_name(stmt.get(i).expect("index out of bounds")) == "env" {
        i += 1;
        while i < stmt.len() && is_env_assign(stmt.get(i).expect("index out of bounds")) {
            i += 1;
        }
    }
    i
}

fn is_env_assign(tok: &str) -> bool {
    if tok.starts_with('-') {
        return false;
    }
    match tok.split_once('=') {
        Some((name, _)) => {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

fn file_name(tok: &str) -> &str {
    Path::new(tok)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(tok)
}

fn simple_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '\'' => {
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    cur.push(c2);
                }
            }
            '"' => {
                while let Some(c2) = chars.next() {
                    if c2 == '"' {
                        break;
                    }
                    if c2 == '\\' {
                        if let Some(n) = chars.next() {
                            cur.push(n);
                        }
                    } else {
                        cur.push(c2);
                    }
                }
            }
            '>' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                let mut op = String::from(">");
                if chars.peek() == Some(&'>') {
                    chars.next();
                    op.push('>');
                }
                out.push(op);
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn resolve_write_path(path: &Path, workspace_root: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace_root.join(path)
    };
    resolve_components(&joined)
}

fn resolve_components(path: &Path) -> PathBuf {
    resolve_components_inner(path, 0).unwrap_or_else(|| lexical_normalize(path))
}

fn resolve_components_inner(path: &Path, depth: usize) -> Option<PathBuf> {
    if depth > MAX_SYMLINKS {
        return None;
    }
    if let Ok(canonical) = dunce::canonicalize(path) {
        return Some(canonical);
    }
    let mut acc = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => acc.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                acc.pop();
            }
            Component::Normal(name) => {
                acc.push(name);
                match std::fs::symlink_metadata(&acc) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        let target = std::fs::read_link(&acc).ok()?;
                        let resolved_target = if target.is_absolute() {
                            target
                        } else {
                            match acc.parent() {
                                Some(parent) => parent.join(target),
                                None => target,
                            }
                        };
                        acc = resolve_components_inner(&resolved_target, depth + 1)?;
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(_) => return None,
                }
            }
        }
    }
    Some(acc)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                Some(Component::ParentDir) | Some(Component::CurDir) | None => {
                    out.push(component.as_os_str());
                }
            },
            _ => out.push(component.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn path_is_under(path: &Path, ancestor: &Path) -> bool {
    let path = lexical_normalize(path);
    let ancestor = lexical_normalize(ancestor);
    path == ancestor || path.starts_with(&ancestor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn assert_refuses(path: &Path, workspace: &Path) -> String {
        let message = refuse_write_if_workspace_dot_grok(path, workspace).unwrap_or_else(|| {
            panic!(
                "expected refuse for {} under {}",
                path.display(),
                workspace.display()
            )
        });
        assert!(
            message.contains("~/.agents/reports/") && message.contains("~/.agents/plans/"),
            "refuse must name ~/.agents/reports/ and ~/.agents/plans/: {message}"
        );
        message
    }

    // Grok OSS: file-level infer-from-path verify. Project-root .grok/reports and .grok/plans are refused.
    #[test]
    fn refuse_workspace_dot_grok_reports_and_plans_under_project_root() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        assert_refuses(&ws.join(".grok/reports/x.md"), ws);
        assert_refuses(&ws.join(".grok/plans/x.md"), ws);
        assert!(
            refuse_write_if_workspace_dot_grok(&ws.join("src/lib.rs"), ws).is_none(),
            "ordinary workspace files must still write"
        );
        assert!(
            refuse_write_if_workspace_dot_grok(&grok_home.path().join("ok.md"), ws).is_none(),
            "writes under grok_home() (GROK_HOME / thread home) must stay allowed"
        );
    }

    // Grok OSS: file-level infer-from-path verify. A symlink into workspace .grok is still refused.
    #[test]
    fn refuse_workspace_dot_grok_follows_symlink_into_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        std::fs::create_dir_all(ws.join(".grok")).unwrap();
        std::os::unix::fs::symlink(ws.join(".grok"), ws.join("link")).unwrap();
        assert_refuses(&ws.join("link/reports/x.md"), ws);
    }

    // Grok OSS: file-level infer-from-path verify. `.` and `..` spellings still land under .grok.
    #[test]
    fn refuse_workspace_dot_grok_resolves_dot_and_dotdot_spellings() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        let dotted = assert_refuses(&ws.join(".grok/./x.md"), ws);
        assert!(
            dotted.contains("~/.agents/reports/"),
            "dot spelling must name ~/.agents/reports/: {dotted}"
        );
        let parented = assert_refuses(&ws.join("missing/../.grok/x.md"), ws);
        assert!(
            parented.contains("~/.agents/reports/"),
            "dotdot spelling must name ~/.agents/reports/: {parented}"
        );
    }

    // Grok OSS: file-level infer-from-path verify. When workspace is home, grok_home() writes stay allowed.
    #[test]
    fn refuse_workspace_dot_grok_allows_grok_home_when_workspace_is_home() {
        let home = tempfile::tempdir().unwrap();
        let grok_home = home.path().join(".grok");
        let _guard = xai_dirs::set_thread_grok_home_for_tests(&grok_home);
        assert_eq!(xai_dirs::grok_home(), grok_home);
        let source = xai_dirs::resolve_grok_home_with_source().expect("thread grok home");
        assert_eq!(source.0, grok_home);
        assert_eq!(source.1, xai_dirs::GrokHomeSource::EnvOverride);
        assert!(
            refuse_write_if_workspace_dot_grok(&grok_home.join("reports/x.md"), home.path())
                .is_none(),
            "writes under grok_home() when the workspace is that home must stay allowed"
        );
    }

    // Grok OSS: file-level infer-from-path verify. `.gitignore` and `.git/` are not workspace .grok.
    #[test]
    fn refuse_workspace_dot_grok_does_not_refuse_gitignore() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        assert!(
            refuse_write_if_workspace_dot_grok(&ws.join(".gitignore"), ws).is_none(),
            ".gitignore must not be refused"
        );
        assert!(
            refuse_write_if_workspace_dot_grok(&ws.join(".git/config"), ws).is_none(),
            ".git/config must not be refused"
        );
    }

    // Grok OSS: file-level infer-from-path verify. This diverges from upstream xAI because a shell redirect into workspace .grok/ must be refused.
    #[test]
    fn try_parse_refuses_echo_redirect_into_workspace_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        let msg = try_parse_workspace_dot_grok_refuse("echo x > .grok/bar", ws)
            .expect("echo redirect into .grok must be refused");
        assert!(
            msg.contains("~/.agents/reports/") && msg.contains("~/.agents/plans/"),
            "refuse must name ~/.agents/reports/ and ~/.agents/plans/: {msg}"
        );
        assert!(
            try_parse_workspace_dot_grok_refuse("echo x > src/lib.rs", ws).is_none(),
            "ordinary workspace redirect must still run"
        );
    }

    // Grok OSS: file-level infer-from-path verify. This diverges from upstream xAI because `rm -rf` of workspace .grok/ must be refused.
    #[test]
    fn try_parse_refuses_rm_rf_workspace_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        let msg = try_parse_workspace_dot_grok_refuse("rm -rf .grok/foo", ws)
            .expect("rm -rf .grok/foo must be refused");
        assert!(
            msg.contains("~/.agents/reports/") && msg.contains("~/.agents/plans/"),
            "refuse must name ~/.agents/reports/ and ~/.agents/plans/: {msg}"
        );
    }

    fn assert_parse_refuses(command: &str, ws: &Path, why: &str) {
        let msg = try_parse_workspace_dot_grok_refuse(command, ws)
            .unwrap_or_else(|| panic!("{why}: {command}"));
        assert!(
            msg.contains("~/.agents/reports/") && msg.contains("~/.agents/plans/"),
            "refuse must name ~/.agents/reports/ and ~/.agents/plans/: {msg}"
        );
    }

    // Grok OSS: file-level infer-from-path verify. This diverges from upstream xAI because tee/cp/mv/touch/mkdir/install into workspace .grok/ must be refused.
    #[test]
    fn try_parse_refuses_write_commands_into_workspace_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        for cmd in [
            "tee .grok/bar",
            "cp x .grok/bar",
            "mv x .grok/bar",
            "touch .grok/bar",
            "mkdir .grok/bar",
            "install x .grok/bar",
        ] {
            assert_parse_refuses(cmd, ws, "write command into .grok must be refused");
        }
        for cmd in [
            "tee src/lib.rs",
            "cp x src/lib.rs",
            "mv x src/lib.rs",
            "touch src/lib.rs",
            "mkdir src",
            "install x src/lib.rs",
            "echo x > src/lib.rs",
        ] {
            assert!(
                try_parse_workspace_dot_grok_refuse(cmd, ws).is_none(),
                "ordinary workspace write must still run: {cmd}"
            );
        }
    }

    // Grok OSS: file-level infer-from-path verify. This diverges from upstream xAI because a glued echo redirect into workspace .grok/ must be refused.
    #[test]
    fn try_parse_refuses_glued_echo_redirect_into_workspace_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        assert_parse_refuses(
            "echo x>.grok/bar",
            ws,
            "glued echo redirect into .grok must be refused",
        );
        assert!(
            try_parse_workspace_dot_grok_refuse("echo x>src/lib.rs", ws).is_none(),
            "ordinary glued workspace redirect must still run"
        );
    }

    // Grok OSS: file-level infer-from-path verify. This diverges from upstream xAI because `command rm` of workspace .grok/ must be refused.
    #[test]
    fn try_parse_refuses_command_rm_workspace_dot_grok() {
        let workspace = tempfile::tempdir().unwrap();
        let grok_home = tempfile::tempdir().unwrap();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let ws = workspace.path();
        assert_parse_refuses(
            "command rm -rf .grok/foo",
            ws,
            "command rm -rf .grok/foo must be refused",
        );
    }
}
