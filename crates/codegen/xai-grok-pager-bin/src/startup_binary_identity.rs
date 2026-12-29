//! Compile-time binary identity for pager-bin.
//!
//! `xai-grok-pager` and `xai-grok-shell` do not stamp `BINARY_BUILT_AT`.
//! pager-bin `build.rs` does. Pass these values into
//! [`xai_grok_shell::session_bus::listen::set_process_binary_identity`].
//!
//! `GROK_INSTALLED_GIT_SHA` may replace compile-time `"unknown"` only. A real
//! compile-time SHA stays so a local unwrapped binary does not inherit the
//! wrapper SHA.

use std::sync::OnceLock;

/// Same rule as pager-bin `build.rs`: 7..=40 ASCII hex digits.
fn is_git_sha(s: &str) -> bool {
    let len = s.len();
    (7..=40).contains(&len) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Installed wrapper SHA replaces compile-time `"unknown"` only.
#[must_use]
pub(crate) fn resolve_git_sha<'a>(
    compiled_sha: &'a str,
    installed_sha_env: Option<&'a str>,
) -> &'a str {
    if compiled_sha != "unknown" {
        return compiled_sha;
    }
    match installed_sha_env {
        Some(installed) if is_git_sha(installed) => installed,
        _ => compiled_sha,
    }
}

/// Restamp `{pkg_version} ({sha})` only when `resolve_git_sha` took the installed SHA.
#[must_use]
pub(crate) fn resolve_binary_version(
    compiled_version: &str,
    compiled_sha: &str,
    pkg_version: &str,
    installed_sha_env: Option<&str>,
) -> String {
    let sha = resolve_git_sha(compiled_sha, installed_sha_env);
    if sha == compiled_sha {
        compiled_version.to_string()
    } else {
        format!("{pkg_version} ({sha})")
    }
}

/// `VERSION_WITH_COMMIT` from pager-bin `build.rs`, restamped from
/// `GROK_INSTALLED_GIT_SHA` only when compile-time SHA is `"unknown"`.
#[must_use]
pub fn binary_version() -> &'static str {
    static BINARY_VERSION: OnceLock<String> = OnceLock::new();
    BINARY_VERSION.get_or_init(|| {
        let installed = std::env::var("GROK_INSTALLED_GIT_SHA").ok();
        resolve_binary_version(
            env!("VERSION_WITH_COMMIT"),
            env!("GROK_GIT_SHA"),
            env!("CARGO_PKG_VERSION"),
            installed.as_deref(),
        )
    })
}

/// RFC3339 `BINARY_BUILT_AT` from pager-bin `build.rs`.
#[must_use]
pub fn binary_built_at() -> &'static str {
    env!("BINARY_BUILT_AT")
}

/// Git object id from pager-bin `build.rs`, restamped from
/// `GROK_INSTALLED_GIT_SHA` only when compile-time SHA is `"unknown"`.
#[must_use]
pub fn git_sha() -> &'static str {
    static GIT_SHA: OnceLock<String> = OnceLock::new();
    GIT_SHA.get_or_init(|| {
        let installed = std::env::var("GROK_INSTALLED_GIT_SHA").ok();
        resolve_git_sha(env!("GROK_GIT_SHA"), installed.as_deref()).to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_time_binary_built_at_is_rfc3339_and_version_is_stamped() {
        let built = binary_built_at();
        assert!(
            built.contains('T') && built.ends_with('Z'),
            "BINARY_BUILT_AT must be RFC3339 from pager-bin build.rs, got {built:?}"
        );
        let version = binary_version();
        assert!(
            !version.is_empty(),
            "VERSION_WITH_COMMIT must be set in pager-bin"
        );
    }

    /// Installed SHA from the wrapper env may replace compile-time `"unknown"`
    /// only. A real compile-time SHA must stay, so a local unwrapped binary
    /// inside a wrapped session does not inherit the outer wrapper SHA.
    #[test]
    fn installed_git_sha_overrides_unknown_compile_time_sha_only() {
        let installed = Some("236d7001abcd");
        let pkg_version = "1.0.45";

        assert_eq!(
            resolve_git_sha("unknown", installed),
            "236d7001abcd",
            "unknown compile-time SHA takes a valid installed SHA"
        );
        assert_eq!(
            resolve_binary_version("1.0.45 (unknown)", "unknown", pkg_version, installed),
            "1.0.45 (236d7001abcd)",
            "unknown compile-time SHA restamps version from pkg_version and installed SHA"
        );

        let compiled_sha = "408f8737b2a1";
        let compiled_version = "1.0.45 (408f8737b2a1)";
        assert_eq!(
            resolve_git_sha(compiled_sha, installed),
            compiled_sha,
            "non-unknown compile-time SHA must not inherit the wrapper SHA"
        );
        assert_eq!(
            resolve_binary_version(compiled_version, compiled_sha, pkg_version, installed),
            compiled_version,
            "non-unknown compile-time version must not inherit the wrapper SHA"
        );

        for invalid in [Some("unknown"), Some(""), Some("not-hex"), Some("abc12")] {
            assert_eq!(
                resolve_git_sha("unknown", invalid),
                "unknown",
                "invalid installed SHA {invalid:?} must not replace unknown compile-time SHA"
            );
            assert_eq!(
                resolve_binary_version("1.0.45 (unknown)", "unknown", pkg_version, invalid),
                "1.0.45 (unknown)",
                "invalid installed SHA {invalid:?} must not restamp unknown compile-time version"
            );
            assert_eq!(
                resolve_git_sha(compiled_sha, invalid),
                compiled_sha,
                "invalid installed SHA {invalid:?} must fall back to compile-time SHA"
            );
            assert_eq!(
                resolve_binary_version(compiled_version, compiled_sha, pkg_version, invalid),
                compiled_version,
                "invalid installed SHA {invalid:?} must fall back to compile-time version"
            );
        }
    }
}
