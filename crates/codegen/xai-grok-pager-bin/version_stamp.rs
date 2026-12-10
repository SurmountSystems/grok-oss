/// Format `VERSION_WITH_COMMIT`.
/// Clean tree: `{version} ({commit})`.
/// Non-empty `git status --porcelain`: `{version} ({commit}) -dirty`.
fn version_with_commit(version: &str, commit: &str, porcelain: &str) -> String {
    if porcelain.trim().is_empty() {
        format!("{version} ({commit})")
    } else {
        format!("{version} ({commit}) -dirty")
    }
}
