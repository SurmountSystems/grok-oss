//! Compile-time binary identity for pager-bin.
//!
//! `xai-grok-pager` and `xai-grok-shell` do not stamp `BINARY_BUILT_AT`.
//! pager-bin `build.rs` does. Pass these values into
//! [`xai_grok_shell::session_bus::listen::set_process_binary_identity`].

/// `VERSION_WITH_COMMIT` from pager-bin `build.rs`.
#[must_use]
pub fn binary_version() -> &'static str {
    env!("VERSION_WITH_COMMIT")
}

/// RFC3339 `BINARY_BUILT_AT` from pager-bin `build.rs`.
#[must_use]
pub fn binary_built_at() -> &'static str {
    env!("BINARY_BUILT_AT")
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
}
