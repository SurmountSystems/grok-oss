//! The session header row: `branch worktree path` on the left, `◆ N │ 421K / 1.0M │ ‹ i/n › │ [L1]` on the right.
//! Inside the dashboard overlay the agent's title leads the row (`title │ branch …`); there is no separate title band.
use super::{
    AgentPane, AgentView, AppRenderParams, BannerSlotParams, OverlayHeader, test_fixtures,
};
use crate::actions::ActionRegistry;
use crate::app::actions::Action;
use crate::app::app_view::InputOutcome;
use crate::scrollback::render::ScratchBuffer;
use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use xai_grok_shell::tools::{TodoItem, TodoStatus};
const PATH: &str = "/grok-header-marker";
/// Unique session folder for header path-click tests. Isolated from `/grok-header-marker`
/// so a leftover file-manager test slot cannot satisfy `last_opened_path_for_test`.
const PATH_CLICK_CWD: &str = "/hdr-cwd-click";
const TASKS_CHIP: &str = "tasks 1/1";
/// `/dashboard` is pinned visible so the plain-session `[L1]` chip gate does not read `GROK_AGENT_DASHBOARD` or the
/// developer's config. `draw` re-measures the terminal from its area, so the width lives only in `last_terminal_size`.
fn agent_at(width: u16) -> AgentView {
    let mut agent = test_fixtures::make_agent();
    agent.last_terminal_size = (width, 30);
    agent.session.cwd = std::path::PathBuf::from(PATH);
    agent.set_dashboard_visible(true);
    agent
}
fn draw(
    agent: &mut AgentView,
    registry: &ActionRegistry,
    in_overlay: bool,
    header: OverlayHeader<'_>,
) -> Buffer {
    let (width, height) = agent.last_terminal_size;
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    let mut scratch = ScratchBuffer::new();
    agent.draw(
        area,
        &mut buf,
        registry,
        &mut scratch,
        None,
        false,
        BannerSlotParams::none(),
        in_overlay,
        false,
        &mut Vec::new(),
        AppRenderParams {
            overlay_header: header,
            ..AppRenderParams::default()
        },
    );
    buf
}
fn fg(buf: &Buffer, x: u16, y: u16) -> ratatui::style::Color {
    buf.cell((x, y))
        .unwrap_or_else(|| panic!("missing cell ({x},{y})"))
        .fg
}
fn text_at(buf: &Buffer, rect: Rect) -> String {
    (rect.x..rect.x + rect.width)
        .filter_map(|x| buf.cell((x, rect.y)).map(|c| c.symbol().to_string()))
        .collect()
}
fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
        .collect()
}
/// The header row's text, from the `[L1]` rect's row.
fn header_row(agent: &AgentView, buf: &Buffer) -> String {
    let y = agent
        .hit_dashboard
        .rect
        .map(|r| r.y)
        .expect("[L1] is painted in the overlay and whenever the dashboard feature is on");
    row_text(buf, y)
}
fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    })
}
fn click(column: u16, row: u16) -> Event {
    mouse(MouseEventKind::Down(MouseButton::Left), column, row)
}
fn switcher_text(cur: usize, total: usize) -> String {
    format!(
        "{} {cur}/{total} {}",
        crate::glyphs::chevron_left(),
        crate::glyphs::chevron()
    )
}
#[test]
fn worktree_session_header_keeps_badge_and_omits_main_repo_suffix() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    agent.is_worktree = true;
    agent.main_repo = Some("~/xai".into());
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    assert!(row.contains("worktree"), "row = {row:?}");
    assert!(row.contains(PATH), "row = {row:?}");
    assert!(
        !row.contains("(worktree of"),
        "no leftover main-repo suffix, row = {row:?}"
    );
}
/// Issue 186: a wide status row keeps the path when columns remain, and shortens only when the measured budget does not fit.
#[test]
fn session_header_always_shortens_deep_cwd() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    agent.session.cwd = std::path::PathBuf::from("/deep/alpha/bravo/charlie/delta");
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    assert!(
        row.contains("/deep/alpha/bravo/charlie/delta"),
        "a wide status row keeps the full path when columns remain, row = {row:?}"
    );
    assert!(
        !row.contains("/d/a/b/charlie/delta"),
        "a wide row does not shorten while columns remain, row = {row:?}"
    );
}
/// Frame 5: a plain session shows `path … [L1]` on one row with no title and no switcher, the path in `text_secondary`.
/// `[L1]` opens the dashboard on click.
#[test]
fn plain_session_header_has_path_and_dashboard_button_only() {
    let _theme = crate::theme::cache::pin_theme();
    let theme = crate::theme::Theme::current();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    let y = agent.hit_dashboard.rect.unwrap().y;
    assert!(row.contains(PATH), "row = {row:?}");
    assert!(row.contains("[L1]"), "row = {row:?}");
    assert!(
        !row.contains(crate::glyphs::chevron_left()) && !row.contains(crate::glyphs::chevron()),
        "no switcher in a plain session, row = {row:?}"
    );
    assert!(agent.hit_overlay_prev.rect.is_none() && agent.hit_overlay_next.rect.is_none());
    let path_x = row.find(PATH).unwrap() as u16;
    assert_eq!(fg(&buf, path_x, y), theme.text_secondary);
    let dash = agent.hit_dashboard.rect.unwrap();
    assert!(matches!(
        agent.handle_input(&click(dash.x, dash.y), &registry),
        InputOutcome::Action(Action::OpenDashboard)
    ));
}
/// Outside the overlay `[L1]` follows the `/dashboard` feature gate: a disabled dashboard paints no dead button. Inside
/// the overlay the button is the way back, so it stays regardless.
#[test]
fn dashboard_button_follows_the_feature_gate_outside_the_overlay() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    agent.set_dashboard_visible(false);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    assert!(agent.hit_dashboard.rect.is_none());
    let screen: String = (0..buf.area.height).map(|y| row_text(&buf, y)).collect();
    assert!(
        screen.contains(PATH) && !screen.contains("[L1]") && !screen.contains("[L0]"),
        "the header row is painted, without the button"
    );
    draw(&mut agent, &registry, true, OverlayHeader::default());
    assert!(
        agent.hit_dashboard.rect.is_some(),
        "the overlay always offers the way back"
    );
}
/// Frame 7: inside the dashboard overlay the title leads (`title │ …`), the path steps back to the dim tier, and the switcher
/// `‹ i/n ›` sits before `[L1]`. Its chevrons are the prev/next click targets and `[L1]` returns to the dashboard.
#[test]
fn overlay_header_leads_with_title_and_paints_switcher() {
    let _theme = crate::theme::cache::pin_theme();
    let theme = crate::theme::Theme::current();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let header = OverlayHeader {
        title: Some("Refactor the theme loader"),
        position: Some((2, 5)),
    };
    let buf = draw(&mut agent, &registry, true, header);
    let row = header_row(&agent, &buf);
    let y = agent.hit_dashboard.rect.unwrap().y;
    let sep = crate::views::agent_status::separator(&theme);
    assert!(
        row.contains(&format!("Refactor the theme loader{}{PATH}", sep.content)),
        "title, separator, then the location, row = {row:?}"
    );
    let title_x = row.find("Refactor").unwrap() as u16;
    assert_eq!(fg(&buf, title_x, y), theme.text_secondary, "title tier");
    let path_x = row.find(PATH).unwrap() as u16;
    assert_eq!(
        fg(&buf, path_x, y),
        theme.gray_dim,
        "path steps back behind a title"
    );
    let switcher = switcher_text(2, 5);
    assert!(row.contains(&switcher), "row = {row:?}");
    let prev = agent.hit_overlay_prev.rect.expect("‹ rect");
    let next = agent.hit_overlay_next.rect.expect("› rect");
    assert_eq!(prev.width, 1);
    assert_eq!(next.width, 1);
    assert_eq!(
        next.x - prev.x,
        switcher.chars().count() as u16 - 1,
        "chevrons bracket the position"
    );
    assert!(matches!(
        agent.handle_input(&click(prev.x, prev.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayPrev)
    ));
    assert!(matches!(
        agent.handle_input(&click(next.x, next.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayNext)
    ));
    let dash = agent.hit_dashboard.rect.unwrap();
    assert!(matches!(
        agent.handle_input(&click(dash.x, dash.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayExit)
    ));
}
/// An unnamed session in the overlay omits the title segment and its separator; a single agent omits the switcher.
#[test]
fn overlay_header_omits_title_when_unnamed_and_switcher_when_alone() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let header = OverlayHeader {
        title: None,
        position: Some((1, 1)),
    };
    let buf = draw(&mut agent, &registry, true, header);
    let row = header_row(&agent, &buf);
    assert!(
        row.trim_start().starts_with(PATH),
        "location leads when there is no title, row = {row:?}"
    );
    assert!(
        !row.contains(crate::views::context_bar::SEPARATOR)
            || row.find(PATH) < row.find(crate::views::context_bar::SEPARATOR),
        "no title separator before the location, row = {row:?}"
    );
    assert!(
        !row.contains("1/1"),
        "no switcher for a lone agent, row = {row:?}"
    );
    assert!(agent.hit_overlay_prev.rect.is_none() && agent.hit_overlay_next.rect.is_none());
    assert!(agent.hit_dashboard.rect.is_some());
}
/// On a narrow terminal the title yields first (it is capped at half the left budget), so the location survives; the right-hand
/// group — switcher and `[L1]` — stays present and clickable.
#[test]
fn narrow_overlay_header_caps_title_and_keeps_location_and_buttons() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(60);
    let header = OverlayHeader {
        title: Some("A generated title long enough to need trimming here"),
        position: Some((2, 5)),
    };
    let buf = draw(&mut agent, &registry, true, header);
    let row = header_row(&agent, &buf);
    assert!(
        row.contains(&switcher_text(2, 5)),
        "switcher survives, row = {row:?}"
    );
    assert!(agent.hit_dashboard.rect.is_some() && agent.hit_overlay_next.rect.is_some());
    assert!(
        row.contains("A generated") && !row.contains("trimming here"),
        "the title is cut, row = {row:?}"
    );
    assert!(
        row.contains("/grok-header") && !row.contains(PATH),
        "the location is cut from the right but outlives the title, row = {row:?}"
    );
    assert!(
        agent.hit_cwd.rect.is_some(),
        "the path keeps its click target while any of it is visible"
    );
}
/// The title is capped against what the location needs, not just half the budget: with a long branch in front of the path,
/// the branch, the `worktree` badge, and the first columns of the path still paint and the path keeps its click target.
#[test]
fn long_title_and_long_branch_leave_the_path_visible() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(100);
    agent.current_branch = Some("feature/very-long-branch-name".into());
    agent.is_worktree = true;
    let header = OverlayHeader {
        title: Some("A generated title long enough to need trimming here"),
        position: Some((2, 5)),
    };
    let buf = draw(&mut agent, &registry, true, header);
    let row = header_row(&agent, &buf);
    assert!(
        row.contains("A generated") && !row.contains("trimming here"),
        "the title is cut, row = {row:?}"
    );
    assert!(
        row.contains("feature/very-long-branch-name worktree /grok-h"),
        "branch, badge, and the start of the path survive the title, row = {row:?}"
    );
    let cwd = agent.hit_cwd.rect.expect("the path keeps its click target");
    let path_byte = row.find("/grok-h").expect("path on the row");
    let path_col = row.get(..path_byte).map_or(0, |s| s.chars().count()) as u16;
    assert_eq!(
        cwd.x, path_col,
        "the hit rect starts where the path is painted"
    );
}
/// Hover brightens exactly the affordance under the pointer: `›` to `text_primary` while `‹` stays faint, and `[L1]` from
/// `gray` to `text_primary`.
#[test]
fn hover_brightens_only_the_pointed_affordance() {
    let _theme = crate::theme::cache::pin_theme();
    let theme = crate::theme::Theme::current();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let header = OverlayHeader {
        title: None,
        position: Some((2, 5)),
    };
    let buf = draw(&mut agent, &registry, true, header);
    let prev = agent.hit_overlay_prev.rect.unwrap();
    let next = agent.hit_overlay_next.rect.unwrap();
    let dash = agent.hit_dashboard.rect.unwrap();
    let faint_fg = theme.faint().fg.expect("pinned theme blends");
    assert_eq!(fg(&buf, next.x, next.y), faint_fg, "resting ›");
    assert_eq!(fg(&buf, dash.x, dash.y), theme.gray, "resting [L1]");
    assert!(matches!(
        agent.handle_input(&mouse(MouseEventKind::Moved, next.x, next.y), &registry),
        InputOutcome::Changed
    ));
    let buf = draw(&mut agent, &registry, true, header);
    assert_eq!(fg(&buf, next.x, next.y), theme.text_primary, "hovered ›");
    assert_eq!(fg(&buf, prev.x, prev.y), faint_fg, "‹ untouched");
    agent.handle_input(&mouse(MouseEventKind::Moved, dash.x, dash.y), &registry);
    let buf = draw(&mut agent, &registry, true, header);
    assert_eq!(fg(&buf, dash.x, dash.y), theme.text_primary, "hovered [L1]");
    assert_eq!(fg(&buf, next.x, next.y), faint_fg, "› released");
}
/// The link preview is sized to what the other chips leave, so a long URL under navigation shortens instead of pushing
/// `‹ i/n ›` and `[L1]` off the row, and it leaves the location its floor. Too narrow for a readable URL, the
/// preview is skipped rather than painted as a bare `…`.
#[test]
fn long_link_preview_yields_to_the_switcher_and_dashboard_button() {
    use crate::render::osc8::{LinkOverlay, LinkPresentation, LinkTarget, OverlayLink};
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let url = format!("https://example.com/{}", "segment/".repeat(30));
    let highlight = |agent: &mut AgentView| {
        let mut overlay = LinkOverlay::new();
        overlay.push(OverlayLink {
            screen_row: 0,
            col_start: 0,
            col_end: 10,
            target: LinkTarget::Url(std::sync::Arc::from(url.as_str())),
            presentation: LinkPresentation::Opaque,
            id: Some(0),
        });
        agent.visible_link_map.rebuild(1, &overlay, vec![]);
        agent.highlighted_link_idx = Some(0);
        assert!(agent.highlighted_link_url().is_some());
    };
    let header = OverlayHeader {
        title: None,
        position: Some((2, 5)),
    };
    let mut agent = agent_at(100);
    highlight(&mut agent);
    let buf = draw(&mut agent, &registry, true, header);
    let dash = agent.hit_dashboard.rect.expect("[L1] stays on the row");
    let next = agent.hit_overlay_next.rect.expect("› stays on the row");
    assert!(dash.x + dash.width <= 100 && next.x < dash.x);
    let row = header_row(&agent, &buf);
    assert!(
        row.contains("https://example.com/segment/") && row.contains("…"),
        "the URL is what shortens, row = {row:?}"
    );
    assert!(
        row.contains(PATH),
        "the location keeps its floor next to the preview, row = {row:?}"
    );
    assert_eq!(text_at(&buf, dash), "[L1]");
    let mut agent = agent_at(60);
    highlight(&mut agent);
    let buf = draw(&mut agent, &registry, true, header);
    let row = header_row(&agent, &buf);
    assert!(
        !row.contains("https://") && row.contains(PATH),
        "no preview, location intact, row = {row:?}"
    );
    assert!(agent.hit_overlay_next.rect.is_some() && agent.hit_dashboard.rect.is_some());
}
/// Navigation targets disarm while a dropdown is open (an upward completion list can cover this row) and come back
/// once it closes.
#[test]
fn open_dropdown_disarms_the_navigation_targets_until_it_closes() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let header = OverlayHeader {
        title: None,
        position: Some((2, 5)),
    };
    draw(&mut agent, &registry, true, header);
    let dash = agent.hit_dashboard.rect.expect("armed with no dropdown");
    let next = agent.hit_overlay_next.rect.expect("armed with no dropdown");
    let _ = agent.prompt.handle_paste("/");
    agent.prompt.refresh_slash(&agent.session.models);
    assert!(
        agent.prompt.any_dropdown_open(),
        "setup: slash dropdown open"
    );
    draw(&mut agent, &registry, true, header);
    assert!(agent.hit_dashboard.rect.is_none() && agent.hit_overlay_prev.rect.is_none());
    assert!(agent.hit_overlay_next.rect.is_none());
    assert!(
        !matches!(
            agent.handle_input(&click(dash.x, dash.y), &registry),
            InputOutcome::Action(Action::DashboardOverlayExit)
        ),
        "a click where [L1] was must not navigate"
    );
    assert!(!matches!(
        agent.handle_input(&click(next.x, next.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayNext)
    ));
    agent.prompt.set_text("");
    agent.prompt.refresh_slash(&agent.session.models);
    assert!(!agent.prompt.any_dropdown_open(), "setup: dropdown closed");
    draw(&mut agent, &registry, true, header);
    assert_eq!(agent.hit_dashboard.rect, Some(dash));
    assert!(matches!(
        agent.handle_input(&click(next.x, next.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayNext)
    ));
}
/// A subagent's fullscreen takeover returns before the header is painted, so the header's hit rects from the previous
/// frame must drop with the rest of the parent chrome.
#[test]
fn subagent_takeover_drops_the_header_hits() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let header = OverlayHeader {
        title: None,
        position: Some((2, 5)),
    };
    draw(&mut agent, &registry, true, header);
    assert!(agent.hit_dashboard.rect.is_some() && agent.hit_overlay_next.rect.is_some());
    agent.active_subagent = Some("child-sid".into());
    draw(&mut agent, &registry, true, header);
    assert!(agent.hit_dashboard.rect.is_none());
    assert!(agent.hit_overlay_prev.rect.is_none());
    assert!(agent.hit_overlay_next.rect.is_none());
}
/// A subagent opened from a session in the dashboard overlay inherits the overlay chrome: the takeover row keeps the
/// parent's title and `‹ i/n ›`, its `›` cycles, and its `[L1]` goes back to the dashboard (`DashboardOverlayExit`)
/// rather than re-opening it from scratch.
#[test]
fn nested_subagent_keeps_the_parent_header_and_routes_like_it() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut parent = agent_at(120);
    let child_sid = "child-sid".to_string();
    parent.insert_test_child(child_sid.clone(), Box::new(agent_at(120)));
    parent.active_subagent = Some(child_sid.clone());
    let header = OverlayHeader {
        title: Some("Parent title"),
        position: Some((2, 5)),
    };
    let buf = draw(&mut parent, &registry, true, header);
    let child = parent
        .subagent_views
        .get(&child_sid)
        .expect("child view installed");
    let dash = child.hit_dashboard.rect.expect("the child paints [L1]");
    let next = child
        .hit_overlay_next
        .rect
        .expect("the child keeps the parent's switcher");
    assert!(child.overlay_can_cycle, "and the footer's prev/next hint");
    let row = row_text(&buf, dash.y);
    assert!(
        row.contains("Parent title") && row.contains(&switcher_text(2, 5)),
        "the takeover row still describes the parent, row = {row:?}"
    );
    assert!(matches!(
        parent.handle_input(&click(next.x, next.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayNext)
    ));
    assert!(matches!(
        parent.handle_input(&click(dash.x, dash.y), &registry),
        InputOutcome::Action(Action::DashboardOverlayExit)
    ));
}
/// The top-level L1 session header paints `[L1]` and does not paint `[L0]`.
#[test]
fn top_level_session_header_shows_l1() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    assert!(
        row.contains("[L1]"),
        "owed: the top-level L1 header paints `[L1]`. row = {row:?}"
    );
    assert!(
        !row.contains("[L0]"),
        "owed: the top-level L1 header does not paint `[L0]`. row = {row:?}"
    );
}
/// The existing dashboard control paints `[L1]`, not `[Dashboard]`.
/// The same click still opens the dashboard.
#[test]
fn l1_header_control_is_labeled_l1() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = agent_at(120);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let dash = agent
        .hit_dashboard
        .rect
        .expect("the dashboard control must stay a click target");
    let label = text_at(&buf, dash);
    let row = header_row(&agent, &buf);
    assert_eq!(
        label, "[L1]",
        "owed: the existing dashboard control paints `[L1]`, not `[Dashboard]`. \
         painted {label:?} on row {row:?}"
    );
    assert!(
        !row.contains("[Dashboard]"),
        "owed: the header control is `[L1]`, not `[Dashboard]`. row = {row:?}"
    );
    assert!(
        matches!(
            agent.handle_input(&click(dash.x, dash.y), &registry),
            InputOutcome::Action(Action::OpenDashboard)
        ),
        "owed: the same click still opens the dashboard"
    );
}

fn char_index(row: &str, needle: &str) -> Option<usize> {
    row.find(needle).map(|byte| row[..byte].chars().count())
}

/// `~/Projects/surmount/grok-build` and `120K / 500K` on this header row.
fn assert_projects_and_context(row: &str, owed: &str) {
    let full = "~/Projects/surmount/grok-build";
    let shortened = "~/P/surmount/grok-build";
    let context = "120K / 500K";
    assert!(
        row.contains(full),
        "owed: {owed} The row must paint `{full}`, not `{shortened}`.\n{row}"
    );
    assert!(
        !row.contains(shortened),
        "owed: {owed} The row must not paint `{shortened}` while empty columns remain before the context figure.\n{row}"
    );
    let path_at = char_index(row, full).expect("full path");
    let context_at = char_index(row, context).unwrap_or_else(|| {
        panic!("owed: {owed} The context figure `{context}` stays on the row.\n{row}")
    });
    let path_end = path_at + full.chars().count();
    assert!(
        path_end <= context_at,
        "owed: {owed} `{full}` ends at or before the context figure. path_end={path_end} context_at={context_at}\n{row}"
    );
}

/// The photographed grok-build header. Branch `HB-1`, context `120K / 500K`.
/// Width 79 leaves a visual gap that can hold `~/Projects/surmount/grok-build`
/// while the fit budget still shortens `Projects`. The plan side pane case
/// is the same path plus the same context figure.
#[test]
#[serial_test::serial]
fn photographed_status_row_keeps_projects_and_the_context_figure() {
    let home = tempfile::tempdir().expect("temp HOME");
    let grok_home = tempfile::tempdir().expect("temp GROK_HOME");
    let _home_env = xai_grok_test_support::EnvGuard::set("HOME", home.path());
    let _grok_env = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();

    let mut agent = agent_at(79);
    agent.current_branch = Some("HB-1".to_string());
    agent.session.cwd = home
        .path()
        .join("Projects")
        .join("surmount")
        .join("grok-build");
    agent.session.models.override_context_window(500_000);
    agent.session_sampling_window = Some(500_000);
    agent.context_state = Some(xai_grok_shell::session::ContextInfo {
        used: 120_000,
        ..xai_grok_shell::session::ContextInfo::default()
    });
    agent.plan_mode_active = false;
    agent.line_viewer = None;

    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    assert_projects_and_context(
        &row,
        "A wide header whose shortened path still leaves empty columns before the context figure must paint `~/Projects/surmount/grok-build`, not `~/P/surmount/grok-build`. The context figure stays on the row.",
    );

    let mut viewer =
        crate::views::file_search::line_viewer::LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nKeep the path and the context figure.\n".to_string(),
            None,
        )
        .expect("plan pane content");
    viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
    viewer.fullscreen = false;
    agent.line_viewer = Some(viewer);
    agent.last_terminal_size = (160, 30);

    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let row = header_row(&agent, &buf);
    assert_projects_and_context(
        &row,
        "With the plan side pane open (plan preview, fullscreen off), the header still paints `~/Projects/surmount/grok-build` and the context figure stays on the row.",
    );
}

/// Header with a painted workspace path, a `tasks 1/1` chip, Goal chrome, and the
/// context figure. Todo overlay stays closed so a session-board row cannot steal
/// the header click. Tasks overlay starts closed so the chip click is what opens it.
fn header_with_path_tasks_goal_and_context(width: u16) -> AgentView {
    crate::appearance::cache::set_hide_header(false);
    let mut agent = agent_at(width);
    agent.session.cwd = std::path::PathBuf::from(PATH_CLICK_CWD);
    agent.goal_state = Some(crate::app::agent::GoalDisplayState::test_stub());
    agent.show_goal_detail = false;
    agent.todo.update_todos(vec![TodoItem {
        content: "header-tasks-chip-row".into(),
        priority: Default::default(),
        status: TodoStatus::InProgress,
        meta: None,
        size: None,
    }]);
    agent.todo.overlay.visible = false;
    agent.tasks.overlay.visible = false;
    agent.tasks.overlay.focused = false;
    agent.context_state = Some(xai_grok_shell::session::ContextInfo {
        used: 120_000,
        ..xai_grok_shell::session::ContextInfo::default()
    });
    agent.session.models.override_context_window(500_000);
    agent.session_sampling_window = Some(500_000);
    agent
}

/// Column of `needle` on a painted header row. Each cell is one column for ASCII.
fn find_on_header_row(buf: &Buffer, y: u16, needle: &str) -> Option<u16> {
    let chars: Vec<char> = needle.chars().collect();
    let n = chars.len();
    if n == 0 {
        return None;
    }
    let width = buf.area.width as usize;
    if width < n {
        return None;
    }
    for x in 0..=width - n {
        let mut ok = true;
        for (i, ch) in chars.iter().enumerate() {
            let mut tmp = [0u8; 4];
            let expected = ch.encode_utf8(&mut tmp);
            if !buf
                .cell((x as u16 + i as u16, y))
                .is_some_and(|c| c.symbol() == expected)
            {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(x as u16);
        }
    }
    None
}

fn header_y(agent: &AgentView) -> u16 {
    agent
        .hit_dashboard
        .rect
        .expect("header row: [L1] stays painted so the path and tasks chip have a row")
        .y
}

fn toast_text(agent: &AgentView) -> String {
    agent
        .toast
        .as_ref()
        .map(|(msg, _)| msg.clone())
        .unwrap_or_default()
}

/// Former path action (quote, do not invent): Isolated Preview still opens the
/// session folder in the file manager (`viewer.rs` header directory click calls
/// `open_path`; `mouse.rs` `open_path` toasts `Opened the session directory.`
/// and records the path in tests). Clipboard copy is not the click
/// (`open_path` comment in `mouse.rs`). Main `handle_mouse` currently copies
/// `location_path` instead. This test clicks the painted path cell and asserts
/// the former open-folder action.
#[test]
#[serial_test::serial]
fn header_workspace_path_click_fires_the_path_action() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = header_with_path_tasks_goal_and_context(180);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let y = header_y(&agent);
    let path_x = find_on_header_row(&buf, y, PATH_CLICK_CWD).unwrap_or_else(|| {
        panic!(
            "owed: the title-bar workspace path is painted so a click can target it. row={:?}",
            header_row(&agent, &buf)
        )
    });
    let cwd = agent.session.cwd.clone();
    let outcome = agent.handle_input(&click(path_x, y), &registry);
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "owed: a left click on the painted workspace path fires the path action. got {outcome:?}"
    );
    let opened = crate::app::mouse::last_opened_path_for_test();
    assert_eq!(
        opened.as_deref(),
        Some(cwd.as_path()),
        "owed: path click opens or reveals the workspace folder in the file manager (same as Isolated Preview `open_path`). clipboard copy is not the click. opened={opened:?}"
    );
    let toast = toast_text(&agent);
    assert!(
        toast.contains("Opened the session directory."),
        "owed: path click toasts that the session directory opened. toast={toast:?}"
    );
    assert!(
        !toast.contains("Copied"),
        "owed: clipboard copy is not the header path click. toast={toast:?}"
    );
}

/// Former tasks action (quote, do not invent): `hit_bg_status` in `mouse.rs`
/// toggles `tasks.overlay` and focuses `AgentPane::Tasks` (the Subagents /
/// tasks list, same as the watching-cue click / Ctrl+G). The header paints
/// `tasks N/N` under status key `"tasks"` (`render.rs`) but does not assign
/// that area to a hit target (`hit_bg_status` reads `"bg_tasks"`). This test
/// clicks the painted `tasks N/N` cell and asserts that former list-open
/// action. A paint of `tasks 1/1` is not the contract.
#[test]
#[serial_test::serial]
fn header_tasks_chip_click_opens_the_tasks_list() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = header_with_path_tasks_goal_and_context(180);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let y = header_y(&agent);
    let row = header_row(&agent, &buf);
    let tasks_x = find_on_header_row(&buf, y, TASKS_CHIP).unwrap_or_else(|| {
        panic!("owed: the header paints `{TASKS_CHIP}` so a click can target the chip. row={row:?}")
    });
    assert!(
        !agent.tasks.overlay.visible && !agent.tasks.overlay.focused,
        "setup: tasks list starts closed"
    );
    let outcome = agent.handle_input(&click(tasks_x, y), &registry);
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "owed: a left click on the painted `tasks N/N` chip fires the tasks-list action. got {outcome:?} row={row:?}"
    );
    assert!(
        agent.tasks.overlay.visible && agent.tasks.overlay.focused,
        "owed: tasks chip click opens the Subagents / tasks list. visible={} focused={}",
        agent.tasks.overlay.visible,
        agent.tasks.overlay.focused
    );
    assert_eq!(
        agent.active_pane,
        AgentPane::Tasks,
        "owed: tasks chip click focuses the tasks pane"
    );
    assert!(
        !agent.show_goal_detail,
        "owed: the Goal chip must not eat the tasks chip click"
    );
}

/// Header mouse-hit map. Goal chrome, token counts, and the tasks chip share
/// one status row. A later Goal or plan overlay must not cover the path or
/// the `tasks N/N` chip, must not zero those hits, and must not delete the
/// handlers. This test clicks both cells while Goal is on screen.
#[test]
#[serial_test::serial]
fn header_mouse_hit_map_keeps_path_and_tasks_live_under_goal_chrome() {
    let _theme = crate::theme::cache::pin_theme();
    let registry = ActionRegistry::defaults();
    let mut agent = header_with_path_tasks_goal_and_context(180);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let y = header_y(&agent);
    let row = header_row(&agent, &buf);
    let path_x = find_on_header_row(&buf, y, PATH_CLICK_CWD).unwrap_or_else(|| {
        panic!("owed: workspace path stays painted under Goal chrome. row={row:?}")
    });
    let tasks_x = find_on_header_row(&buf, y, TASKS_CHIP).unwrap_or_else(|| {
        panic!("owed: `{TASKS_CHIP}` stays painted under Goal chrome. row={row:?}")
    });
    let path_w = PATH_CLICK_CWD.chars().count() as u16;
    let tasks_w = TASKS_CHIP.chars().count() as u16;
    let path_hit = Rect {
        x: path_x,
        y,
        width: path_w,
        height: 1,
    };
    let tasks_hit = Rect {
        x: tasks_x,
        y,
        width: tasks_w,
        height: 1,
    };
    assert!(
        path_x + path_w <= buf.area.width && tasks_x + tasks_w <= buf.area.width,
        "owed: zero-rect: path and tasks labels occupy a non-zero cell range on the header row. path={path_hit:?} tasks={tasks_hit:?} row={row:?}"
    );
    assert!(
        agent
            .hit_cwd
            .rect
            .is_some_and(|r| r.width > 0 && r.height > 0),
        "owed: zero-rect: hit_cwd must stay a non-zero rectangle while Goal chrome is on screen. hit_cwd={:?}",
        agent.hit_cwd.rect
    );
    let goal = agent.hit_goal_status.rect.expect(
        "owed: Goal chip is on screen so this hit-map can prove it does not cover path or tasks",
    );
    assert!(
        !goal.intersects(path_hit),
        "owed: covered-by-Goal-chip: Goal rect {goal:?} must not cover the workspace path {path_hit:?}. row={row:?}"
    );
    assert!(
        !goal.intersects(tasks_hit),
        "owed: covered-by-Goal-chip: Goal rect {goal:?} must not cover the tasks chip {tasks_hit:?}. row={row:?}"
    );
    assert!(
        !agent.hit_plan_button.contains(path_x, y) && !agent.hit_plan_button.contains(tasks_x, y),
        "owed: plan chrome must not cover the path or tasks hits. plan={:?}",
        agent.hit_plan_button.rect
    );
    assert!(
        !agent.hit_credits.contains(path_x, y) && !agent.hit_context.contains(path_x, y),
        "owed: credits and context chips must not cover the workspace path"
    );

    let cwd = agent.session.cwd.clone();
    crate::app::mouse::clear_last_opened_path_for_test();
    assert!(
        crate::app::mouse::last_opened_path_for_test().is_none(),
        "setup: LAST_OPENED_PATH starts empty so a leftover path-click cannot satisfy this assert"
    );
    let path_outcome = agent.handle_input(&click(path_x, y), &registry);
    assert!(
        matches!(path_outcome, InputOutcome::Changed),
        "owed: handler-deleted: path click still fires under Goal chrome. got {path_outcome:?}"
    );
    assert_eq!(
        crate::app::mouse::last_opened_path_for_test().as_deref(),
        Some(cwd.as_path()),
        "owed: handler-deleted: path click still opens the workspace folder while Goal is on screen"
    );
    let toast = toast_text(&agent);
    assert!(
        toast.contains("Opened the session directory."),
        "owed: handler-deleted: path click still toasts that the session directory opened. toast={toast:?}"
    );

    let mut agent = header_with_path_tasks_goal_and_context(180);
    let buf = draw(&mut agent, &registry, false, OverlayHeader::default());
    let y = header_y(&agent);
    let tasks_x = find_on_header_row(&buf, y, TASKS_CHIP).expect("tasks chip after redraw");
    let tasks_outcome = agent.handle_input(&click(tasks_x, y), &registry);
    assert!(
        matches!(tasks_outcome, InputOutcome::Changed),
        "owed: handler-deleted: tasks chip click still fires under Goal chrome. got {tasks_outcome:?}"
    );
    assert!(
        agent.tasks.overlay.visible && agent.tasks.overlay.focused,
        "owed: handler-deleted: tasks chip still opens the Subagents / tasks list while Goal is on screen"
    );
    assert_eq!(agent.active_pane, AgentPane::Tasks);
    assert!(
        !agent.show_goal_detail,
        "owed: covered-by-Goal-chip: the tasks click must not open Goal detail"
    );
}
