//! README Keyboard Shortcuts must name the product quit chords.
//! Pattern: pager tests that `include_str!` user-guide files
//! (`registered_features_are_documented.rs`).

const README: &str = include_str!("../README.md");

#[test]
fn pager_readme_names_ctrl_c_ctrl_shift_c_and_ctrl_q_for_quitting() {
    let quit_rows: Vec<&str> = README
        .lines()
        .filter(|line| line.starts_with('|') && line.to_ascii_lowercase().contains("quit"))
        .collect();
    let quit_text = quit_rows.join("\n");

    for key in ["Ctrl+C", "Ctrl+Shift+C", "Ctrl+Q"] {
        assert!(
            quit_text.contains(key),
            "README missing a key: {key} must appear in the quit row"
        );
    }
}
