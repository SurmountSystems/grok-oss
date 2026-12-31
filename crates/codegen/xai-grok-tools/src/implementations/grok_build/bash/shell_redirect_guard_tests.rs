//! Named contracts for the bash pre-exec redirect lint (GitHub issue 367).
//!
//! Loaded from [`super`] via `#[cfg(test)] #[path = "shell_redirect_guard_tests.rs"]`.

use super::{check_shell_redirects, try_parse_shell_redirect_refuse};

fn must_refuse(command: &str) {
    let Err(err) = check_shell_redirects(command) else {
        panic!("suspicious redirect must be refused: `{command}`");
    };
    assert!(
        err.contains("Refused"),
        "refuse for `{command}` must say Refused: {err}"
    );
    assert!(
        err.contains('>') || err.to_lowercase().contains("redirect"),
        "refuse for `{command}` must name the redirect: {err}"
    );
    let msg = try_parse_shell_redirect_refuse(command)
        .unwrap_or_else(|| panic!("try_parse_shell_redirect_refuse must refuse `{command}`"));
    assert_eq!(msg, err);
}

fn must_allow(command: &str) {
    if let Err(msg) = check_shell_redirects(command) {
        panic!("must allow `{command}`, got {msg}");
    }
    assert!(
        try_parse_shell_redirect_refuse(command).is_none(),
        "try_parse_shell_redirect_refuse must allow `{command}`"
    );
}

#[test]
fn shell_redirect_to_then_is_blocked_before_execution() {
    must_refuse("echo hello > then");
    must_refuse("echo hello >then");
    must_refuse("echo hello >> then");
    must_refuse("echo hello>>then");
    must_refuse("printf '%s\\n' hello > then");
    must_refuse("echo --- horizon /-- after = else --- > then");
    for kw in ["then", "else", "fi", "do", "done", "esac", "in"] {
        must_refuse(&format!("echo hello > {kw}"));
        must_refuse(&format!("ls > {kw}"));
    }
}

#[test]
fn shell_quoted_and_descriptor_redirects_remain_allowed() {
    must_allow("echo hello > /dev/null");
    must_allow("cmd 2>&1");
    must_allow("cmd >/dev/null 2>&1");
    must_allow("cmd 2>/dev/null");
    must_allow(r#"echo "hello > then""#);
    must_allow("echo 'hello > then'");
    must_allow(r"echo hello \> then");
    must_allow("echo 'if true; then echo hi; fi'");
    must_allow("if true; then echo hi; fi");
    must_allow("for x in a b; do echo \"$x\"; done");
    must_allow("cat <<EOF\n> then\nEOF\n");
    must_allow("cat <<'EOF'\necho hello > then\nEOF\n");
    must_allow("echo hello");
    must_allow("echo hello > /tmp/out");
}
