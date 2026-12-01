//! Planning must insert through the L1 composer (`AgentView.prompt: PromptWidget`).
//!
//! Revise submit is `send_plan_feedback` in `plan.rs`. That function is
//! `pub(crate)` and calls `send_cancelled`, not the approved-plan sentence.
//! This file does not invent a failing assert for that path.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use xai_grok_pager::theme::Theme;
use xai_grok_pager::views::file_search::line_viewer::{
    LineViewerKind, LineViewerState, SelectedPlanCta, render_line_viewer,
};
use xai_grok_pager::views::plan_approval_view::PlanApprovalViewState;
use xai_grok_pager::views::prompt_widget::PromptWidget;

#[test]
fn planning_prompt_uses_the_same_input_as_the_l1_composer() {
    // L1 Operator box: `AgentView.prompt: PromptWidget`.
    // Planning keeps `feedback_draft: PromptWidget` and
    // `stashed_feedback_prompt: PromptWidget`.
    let state = PlanApprovalViewState::for_idle_decision(Some("# plan\n".to_string()));
    let composer = std::any::type_name::<PromptWidget>();
    let planning_draft = std::any::type_name_of_val(&state.feedback_draft);
    let planning_stash = std::any::type_name_of_val(&state.stashed_feedback_prompt);

    assert_eq!(
        planning_draft, composer,
        "planning feedback_draft must be the L1 composer PromptWidget, not a separate buffer. A typed sentence must land once, in order, and the letter a must stay the letter a"
    );
    assert_eq!(
        planning_stash, composer,
        "planning stashed_feedback_prompt must be the L1 composer PromptWidget, not a second buffer"
    );

    // Type-name alone can pass while a second boxed field is still painted.
    // After Revise, `show_revision_prompt` is the latch AgentView sets.
    // That latch must not paint an in-panel box. Click, type, and paste
    // use AgentView.prompt.
    let mut viewer = LineViewerState::open_markdown_content(
        "plan.md",
        "# Plan\n\nFile-backed approval\n".to_owned(),
        None,
    )
    .expect("open plan");
    viewer.kind = LineViewerKind::PlanPreview;
    viewer.fullscreen = false;
    viewer.plan_mut().feedback_active = true;
    viewer.plan_mut().show_action_buttons = true;
    viewer.plan_mut().comment_flow_active = false;
    viewer.plan_mut().show_revision_prompt = true;
    viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Revise);

    let full = Rect::new(0, 0, 100, 30);
    let mut buf = Buffer::empty(full);
    let theme = Theme::current();
    render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

    assert!(
        viewer
            .plan_ref()
            .is_some_and(|plan| plan.revision_prompt_area.is_none()),
        "a second in-panel boxed field is the bug; after Revise, revision_prompt_area must be None so click, type, and paste use AgentView.prompt"
    );

    let screen = (0..full.height)
        .map(|y| {
            (0..full.width)
                .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !screen.contains("Type a revision"),
        "after Revise the plan pane must not paint Type a revision...; that second box is the bug:\n{screen}"
    );
    let footer = screen.to_ascii_lowercase();
    for needle in ["approve", "comment", "revise", "exit"] {
        assert!(
            footer.contains(needle),
            "idle Approve | Comment | Revise | Exit stay; missing {needle}:\n{screen}"
        );
    }
}
