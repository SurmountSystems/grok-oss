//! Fixture tests for `crates_with_doctests`.
//!
//! Workspaces are built in a temporary directory so these tests run both in
//! the full workspace and in the isolated `grok-nix-helper-tests` Nix check
//! (that fileset has no justfile and no `doctest-crates.txt`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::doctest_crates::crates_with_doctests;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "grok-nix-helper-doctest-{tag}-{}-{nanos}",
            process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap_or_else(|e| panic!("mkdir {}: {e}", root.display()));
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|e| panic!("mkdir {}: {e}", parent.display()));
    }
    fs::write(&path, body).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn write_workspace(root: &Path, members: &[&str]) {
    let mut body = String::from("[workspace]\nresolver = \"2\"\nmembers = [\n");
    for member in members {
        body.push_str("    \"");
        body.push_str(member);
        body.push_str("\",\n");
    }
    body.push_str("]\n");
    write(root, "Cargo.toml", &body);
}

fn write_package(root: &Path, member: &str, name: &str, extra: &str, src_rel: &str, src: &str) {
    let mut cargo = String::from("[package]\nname = \"");
    cargo.push_str(name);
    cargo.push_str("\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    if !extra.is_empty() {
        cargo.push('\n');
        cargo.push_str(extra);
        if !extra.ends_with('\n') {
            cargo.push('\n');
        }
    }
    let cargo_rel = format!("{member}/Cargo.toml");
    write(root, &cargo_rel, &cargo);
    let src_joined = format!("{member}/{src_rel}");
    write(root, &src_joined, src);
}

fn scan(root: &Path) -> Vec<String> {
    crates_with_doctests(root).unwrap_or_else(|e| panic!("crates_with_doctests: {e}"))
}

fn names_in(scanned: &[String], name: &str) -> bool {
    scanned.iter().any(|n| n == name)
}

/// Compare scan output to a committed list file (one package name per line).
/// Extra or missing names fail. Order does not matter.
fn compare_scan_to_list_file(scanned: &[String], list_path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(list_path).map_err(|e| e.to_string())?;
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

const RUST_DOCTEST_LIB: &str =
    "/// ```rust\n/// assert_eq!(1 + 1, 2);\n/// ```\npub fn marker() {}\n";

#[test]
fn doctest_crate_list_from_fixture_fails_when_a_doctest_crate_is_missing() {
    let fx = Fixture::new("missing-list");
    write_workspace(fx.path(), &["crates/doctest_keep", "crates/doctest_also"]);
    write_package(
        fx.path(),
        "crates/doctest_keep",
        "has_doctest",
        "[lib]\nproc-macro = true\n",
        "src/lib.rs",
        RUST_DOCTEST_LIB,
    );
    write_package(
        fx.path(),
        "crates/doctest_also",
        "also_has_doctest",
        "",
        "src/lib.rs",
        RUST_DOCTEST_LIB,
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "has_doctest"),
        "scan must list package name has_doctest (proc-macro lib with a rust doctest fence), not the member path; got {scanned:?}"
    );
    assert!(
        names_in(&scanned, "also_has_doctest"),
        "scan must list also_has_doctest when that lib crate has a rust doctest fence; got {scanned:?}"
    );
    assert!(
        !names_in(&scanned, "crates/doctest_keep") && !names_in(&scanned, "doctest_keep"),
        "scan must use cargo package names for -p, not member paths; got {scanned:?}"
    );

    let list_path = fx.path().join("doctest-crates.txt");

    write(fx.path(), "doctest-crates.txt", "also_has_doctest\n");
    let omitted = compare_scan_to_list_file(&scanned, &list_path);
    assert!(
        omitted.is_err(),
        "omitting a scanned doctest crate from the list file must fail; scanned {scanned:?}"
    );
    let omitted_err = omitted.unwrap_err();
    assert!(
        omitted_err.contains("has_doctest"),
        "mismatch error must name the missing crate: {omitted_err}"
    );

    write(
        fx.path(),
        "doctest-crates.txt",
        "also_has_doctest\nhas_doctest\nextra_crate\n",
    );
    let extra = compare_scan_to_list_file(&scanned, &list_path);
    assert!(
        extra.is_err(),
        "an extra name in the list file must fail; scanned {scanned:?}"
    );

    write(
        fx.path(),
        "doctest-crates.txt",
        "has_doctest\nalso_has_doctest\n",
    );
    compare_scan_to_list_file(&scanned, &list_path)
        .unwrap_or_else(|e| panic!("matching list must succeed: {e}"));
}

#[test]
fn doctest_crate_list_counts_doc_include_str_markdown() {
    let fx = Fixture::new("include-str");
    write_workspace(fx.path(), &["crates/with_include_str"]);
    write_package(
        fx.path(),
        "crates/with_include_str",
        "with_include_str",
        "",
        "src/lib.rs",
        "#![doc = include_str!(\"guide.md\")]\n\npub fn ping() -> u8 { 1 }\n",
    );
    write(
        fx.path(),
        "crates/with_include_str/src/guide.md",
        "# Guide\n\n```rust\nassert_eq!(1 + 1, 2);\n```\n",
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "with_include_str"),
        "scan must follow #![doc = include_str!(...)] into Markdown that has a cargo-runnable fence; got {scanned:?}"
    );
}

#[test]
fn doctest_scan_ignores_text_bash_toml_json_and_ignore_fences() {
    let fx = Fixture::new("ignore-fences");
    write_workspace(
        fx.path(),
        &["crates/only_non_rust_fences", "crates/real_doctest"],
    );
    write_package(
        fx.path(),
        "crates/only_non_rust_fences",
        "only_non_rust_fences",
        "",
        "src/lib.rs",
        r#"//! Fences cargo would not run as doctests. Closing fences are unlabeled;
//! pairing must not count those closers as opening fences.
//!
//! ```text
//! hello
//! ```
//!
//! ```bash
//! echo hi
//! ```
//!
//! ```sh
//! echo hi
//! ```
//!
//! ```toml
//! a = 1
//! ```
//!
//! ```json
//! {}
//! ```
//!
//! ```jsonc
//! {}
//! ```
//!
//! ```yaml
//! a: 1
//! ```
//!
//! ```ignore
//! let x = 1;
//! ```
//!
//! ```rust,ignore
//! let x = 1;
//! ```
//!
//! ```rust, ignore
//! let x = 1;
//! ```
pub fn marker() {}
"#,
    );
    write_package(
        fx.path(),
        "crates/real_doctest",
        "real_doctest",
        "",
        "src/lib.rs",
        RUST_DOCTEST_LIB,
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "real_doctest"),
        "scan must still list a sibling lib crate that has a rust doctest fence; got {scanned:?}"
    );
    assert!(
        !names_in(&scanned, "only_non_rust_fences"),
        "scan must not list a crate whose only fences are text, bash, sh, toml, json, jsonc, yaml, ignore, or a label that contains ignore; got {scanned:?}"
    );
}

#[test]
fn doctest_scan_counts_rust_no_run_and_unlabeled_fences() {
    let fx = Fixture::new("count-fences");
    write_workspace(
        fx.path(),
        &["crates/with_rust_no_run", "crates/with_unlabeled_fence"],
    );
    write_package(
        fx.path(),
        "crates/with_rust_no_run",
        "with_rust_no_run",
        "",
        "src/lib.rs",
        "/// ```rust,no_run\n/// std::process::exit(0);\n/// ```\npub fn marker() {}\n",
    );
    write_package(
        fx.path(),
        "crates/with_unlabeled_fence",
        "with_unlabeled_fence",
        "",
        "src/lib.rs",
        "//! ```\n//! let _ = 1;\n//! ```\npub fn marker() {}\n",
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "with_rust_no_run"),
        "scan must list a crate whose rustdoc fence is rust,no_run; got {scanned:?}"
    );
    assert!(
        names_in(&scanned, "with_unlabeled_fence"),
        "scan must list a crate whose rustdoc fence has an empty info string; got {scanned:?}"
    );
}

#[test]
fn doctest_scan_never_lists_a_crate_without_a_library_target() {
    let fx = Fixture::new("bin-only");
    write_workspace(fx.path(), &["crates/bin_only", "crates/lib_with_doctest"]);
    write_package(
        fx.path(),
        "crates/bin_only",
        "bin_only",
        "",
        "src/main.rs",
        "/// ```rust\n/// assert_eq!(1, 1);\n/// ```\nfn main() {}\n",
    );
    write_package(
        fx.path(),
        "crates/lib_with_doctest",
        "lib_with_doctest",
        "",
        "src/lib.rs",
        RUST_DOCTEST_LIB,
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "lib_with_doctest"),
        "scan must list a sibling lib crate that has a rust doctest fence; got {scanned:?}"
    );
    assert!(
        !names_in(&scanned, "bin_only"),
        "scan must never list a bin-only crate (no src/lib.rs and no [lib]) even when main.rs has a rustdoctest-looking fence; got {scanned:?}"
    );
}

#[test]
fn doctest_scan_ignores_hash_bracket_inside_a_string() {
    let fx = Fixture::new("hash-bracket-string");
    write_workspace(
        fx.path(),
        &["crates/string_hash_bracket", "crates/real_doctest"],
    );
    write_package(
        fx.path(),
        "crates/string_hash_bracket",
        "string_hash_bracket",
        "",
        "src/lib.rs",
        r##"
pub fn ping() -> u8 { 1 }

#[cfg(test)]
mod tests {
    #[test]
    fn scan_string_must_not_look_like_a_doc_attr() {
        let rest = "dummy";
        let _ = rest.find("#[serde(alias = \"");
    }
}
"##,
    );
    write_package(
        fx.path(),
        "crates/real_doctest",
        "real_doctest",
        "",
        "src/lib.rs",
        RUST_DOCTEST_LIB,
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "real_doctest"),
        "scan must still list a sibling lib crate that has a rust doctest fence; got {scanned:?}"
    );
    assert!(
        !names_in(&scanned, "string_hash_bracket"),
        "scan must not list a crate whose only `#[` is inside a string like `#[serde(alias = \"` (unclosed `[` is not a doc attribute); got {scanned:?}"
    );
}

#[test]
fn doctest_scan_counts_doc_attr_fence_on_the_same_line_as_a_lifetime() {
    let fx = Fixture::new("doc-attr-lifetime");
    write_workspace(
        fx.path(),
        &["crates/doc_attr_lifetime", "crates/lifetime_only"],
    );
    write_package(
        fx.path(),
        "crates/doc_attr_lifetime",
        "doc_attr_lifetime",
        "",
        "src/lib.rs",
        "pub fn foo<'a>(#[doc = \"```\\nlet _ = 1;\\n```\"] x: &'a u8) -> &'a u8 { x }\n",
    );
    write_package(
        fx.path(),
        "crates/lifetime_only",
        "lifetime_only",
        "",
        "src/lib.rs",
        "pub fn foo<'a>(x: &'a u8) -> &'a u8 { x }\n",
    );

    let scanned = scan(fx.path());
    assert!(
        names_in(&scanned, "doc_attr_lifetime"),
        "scan must list a lib crate whose only cargo-runnable fence is `#[doc = \"```...```\"]` on the same line as a lifetime; got {scanned:?}"
    );
    assert!(
        !names_in(&scanned, "lifetime_only"),
        "scan must not list a crate whose src has lifetimes but no cargo-runnable rustdoc fence; got {scanned:?}"
    );
}
