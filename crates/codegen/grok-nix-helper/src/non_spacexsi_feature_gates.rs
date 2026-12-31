//! Cargo feature gates for non-SpaceXSI providers
//! (`anthropic`, `google`, `openrouter`).
//!
//! These tests inspect manifests and FORK.md. They do not cfg-gate sampler or
//! shell product files. Isolated helperSrc skips when the repo root is not
//! next to this crate.

use std::fs;
use std::path::{Path, PathBuf};

const PAGER_BIN: &str = "crates/codegen/xai-grok-pager-bin/Cargo.toml";
const SHELL: &str = "crates/codegen/xai-grok-shell/Cargo.toml";
const SAMPLER: &str = "crates/codegen/xai-grok-sampler/Cargo.toml";
const SAMPLING_TYPES: &str = "crates/codegen/xai-grok-sampling-types/Cargo.toml";
const CONFIG_TYPES: &str = "crates/codegen/xai-grok-config-types/Cargo.toml";
const LOGIN: &str = "crates/codegen/xai-grok-login/Cargo.toml";
const FORK_MD: &str = "FORK.md";

const LIB_MANIFESTS: [&str; 5] = [SHELL, SAMPLER, SAMPLING_TYPES, CONFIG_TYPES, LOGIN];
const PROVIDERS: [&str; 3] = ["anthropic", "google", "openrouter"];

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

fn skip_or_root() -> Option<PathBuf> {
    match repo_root() {
        Some(r) => Some(r),
        None => {
            eprintln!(
                "skipping non-SpaceXSI feature gates: repo root not next to crate (isolated helperSrc)"
            );
            None
        }
    }
}

fn read_file(root: &Path, rel: &str) -> String {
    let path = root.join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn features_table(manifest: &str, rel: &str) -> String {
    toml_table_body(manifest, "features").unwrap_or_else(|| {
        panic!("{rel} must have a [features] table for anthropic/google/openrouter gates")
    })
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

fn feature_list(table: &str, key: &str) -> Option<Vec<String>> {
    let mut lines = table.lines();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        let t = t.split('#').next().unwrap_or("").trim();
        let Some((k, rest)) = t.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let mut buf = rest.to_string();
        while !buf.contains(']') {
            match lines.next() {
                Some(more) => {
                    buf.push('\n');
                    buf.push_str(more);
                }
                None => break,
            }
        }
        let start = buf.find('[')?;
        let end = buf[start..].find(']')?;
        return Some(quoted_items(&buf[start..=start + end]));
    }
    None
}

fn quoted_items(bracketed: &str) -> Vec<String> {
    let inner = bracketed
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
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
        out.push(t.to_string());
    }
    out
}

fn must_list(table: &str, key: &str, rel: &str) -> Vec<String> {
    feature_list(table, key)
        .unwrap_or_else(|| panic!("{rel} [features] must declare `{key}` as a list"))
}

fn enables_provider(items: &[String], provider: &str) -> bool {
    let suffix = format!("/{provider}");
    items
        .iter()
        .any(|item| item == provider || item.ends_with(&suffix))
}

fn assert_contains(items: &[String], needle: &str, rel: &str, key: &str) {
    assert!(
        items.iter().any(|i| i == needle),
        "{rel} `{key}` must include `{needle}`, got {items:?}"
    );
}

fn assert_not_contains(items: &[String], needle: &str, rel: &str, key: &str) {
    assert!(
        items.iter().all(|i| i != needle),
        "{rel} `{key}` must not include `{needle}`, got {items:?}"
    );
}

fn assert_independent_of_others(table: &str, rel: &str, this: &str) {
    let items = must_list(table, this, rel);
    for other in PROVIDERS {
        if other == this {
            continue;
        }
        assert!(
            !enables_provider(&items, other),
            "{rel} feature `{this}` must not enable `{other}`: {items:?}"
        );
    }
}

fn assert_lib_forwards(table: &str, rel: &str, provider: &str, dep: &str) {
    let items = must_list(table, provider, rel);
    let needle = format!("{dep}/{provider}");
    assert_contains(&items, &needle, rel, provider);
}

fn assert_no_openai_feature(table: &str, rel: &str) {
    assert!(
        feature_list(table, "openai").is_none(),
        "{rel} must not declare an `openai` Cargo feature (BYOK ChatCompletions, not a first-class backend)"
    );
}

fn assert_fork_documents_gates(root: &Path) {
    let fork = read_file(root, FORK_MD);
    let needles = [
        "### Non-SpaceXSI provider Cargo features",
        "`anthropic`",
        "`google`",
        "`openrouter`",
        "--no-default-features --features google",
        "--no-default-features --features anthropic",
        "--no-default-features --features openrouter",
        "--no-default-features --features stock,jemalloc,sandbox-enforce",
        "ON in `default`",
        "not inside `stock`",
        "cargoExtraArgs",
        "cargo_feature_anthropic_is_in_default_and_toggleable",
        "cargo_feature_google_is_in_default_and_toggleable",
        "cargo_feature_openrouter_is_in_default_and_toggleable",
        "grok_oss_builds_with_anthropic_feature_disabled",
        "grok_oss_builds_with_google_feature_disabled",
        "grok_oss_builds_with_openrouter_feature_disabled",
        "grok_oss_toml_runtime_toggles_default_on_when_compiled_in",
        "grok_oss_toml_runtime_off_is_fail_closed_no_silent_fallback",
        "compiled_out_feature_cannot_be_enabled_at_runtime",
        "settings_e2e_persists_non_spacexsi_toggles_to_grok_oss_toml_not_config_toml",
        "config_toml_has_no_fork_only_provider_toggles",
        "xai-grok-pager-bin",
        "xai-grok-shell",
        "xai-grok-sampler",
        "xai-grok-sampling-types",
        "xai-grok-config-types",
        "$GROK_HOME/grok-oss.toml",
        "set_thread_grok_home_for_tests",
        "fs_atomic",
        "fail-closed",
        "no silent fallback",
        "Do not add an `openai` Cargo feature",
    ];
    let missing: Vec<&str> = needles
        .iter()
        .copied()
        .filter(|n| !fork.contains(n))
        .collect();
    assert!(
        missing.is_empty(),
        "FORK.md Non-SpaceXSI provider Cargo features is missing:\n{}",
        missing.join("\n")
    );
}

fn assert_pager_bin_composition_root(root: &Path, provider: &str) {
    let manifest = read_file(root, PAGER_BIN);
    let table = features_table(&manifest, PAGER_BIN);
    let default = must_list(&table, "default", PAGER_BIN);
    let default_bazel = must_list(&table, "default-bazel", PAGER_BIN);
    let release_dist = must_list(&table, "release-dist", PAGER_BIN);
    let stock = must_list(&table, "stock", PAGER_BIN);
    assert_contains(&default, provider, PAGER_BIN, "default");
    assert_contains(&default_bazel, provider, PAGER_BIN, "default-bazel");
    assert_contains(&release_dist, provider, PAGER_BIN, "release-dist");
    for p in PROVIDERS {
        assert_not_contains(&stock, p, PAGER_BIN, "stock");
    }
    assert_lib_forwards(&table, PAGER_BIN, provider, "xai-grok-shell");
    assert_independent_of_others(&table, PAGER_BIN, provider);
    assert_no_openai_feature(&table, PAGER_BIN);
}

fn assert_library_graph(root: &Path, provider: &str) {
    for rel in LIB_MANIFESTS {
        let manifest = read_file(root, rel);
        let table = features_table(&manifest, rel);
        let _ = must_list(&table, provider, rel);
        assert_independent_of_others(&table, rel, provider);
        assert_no_openai_feature(&table, rel);
        if let Some(default) = feature_list(&table, "default") {
            for p in PROVIDERS {
                assert_not_contains(&default, p, rel, "default");
            }
        }
        let default_bazel = must_list(&table, "default-bazel", rel);
        assert_contains(&default_bazel, provider, rel, "default-bazel");
    }
    let shell = features_table(&read_file(root, SHELL), SHELL);
    assert_lib_forwards(&shell, SHELL, provider, "xai-grok-sampler");
    assert_lib_forwards(&shell, SHELL, provider, "xai-grok-sampling-types");
    assert_lib_forwards(&shell, SHELL, provider, "xai-grok-config-types");
    assert_lib_forwards(&shell, SHELL, provider, "xai-grok-login");
    let sampler = features_table(&read_file(root, SAMPLER), SAMPLER);
    assert_lib_forwards(&sampler, SAMPLER, provider, "xai-grok-sampling-types");
}

fn assert_disabled_without_others(root: &Path, disabled: &str) {
    let table = features_table(&read_file(root, PAGER_BIN), PAGER_BIN);
    let stock = must_list(&table, "stock", PAGER_BIN);
    assert_not_contains(&stock, disabled, PAGER_BIN, "stock");
    for other in PROVIDERS {
        if other == disabled {
            continue;
        }
        let items = must_list(&table, other, PAGER_BIN);
        assert!(
            !enables_provider(&items, disabled),
            "{PAGER_BIN} `--no-default-features --features {other}` must not enable {disabled}: {items:?}"
        );
    }
    assert_fork_documents_gates(root);
}

#[test]
fn cargo_feature_anthropic_is_in_default_and_toggleable() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_pager_bin_composition_root(&root, "anthropic");
    assert_library_graph(&root, "anthropic");
    assert_fork_documents_gates(&root);
}

#[test]
fn cargo_feature_google_is_in_default_and_toggleable() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_pager_bin_composition_root(&root, "google");
    assert_library_graph(&root, "google");
    assert_fork_documents_gates(&root);
}

#[test]
fn cargo_feature_openrouter_is_in_default_and_toggleable() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_pager_bin_composition_root(&root, "openrouter");
    assert_library_graph(&root, "openrouter");
    assert_fork_documents_gates(&root);
}

#[test]
fn grok_oss_builds_with_anthropic_feature_disabled() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_disabled_without_others(&root, "anthropic");
}

#[test]
fn grok_oss_builds_with_google_feature_disabled() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_disabled_without_others(&root, "google");
}

#[test]
fn grok_oss_builds_with_openrouter_feature_disabled() {
    let Some(root) = skip_or_root() else {
        return;
    };
    assert_disabled_without_others(&root, "openrouter");
}
