//! Idle plan approval actions are a little bigger and spaced out better.
//!
//! Operator: "plan search works very well, but the buttons are mushed too
//! close together. Make them a little bigger and spaced out better."
//!
//! The wide row is ` Approve    Comment    Revise    Exit `.
//! Each action is wider than the bare word. Four spaces sit between words.
//! There is no pipe. The four idle actions stay Approve, Comment, Revise,
//! Exit. Clarify is comment-flow only.
//!
//! Empty Enter never Approves. That contract stays in
//! `empty_enter_never_approves_even_when_approve_is_marked` and
//! `empty_enter_never_approves_exclusive_covering_present_github_122`.
//! This test does not change those asserts.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::views::file_search::line_viewer::{
    LineViewerKind, LineViewerState, plan_approval_spaced_action_row, render_line_viewer,
};

const OPERATOR_CONTRACT: &str = concat!(
    "plan search works very well, but the buttons are mushed too close together. ",
    "Make them a little bigger and spaced out better."
);

const IDLE_LABELS: [&str; 4] = ["Approve", "Comment", "Revise", "Exit"];
const COMMENT_FLOW_LABELS: [&str; 4] = ["Approve", "Clarify", "Revise", "Exit"];
/// Fullscreen wide idle row: pad cell, four spaces between words, no pipe.
const SPACED_IDLE_ROW: &str = " Approve    Comment    Revise    Exit ";
const SPACED_COMMENT_FLOW_ROW: &str = " Approve    Clarify    Revise    Exit ";
/// Soft side pane idle row: no pad cells, two spaces between words.
const SOFT_SIDE_PANE_IDLE_ROW: &str = "Approve  Comment  Revise  Exit";
/// Narrow dock idle row: one space between words.
const NARROW_IDLE_ROW: &str = "Approve Comment Revise Exit";
/// Pre-edit wide paint: lowercase words, two spaces around each pipe.
const OLD_PIPE_IDLE_ROW: &str = " approve  |  comment  |  revise  |  exit ";

fn rect_text(buf: &Buffer, area: Rect) -> String {
    let mut text = String::new();
    for x in area.x..area.x + area.width {
        text.push_str(buf[(x, area.y)].symbol());
    }
    text
}

fn span_text(buf: &Buffer, y: u16, x0: u16, x1: u16) -> String {
    let mut text = String::new();
    for x in x0..x1 {
        text.push_str(buf[(x, y)].symbol());
    }
    text
}

#[test]
fn plan_approval_actions_are_a_little_bigger_and_spaced_out_better() {
    assert!(
        OPERATOR_CONTRACT.contains("the buttons are mushed too close together"),
        "the test must quote the Operator"
    );
    assert!(
        OPERATOR_CONTRACT.contains("a little bigger and spaced out better"),
        "the test must quote the Operator"
    );

    let row = plan_approval_spaced_action_row(IDLE_LABELS);
    assert_eq!(row, SPACED_IDLE_ROW);
    assert_ne!(
        row, SOFT_SIDE_PANE_IDLE_ROW,
        "fullscreen idle keeps pad cells and four spaces, not the unpadded two-space pane"
    );
    assert_ne!(
        row, OLD_PIPE_IDLE_ROW,
        "idle CTAs must not keep the old pipe row: {row:?}"
    );
    assert!(
        !row.contains('|'),
        "idle CTAs are space-separated buttons, not pipes: {row:?}"
    );
    assert!(
        !row.contains("Approve|"),
        "reject Approve jammed against a pipe: {row:?}"
    );
    assert!(
        row.contains("    "),
        "four spaces sit between padded action words: {row:?}"
    );
    let words = IDLE_LABELS;
    let segments: Vec<&str> = row.split("    ").collect();
    assert_eq!(segments.len(), 4, "still exactly four actions");
    for (segment, word) in segments.iter().zip(words) {
        assert_eq!(
            segment.trim(),
            word,
            "no extra decision word in {segment:?}"
        );
    }
    assert!(
        segments[0].chars().count() > words[0].chars().count(),
        "leading pad makes the first action bigger than the bare word"
    );
    assert!(
        segments[3].chars().count() > words[3].chars().count(),
        "trailing pad makes the last action bigger than the bare word"
    );
    let clarify = plan_approval_spaced_action_row(COMMENT_FLOW_LABELS);
    assert_eq!(
        clarify, SPACED_COMMENT_FLOW_ROW,
        "comment flow keeps the same spacing and does not add actions"
    );
    assert!(
        !clarify.contains('|'),
        "comment-flow CTAs are space-separated buttons, not pipes: {clarify:?}"
    );

    let mut viewer = LineViewerState::open_markdown_content(
        "plan.md",
        "# Plan\n\nDo the thing\n".to_owned(),
        None,
    )
    .expect("open plan");
    viewer.kind = LineViewerKind::PlanPreview;
    viewer.fullscreen = true;
    viewer.plan_mut().feedback_active = true;
    viewer.plan_mut().show_action_buttons = false;

    let full = Rect::new(0, 0, 80, 24);
    let mut buf = Buffer::empty(full);
    let theme = crate::theme::Theme::current();
    render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

    let plan = viewer.plan_ref().expect("plan extras");
    let approve = plan.approve_button_area.expect("approve hit box");
    let comment = plan.comment_button_area.expect("comment hit box");
    let revise = plan.send_button_area.expect("revise hit box");
    let exit = plan.abandon_button_area.expect("exit hit box");
    assert!(
        plan.questions_button_area.is_none(),
        "idle row is not clarify"
    );
    assert!(
        plan.approve_notes_button_area.is_none(),
        "notes is not an action"
    );

    let painted = span_text(&buf, approve.y, approve.x, exit.x + exit.width);
    assert_eq!(
        painted, row,
        "paint must use the spaced row, not the mushed bare words"
    );
    assert_eq!(painted, SPACED_IDLE_ROW);
    assert!(
        !painted.contains('|'),
        "painted idle row must not keep pipes: {painted:?}"
    );

    let boxes = [approve, comment, revise, exit];
    for (area, word) in boxes.iter().zip(words) {
        let text = rect_text(&buf, *area);
        assert_eq!(text.trim(), word, "hit box still names {word}");
        assert!(
            (text.chars().count() as u16) > word.chars().count() as u16,
            "hit box {text:?} must be a little bigger than the bare word {word}"
        );
        assert!(
            !text.contains('|'),
            "hit rects stay on the word, with no pipe inside {word}"
        );
    }
    assert!(approve.x < comment.x && comment.x < revise.x && revise.x < exit.x);
    assert!(approve.x + approve.width <= comment.x);
    assert!(comment.x + comment.width <= revise.x);
    assert!(revise.x + revise.width <= exit.x);
    assert!(
        comment.x >= approve.x + approve.width + 2,
        "two-space BETWEEN sits between Approve and Comment"
    );
    assert_eq!(rect_text(&buf, approve).trim(), "Approve");
    assert_eq!(rect_text(&buf, comment).trim(), "Comment");
    assert_eq!(rect_text(&buf, revise).trim(), "Revise");
    assert_eq!(rect_text(&buf, exit).trim(), "Exit");

    let search = plan
        .search_button_area
        .expect("plan search magnifying glass stays a hit target");
    assert_ne!(
        search.y, approve.y,
        "plan search stays on the title bar, not the action row"
    );
    assert_eq!(
        search.width, 3,
        "search is the same 3 columns as the bracket controls"
    );
    assert_eq!(
        buf[(search.x, search.y)].symbol(),
        "[",
        "search opens with a square bracket"
    );
    assert_eq!(
        buf[(search.x + 1, search.y)].symbol(),
        crate::glyphs::search_icon(),
        "magnifying glass glyph is unchanged"
    );
    assert_eq!(
        buf[(search.x + 2, search.y)].symbol(),
        "]",
        "search closes with a square bracket"
    );
}

/// Search, next, and previous stay on the search row. Approve, Comment,
/// Revise, and Exit stay on the action row. Those rows are not one line.
#[test]
fn painted_search_row_and_painted_action_row_are_separate() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let mut viewer = LineViewerState::open_markdown_content(
        "plan.md",
        "# Plan\n\nDo the thing\n".to_owned(),
        None,
    )
    .expect("open plan");
    viewer.kind = LineViewerKind::PlanPreview;
    viewer.fullscreen = true;
    viewer.plan_mut().feedback_active = true;
    viewer.plan_mut().show_action_buttons = false;
    viewer.list_state.open_search(&viewer.lines);
    for ch in ['d', 'u', 'c', 'k'] {
        viewer.list_state.handle_key_event(
            &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &viewer.lines,
        );
    }

    let full = Rect::new(0, 0, 80, 24);
    let mut buf = Buffer::empty(full);
    let theme = crate::theme::Theme::current();
    render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

    let rows: Vec<(u16, String)> = (0..full.height)
        .map(|y| (y, span_text(&buf, y, 0, full.width)))
        .filter(|(_, row)| !row.trim().is_empty())
        .collect();
    let frame = rows
        .iter()
        .map(|(y, row)| format!("{y}: {row}"))
        .collect::<Vec<_>>()
        .join("\n");

    let search_row = rows.iter().find(|(_, row)| {
        let lower = row.to_ascii_lowercase();
        lower.contains("search") && lower.contains("duck")
    });
    let action_row = rows.iter().find(|(_, row)| {
        let lower = row.to_ascii_lowercase();
        lower.contains("approve")
            && lower.contains("comment")
            && lower.contains("revise")
            && lower.contains("exit")
    });
    let (search_y, search_text) =
        search_row.unwrap_or_else(|| panic!("search row must paint search: duck\n{frame}"));
    let (action_y, action_text) =
        action_row.unwrap_or_else(|| panic!("action row must paint the four actions\n{frame}"));
    assert_ne!(
        search_y, action_y,
        "search: duck must not share a line with Approve    Comment    Revise    Exit\nsearch: {search_text:?}\naction: {action_text:?}"
    );

    let search_lower = search_text.to_ascii_lowercase();
    assert!(
        search_lower.contains("next") && search_lower.contains("previous"),
        "next and previous stay on the search row, not a second control line: {search_text:?}"
    );
    let action_lower = action_text.to_ascii_lowercase();
    assert!(
        !action_lower.contains("search")
            && !action_lower.contains("next")
            && !action_lower.contains("previous"),
        "search, next, and previous must not sit in the action row: {action_text:?}"
    );
    assert!(
        action_text.contains(SPACED_IDLE_ROW.trim()),
        "opening search must not shrink or reflow the spaced action row: {action_text:?}"
    );
    assert!(
        !action_text.contains('|'),
        "opening search must not restore pipes on the action row: {action_text:?}"
    );
}

fn paint_fullscreen_idle_plan() -> (LineViewerState, Buffer) {
    let mut viewer = LineViewerState::open_markdown_content(
        "plan.md",
        "# Plan\n\nDo the thing\n".to_owned(),
        None,
    )
    .expect("open plan");
    viewer.kind = LineViewerKind::PlanPreview;
    viewer.fullscreen = true;
    viewer.plan_mut().feedback_active = true;
    viewer.plan_mut().show_action_buttons = false;
    viewer.plan_mut().comment_flow_active = false;
    let full = Rect::new(0, 0, 80, 24);
    let mut buf = Buffer::empty(full);
    let theme = crate::theme::Theme::current();
    render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);
    (viewer, buf)
}

/// Idle Plan panel CTAs are capitalized buttons with no pipe separators.
#[test]
fn plan_panel_idle_ctas_are_capitalized_buttons_without_pipes() {
    let row = plan_approval_spaced_action_row(IDLE_LABELS);
    assert_eq!(row, " Approve    Comment    Revise    Exit ");
    assert_eq!(row, SPACED_IDLE_ROW);
    assert_eq!(SOFT_SIDE_PANE_IDLE_ROW, "Approve  Comment  Revise  Exit");
    assert_eq!(NARROW_IDLE_ROW, "Approve Comment Revise Exit");
    assert!(
        !row.contains('|'),
        "idle CTAs must not paint pipes: {row:?}"
    );
    assert!(
        !SOFT_SIDE_PANE_IDLE_ROW.contains('|') && !NARROW_IDLE_ROW.contains('|'),
        "soft and narrow idle rows must not paint pipes"
    );
    for word in IDLE_LABELS {
        assert!(
            word.starts_with(|c: char| c.is_ascii_uppercase()),
            "idle CTA {word} must be capitalized"
        );
        assert!(row.contains(word), "idle row must contain {word}: {row:?}");
    }
    assert!(
        !row.contains("a Approve") && !row.contains("a approve"),
        "no letter prefixes on idle CTAs: {row:?}"
    );

    let (viewer, buf) = paint_fullscreen_idle_plan();
    let plan = viewer.plan_ref().expect("plan extras");
    let approve = plan.approve_button_area.expect("approve hit box");
    let exit = plan.abandon_button_area.expect("exit hit box");
    let painted = span_text(&buf, approve.y, approve.x, exit.x + exit.width);
    assert_eq!(
        painted, SPACED_IDLE_ROW,
        "fullscreen idle paint must be capitalized buttons without pipes"
    );
    assert!(
        !painted.contains('|'),
        "painted idle CTAs must not keep pipes: {painted:?}"
    );
    assert_eq!(rect_text(&buf, approve).trim(), "Approve");
}

/// Idle Plan panel CTAs are Approve, Comment, Revise, Exit. Clarify is
/// not an idle button. Comment-flow labels are Approve, Clarify, Revise,
/// Exit.
#[test]
fn plan_panel_idle_ctas_do_not_include_clarify() {
    let idle = plan_approval_spaced_action_row(IDLE_LABELS);
    assert_eq!(idle, SPACED_IDLE_ROW);
    assert!(idle.contains("Comment"), "idle row keeps Comment: {idle:?}");
    assert!(
        !idle.contains("Clarify") && !idle.contains("clarify"),
        "idle row must not include Clarify: {idle:?}"
    );

    let comment_flow = plan_approval_spaced_action_row(COMMENT_FLOW_LABELS);
    assert_eq!(comment_flow, SPACED_COMMENT_FLOW_ROW);
    assert!(
        comment_flow.contains("Clarify"),
        "comment-flow row uses Clarify: {comment_flow:?}"
    );
    assert!(
        !comment_flow.contains("Comment"),
        "comment-flow row replaces Comment with Clarify: {comment_flow:?}"
    );

    let (viewer, buf) = paint_fullscreen_idle_plan();
    let plan = viewer.plan_ref().expect("plan extras");
    assert!(
        plan.comment_button_area.is_some(),
        "idle Comment must stay a hit target"
    );
    assert!(
        plan.questions_button_area.is_none(),
        "idle row is not Clarify"
    );
    let approve = plan.approve_button_area.expect("approve hit box");
    let exit = plan.abandon_button_area.expect("exit hit box");
    let painted = span_text(&buf, approve.y, approve.x, exit.x + exit.width);
    assert!(
        painted.contains("Comment"),
        "idle paint keeps Comment: {painted:?}"
    );
    assert!(
        !painted.contains("Clarify") && !painted.contains("clarify"),
        "idle paint must not include Clarify: {painted:?}"
    );
}
