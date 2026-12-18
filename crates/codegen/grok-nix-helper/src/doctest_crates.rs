//! Workspace scan for crates that contain a rustdoc doctest cargo would run.
//!
//! No crate dependencies. Parallelism is `std::thread::scope`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Path of the committed crate list, relative to the workspace root.
pub const COMMITTED_LIST_REL: &str = "crates/codegen/grok-nix-helper/doctest-crates.txt";

const SKIP_DIR_NAMES: &[&str] = &["target", ".git", "tests", "benches", "examples", "bin"];

const FENCE_ATTRS: &[&str] = &[
    "rust",
    "edition2015",
    "edition2018",
    "edition2021",
    "edition2024",
    "should_panic",
    "no_run",
    "compile_fail",
    "test_harness",
];

/// Package names of workspace members that contain a rustdoc doctest cargo
/// would run (`cargo test --doc -p`). Same error type as `git_stdout` / `probe`.
pub fn crates_with_doctests(workspace_root: &Path) -> Result<Vec<String>, String> {
    let members = workspace_member_dirs(workspace_root)?;
    let mut names = Vec::new();
    let mut first_err: Option<String> = None;
    std::thread::scope(|scope| {
        let handles: Vec<_> = members
            .iter()
            .map(|member| scope.spawn(|| scan_member(workspace_root, member)))
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(Ok(Some(name))) => names.push(name),
                Ok(Ok(None)) => {}
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("doctest scan thread panicked".into());
                    }
                }
            }
        }
    });
    if let Some(e) = first_err {
        return Err(e);
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Absolute path of the committed list under `workspace_root`.
pub fn committed_list_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(COMMITTED_LIST_REL)
}

/// Compare scan output to a committed list file (one package name per line).
/// Extra or missing names fail. Order does not matter.
pub fn compare_scan_to_list_file(scanned: &[String], list_path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(list_path).map_err(|e| {
        format!(
            "read committed doctest crate list {}: {e}",
            list_path.display()
        )
    })?;
    let listed: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect();
    let mut scanned_sorted = scanned.to_vec();
    let mut listed_sorted = listed;
    scanned_sorted.sort();
    listed_sorted.sort();
    if scanned_sorted == listed_sorted {
        return Ok(());
    }
    let missing: Vec<&String> = scanned_sorted
        .iter()
        .filter(|name| !listed_sorted.contains(name))
        .collect();
    let extra: Vec<&String> = listed_sorted
        .iter()
        .filter(|name| !scanned_sorted.contains(name))
        .collect();
    Err(format!(
        "doctest crate list mismatch: missing {missing:?} extra {extra:?}"
    ))
}

/// `grok-nix-helper doctest-crates [--root PATH]`
///
/// Prints one package name per line after checking the committed list.
pub fn run(args: &[String]) -> ExitCode {
    match run_inner(args) {
        Ok(names) => {
            for name in names {
                let _ = writeln!(io::stdout(), "{name}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "grok-nix-helper doctest-crates: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_inner(args: &[String]) -> Result<Vec<String>, String> {
    let root = parse_root(args)?;
    let scanned = crates_with_doctests(&root)?;
    compare_scan_to_list_file(&scanned, &committed_list_path(&root))?;
    Ok(scanned)
}

fn parse_root(args: &[String]) -> Result<PathBuf, String> {
    let mut root = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                let p = args
                    .get(i + 1)
                    .ok_or_else(|| "doctest-crates: --root needs a path".to_string())?;
                root = Some(PathBuf::from(p));
                i += 2;
            }
            other => {
                return Err(format!("doctest-crates: unknown argument {other}"));
            }
        }
    }
    match root {
        Some(p) => Ok(p),
        None => find_workspace_root(),
    }
}

fn find_workspace_root() -> Result<PathBuf, String> {
    let mut p = std::env::current_dir().map_err(|e| e.to_string())?;
    loop {
        let cargo = p.join("Cargo.toml");
        if cargo.is_file() {
            if let Ok(text) = fs::read_to_string(&cargo) {
                if text.contains("[workspace]")
                    && (text.contains("members =") || text.contains("members="))
                {
                    return Ok(p);
                }
            }
        }
        if !p.pop() {
            break;
        }
    }
    Err("doctest-crates: workspace root not found (no Cargo.toml with [workspace] members)".into())
}

fn workspace_member_dirs(root: &Path) -> Result<Vec<PathBuf>, String> {
    let cargo_path = root.join("Cargo.toml");
    let text = fs::read_to_string(&cargo_path)
        .map_err(|e| format!("read workspace Cargo.toml {}: {e}", cargo_path.display()))?;
    let list = bracket_list(&text, "members =")
        .or_else(|| bracket_list(&text, "members="))
        .ok_or_else(|| {
            format!(
                "workspace Cargo.toml {} has no members list",
                cargo_path.display()
            )
        })?;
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
        if t.contains('*') || t.contains('{') {
            return Err(format!(
                "workspace members list has a glob entry {t:?}; scan only explicit paths"
            ));
        }
        out.push(root.join(t));
    }
    Ok(out)
}

fn bracket_list<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let start = src.find(key)?;
    let rest = &src[start..];
    let open = rest.find('[')?;
    let close = rest[open..].find(']')?;
    Some(&rest[open..=open + close])
}

fn table_body(src: &str, name: &str) -> Option<String> {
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

fn package_name(manifest: &str, crate_dir: &Path) -> String {
    if let Some(pkg) = table_body(manifest, "package") {
        for line in pkg.lines() {
            let t = line.trim();
            if t.starts_with('#') {
                continue;
            }
            let t = t.split('#').next().unwrap_or("").trim();
            let Some((k, v)) = t.split_once('=') else {
                continue;
            };
            if k.trim() != "name" {
                continue;
            }
            let name = v.trim().trim_matches('"').trim();
            if !name.is_empty() && name != "true" {
                return name.to_string();
            }
        }
    }
    crate_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn has_library_target(crate_dir: &Path, manifest: &str) -> bool {
    table_body(manifest, "lib").is_some() || crate_dir.join("src/lib.rs").is_file()
}

fn lib_src_dir(crate_dir: &Path, manifest: &str) -> PathBuf {
    let Some(body) = table_body(manifest, "lib") else {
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

fn scan_member(workspace_root: &Path, crate_dir: &Path) -> Result<Option<String>, String> {
    let manifest_path = crate_dir.join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path).map_err(|e| {
        format!(
            "read member Cargo.toml {} (workspace {}): {e}",
            manifest_path.display(),
            workspace_root.display()
        )
    })?;
    if !has_library_target(crate_dir, &manifest) {
        return Ok(None);
    }
    let name = package_name(&manifest, crate_dir);
    let src_dir = lib_src_dir(crate_dir, &manifest);
    let mut files = Vec::new();
    walk_rs_files(&src_dir, &mut files);
    let mut unclear = false;
    for file in files {
        match file_has_doctest(&file) {
            Ok(true) => return Ok(Some(name)),
            Ok(false) => {}
            Err(_) => unclear = true,
        }
    }
    if unclear {
        return Ok(Some(name));
    }
    Ok(None)
}

fn walk_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.path());
    let dir_is_src = dir.file_name().is_some_and(|n| n == "src");
    for ent in ents {
        let p = ent.path();
        let name = ent.file_name();
        if p.is_dir() {
            if SKIP_DIR_NAMES.iter().any(|n| name == *n) {
                continue;
            }
            walk_rs_files(&p, out);
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if dir_is_src && name == "main.rs" {
            continue;
        }
        out.push(p);
    }
}

/// `Ok(true)` has a cargo-runnable rustdoc fence. `Ok(false)` does not.
/// `Err(())` is unclear: count the crate.
fn file_has_doctest(path: &Path) -> Result<bool, ()> {
    let src = fs::read_to_string(path).map_err(|_| ())?;
    source_has_doctest(&src, path)
}

fn source_has_doctest(src: &str, path: &Path) -> Result<bool, ()> {
    let mut unclear = false;
    for block in rust_source_doc_markdown_blocks(src) {
        if markdown_has_runnable_fence(&block) {
            return Ok(true);
        }
    }
    match doc_attrs_have_doctest(src, path) {
        Ok(true) => return Ok(true),
        Ok(false) => {}
        Err(()) => unclear = true,
    }
    if unclear { Err(()) } else { Ok(false) }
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

fn markdown_has_runnable_fence(md: &str) -> bool {
    let mut in_fence: Option<(char, usize, bool)> = None;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if let Some((ch, n, runnable)) = in_fence {
            if let Some((close_ch, close_n, rest)) = fence_marker(trimmed) {
                if close_ch == ch && close_n >= n && rest.is_empty() {
                    if runnable {
                        return true;
                    }
                    in_fence = None;
                    continue;
                }
            }
            continue;
        }
        if let Some((ch, n, info)) = fence_marker(trimmed) {
            in_fence = Some((ch, n, fence_is_runnable(info)));
        }
    }
    matches!(in_fence, Some((_, _, true)))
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

fn fence_is_runnable(info: &str) -> bool {
    let info = info.trim();
    if info.is_empty() {
        return true;
    }
    for tok in info.split(|c: char| c == ',' || c.is_whitespace()) {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if lower.contains("ignore") {
            return false;
        }
        if !FENCE_ATTRS.iter().any(|a| *a == lower) {
            return false;
        }
    }
    true
}

fn doc_attrs_have_doctest(src: &str, path: &Path) -> Result<bool, ()> {
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // `#` in comments or string literals is not an attribute. A search
        // string like `"#[serde(alias = \""` has an unclosed `[` and would
        // otherwise make matching_bracket fail (unclear → count).
        if let Some(end) = skip_comment_or_string(src, i) {
            i = end.max(i + 1);
            continue;
        }
        if bytes[i] != b'#' {
            i += 1;
            continue;
        }
        let after_hash = skip_ws(src, i + 1);
        let after_bang = if src[after_hash..].starts_with('!') {
            skip_ws(src, after_hash + 1)
        } else {
            after_hash
        };
        if !src[after_bang..].starts_with('[') {
            i += 1;
            continue;
        }
        let inner_start = after_bang + 1;
        let Some(inner_end) = matching_bracket(src, after_bang) else {
            return Err(());
        };
        let inner = src[inner_start..inner_end].trim();
        i = inner_end + 1;
        match doc_attr_inner_has_doctest(inner, path) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(()) => return Err(()),
        }
    }
    Ok(false)
}

fn skip_comment_or_string(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    if i >= b.len() {
        return None;
    }
    if b[i] == b'/' {
        if i + 1 < b.len() && b[i + 1] == b'/' {
            return Some(skip_line_comment(b, i));
        }
        if i + 1 < b.len() && b[i + 1] == b'*' {
            return Some(skip_block_comment(b, i));
        }
        return None;
    }
    skip_stringish(src, i)
}

fn skip_line_comment(b: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    while i < b.len() && b[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(b: &[u8], start: usize) -> usize {
    let mut depth = 1usize;
    let mut i = start + 2;
    while i + 1 < b.len() {
        if b[i] == b'/' && b[i + 1] == b'*' {
            depth += 1;
            i += 2;
            continue;
        }
        if b[i] == b'*' && b[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
            continue;
        }
        i += 1;
    }
    b.len()
}

fn skip_stringish(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    if i >= b.len() {
        return None;
    }
    let mut j = i;
    if b[j] == b'b' || b[j] == b'c' {
        if let Some(b'r' | b'"' | b'\'') = b.get(j + 1).copied() {
            j += 1;
        }
    }
    if j < b.len() && b[j] == b'r' {
        if let Some(end) = skip_raw_string(b, j) {
            return Some(end);
        }
        if j != i {
            return None;
        }
    }
    if j < b.len() && b[j] == b'"' {
        return Some(skip_quoted_string(b, j));
    }
    if j < b.len() && b[j] == b'\'' {
        // `'a` / `'static` / `'foo:` are lifetimes or labels, not char lits.
        // Treating them as chars would skip until the next `'` or newline and
        // can swallow a same-line `#[doc = "..."]` fence.
        if lifetime_or_label_prefix(b, j) {
            return None;
        }
        return Some(skip_char_lit(b, j));
    }
    None
}

/// True for `'ident` that is not the char literal `'x'`.
fn lifetime_or_label_prefix(b: &[u8], quote_at: usize) -> bool {
    let i = quote_at + 1;
    if i >= b.len() {
        return false;
    }
    if b[i] == b'\\' {
        return false;
    }
    if !(b[i] == b'_' || b[i].is_ascii_alphabetic()) {
        return false;
    }
    let mut j = i + 1;
    while j < b.len() && (b[j] == b'_' || b[j].is_ascii_alphanumeric()) {
        j += 1;
    }
    !(j == i + 1 && j < b.len() && b[j] == b'\'')
}

fn skip_raw_string(b: &[u8], r_at: usize) -> Option<usize> {
    let mut j = r_at + 1;
    let mut hashes = 0usize;
    while j < b.len() && b[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if j >= b.len() || b[j] != b'"' {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == b'"' {
            let mut k = 0usize;
            while k < hashes && j + 1 + k < b.len() && b[j + 1 + k] == b'#' {
                k += 1;
            }
            if k == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(b.len())
}

fn skip_quoted_string(b: &[u8], quote_at: usize) -> usize {
    let mut i = quote_at + 1;
    let mut escape = false;
    while i < b.len() {
        let c = b[i];
        if escape {
            escape = false;
            i += 1;
            continue;
        }
        if c == b'\\' {
            escape = true;
            i += 1;
            continue;
        }
        if c == b'"' {
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

fn skip_char_lit(b: &[u8], quote_at: usize) -> usize {
    let mut i = quote_at + 1;
    let mut escape = false;
    while i < b.len() {
        if escape {
            escape = false;
            i += 1;
            continue;
        }
        match b[i] {
            b'\\' => {
                escape = true;
                i += 1;
            }
            b'\'' => return i + 1,
            b'\n' => return i,
            _ => i += 1,
        }
    }
    b.len()
}

fn skip_ws(src: &str, mut i: usize) -> usize {
    let b = src.as_bytes();
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn matching_bracket(src: &str, open_at: usize) -> Option<usize> {
    let b = src.as_bytes();
    if open_at >= b.len() || b[open_at] != b'[' {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open_at;
    let mut in_str = false;
    let mut escape = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if escape {
                escape = false;
            } else if c == b'\\' {
                escape = true;
            } else if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn doc_attr_inner_has_doctest(inner: &str, path: &Path) -> Result<bool, ()> {
    let inner = inner.trim();
    let Some(rest) = inner.strip_prefix("doc") else {
        return Ok(false);
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('=') else {
        return Ok(false);
    };
    let rest = rest.trim_start();
    if let Some(after) = strip_ident_bang(rest, "include_str") {
        let after = after.trim_start();
        let Some(after) = after.strip_prefix('(') else {
            return Err(());
        };
        let after = after.trim_start();
        let Some((lit, _)) = parse_rust_string(after) else {
            return Err(());
        };
        return include_markdown_has_doctest(path, &lit);
    }
    if let Some((lit, _)) = parse_rust_string(rest) {
        return Ok(markdown_has_runnable_fence(&lit));
    }
    Err(())
}

fn strip_ident_bang<'a>(s: &'a str, ident: &str) -> Option<&'a str> {
    let s = s.strip_prefix(ident)?;
    let s = s.trim_start();
    s.strip_prefix('!')
}

fn parse_rust_string(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('r') {
        return parse_raw_string(rest);
    }
    let rest = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, n) = chars.next()?;
                match n {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '0' => out.push('\0'),
                    other => out.push(other),
                }
            }
            '"' => return Some((out, &rest[i + 1..])),
            _ => out.push(c),
        }
    }
    None
}

fn parse_raw_string(s: &str) -> Option<(String, &str)> {
    let hashes = s.chars().take_while(|c| *c == '#').count();
    let rest = s.get(hashes..)?;
    let rest = rest.strip_prefix('"')?;
    let close = format!("\"{}", "#".repeat(hashes));
    let idx = rest.find(&close)?;
    Some((rest[..idx].to_string(), &rest[idx + close.len()..]))
}

fn include_markdown_has_doctest(rs_path: &Path, rel: &str) -> Result<bool, ()> {
    let Some(parent) = rs_path.parent() else {
        return Err(());
    };
    let md_path = parent.join(rel);
    let md = fs::read_to_string(&md_path).map_err(|_| ())?;
    Ok(markdown_has_runnable_fence(&md))
}
