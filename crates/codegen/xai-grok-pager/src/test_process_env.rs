//! Hermetic process environment for this crate's unit tests (#305).
//!
//! Runs before main, so it beats every lazily cached read. Tests then never
//! depend on the operator's colour variables, terminal, home directories or
//! global git signing. Tests that need something else set it with `EnvGuard`.

/// This process's id and its test env dir, for the exit handler.
#[cfg(unix)]
static TEST_ENV_ROOT: std::sync::OnceLock<(u32, std::path::PathBuf)> = std::sync::OnceLock::new();

/// Removes the test env dir at exit. Skipped in a forked child, whose id
/// differs, so it never removes its parent's dir.
#[cfg(unix)]
extern "C" fn remove_test_env_root() {
    if let Some((pid, root)) = TEST_ENV_ROOT.get()
        && *pid == std::process::id()
    {
        let _ = std::fs::remove_dir_all(root);
    }
}

#[ctor::ctor(unsafe)]
fn hermetic_test_process_environment() {
    let root = std::env::temp_dir().join(format!("grok-pager-test-env-{}", std::process::id()));
    let home = root.join("home");
    let grok_home = root.join("grok-home");
    for dir in [&home, &grok_home] {
        let _ = std::fs::create_dir_all(dir);
    }
    // Remove this dir when the process exits, also after a panicking test:
    // libtest ends a run with failures through process::exit, which runs
    // atexit handlers. One dir per test process, some over 1 GB, filled /tmp
    // (#319). A process killed by a signal still leaves its dir.
    #[cfg(unix)]
    let _ = TEST_ENV_ROOT.set((std::process::id(), root.clone()));
    // SAFETY: registers a plain extern "C" fn that takes no arguments.
    #[cfg(unix)]
    unsafe {
        libc::atexit(remove_test_env_root);
    }
    // SAFETY: pre-main, before any other thread exists.
    unsafe {
        xai_grok_test_support::isolate_grok_env(&grok_home);
        // Keep cargo and rustup on the operator's real toolchain before HOME
        // moves: insta runs `cargo metadata` to find the workspace, and under a
        // fresh HOME that call spent close to a minute per snapshot test.
        if let Some(real_home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
            if std::env::var_os("CARGO_HOME").is_none() {
                std::env::set_var("CARGO_HOME", real_home.join(".cargo"));
            }
            if std::env::var_os("RUSTUP_HOME").is_none() {
                std::env::set_var("RUSTUP_HOME", real_home.join(".rustup"));
            }
        }
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
        std::env::set_var("XDG_DATA_HOME", root.join("data"));
        std::env::set_var("XDG_STATE_HOME", root.join("state"));
        std::env::set_var("XDG_CACHE_HOME", root.join("cache"));
        for var in ["NO_COLOR", "FORCE_COLOR", "CLICOLOR_FORCE", "CLICOLOR"] {
            std::env::remove_var(var);
        }
        std::env::set_var("TERM", "xterm-256color");
        // No unit test reaches the operator's desktop clipboard: xclip or
        // wl-copy would replace it and outlive the test holding inherited
        // file locks (#317). A test that needs a display sets it itself.
        for var in ["DISPLAY", "WAYLAND_DISPLAY"] {
            std::env::remove_var(var);
        }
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
}

#[cfg(test)]
mod tests {
    /// Run only as the child process of the exit test below. It panics on request so that test
    /// also sees a run with a failing test.
    #[test]
    fn child_process_for_the_env_dir_exit_test() {
        if std::env::var_os("GROK_PAGER_ENV_EXIT_CHILD_PANIC").is_some() {
            panic!("child test panics on purpose");
        }
    }

    /// Each test process removes its own `grok-pager-test-env-<pid>` dir when it exits, also after a
    /// panicking test. Left behind, one per test process and some over 1 GB, they filled /tmp (issue #319).
    #[test]
    fn a_test_process_removes_its_env_dir_when_it_exits() {
        let exe = std::env::current_exe().expect("test binary");
        for panic in [false, true] {
            let mut command = std::process::Command::new(&exe);
            command
                .args([
                    "--exact",
                    "test_process_env::tests::child_process_for_the_env_dir_exit_test",
                    "--test-threads",
                    "1",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if panic {
                command.env("GROK_PAGER_ENV_EXIT_CHILD_PANIC", "1");
            } else {
                command.env_remove("GROK_PAGER_ENV_EXIT_CHILD_PANIC");
            }
            #[allow(clippy::disallowed_methods)] // waited on right below
            let mut child = command.spawn().expect("spawn the child test process");
            let dir = std::env::temp_dir().join(format!("grok-pager-test-env-{}", child.id()));
            let status = child.wait().expect("wait for the child test process");
            assert_eq!(
                status.success(),
                !panic,
                "child test process exit status (panic: {panic})"
            );
            assert!(
                !dir.exists(),
                "{} is still there after its test process exited (panic: {panic})",
                dir.display()
            );
        }
    }

    /// Clipboard writes in a test must never reach the operator's desktop:
    /// they replace the operator's clipboard, and the xclip or wl-copy helper
    /// outlives the test holding the suite's inherited file lock (#317).
    #[test]
    fn pager_unit_tests_never_reach_the_operators_clipboard() {
        for var in ["DISPLAY", "WAYLAND_DISPLAY"] {
            assert!(
                std::env::var_os(var).is_none(),
                "{var} must be unset in the pager test process, so clipboard writes cannot spawn xclip or wl-copy against the operator's session"
            );
        }
    }
}
