#[cfg(test)]
mod env_isolation_tests;
#[cfg(test)]
mod keyring_isolation_tests;
pub(crate) mod lsp_runtime;

pub(crate) const TEST_MODEL: &str = "test-model";

/// Permission bits (`mode & 0o777`) of `path`, for owner-only assertions.
#[cfg(unix)]
pub(crate) fn unix_mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Set `path`'s permission bits, e.g. to simulate umask-default dirs.
#[cfg(unix)]
pub(crate) fn set_unix_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Keep this crate's unit-test binary from writing synthetic events into the real unified log.
/// Runs pre-main so the redirect beats the lazily-opened writer.
/// Integration binaries under `tests/` isolate via `TestSandbox` homes instead.
#[ctor::ctor(unsafe)]
fn redirect_unified_log_for_tests() {
    // A private home unless a parent test process already chose one for this
    // child process, so a test never reads or writes the operator's ~/.grok.
    if std::env::var_os("GROK_HOME").is_none() {
        let home = std::env::temp_dir().join(format!("grok-home-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&home);
        unsafe {
            std::env::set_var("GROK_HOME", &home);
        }
    }
    // Pin the process-wide grok_home() OnceLock to this home now. Otherwise the
    // first test to call it pins it to whatever GROK_HOME that test had set,
    // often a TempDir that is deleted when that test ends, and later tests
    // then write session files under a directory another test removes.
    let _ = xai_dirs::grok_home();
    unsafe {
        // Test repos use no global or system git config: the operator's
        // signing settings and global hooks (core.hooksPath) must not decide
        // whether a test passes (#305). Same isolation `git_head_sha` already
        // uses. Tests that commit get an identity from here.
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_AUTHOR_NAME", "Test");
        std::env::set_var("GIT_AUTHOR_EMAIL", "test@example.com");
        std::env::set_var("GIT_COMMITTER_NAME", "Test");
        std::env::set_var("GIT_COMMITTER_EMAIL", "test@example.com");
        // SuperGrok session secrets go to each test's own GROK_HOME, never the
        // OS keyring. The keyring keys them by account name only, so tests and
        // concurrent test processes shared one secret, and fixture tokens
        // reached the operator's keyring (#315).
        std::env::set_var("GROK_CREDENTIALS_FORCE_FILE", "1");
    }
    xai_grok_telemetry::unified_log::redirect_to_temp_for_tests();
}

/// Prepend the hermetic git binary (via `GIT_BIN_PATH`) to `PATH`.
/// `Command::new("git")` in test helpers then resolves to the Bazel-provided static binary instead of system-installed git.
/// Safe to call multiple times; only the first call mutates `PATH`.
pub(crate) fn ensure_hermetic_git_on_path() {
    use std::path::PathBuf;
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if let Ok(git_bin) = std::env::var("GIT_BIN_PATH") {
            let p = PathBuf::from(&git_bin);
            let p = if p.is_relative() {
                std::env::current_dir().unwrap().join(&p)
            } else {
                p
            };
            if let Some(dir) = p.parent() {
                let cur = std::env::var("PATH").unwrap_or_default();
                unsafe {
                    std::env::set_var("PATH", format!("{}:{}", dir.display(), cur));
                    // git-minimal spawns subcommands (`git stash` invokes `git update-index`) through its exec path That path is baked to a build-machine prefix Helpers live next to the binary, so point the exec path there
                    // Skip the host-fallback wrapper: host git must keep its own exec path
                    if p.file_name().is_some_and(|name| name == "git") {
                        std::env::set_var("GIT_EXEC_PATH", dir);
                    }
                }
            }
        }
    });
}
