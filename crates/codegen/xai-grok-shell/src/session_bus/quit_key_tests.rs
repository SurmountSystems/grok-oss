//! Session Bus quit keys and replies (issues #312 and #314).

use super::act::{ActEffect, is_known_key_name, is_quit_key_name};

/// #312: the pager quit keys are Ctrl+C, Ctrl+Shift+C and Ctrl+Q. `bus key` must
/// know all three, in the spellings a client types.
#[test]
fn bus_key_names_include_the_pager_quit_keys() {
    for name in [
        "ctrl+c",
        "ctrl+shift+c",
        "ctrl+q",
        "Ctrl+C",
        "CTRL+SHIFT+C",
        "Ctrl+Q",
        "ctrl-q",
        "C-c",
        "C-S-c",
        "C-q",
    ] {
        assert!(is_known_key_name(name), "bus key must accept {name}");
        assert!(is_quit_key_name(name), "{name} must be a quit key");
    }
    for name in ["enter", "esc", "tab", "backspace", "q", "c", "ctrl+x"] {
        assert!(!is_quit_key_name(name), "{name} must not quit the session");
    }
    assert!(
        !is_known_key_name("ctrl+x"),
        "unknown chords stay unknown_key"
    );
}

/// #312 and #314: the act reply can name the new effects.
#[test]
fn act_reply_names_session_exiting_and_plan_review_open() {
    assert_eq!(ActEffect::SessionExiting.as_str(), "session_exiting");
    assert_eq!(
        ActEffect::from_label("session_exiting"),
        ActEffect::SessionExiting
    );
    assert_eq!(ActEffect::PlanReviewOpen.as_str(), "plan_review_open");
    assert_eq!(
        ActEffect::from_label("plan_review_open"),
        ActEffect::PlanReviewOpen
    );
    assert_eq!(
        ActEffect::from_label("not_a_real_effect"),
        ActEffect::NotAppliedTimeout,
        "unknown labels still map to not_applied_timeout"
    );
}

/// Multi-tab `bus quit` replies `tab_closed`. Unknown labels stay timeout.
#[test]
fn act_reply_names_tab_closed() {
    assert_eq!(ActEffect::from_label("tab_closed"), ActEffect::TabClosed);
    assert_eq!(ActEffect::TabClosed.as_str(), "tab_closed");
    assert_eq!(
        ActEffect::from_label("not_a_real_effect"),
        ActEffect::NotAppliedTimeout,
        "unknown labels still map to not_applied_timeout"
    );
}
