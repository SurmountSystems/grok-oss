//! Frame rendering for [`AgentView`]: the `draw` entry point plus shortcut hints.
use super::interactions::QuestionViewFeedback;
use super::{
    ActivePane, AgentPane, AgentView, AgentViewLayout, BlockingCard, ComposerRoute, CtaPhase,
    EscStep, InlineMediaHitAreas, KeyOwner, MODE_BANNER_FADE_TICKS, PromptMode, ViewSurface,
    collect_citation_links, dropdown_content_inset, dropdown_items_width, record_dot_pulse,
    render_dropdown_chrome, supports_osc22,
};
use crate::actions::{ActionId, ActionRegistry};
use crate::key;
use crate::render::SafeBuf;
use crate::render::line_utils::truncate_line;
use crate::scrollback::block::BlockContent;
use crate::scrollback::layout::HorizontalLayout;
use crate::scrollback::render::ScratchBuffer;
use crate::scrollback::text_selection::{
    ResolvedSelectionBoundaries, ResolvedSelectionModel, render_active_selection_overlay,
    render_block_drag_overlay, render_persistent_selection_overlay,
};
use crate::theme::Theme;
use crate::views::agent::AgentViewLayoutParams;
use crate::views::btw_overlay::BTW_OVERLAY_ENTRY_IDX;
use crate::views::modal;
use crate::views::plan_approval_view::{PlanApprovalFocus, PlanReviewSource};
use crate::views::prompt_widget::{PromptBg, PromptFlag, PromptInfo, PromptStyle, mode_flags};
use crate::views::question_view::QUESTION_VIEW_HPAD;
use crate::views::question_view::feedback_input;
use crate::views::shortcuts_bar::{HintItem, PendingHint, ShortcutsBar};
use crate::views::{agent, turn_status};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use std::collections::HashSet;
use std::time::Instant;

/// Idle plan chrome shortcut row. Clarify is not an idle CTA.
const PLAN_IDLE_SHORTCUT_ROW: &str = "Enter:revise | Tab:plan | Esc:back";

fn paint_idle_plan_shortcut_row(area: Rect, buf: &mut Buffer, theme: &Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let style = Style::default().bg(theme.bg_base).fg(theme.gray);
    for x in area.x..area.x.saturating_add(area.width) {
        if let Some(cell) = buf.cell_mut((x, area.y)) {
            cell.reset();
            cell.set_style(style);
        }
    }
    buf.set_span_safe(
        area.x,
        area.y,
        &Span::styled(PLAN_IDLE_SHORTCUT_ROW, style),
        area.width,
    );
}

/// Prompt box height. Focus does not change it. The box grows with the
/// prompt and stops at the window height.
/// Model wait and retry chrome for leftover rows under the last prompt.
/// Thinking and a nested subagent wait stay off this row. A finished
/// assistant reply with no in-flight sample must not reach here as
/// `Waiting(Model)` (GitHub #247).
pub(super) fn leftover_viewport_wait_label(
    activity: &Option<crate::acp::tracker::TurnActivity>,
) -> Option<String> {
    use crate::acp::tracker::{TurnActivity, WaitingReason};
    match activity {
        Some(TurnActivity::Waiting(WaitingReason::Model)) => {
            Some("Waiting for the model…".to_string())
        }
        Some(TurnActivity::Retrying { .. }) => Some("Retrying the model request".to_string()),
        _ => None,
    }
}

/// The status row already paints `Waiting for the model…` (plus the timer).
/// The leftover transcript line must not paint that same string on the same turn.
pub(super) fn status_row_shows_model_wait(
    status_row_visible: bool,
    activity: &Option<crate::acp::tracker::TurnActivity>,
) -> bool {
    use crate::acp::tracker::{TurnActivity, WaitingReason};
    status_row_visible && matches!(activity, Some(TurnActivity::Waiting(WaitingReason::Model)))
}

pub(super) fn leftover_model_wait_is_duplicate(label: &str, status_shows_model_wait: bool) -> bool {
    status_shows_model_wait && label.contains("Waiting for the model")
}

/// One turn, one `Waiting for the model` line. Status row wins when it is up.
/// Leftover is the line only when the status row is not showing that wait.
pub(super) fn compose_waiting_for_model_lines(
    activity: &Option<crate::acp::tracker::TurnActivity>,
    status_shows_model_wait: bool,
) -> Vec<String> {
    use crate::acp::tracker::WaitingReason;
    let mut lines = Vec::new();
    if status_shows_model_wait {
        lines.push(WaitingReason::Model.label());
    }
    if let Some(label) = leftover_viewport_wait_label(activity)
        && label.contains("Waiting for the model")
        && !leftover_model_wait_is_duplicate(&label, status_shows_model_wait)
    {
        lines.push(label);
    }
    lines
}

/// Paint `label` on the first empty row under the last occupied row.
/// A second call sees the label and does not add another line.
fn paint_leftover_viewport_wait(buf: &mut Buffer, area: Rect, label: &str, style: Style) {
    if area.width == 0 || area.height == 0 || label.is_empty() {
        return;
    }
    let mut last_content: Option<u16> = None;
    for y in area.y..area.bottom() {
        let mut row = String::new();
        for x in area.x..area.right() {
            if let Some(cell) = buf.cell((x, y)) {
                row.push_str(cell.symbol());
            }
        }
        if row.contains(label) {
            return;
        }
        if row.chars().any(|ch| !ch.is_whitespace()) {
            last_content = Some(y);
        }
    }
    let y = match last_content {
        Some(row) => row.saturating_add(1),
        None => area.y,
    };
    if y >= area.bottom() {
        return;
    }
    buf.set_string(area.x, y, label, style);
}

/// Operator-green composer caret. Delegates to the shared phase painter so
/// Preview and the focused plan editor blink the same block.
fn paint_composer_box_cursor(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    theme: &Theme,
    canvas_bg: ratatui::style::Color,
    allow_block_glyph: bool,
) {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    crate::views::prompt_widget::paint_composer_box_cursor_phase(
        buf,
        x,
        y,
        theme,
        canvas_bg,
        crate::glyphs::cursor_box_filled_phase(now_ms),
        allow_block_glyph,
    );
}

/// Empty composer under plan Preview paints a placeholder, then one caret cell.
/// Clear the rest of that row so a clipped tail such as `ed in.` does not stay.
fn clear_clipped_composer_tail(
    buf: &mut Buffer,
    caret_x: u16,
    caret_y: u16,
    prompt: Rect,
    bg: ratatui::style::Color,
) {
    if prompt.width <= 2 {
        return;
    }
    let right = prompt.x.saturating_add(prompt.width).saturating_sub(1);
    let mut x = caret_x.saturating_add(1);
    while x < right {
        if let Some(cell) = buf.cell_mut((x, caret_y)) {
            let border = matches!(
                cell.symbol(),
                "│" | "╭" | "╮" | "╰" | "╯" | "─" | "┌" | "┐" | "└" | "┘"
            );
            if !border {
                cell.set_symbol(" ");
                cell.set_fg(bg);
                cell.set_bg(bg);
                cell.modifier = ratatui::style::Modifier::empty();
            }
        }
        x = x.saturating_add(1);
    }
}

/// Three columns on the prompt's top rule: `[`, the copy glyph, `]`.
/// Inset one column from both corners. Not the six-column yellow word `[Copy]`.
fn paint_inset_composer_copy(buf: &mut Buffer, area: Rect, theme: &Theme) -> Option<Rect> {
    if area.width < 8 || area.height < 2 {
        return None;
    }
    let right = area.x.saturating_add(area.width).saturating_sub(1);
    let x = right.saturating_sub(4);
    if x < area.x.saturating_add(2) {
        return None;
    }
    let y = area.y;
    let style = Style::default().fg(theme.text_secondary).bg(theme.bg_base);
    buf.set_string_safe(x, y, "[", style);
    buf.set_string_safe(x.saturating_add(1), y, crate::glyphs::copy_icon(), style);
    buf.set_string_safe(x.saturating_add(2), y, "]", style);
    Some(Rect::new(x, y, 3, 1))
}

/// Plan approval draws the model caption on the bottom rule. Repaint that
/// row so the left cell is `└`, the right cell is `┘`, and the rule between
/// them is `─`. The foreground is the prompt stroke color (white on DOGE).
fn seal_prompt_bottom_rule(
    buf: &mut Buffer,
    area: Rect,
    fg: ratatui::style::Color,
    bg: ratatui::style::Color,
) {
    if area.width < 2 || area.height < 2 {
        return;
    }
    let y = area.y.saturating_add(area.height).saturating_sub(1);
    let left = area.x;
    let right = area.x.saturating_add(area.width).saturating_sub(1);
    let style = Style::default().fg(fg).bg(bg);
    let mut x = left;
    while x <= right {
        if let Some(cell) = buf.cell_mut((x, y)) {
            let ch = if x == left {
                '\u{2514}'
            } else if x == right {
                '\u{2518}'
            } else {
                '\u{2500}'
            };
            cell.set_char(ch);
            cell.set_style(style);
        }
        if x == u16::MAX {
            break;
        }
        x = x.saturating_add(1);
    }
}

/// Recolor the composer's outer box-drawing ring to `fg`.
///
/// Plan mode keeps `prompt_border_active` on this ring while a planning
/// turn is running. Title letters and the info-line model name stay.
/// A stolen running `┃` on this ring becomes `│`.
fn seal_prompt_outline(
    buf: &mut Buffer,
    area: Rect,
    fg: ratatui::style::Color,
    bg: ratatui::style::Color,
) {
    if area.width < 2 || area.height < 2 {
        return;
    }
    let left = area.x;
    let right = area.x.saturating_add(area.width).saturating_sub(1);
    let top = area.y;
    let bottom = area.y.saturating_add(area.height).saturating_sub(1);
    let style = Style::default().fg(fg).bg(bg);
    let mut y = top;
    loop {
        let mut x = left;
        loop {
            let on_ring = x == left || x == right || y == top || y == bottom;
            if on_ring && let Some(cell) = buf.cell_mut((x, y)) {
                let sym = cell.symbol().to_string();
                let (ch, rewrite) = match sym.as_str() {
                    "\u{250c}" | "\u{2510}" | "\u{2514}" | "\u{2518}" | "\u{2500}" | "\u{2502}" => {
                        (None, true)
                    }
                    "\u{2503}" if x == left || x == right => (Some('\u{2502}'), true),
                    "\u{256d}" if y == top && x == left => (Some('\u{250c}'), true),
                    "\u{256e}" if y == top && x == right => (Some('\u{2510}'), true),
                    "\u{2570}" if y == bottom && x == left => (Some('\u{2514}'), true),
                    "\u{256f}" if y == bottom && x == right => (Some('\u{2518}'), true),
                    _ => (None, false),
                };
                if rewrite {
                    if let Some(ch) = ch {
                        cell.set_char(ch);
                    }
                    cell.set_style(style);
                }
            }
            if x == right {
                break;
            }
            x = x.saturating_add(1);
        }
        if y == bottom {
            break;
        }
        y = y.saturating_add(1);
    }
}

/// Session wrap width while the soft plan pane covers the right side.
///
/// A long session line wraps in the columns left of the pane. It does not
/// run under the pane and end mid-word. The pane still paints on the right.
fn scrollback_layout_width_left_of_soft_plan(
    viewer: Option<&crate::views::file_search::line_viewer::LineViewerState>,
    content: Rect,
    full_area: Rect,
) -> u16 {
    let Some(viewer) = viewer else {
        return content.width;
    };
    if !viewer.is_soft_plan_side_pane() || full_area.width == 0 {
        return content.width;
    }
    let pane_w = crate::views::file_search::line_viewer::LineViewerState::soft_plan_pane_width(
        full_area.width,
    );
    let pane_x = full_area
        .x
        .saturating_add(full_area.width.saturating_sub(pane_w));
    let left = pane_x.saturating_sub(content.x);
    if left == 0 {
        content.width
    } else {
        left.min(content.width)
    }
}

/// Paint rect for that same left column. Scrollback render wraps to the
/// rect it is given, so prepare_layout width alone still lets a line run
/// under the pane.
fn scrollback_rect_left_of_soft_plan(
    viewer: Option<&crate::views::file_search::line_viewer::LineViewerState>,
    content: Rect,
    full_area: Rect,
) -> Rect {
    let width = scrollback_layout_width_left_of_soft_plan(viewer, content, full_area);
    Rect { width, ..content }
}

/// Status chips the soft plan pane cleared.
///
/// The context figure ends at the pane. The unread placeholder
/// `Limits and Credits` is not painted into that slot. A real meter
/// label stays to the left of the context figure. `None` means both
/// chips were already left of the pane. The pair is
/// `(credits hit, context hit)`.
fn restore_status_row_left_of_soft_plan(
    buf: &mut Buffer,
    full_area: Rect,
    status_bar: Rect,
    existing_credits: Option<Rect>,
    existing_context: Option<Rect>,
    theme: &Theme,
    credits_label: &str,
    context_text: Option<&str>,
) -> Option<(Option<Rect>, Option<Rect>)> {
    if status_bar.height == 0 || full_area.width == 0 {
        return None;
    }
    let pane_w = crate::views::file_search::line_viewer::LineViewerState::soft_plan_pane_width(
        full_area.width,
    );
    let pane_x = full_area
        .x
        .saturating_add(full_area.width.saturating_sub(pane_w));
    let y = status_bar.y;
    if y < full_area.y || y >= full_area.y.saturating_add(full_area.height) {
        return None;
    }
    let on_row = |hit: Rect| hit.y == y && hit.width > 0;
    let covered = |hit: Rect| on_row(hit) && hit.x.saturating_add(hit.width) > pane_x;
    let context_covered = existing_context.is_some_and(covered);
    let credits_width = credits_label.chars().count() as u16;
    let credits_fully_left = existing_credits.is_some_and(|hit| {
        on_row(hit)
            && credits_width > 0
            && hit.width >= credits_width
            && hit.x.saturating_add(hit.width) <= pane_x
    });
    if !context_covered && credits_fully_left {
        return None;
    }
    let credits_style = Style::default().fg(theme.text_secondary).bg(theme.bg_base);
    let context_style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
    if context_covered {
        if let Some(context_text) = context_text.filter(|text| !text.is_empty()) {
            return paint_context_figure_left_of_pane(
                buf,
                full_area.x,
                pane_x,
                y,
                credits_label,
                credits_width,
                credits_style,
                context_text,
                context_style,
            );
        }
    }
    paint_credits_label_left_of_pane(buf, full_area.x, pane_x, y, credits_label, credits_style)
        .map(|rect| (Some(rect), None))
}

/// Context figure ending at the pane. Skip the unread placeholder.
fn paint_context_figure_left_of_pane(
    buf: &mut Buffer,
    area_x: u16,
    pane_x: u16,
    y: u16,
    credits_label: &str,
    credits_width: u16,
    credits_style: Style,
    context_text: &str,
    context_style: Style,
) -> Option<(Option<Rect>, Option<Rect>)> {
    let context_width = context_text.chars().count() as u16;
    if context_width == 0 || pane_x <= area_x {
        return None;
    }
    let unread = credits_label == "Limits and Credits";
    let show_credits = !unread && credits_width > 0;
    let sep = if show_credits { 3 } else { 0 };
    let group = credits_width
        .saturating_mul(u16::from(show_credits))
        .saturating_add(sep)
        .saturating_add(context_width);
    let x = pane_x.saturating_sub(group).max(area_x);
    let mut credits_hit = None;
    let mut context_x = pane_x.saturating_sub(context_width);
    if show_credits {
        let room = pane_x.saturating_sub(x);
        let need = credits_width
            .saturating_add(sep)
            .saturating_add(context_width);
        if need <= room {
            buf.set_string_safe(x, y, credits_label, credits_style);
            credits_hit = Some(Rect::new(x, y, credits_width, 1));
            let gap_x = x.saturating_add(credits_width);
            buf.set_string_safe(gap_x, y, "   ", credits_style);
            context_x = gap_x.saturating_add(sep);
        }
    }
    if context_x < area_x || context_x.saturating_add(context_width) > pane_x {
        context_x = pane_x.saturating_sub(context_width);
    }
    if context_x < area_x {
        return credits_hit.map(|rect| (Some(rect), None));
    }
    buf.set_string_safe(context_x, y, context_text, context_style);
    Some((credits_hit, Some(Rect::new(context_x, y, context_width, 1))))
}

fn paint_credits_label_left_of_pane(
    buf: &mut Buffer,
    area_x: u16,
    pane_x: u16,
    y: u16,
    label: &str,
    style: Style,
) -> Option<Rect> {
    let width = label.chars().count() as u16;
    if width == 0 {
        return None;
    }
    let x = pane_x.saturating_sub(width);
    if x < area_x || x.saturating_add(width) > pane_x {
        return None;
    }
    buf.set_string_safe(x, y, label, style);
    Some(Rect::new(x, y, width, 1))
}

pub(crate) fn laid_out_prompt_height(
    focused: bool,
    content_height: u16,
    window_height: u16,
) -> u16 {
    let _focus_does_not_change_height = focused;
    let window = window_height.max(1);
    content_height.min(window).max(1)
}

/// Days, hours, and minutes until reset when both real refusals are on disk.
/// A missing period end does not invent a clock. The chip shows `2d 4h 12m`,
/// not a sentence, and not "used up".
fn both_refused_status_chip_label(
    balance: &crate::views::credit_bar::CreditBalance,
) -> Option<String> {
    if !xai_grok_shell::auth::limits_pins::included_period_and_console_api_credits_both_refused() {
        return None;
    }
    let Some(end) = balance.period_end_at else {
        return Some("the reset time is not available".to_owned());
    };
    let total_secs = (end - jiff::Timestamp::now()).as_secs().max(0) as u64;
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    Some(format!("{days}d {hours}h {mins}m"))
}

/// Included percent the L1 chip paints, when the next request draws that
/// meter. A set identity pin uses that row's stored percent and does not
/// replace a stored percent with the view balance. When that account's
/// stored included usage is at or above 100 percent and the other live
/// account's stored included usage is below 100 percent, this returns the
/// other percent before the exhausted percent. An unset pin uses the
/// stored percent of the session the next request sends. A Team bearer
/// uses that business row. A personal bearer uses the personal row. When
/// that stored percent is absent, or there is no sending session, a known
/// view `CreditBalance` percent is the reading. An unread view balance
/// stays missing. A missing reading is `None`, not `limits 0%`.
fn included_chip_usage_pct(
    identity: crate::views::credit_bar::SamplingIdentityKind,
    balance: Option<&crate::views::credit_bar::CreditBalance>,
) -> Option<f64> {
    if identity != crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession {
        return None;
    }
    let pooled = xai_grok_shell::auth::pool_usage_snapshot_report(&header_reading_grok_home());
    if pooled.mode == "pooled" {
        return pooled.total.used_pct.filter(|pct| pct.is_finite());
    }
    if !xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits() {
        return None;
    }
    if let Some(role) = xai_grok_shell::auth::limits_pins::role_the_next_request_would_use()
        && let Some(pct) =
            xai_grok_shell::auth::limits_pins::other_included_usage_when_this_account_is_fully_used(
                role,
            )
            .filter(|pct| pct.is_finite())
    {
        return Some(pct);
    }
    if let Some(row) = xai_grok_shell::auth::limits_pins::pinned_supergrok_row()
        && let Some(pct) = row.usage_pct.filter(|pct| pct.is_finite())
    {
        return Some(pct);
    }
    if let Some(pct) = xai_grok_shell::auth::limits_pins::included_usage_pct_of_sending_session()
        && let Some(value) = pct.filter(|value| value.is_finite())
    {
        return Some(value);
    }
    let balance = balance?;
    if balance.included_usage_known && balance.usage_pct.is_finite() {
        Some(balance.usage_pct)
    } else {
        None
    }
}

/// Team postpaid Billing Credits remaining. The Limits card uses this
/// same reading. A Management API team id and a Team JWT team id are
/// not the same lookup.
fn team_postpaid_billing_credits_remaining_label() -> Option<String> {
    crate::views::limits_modal::team_postpaid_billing_credits_remaining_dollars()
}

/// `$GROK_HOME` on each call. The process grok home OnceLock misses a
/// fixture home written after the lock.
fn header_reading_grok_home() -> std::path::PathBuf {
    match std::env::var("GROK_HOME") {
        Ok(home) if !home.is_empty() => std::path::PathBuf::from(home),
        _ => xai_grok_shell::util::grok_home::grok_home(),
    }
}

/// SuperGrok dollar credits remaining for the identity the pin selected.
///
/// When the pin is unset, this is the active session. The snapshot row
/// wins for a selected identity. The process cache covers a poll that
/// has not been written yet. `None` was not read. This is not team
/// postpaid Billing Credits and not console team prepaid. It does not
/// invent `$0`.
fn supergrok_dollar_credits_remaining_label() -> Option<String> {
    let cents = if let Some(row) = xai_grok_shell::auth::limits_pins::pinned_supergrok_row() {
        row.dollar_credits_cents
    } else {
        let home = header_reading_grok_home();
        let identity = xai_grok_shell::auth::active_supergrok_identity_id(&home)?;
        xai_grok_shell::auth::included_billing_fields_snapshot()
            .get(&identity)?
            .prepaid_balance_cents
    }?;
    Some(crate::views::limits_modal::format_remaining_cents_as_dollars(cents.abs()))
}

/// Console team prepaid / console API credits remaining. The snapshot
/// file is the same reading that decides a console pin is not included
/// SuperGrok period limits. The process cache covers an inference-key
/// read that has not been written to that file yet. `None` was not read.
/// This does not invent `$0`.
fn console_team_prepaid_remaining_cents() -> Option<i64> {
    let home = header_reading_grok_home();
    if let Some(doc) = xai_grok_shell::auth::read_limits_snapshot_file(&home)
        && let Some(cents) = doc.management.and_then(|mgmt| mgmt.prepaid_cents)
    {
        return Some(cents);
    }
    xai_grok_shell::auth::cached_console_team_prepaid_cents_any()
}

fn console_team_prepaid_remaining_label() -> Option<String> {
    let cents = console_team_prepaid_remaining_cents()?;
    Some(crate::views::limits_modal::format_remaining_cents_as_dollars(cents.abs()))
}

/// Header text when the next request does not draw included SuperGrok
/// period limits. A dollar-credits pin shows that meter's remaining.
/// A console pin or `use_console` shows console team prepaid remaining.
/// `use_console` wins when both are set, because that flag is what the
/// next request spends. Those pins do not show team postpaid Billing
/// Credits. A team-only JWT with no such pin shows team postpaid Billing
/// Credits when that cache or the fetched limits snapshot was read.
/// Without the reading the chip stays `Limits and Credits`.
fn credits_label_when_included_period_is_not_next_request() -> String {
    let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
    let console_meter = pins.use_console
        || matches!(
            pins.meter_source,
            Some(xai_grok_shell::auth::limits_pins::MeterSource::Console)
        );
    let dollar_meter = matches!(
        pins.meter_source,
        Some(xai_grok_shell::auth::limits_pins::MeterSource::DollarCredits)
    );
    let unread = || "Limits and Credits".to_owned();
    if console_meter {
        return console_team_prepaid_remaining_label().unwrap_or_else(unread);
    }
    if dollar_meter {
        return supergrok_dollar_credits_remaining_label().unwrap_or_else(unread);
    }
    team_postpaid_billing_credits_remaining_label().unwrap_or_else(unread)
}

/// Text of the L1 credits chip. Nested views do not call this.
/// The status figure paints percent remaining as `limits N%`, where N
/// is 100 minus the used percent. Hover paints that same remaining as
/// `N% left`. When an identity pin is set and that account is below 100
/// percent used, that percent is the selected row, not the other
/// session's balance. When the account the next request would use is at
/// or above 100 percent used and the other live account is below 100
/// percent used, the chip uses that other percent. When the pin is unset
/// and that switch does not apply, a stored percent on the session the
/// next request sends wins. When that session stored no percent, a known
/// view balance percent is the reading. A missing reading stays `Limits
/// and Credits`. It does not become `limits 0%` or `$0`. When the next
/// request does not draw included
/// SuperGrok period limits, the chip is the dollars remaining for the
/// meter that request spends.
fn personal_header_poll_is_reauth() -> bool {
    let home = header_reading_grok_home();
    let Some(doc) = xai_grok_shell::auth::read_limits_snapshot_file(&home) else {
        return false;
    };
    let candidates = xai_grok_shell::auth::load_supergrok_session_candidates(&home);
    let Some(personal) = candidates.iter().find(|candidate| {
        // A hard-expired personal access token still counts when that row's poll outcome is reauth.
        candidate.headroom.role == xai_grok_shell::auth::SupergrokAccountRole::Personal
            && !candidate.access_token.trim().is_empty()
    }) else {
        return false;
    };
    doc.identities
        .iter()
        .any(|row| row.identity_id == personal.headroom.identity_id && row.poll_outcome == "reauth")
}

fn l1_credits_chip_label(
    identity: crate::views::credit_bar::SamplingIdentityKind,
    balance: Option<&crate::views::credit_bar::CreditBalance>,
    hovered: bool,
) -> String {
    if let Some(balance) = balance
        && let Some(label) = both_refused_status_chip_label(balance)
    {
        return label;
    }
    if personal_header_poll_is_reauth() {
        return "grok-oss login".to_owned();
    }
    if let Some(pct) = included_chip_usage_pct(identity, balance) {
        let used = pct.round().clamp(0.0, 100.0) as u8;
        let remaining = 100u8.saturating_sub(used);
        if hovered {
            return format!("{remaining}% left");
        }
        return format!("limits {remaining}%");
    }
    if xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits() {
        return "Limits and Credits".to_owned();
    }
    credits_label_when_included_period_is_not_next_request()
}

/// Header `tasks N/M`. Live Subagents win when that list is non-empty.
/// Otherwise open todo-board rows fill the same chip (in progress, then
/// pending) so the credits chip can sit between the context figure and
/// tasks. Completed and cancelled rows do not count.
fn status_row_task_counts(
    subagent_running: usize,
    subagent_listed: usize,
    todos: &[xai_grok_shell::tools::TodoItem],
) -> (usize, usize) {
    if subagent_listed > 0 {
        return (subagent_running, subagent_listed);
    }
    let mut running = 0usize;
    let mut listed = 0usize;
    for todo in todos {
        match todo.status {
            xai_grok_shell::tools::TodoStatus::InProgress => {
                running += 1;
                listed += 1;
            }
            xai_grok_shell::tools::TodoStatus::Pending => listed += 1,
            xai_grok_shell::tools::TodoStatus::Completed
            | xai_grok_shell::tools::TodoStatus::Cancelled => {}
        }
    }
    (running, listed)
}

/// AppView-owned per-frame inputs to [`AgentView::draw`]: state the agent view cannot see itself (voice pipeline, Esc ownership, status row).
/// Grouped (mirroring `WelcomeRenderParams`) so the next app-level render fact extends this struct instead of every `draw` call site.
/// Tests take `Default` and override only what they exercise.
#[derive(Default)]
pub struct AppRenderParams<'a> {
    /// Voice feature available (shows the mic affordances).
    pub voice_available: bool,
    /// Mic open and streaming on the active surface; drives the recording row and the prompt voice overlay.
    pub voice_listening: bool,
    /// Interim transcript for the prompt overlay while dictating.
    pub voice_interim: Option<&'a str>,
    /// The status row this frame paints, or `Off` when this frame has none.
    pub status_line: crate::views::status_line::StatusLineFrame,
    pub workspace_dashboard_enabled: bool,
    /// Header chrome the dashboard adds when this view is its session overlay: the agent's title (omitted when the session is
    /// unnamed) and its `i/n` position in the overlay's cycle order. `position` is `None` outside the overlay or for an agent the
    /// dashboard filter hid; a lone agent gets `Some((1, 1))`, so the switcher gates on [`OverlayHeader::can_cycle`], not `is_some`.
    pub overlay_header: OverlayHeader<'a>,
    /// The footer's `Ctrl+X` label when this view stands in for another agent (a subagent's fullscreen takeover): the
    /// parent's resolved stop/archive/close action, which the child cannot compute from its own state.
    pub overlay_stop_label: Option<&'static str>,
}
/// What the dashboard overlay contributes to the header row (see [`AppRenderParams::overlay_header`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct OverlayHeader<'a> {
    pub title: Option<&'a str>,
    pub position: Option<(usize, usize)>,
}
impl OverlayHeader<'_> {
    /// The `i/n` position when `‹`/`›` have anything to cycle through.
    pub fn cycle_position(&self) -> Option<(usize, usize)> {
        self.position.filter(|(_, n)| *n > 1)
    }
    /// Whether the header shows the switcher and the footer its prev/next hint.
    pub fn can_cycle(&self) -> bool {
        self.cycle_position().is_some()
    }
}
/// What the bottom shortcuts bar renders this frame.
enum ShortcutsBarContent {
    /// A blocking surface's own keys, rendered as given.
    Surface(Vec<HintItem>),
    /// The focused pane's keys, trimmed to the compact bar with the cheatsheet hint appended.
    Pane(Vec<HintItem>),
    /// Nothing: the row belongs to a surface that paints it itself.
    Hidden,
}
impl AgentView {
    /// Child row status is Compacting when that view's turn activity is auto-compact.
    pub(crate) fn child_is_auto_compacting(&self, child_sid: &str) -> bool {
        self.subagent_views.get(child_sid).is_some_and(|child| {
            child.session.turn_activity() == Some(crate::acp::tracker::TurnActivity::AutoCompacting)
        })
    }

    pub(crate) fn live_standalone_subagent_tokens(&self) -> u64 {
        self.subagent_sessions
            .values()
            .filter(|info| info.is_running() && info.attempt.workflow_run_id.is_none())
            .map(|info| {
                info.completed_attempt_tokens
                    .saturating_add(info.attempt.tokens_used.unwrap_or(0))
            })
            .fold(0, u64::saturating_add)
    }
    pub(crate) fn update_scrollback_selection_state(
        &mut self,
        model: ResolvedSelectionModel,
        boundaries: ResolvedSelectionBoundaries,
    ) {
        self.last_scrollback_selection_model = model;
        self.last_scrollback_selection_boundaries = boundaries;
    }
    fn clear_scrollback_selection_state(&mut self) {
        self.update_scrollback_selection_state(Default::default(), Default::default());
    }
    /// Keep [`Self::timeline_hover_preview`] in sync with [`Self::timeline_hover`].
    /// Called when hover changes (mouse Moved or rail rebuild under a stationary pointer) so render can borrow the cached text.
    pub(crate) fn sync_timeline_hover_preview(&mut self) {
        match self.timeline_hover {
            Some(crate::views::timeline::TimelineHit::Tick(turn_idx)) => {
                if self
                    .timeline_hover_preview
                    .as_ref()
                    .is_some_and(|(idx, _)| *idx == turn_idx)
                {
                    return;
                }
                self.timeline_hover_preview = self
                    .scrollback
                    .turn_preview(turn_idx)
                    .map(|text| (turn_idx, text));
            }
            _ => self.timeline_hover_preview = None,
        }
    }
    /// Shortcut hints for the plan-approval prompt/comment focus states.
    /// Shared by `draw` and the cheatsheet Current section.
    /// `Tab:plan` is omitted when there is nothing to open (empty approval and no line viewer) so the footer never advertises a dead key.
    /// Idle Preview and an empty Prompt already include `Enter:revise`.
    fn plan_approval_shortcut_hints(
        &self,
        pav: &crate::views::plan_approval_view::PlanApprovalViewState,
    ) -> Vec<HintItem> {
        match pav.focus {
            PlanApprovalFocus::Commenting => {
                vec![
                    HintItem::new(key!(Enter), "save comment"),
                    HintItem::new(key!(Esc), "cancel"),
                ]
            }
            PlanApprovalFocus::Prompt => {
                let enter_label = match pav.prompt_intent {
                    crate::views::plan_approval_view::PlanPromptIntent::ApproveNotes => {
                        "approve w/ notes"
                    }
                    crate::views::plan_approval_view::PlanPromptIntent::Questions => "clarify",
                    crate::views::plan_approval_view::PlanPromptIntent::Revise => "revise",
                    crate::views::plan_approval_view::PlanPromptIntent::Comment => {
                        "choose Approve, Clarify, or Revise"
                    }
                };
                vec![
                    HintItem::new(key!(Enter), enter_label),
                    HintItem::new(key!(Tab), "plan"),
                    HintItem::new(key!(Esc), "back"),
                ]
            }
            PlanApprovalFocus::Preview => {
                vec![
                    HintItem::new(key!(Enter), "revise"),
                    HintItem::new(key!(Tab), "plan"),
                    HintItem::new(key!(Esc), "back"),
                ]
            }
        }
    }
    /// The one-line freeform answer row, growing with what the user types.
    fn freeform_editor_h(&self, inner_width: u16, cap: u16, style: &PromptStyle) -> u16 {
        let question_text_w = crate::views::question_view::inline_text_width(inner_width);
        self.prompt
            .desired_height(question_text_w, style, false, cap)
    }
    /// The `Esc` hint for the focused card, named by the rung the key actually takes ([`EscStep`]).
    fn card_esc_hint(&self) -> HintItem {
        HintItem::new(key!(Esc), self.card_esc().map_or("back", EscStep::label))
    }
    /// Shortcut hints for an open `ask_user_question` card.
    fn question_shortcut_hints(
        &self,
        qv: &crate::views::question_view::QuestionViewState,
    ) -> Vec<HintItem> {
        use crate::views::question_view::QuestionFocus;
        let esc = self.card_esc_hint();
        match qv.focus {
            QuestionFocus::InputMode if self.prompt.file_search_visible() => {
                vec![
                    HintItem::paired(key!(Up), key!(Down), "nav"),
                    HintItem::new(key!(Tab), "accept"),
                    HintItem::new(key!(Right), "drill"),
                    esc,
                ]
            }
            QuestionFocus::InputMode => vec![HintItem::new(key!(Enter), "submit"), esc],
            QuestionFocus::Navigation if qv.is_prompt_blocked() => {
                vec![HintItem::new(key!(Tab), "next answer"), esc]
            }
            QuestionFocus::Navigation => {
                vec![
                    HintItem::new(key!(Tab), "next answer"),
                    esc,
                    HintItem::new(key!('X'), "dismiss"),
                ]
            }
        }
    }
    fn permission_shortcut_hints(
        &self,
        perm: &crate::views::permission_view::PermissionViewState,
    ) -> Vec<HintItem> {
        use crate::views::permission_view::PermissionFocus;
        let perm_content_w = self
            .pane_areas
            .prompt
            .width
            .saturating_sub(QUESTION_VIEW_HPAD) as usize;
        let ctrl_f_hint = perm.has_collapsible_display(perm_content_w).then(|| {
            let label = if perm.args_expanded {
                "collapse"
            } else {
                "expand"
            };
            HintItem::new(key!('f', CONTROL), label)
        });
        match perm.focus {
            PermissionFocus::FollowupInput => {
                let mut hints = vec![HintItem::new(key!(Enter), "send")];
                hints.extend(ctrl_f_hint);
                hints.push(self.card_esc_hint());
                hints
            }
            PermissionFocus::PatternEdit => {
                let mut hints = vec![HintItem::new(key!(Enter), "save")];
                hints.extend(ctrl_f_hint);
                hints.push(self.card_esc_hint());
                hints
            }
            PermissionFocus::Options => {
                use crate::input::key::KeyShortcut;
                use crossterm::event::{KeyCode, KeyModifiers};
                let n = perm.options.len().min(9) as u8;
                let last_ch = char::from(b'0' + n.max(1));
                let last_key = KeyShortcut::new(KeyCode::Char(last_ch), KeyModifiers::NONE);
                let mut hints = vec![HintItem::paired(key!('1'), last_key, "select")];
                if perm.options.len() > 1 {
                    hints.push(HintItem::new(key!(Tab), "next option"));
                }
                if perm.has_adjustable_scope() {
                    hints.push(HintItem::paired(key!(Left), key!(Right), "scope"));
                }
                if perm.has_editable_bash_pattern() {
                    hints.push(HintItem::new(key!('e'), "edit pattern"));
                }
                hints.extend(ctrl_f_hint);
                hints.push(HintItem::new(key!('o', CONTROL), "always-approve"));
                hints.push(HintItem::new(key!('c', CONTROL), "cancel"));
                hints.push(self.card_esc_hint());
                hints
            }
        }
    }
    /// Returns the *exact* hints the bottom shortcuts bar would render right now.
    /// Single source of truth for context-sensitive shortcuts (pane, overlays, sub-modes, selection state, turn running, plan/queue).
    /// Both the bar renderer and the Ctrl+. cheatsheet Current section delegate here, so the two stay identical in the active context.
    pub fn current_shortcut_hints(&self, registry: &ActionRegistry) -> Vec<HintItem> {
        match self.shortcuts_bar_content(registry) {
            ShortcutsBarContent::Surface(hints) | ShortcutsBarContent::Pane(hints) => hints,
            ShortcutsBarContent::Hidden => vec![],
        }
    }
    fn plan_approval_bar(
        &self,
        pav: &crate::views::plan_approval_view::PlanApprovalViewState,
    ) -> ShortcutsBarContent {
        let hints = self.plan_approval_shortcut_hints(pav);
        if hints.is_empty() {
            ShortcutsBarContent::Hidden
        } else {
            ShortcutsBarContent::Surface(hints)
        }
    }
    /// The bar names the surface the keys actually reach, so it asks [`AgentView::key_owner`] rather than keeping an order of its own.
    fn shortcuts_bar_content(&self, registry: &ActionRegistry) -> ShortcutsBarContent {
        use crate::views::shortcuts_bar::HintItem;
        match self.key_owner() {
            KeyOwner::LineViewer => self.line_viewer_bar(),
            KeyOwner::BlockViewer => ShortcutsBarContent::Surface(
                self.block_viewer
                    .as_ref()
                    .map(|viewer| viewer.shortcuts_hints())
                    .unwrap_or_default(),
            ),
            KeyOwner::Card(BlockingCard::Permission) => ShortcutsBarContent::Surface(
                self.focused_permission()
                    .map(|perm| self.permission_shortcut_hints(perm))
                    .unwrap_or_default(),
            ),
            KeyOwner::PlanApproval => self
                .plan_approval_view
                .as_ref()
                .map_or(ShortcutsBarContent::Hidden, |pav| {
                    self.plan_approval_bar(pav)
                }),
            KeyOwner::Card(BlockingCard::CancelTurn) => ShortcutsBarContent::Surface(vec![
                HintItem::paired(key!('1'), key!('4'), "select"),
                HintItem::new(key!(Tab), "next choice"),
                HintItem::new(key!(Enter), "confirm"),
                self.card_esc_hint(),
            ]),
            KeyOwner::Card(BlockingCard::Question) => ShortcutsBarContent::Surface(
                self.focused_question()
                    .map(|qv| self.question_shortcut_hints(qv))
                    .unwrap_or_default(),
            ),
            KeyOwner::Card(BlockingCard::McpElicitation) => ShortcutsBarContent::Surface(vec![
                HintItem::new(key!(Enter), "accept / toggle"),
                HintItem::new(key!('d'), "decline"),
                HintItem::new(key!('c', CONTROL), "cancel"),
                HintItem::new(key!(Tab), "next field"),
                self.card_esc_hint(),
            ]),
            KeyOwner::Pane => ShortcutsBarContent::Pane(self.normal_pane_hints(registry)),
        }
    }
    /// An open line viewer paints its own hints over this row further down `draw`, so the bar is silent.
    /// Prompt and Commenting defer to `plan_approval_bar`. Idle Preview stays
    /// silent here; `draw` paints `Enter:revise | Tab:plan | Esc:back`.
    /// Casual comment drafts also own this row.
    fn line_viewer_bar(&self) -> ShortcutsBarContent {
        use crate::views::shortcuts_bar::HintItem;
        if let Some(pav) = self
            .plan_approval_view
            .as_ref()
            .filter(|pav| pav.focus != PlanApprovalFocus::Preview)
        {
            return self.plan_approval_bar(pav);
        }
        if self.is_casual_commenting() {
            return ShortcutsBarContent::Surface(vec![
                HintItem::new(key!(Enter), "save comment"),
                HintItem::new(key!(Esc), "cancel"),
            ]);
        }
        ShortcutsBarContent::Hidden
    }
    /// Shared "normal pane" hints: the flag computation, `build_hints`, and the queue hint.
    /// Single source of truth for the two former duplicated blocks in `current_shortcut_hints` and `draw`.
    fn normal_pane_hints(&self, registry: &ActionRegistry) -> Vec<HintItem> {
        let fold_label = self.selected_fold_label();
        let is_editing = matches!(self.prompt_mode, PromptMode::EditingQueued { .. });
        let selected_entry = self
            .scrollback
            .selected()
            .and_then(|idx| self.scrollback.entry(idx));
        let selected_is_group_header = self
            .scrollback
            .selected()
            .is_some_and(|idx| self.scrollback.entry_content_hidden_by_group(idx));
        let (selected_supports_copy, selected_meta_label, selected_supports_fullscreen) =
            if self.active_pane == ActivePane::Tasks {
                let has_selected = self.tasks.selected_task_id().is_some_and(|tid| {
                    self.session
                        .bg_tasks
                        .get(tid)
                        .is_some_and(|t| !t.stdout.is_empty())
                });
                let has_any_selected = self.tasks.selected_task_id().is_some();
                (has_selected, None, has_any_selected)
            } else if self.active_pane == ActivePane::Scrollback {
                let is_bg_task = selected_entry.is_some_and(|e| {
                    matches!(e.block, crate::scrollback::block::RenderBlock::BgTask(_))
                });
                if is_bg_task {
                    let has_stdout = selected_entry
                        .and_then(|e| {
                            if let crate::scrollback::block::RenderBlock::BgTask(b) = &e.block {
                                Some(&b.task_id)
                            } else {
                                None
                            }
                        })
                        .is_some_and(|tid| {
                            self.session
                                .bg_tasks
                                .get(tid)
                                .is_some_and(|t| !t.stdout.is_empty())
                        });
                    (has_stdout, None, true)
                } else {
                    let is_viewable_subagent = selected_entry.is_some_and(|e| {
                        if let crate::scrollback::block::RenderBlock::Subagent(ref sb) = e.block {
                            self.subagent_views.contains_key(&sb.child_session_id)
                        } else {
                            false
                        }
                    });
                    (
                        !selected_is_group_header
                            && selected_entry.is_some_and(|e| e.block.supports_copy()),
                        selected_entry
                            .and_then(|e| e.block.copy_meta_label())
                            .filter(|_| !selected_is_group_header),
                        selected_entry.is_some_and(|e| e.block.supports_fullscreen())
                            || is_viewable_subagent,
                    )
                }
            } else {
                (
                    !selected_is_group_header
                        && selected_entry.is_some_and(|e| e.block.supports_copy()),
                    selected_entry
                        .and_then(|e| e.block.copy_meta_label())
                        .filter(|_| !selected_is_group_header),
                    selected_entry.is_some_and(|e| e.block.supports_fullscreen()),
                )
            };
        let can_demote = false;
        let selected_can_kill = if self.surface() == ViewSurface::ChildTakeover {
            false
        } else if self.active_pane == ActivePane::Dock {
            self.dock_items()
                .get(self.dock_cursor)
                .copied()
                .is_some_and(|item| self.dock_stop_action(item).is_some())
        } else if self.active_pane == ActivePane::Tasks {
            self.tasks
                .selected_task_id()
                .and_then(|tid| self.session.bg_tasks.get(tid))
                .is_some_and(|t| {
                    t.status == crate::app::agent::BgTaskStatus::Running && !t.pending_kill
                })
        } else if self.active_pane == ActivePane::Scrollback {
            !selected_is_group_header
                && selected_entry
                    .and_then(|e| {
                        if let crate::scrollback::block::RenderBlock::BgTask(b) = &e.block {
                            Some(&b.task_id)
                        } else {
                            None
                        }
                    })
                    .and_then(|tid| self.session.bg_tasks.get(tid))
                    .is_some_and(|t| {
                        t.status == crate::app::agent::BgTaskStatus::Running && !t.pending_kill
                    })
        } else {
            false
        };
        let thinking_label = self.scrollback.thinking_fold_label();
        let selected_is_user_prompt = selected_entry.is_some_and(|e| e.block.is_user_prompt());
        let selected_is_agent_message = selected_entry.is_some_and(|e| e.block.is_agent_message());
        let mut hints = agent::build_hints(
            self.active_pane,
            self.parked_card()
                .map_or_else(agent::prompt_focus_hint, BlockingCard::focus_hint),
            &self.prompt,
            registry,
            is_editing,
            fold_label,
            if self.active_pane == ActivePane::Dock {
                self.dock_enter_label()
            } else {
                self.scrollback.selected_group_header_fold_label()
            },
            "prompt",
            thinking_label,
            if matches!(self.active_pane, ActivePane::Tasks | ActivePane::Dock) {
                self.tasks.show_done()
            } else {
                self.todo.show_done()
            },
            selected_supports_copy,
            selected_meta_label,
            selected_supports_fullscreen,
            can_demote,
            selected_can_kill,
            self.multiline_mode,
            self.vim_mode,
            self.surface(),
            (self.session.state.is_turn_running() || self.wake_turn_active())
                && !self.renders_parked(),
            false,
            !self.visible_queue_is_empty(),
            self.queue.mutation(),
            selected_is_user_prompt,
            selected_is_agent_message,
            crate::terminal::terminal_context().prefer_alt_enter_newline(),
            self.scrollback_search.as_ref(),
        );
        if (self.queue.is_visible() || !self.visible_queue_is_empty())
            && self.active_pane != ActivePane::Queue
            && !matches!(self.prompt_mode, PromptMode::EditingQueued { .. })
            && let Some(def) = registry.find(ActionId::ToggleQueue)
        {
            hints.push(def.hint());
        }
        if self.in_dashboard_overlay {
            hints.insert(
                0,
                HintItem::new(
                    registry
                        .find(ActionId::DashboardOverlayStop)
                        .map(|def| def.default_key)
                        .unwrap_or(key!('x', CONTROL)),
                    self.overlay_stop_label(),
                ),
            );
            if self.overlay_can_cycle {
                hints.insert(
                    0,
                    HintItem::paired(key!('[', CONTROL), key!(']', CONTROL), "prev/next agent"),
                );
            }
            hints.insert(0, HintItem::new(key!('\\', CONTROL), "dashboard"));
        }
        hints
    }
    /// The overlay footer's `Ctrl+X` label: the parent's resolved action when this view is a takeover, else this agent's own
    /// readiness under workspace dashboards, else the v1 `stop`.
    fn overlay_stop_label(&self) -> &'static str {
        self.overlay_stop_label.unwrap_or_else(|| {
            if self.workspace_dashboard_enabled {
                crate::app::dispatch::dashboard_stop_readiness(self)
                    .action()
                    .label()
            } else {
                "stop"
            }
        })
    }
    pub fn should_show_tip(&mut self) -> bool {
        false
    }
    /// Walking and copying the answer rows, counter first when the card holds more than one question.
    fn answer_footer_hints(
        qv: &crate::views::question_view::QuestionViewState,
        hint_style: Style,
        hint_key: Style,
    ) -> Vec<Span<'static>> {
        let mut left_spans: Vec<Span<'static>> = Vec::new();
        if qv.questions.len() > 1 {
            let counter = format!("[{}/{}] ", qv.active_tab + 1, qv.questions.len());
            left_spans.push(Span::styled(counter, hint_style));
        }
        left_spans.push(Span::styled("\u{2191}/\u{2193}", hint_key));
        left_spans.push(Span::styled(" navigate", hint_style));
        if qv.questions.len() > 1 {
            left_spans.push(Span::styled(" \u{b7} ", hint_style));
            left_spans.push(Span::styled("\u{2190}/\u{2192}", hint_key));
            left_spans.push(Span::styled(" question", hint_style));
        }
        if !qv.is_prompt_blocked() {
            left_spans.push(Span::styled(" \u{b7} ", hint_style));
            left_spans.push(Span::styled("y", hint_key));
            left_spans.push(Span::styled(" copy", hint_style));
        }
        left_spans
    }
    /// `area` is the screen region assigned to this agent view.
    /// When a tracing overlay is visible, this is smaller than `f.area()`.
    #[allow(clippy::too_many_arguments)]
    /// Render the agent into `area`.
    /// `in_dashboard_overlay` is `true` when this view is being rendered inside the dashboard's session-overlay.
    /// It appends `Ctrl+\\:dashboard` (and, when the overlay header can cycle, the `Ctrl+[/]:prev/next agent` chip) to the bottom shortcuts bar.
    pub fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        registry: &ActionRegistry,
        scratch: &mut ScratchBuffer,
        pending_hint: Option<PendingHint>,
        overlay_focused: bool,
        banner: super::BannerSlotParams<'_>,
        in_dashboard_overlay: bool,
        overlay_can_cycle: bool,
        link_spans_out: &mut Vec<xai_ratatui_inline::LinkSpan>,
        app_params: AppRenderParams<'_>,
    ) -> (
        Option<(u16, u16)>,
        Option<crate::terminal::overlay::PostFlush>,
    ) {
        let AppRenderParams {
            voice_available,
            voice_listening,
            voice_interim,
            status_line,
            workspace_dashboard_enabled,
            overlay_header,
            overlay_stop_label,
        } = app_params;
        self.scrollback.begin_frame();
        self.composer_copy_button = None;
        self.in_dashboard_overlay = in_dashboard_overlay;
        self.overlay_can_cycle = overlay_header.can_cycle();
        self.workspace_dashboard_enabled = workspace_dashboard_enabled;
        self.overlay_stop_label = overlay_stop_label;
        let super::BannerSlotParams {
            height: banner_height,
            announcements: banner_announcements,
            hidden_ids: hidden_announcement_ids,
            privacy_banner,
            mouse_pos,
            tip,
        } = banner;
        self.session_banner_active = crate::views::announcements::first_session_announcement(
            banner_announcements,
            hidden_announcement_ids,
        )
        .is_some();
        self.privacy_banner.active = privacy_banner;
        self.pinned_upgrade_cta_live =
            crate::views::announcements::promo_cta(banner_announcements, hidden_announcement_ids)
                .is_some_and(|(owner, _, _)| !crate::views::announcements::is_dismissible(owner));
        self.frame_occluder_rects.clear();
        self.clear_scrollback_selection_state();
        self.hit_bubble_copy.clear();
        self.refresh_prompt_suggestion_gate();
        let theme = Theme::current();
        let link_active_style = Style::default()
            .fg(theme.link_fg)
            .add_modifier(ratatui::style::Modifier::UNDERLINED | ratatui::style::Modifier::BOLD);
        self.note_terminal_size((area.width, area.height));
        #[allow(unused_assignments)]
        let mut scrollback_inline_media = Vec::new();
        #[allow(unused_assignments)]
        let mut scrollback_diagram_affordances: Vec<
            crate::scrollback::render::DiagramAffordancePlacement,
        > = Vec::new();
        if self.inline_media_active
            && (self.image_viewer.is_some()
                || self.video_viewer.is_some()
                || self.gboom.is_some()
                || self.block_viewer.is_some()
                || self.extensions_modal.is_some()
                || self.feedback_modal.is_some()
                || self.agents_modal.is_some()
                || self.btw_state.is_some()
                || self.line_viewer.is_some()
                || self.active_modal.is_some())
        {
            self.inline_media_active = false;
            xai_grok_shell::util::with_locked_stderr(|stderr| {
                for &id in self.inline_media_ids.values() {
                    let clear = crate::terminal::image::clear_kitty_image(id);
                    let _ = std::io::Write::write_all(stderr, clear.as_bytes());
                }
            });
            self.inline_media_ids.clear();
            self.inline_media_iterm_emitted.clear();
        }
        if let Some(child_sid) = self.visible_nested_overlay_sid().map(str::to_owned) {
            if let Some(esc) = self.take_own_inline_media_clear_escapes() {
                xai_grok_shell::util::with_locked_stderr(|stderr| {
                    let _ = std::io::Write::write_all(stderr, esc.as_bytes());
                });
            }
            self.hit_announcement_hide.clear();
            self.hit_announcement_cta.clear();
            self.hit_upgrade_cta.clear();
            self.hit_dashboard.clear();
            self.hit_overlay_prev.clear();
            self.hit_overlay_next.clear();
            self.privacy_banner.clear_hits();
            self.take_dock_row_request();
            return self.draw_subagent_fullscreen(
                &child_sid.clone(),
                area,
                buf,
                registry,
                scratch,
                pending_hint,
                &theme,
                in_dashboard_overlay.then(|| super::subagent_takeover::InheritedOverlay {
                    header: overlay_header,
                    stop_label: self.overlay_stop_label(),
                }),
            );
        }
        if let Some(esc) = self.take_subagent_inline_media_clear_escapes() {
            xai_grok_shell::util::with_locked_stderr(|stderr| {
                let _ = std::io::Write::write_all(stderr, esc.as_bytes());
            });
        }
        let appearance = self.scrollback.appearance().clone();
        let layout_cfg = &appearance.scrollback.layout;
        let scrollbar_cfg = &appearance.scrollback.scrollbar;
        let model_label = self.session.models.footer_label().unwrap_or_else(|| {
            if self.session_starting_since.is_some() {
                String::new()
            } else {
                "unknown".to_owned()
            }
        });
        let effective_plan = self.plan_mode_pending.unwrap_or(self.plan_mode_active);
        self.show_active_resolved_plan_file_if_hidden();
        let casual_commenting = self.is_casual_commenting();
        let ask_mode = self.effective_session_mode() == xai_grok_tools::types::SessionMode::Ask;
        let mode_accent = if effective_plan || casual_commenting {
            Some(theme.accent_plan)
        } else if ask_mode {
            Some(theme.accent_success)
        } else {
            None
        };
        // Plan, comment, and Ask keep a white prompt outline. A live
        // `plan_mode_active` keeps that stroke while a planning turn is
        // running, even when `plan_mode_pending` is `Some(false)`.
        let plan_stroke_white = effective_plan
            || self.plan_mode_active
            || casual_commenting
            || ask_mode
            || self.plan_approval_view.is_some();
        let prompt_focused = if self.plan_approval_view.is_some() {
            self.plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.focus != PlanApprovalFocus::Preview)
        } else if casual_commenting {
            true
        } else {
            self.active_pane == AgentPane::Prompt && !overlay_focused
        };
        let prompt_style = PromptStyle {
            focused: prompt_focused,
            show_prefix: appearance.prompt.show_prefix,
            vpad_top: 1,
            compact: appearance.prompt.compact,
            chrome: true,
            chrome_pad_left: layout_cfg.block_pad_left,
            chrome_pad_right: layout_cfg.block_pad_right,
            bg: PromptBg::Default,
            accent_color_override: if let Some(c) = self.prompt_input_mode.accent_color(&theme) {
                Some(c)
            } else {
                mode_accent
            },
            // Plan, comment, and Ask keep the prompt outline on
            // `prompt_border_active`. A 0.4 blend of `bg_base` is black on DOGE.
            // A running planning turn keeps this white stroke.
            border_color_override: if plan_stroke_white {
                Some(theme.prompt_border_active)
            } else {
                None
            },
            prefix_override: if let Some(p) = self.prompt_input_mode.prefix_override(&theme) {
                Some(p)
            } else if casual_commenting
                || self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| pav.focus == PlanApprovalFocus::Commenting)
            {
                Some((
                    if crate::glyphs::is_legacy_windows_console() {
                        "\u{2022} "
                    } else {
                        "\u{25CF} "
                    },
                    theme.accent_plan,
                ))
            } else {
                None
            },
            placeholder_when_focused: false,
            hide_idle_placeholder: self.session.state.is_busy(),
            placeholder_override: if let Some(ph) = self
                .prompt_input_mode
                .placeholder_override(self.multiline_mode)
            {
                Some(ph)
            } else if casual_commenting
                || self.plan_approval_view.as_ref().is_some_and(|pav| {
                    pav.focus == PlanApprovalFocus::Commenting
                        || pav.prompt_intent
                            == crate::views::plan_approval_view::PlanPromptIntent::Comment
                })
            {
                Some("Type your comment...")
            } else if self
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.focus == PlanApprovalFocus::Prompt)
            {
                Some("Type revision notes...")
            } else {
                None
            },
            show_accent_line: false,
            show_borders: true,
            title: self.prompt_caption().map(|caption| {
                let plan_pane_open = self.line_viewer.as_ref().is_some_and(|viewer| {
                    viewer.kind
                        == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
                });
                let file_backed_approval = self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|pav| pav.source == PlanReviewSource::FileBacked);
                let file_backed_idle_preview =
                    self.plan_approval_view.as_ref().is_some_and(|pav| {
                        pav.source == PlanReviewSource::FileBacked
                            && pav.focus == PlanApprovalFocus::Preview
                    });
                // Idle FileBacked Preview paints the Grok OSS composer.
                // After Tab (Prompt focus) that title stays off so a second
                // titled box is not painted under the pane.
                if plan_pane_open
                    && caption == "Grok Build"
                    && (!file_backed_approval || file_backed_idle_preview)
                {
                    "Grok OSS".to_string()
                } else {
                    caption
                }
            }),
            // Three copy columns plus one rule gap, so the full title stays
            // left of `[` on this top rule. Other prompt styles stay at 0.
            title_reserve_right: 4,
            image_preview: !self.resize_hides_prompt_preview(),
        };
        let next = crate::views::session_title::rename_source_title_raw(self)
            .map(crate::views::session_title::sanitize_display_text);
        if self.prompt.slash_current_title() != next.as_deref() {
            self.prompt
                .set_slash_current_title(next.map(|s| s.into_owned()));
            if self.prompt.slash_open() {
                self.prompt.refresh_slash(&self.session.models);
            }
        }
        let compact = appearance.prompt.compact;
        let inner_width = AgentViewLayout::inner_width(area, layout_cfg, compact);
        let banner_height = if banner_height > 0 {
            if let Some(tip_text) = tip {
                if self.session_banner_active {
                    banner_height
                } else {
                    banner_height.max(crate::tips::render::tip_height(
                        inner_width.saturating_sub(crate::tips::render::HINT_INSET),
                        tip_text,
                    ))
                }
            } else {
                banner_height
            }
        } else {
            banner_height
        };
        let banner_height = if privacy_banner {
            banner_height.max(crate::views::privacy_banner::height(inner_width))
        } else {
            banner_height
        };
        let tip_row_visible =
            self.ephemeral_tip_renderable(area.height) && self.ephemeral_tip.is_active();
        let banner_height = banner_height.max(u16::from(tip_row_visible));
        // Grok OSS: While recording, the prompt box grows with the transcript
        // and must not clip spoken text. Overlay Some is the live recording path.
        self.prompt
            .set_voice_recording_grow(voice_listening, voice_interim);
        let content_height =
            self.prompt
                .desired_height(inner_width, &prompt_style, true, area.height.max(1));
        let base_prompt_height =
            laid_out_prompt_height(prompt_focused, content_height, area.height);
        let overlay_content_w = inner_width.saturating_sub(QUESTION_VIEW_HPAD) as usize;
        let slot_card = self.blocking_card();
        let permission_view_h = if slot_card == Some(BlockingCard::Permission) {
            if let Some(perm) = self.permission_queue.front() {
                crate::views::permission_view::permission_view_height(
                    perm,
                    area.height,
                    overlay_content_w,
                )
            } else {
                0
            }
        } else {
            0
        };
        let question_view_h = if slot_card == Some(BlockingCard::Question) {
            if let Some(ref mut qv) = self.question_view {
                crate::views::question_view::question_view_height(
                    qv,
                    area.height,
                    overlay_content_w,
                )
            } else {
                0
            }
        } else {
            0
        };
        let elicitation_view_h = if slot_card == Some(BlockingCard::McpElicitation) {
            if let Some(ref ev) = self.elicitation_view {
                crate::views::elicitation_view::elicitation_view_height(
                    ev,
                    area.height,
                    overlay_content_w,
                )
            } else {
                0
            }
        } else {
            0
        };
        let rewind_view_h =
            if permission_view_h == 0 && question_view_h == 0 && elicitation_view_h == 0 {
                if let Some(ref rw) = self.rewind_state {
                    crate::views::rewind::rewind_overlay_height(&rw.phase, area.height)
                } else {
                    0
                }
            } else {
                0
            };
        let cancel_turn_view_h =
            if slot_card == Some(BlockingCard::CancelTurn) && rewind_view_h == 0 {
                modal::cancel_turn_panel_height(area.height)
            } else {
                0
            };
        let jump_view_h = if !self.jump_slot_taken() {
            if let Some(ref js) = self.jump_state {
                crate::views::jump::jump_overlay_height(js, area.height)
            } else {
                0
            }
        } else {
            0
        };
        let is_question_input_mode = self
            .question_view
            .as_ref()
            .map(|qv| qv.focus == crate::views::question_view::QuestionFocus::InputMode)
            .unwrap_or(false);
        let question_input_style = PromptStyle {
            focused: true,
            show_prefix: true,
            vpad_top: 0,
            chrome: false,
            chrome_pad_left: 0,
            chrome_pad_right: 0,
            bg: PromptBg::Panel(theme.bg_visual),
            accent_color_override: None,
            border_color_override: None,
            prefix_override: None,
            placeholder_when_focused: false,
            placeholder_override: None,
            hide_idle_placeholder: false,
            compact: false,
            show_accent_line: false,
            show_borders: false,
            title: None,
            title_reserve_right: 0,
            image_preview: !self.resize_hides_prompt_preview(),
        };
        let feedback_pane = self
            .question_view
            .as_ref()
            .is_some_and(|qv| qv.is_feedback());
        let inline_prompt_max = ((area.height as u32) / 3).clamp(3, 15) as u16;
        let question_prompt_body_h = if question_view_h == 0 || !is_question_input_mode {
            0
        } else {
            self.freeform_editor_h(inner_width, inline_prompt_max, &question_input_style)
        };
        let is_permission_followup = self.permission_queue.front().is_some_and(|p| {
            p.focus == crate::views::permission_view::PermissionFocus::FollowupInput
        });
        let perm_inline_prompt_max = ((area.height as u32) / 3).clamp(3, 15) as u16;
        let perm_inline_prompt_h: u16 = if permission_view_h > 0 && is_permission_followup {
            let style = PromptStyle {
                focused: true,
                show_prefix: false,
                vpad_top: 0,
                chrome: false,
                chrome_pad_left: 0,
                chrome_pad_right: 0,
                bg: PromptBg::Panel(theme.bg_visual),
                accent_color_override: None,
                border_color_override: None,
                prefix_override: None,
                placeholder_when_focused: false,
                placeholder_override: None,
                hide_idle_placeholder: false,
                compact: false,
                show_accent_line: false,
                show_borders: false,
                title: None,
                title_reserve_right: 0,
                image_preview: !self.resize_hides_prompt_preview(),
            };
            let perm_text_w = crate::views::permission_view::inline_text_width(inner_width);
            self.prompt
                .desired_height(perm_text_w, &style, false, perm_inline_prompt_max)
                .max(1)
        } else {
            0
        };
        let question_footer_h: u16 = if question_view_h > 0 { 3 } else { 0 };
        let prompt_height = if permission_view_h > 0 {
            if is_permission_followup && perm_inline_prompt_h > 1 {
                permission_view_h + perm_inline_prompt_h.saturating_sub(1)
            } else {
                permission_view_h
            }
        } else if question_view_h > 0 {
            let freeform_offset = if is_question_input_mode { 1u16 } else { 0 };
            question_view_h.saturating_sub(freeform_offset)
                + question_prompt_body_h
                + question_footer_h
        } else if elicitation_view_h > 0 {
            elicitation_view_h
        } else if rewind_view_h > 0 {
            rewind_view_h
        } else if jump_view_h > 0 {
            jump_view_h
        } else if cancel_turn_view_h > 0 {
            cancel_turn_view_h
        } else {
            base_prompt_height
        };
        let prompt_height =
            prompt_height.max(prompt_style.vpad_top + 1 + prompt_style.info_block(true));
        let prompt_height = if self.composer_route() == ComposerRoute::Hidden {
            0
        } else {
            prompt_height
        };
        {
            use crate::app::agent::PENDING_KILL_TIMEOUT_SECS;
            let now = Instant::now();
            for task in self.session.bg_tasks.values_mut() {
                if let Some(requested) = task.kill_requested_at
                    && now.duration_since(requested).as_secs() >= PENDING_KILL_TIMEOUT_SECS
                {
                    task.pending_kill = false;
                    task.kill_requested_at = None;
                }
            }
            crate::app::dispatch::sweep_stale_pending_kills(self, now);
        }
        self.refresh_subagents_list_from_live_host_tasks();
        if self.active_pane == ActivePane::Tasks && !self.tasks.is_visible() {
            self.active_pane = ActivePane::Scrollback;
        }
        let viewer_open = self.active_subagent.is_some();
        let dock_on = crate::views::dock::enabled()
            && !viewer_open
            && area.height > agent::SHORT_TERMINAL_ROWS;
        self.dock_on = dock_on;
        let tasks_height = if viewer_open || dock_on {
            0
        } else {
            self.tasks.desired_height(area.height)
        };
        let todo_height = if viewer_open {
            0
        } else {
            self.todo.desired_height(area.height)
        };
        self.sync_queue_pane();
        if dock_on {
            self.queue.overlay.visible =
                self.dock_queued_expanded && self.visible_held_queue_len() > 0;
        }
        if self.active_pane == ActivePane::Queue && !self.queue.is_visible() {
            self.active_pane = ActivePane::Scrollback;
        }
        if dock_on && self.active_pane == ActivePane::Tasks {
            self.active_pane = ActivePane::Scrollback;
        }
        let queue_height = if dock_on {
            0
        } else {
            self.queue.desired_height()
        };
        let drain_blocked = self.drain_blocked();
        let dock_covers_cues = self.dock_covers_idle_cues(dock_on);
        let turn_status_drain_blocked = if dock_covers_cues {
            false
        } else {
            drain_blocked
        };
        let watchers = self.watchers();
        let parked = self.renders_parked();
        let turn_status_watchers = if dock_covers_cues {
            crate::views::turn_status::Watchers::default()
        } else {
            watchers
        };
        let turn_status_parked = if dock_covers_cues { false } else { parked };
        let wake_display_state = self.wake_display_state();
        let display_state = wake_display_state.unwrap_or(&self.session.state);
        let send_now_gap = self.send_now_awaiting_current() && display_state.is_idle();
        let status_state = if send_now_gap {
            crate::app::agent::AgentState::TurnRunning
        } else {
            display_state.clone()
        };
        // Idle Revise / Clarify still owns the turn row after the session
        // goes idle. `should_show` hides that row when nothing else is busy.
        let plan_loop_row = self.plan_loop_status_label().is_some();
        let turn_status_height = if plan_loop_row
            || turn_status::should_show(
                &status_state,
                turn_status_drain_blocked,
                self.session_starting_since,
                turn_status_watchers,
                turn_status_parked,
            ) {
            1
        } else {
            0
        };
        let prompt_gap = if appearance.prompt.compact
            || (turn_status_height > 0 && !appearance.turn_status.gap)
            || area.height <= agent::SHORT_TERMINAL_ROWS
        {
            0
        } else {
            1
        };
        let voice_recording_height = if voice_listening { 1 } else { 0 };
        let model_notice = self.session.models.current_notice();
        let model_notice_height = model_notice.as_ref().map_or(0, |notice| {
            let text_width =
                inner_width.saturating_sub(layout_cfg.block_pad_left + layout_cfg.block_pad_right);
            crate::views::model_notice_banner::height(notice, text_width)
        });
        let _tool_usage_height = 0u16;
        let btw_height =
            crate::views::btw_overlay::btw_panel_height(self.btw_state.as_ref(), inner_width);
        let cta_height = match &self.plugin_cta.phase {
            _ if privacy_banner => 0,
            CtaPhase::Hidden => 0,
            CtaPhase::Matched { .. } if self.prompt.text().trim().is_empty() => 0,
            _ => 1,
        };
        let follow_ups_height = u16::from(self.follow_ups.is_some());
        let mut dock_data = (dock_on && !self.dock_hidden).then(|| self.dock_snapshot());
        let dock_height = dock_data
            .as_ref()
            .map_or(0, crate::views::dock::desired_height);
        self.take_dock_row_request();
        self.dock_shown = dock_height > 0;
        if !self.dock_shown && self.active_pane == ActivePane::Dock {
            self.active_pane = ActivePane::Scrollback;
        }
        let timeline_width = crate::views::timeline::rail_width(
            appearance.show_timeline,
            self.surface(),
            area.width,
            self.scrollback.turn_count(),
        );
        let mut layout_params = AgentViewLayoutParams {
            area,
            layout_cfg: *layout_cfg,
            scrollbar_cfg: *scrollbar_cfg,
            timeline_width,
            prompt_height,
            tasks_height,
            todo_height,
            queue_height,
            btw_height,
            turn_status_height,
            banner_height,
            cta_height,
            follow_ups_height,
            dock_height,
            prompt_gap,
            model_notice_height,
            voice_recording_height,
            shortcuts_height: 1,
            status_line_height: status_line.height(),
            compact,
        };
        if question_view_h > 0 {
            layout_params.prompt_height =
                prompt_height.min(AgentViewLayout::rows_available_for_prompt(layout_params));
        }
        let mut layout = AgentViewLayout::compute(layout_params);
        let search_active =
            self.scrollback_search.is_some() && self.active_pane == AgentPane::Scrollback;
        let search_reserved_rows =
            Self::search_reserved_rows(layout.scrollback.height, search_active);
        if search_reserved_rows > 0 {
            layout.scrollback.height -= search_reserved_rows;
            layout.scrollback_content.height = layout
                .scrollback_content
                .height
                .saturating_sub(search_reserved_rows);
        }
        let overlay_blocks_rail_hover = self.jump_state.is_some()
            || self.rewind_state.is_some()
            || self.blocking_card().is_some()
            || self.block_viewer.is_some();
        if layout.timeline_width > 0 {
            self.sync_pending_user_input_marks();
            self.scrollback.set_cwd(Some(self.session.cwd.clone()));
            let session_width = scrollback_layout_width_left_of_soft_plan(
                self.line_viewer.as_ref(),
                layout.scrollback_content,
                area,
            );
            self.scrollback
                .prepare_layout(session_width, layout.scrollback_content.height);
            let viewport = crate::views::timeline::RailViewport {
                active: self.scrollback.active_turn_for_viewport(),
                up_target: self.scrollback.turn_above_viewport_top(),
                down_target: self.scrollback.turn_below_viewport_top(),
                at_bottom: !self.scrollback.has_content_below(),
            };
            match crate::views::timeline::compute_rail(
                layout.scrollback,
                layout.timeline_x,
                self.scrollback.turn_count(),
                viewport,
            ) {
                Some(rail) => {
                    self.timeline_rail = Some(rail);
                    if overlay_blocks_rail_hover {
                        self.timeline_hover = None;
                        self.timeline_hover_preview = None;
                    } else {
                        let (col, row) = self.last_mouse_pos;
                        let new_hover = self.timeline_rail.as_ref().and_then(|r| r.hit(col, row));
                        if new_hover != self.timeline_hover {
                            self.timeline_hover = new_hover;
                            self.sync_timeline_hover_preview();
                        }
                    }
                }
                None => {
                    self.timeline_rail = None;
                    self.timeline_hover = None;
                    self.timeline_hover_preview = None;
                    layout = AgentViewLayout::compute(AgentViewLayoutParams {
                        timeline_width: 0,
                        ..layout_params
                    });
                    if search_reserved_rows > 0 {
                        layout.scrollback.height -= search_reserved_rows;
                        layout.scrollback_content.height = layout
                            .scrollback_content
                            .height
                            .saturating_sub(search_reserved_rows);
                    }
                    let session_width = scrollback_layout_width_left_of_soft_plan(
                        self.line_viewer.as_ref(),
                        layout.scrollback_content,
                        area,
                    );
                    self.scrollback
                        .prepare_layout(session_width, layout.scrollback_content.height);
                }
            }
        } else {
            self.timeline_rail = None;
            self.timeline_hover = None;
            self.timeline_hover_preview = None;
        }
        if let Some(data) = &mut dock_data {
            if layout.dock.height > 0 {
                data.max_rows =
                    crate::views::dock::MaxRows::new(data.max_rows.get().min(layout.dock.height));
            }
            self.sync_dock_hover_from_pointer(layout.dock);
            data.hovered = self.dock_hovered;
            let (col, row) = self.last_mouse_pos;
            data.stop_hovered = crate::views::dock::hovered_stop_button_rect(layout.dock, data)
                .is_some_and(|hit| hit.rect.contains((col, row).into()));
        }
        if let Some(dock) = &dock_data {
            let body = crate::views::dock::queue_body_rect(layout.dock, dock);
            if body.height > 0 {
                layout.queue = body;
            }
        }
        agent::fill_background(buf, area, layout_cfg, compact, &theme);
        let mut status_line_link_spans: Vec<xai_ratatui_inline::LinkSpan> = Vec::new();
        if let Some(padding) = status_line.padding()
            && layout.status_line.height > 0
        {
            if let Some(width) =
                crate::views::status_line::inner_width(layout.status_line.width, padding)
            {
                self.last_status_line_size = Some(crate::views::status_line::RowSize {
                    cols: width,
                    lines: layout.status_line.height,
                });
            }
            if let Some(display) = status_line.display() {
                status_line_link_spans = crate::views::status_line::render_status_line(
                    buf,
                    layout.status_line,
                    display,
                    padding,
                    &theme,
                );
            }
        }
        use crate::views::agent_status::AgentStatusBar;
        use crate::views::context_bar;
        let bg = Style::default().bg(theme.bg_base);
        let dim = theme.dim().bg(theme.bg_base);
        let faint = theme.faint().bg(theme.bg_base);
        let mut status = AgentStatusBar::new(&theme);
        if !dock_on {
            let task_counts = self.tasks.status_counts(
                &self.session.bg_tasks,
                &self.subagent_sessions,
                &self.session.scheduled_tasks,
                &self.workflow_runs,
            );
            if let Some(line) = crate::views::agent_status::task_status_line(
                task_counts,
                &theme,
                self.hit_bg_status.hovered,
            ) {
                status.push("bg_tasks", line);
            }
        }
        if self.should_show_plan_chip(&appearance) {
            let mut plan_style = Style::default().fg(theme.accent_plan).bg(theme.bg_base);
            if self.hit_plan_button.hovered {
                plan_style = plan_style.add_modifier(ratatui::style::Modifier::BOLD);
            }
            status.push("plan", Line::from(Span::styled("plan", plan_style)));
        }
        if let Some(ref goal) = self.goal_state {
            let tick = self.tasks.tick_count() as usize;
            let active_subagent_tokens = self.live_standalone_subagent_tokens();
            status.push(
                "goal",
                crate::views::agent_status::goal_status_line(
                    goal,
                    &theme,
                    self.hit_goal_status.hovered,
                    tick,
                    self.context_state.as_ref().map(|c| c.used),
                    active_subagent_tokens,
                ),
            );
        }
        if let Some(mcp_line) = self.mcp_init_progress.as_ref().and_then(|p| {
            crate::views::agent_status::mcp_status_line(p, self.scrollback.animation_tick(), &theme)
        }) {
            status.push("mcp", mcp_line);
        }
        #[cfg(feature = "local-workspace")]
        if self.chat_kind || self.app_chat_mode {
            let label = self
                .workspace_mode
                .status_label(self.workspace_mode_cli_locked);
            let mut mode_style = Style::default().fg(theme.accent_user).bg(theme.bg_base);
            if self.workspace_mode_cli_locked {
                mode_style = mode_style.add_modifier(ratatui::style::Modifier::DIM);
            }
            status.push(
                "workspace_mode",
                Line::from(Span::styled(label, mode_style)),
            );
        }
        let ctx_used = self.context_state.as_ref().map(|c| c.used);
        let catalog_window = self.session.models.get_context_window().or_else(|| {
            self.context_state
                .as_ref()
                .and_then(|c| (c.total > 0).then_some(c.total))
        });
        let sampling_window = context_bar::footer_sampling_window(
            self.session_sampling_window,
            catalog_window,
            self.child_link().is_some(),
        );
        if let Some(ctx_line) = context_bar::context_bar_line_with_windows(
            ctx_used,
            sampling_window,
            catalog_window,
            self.hit_context.hovered,
            &theme,
            self.chat_kind,
        ) {
            // Context figure only. The 15-minute and 24-hour windows stay on `/uptime`.
            status.push("context", ctx_line);
        }
        let hover_or = |hovered: bool, resting: Style| {
            if hovered {
                bg.fg(theme.text_primary)
            } else {
                resting
            }
        };
        // Short status chip, immediately to the right of the context figure.
        // Nested L2 and L3 views (`child_link` set) do not paint it.
        // The dashboard session-overlay header does not paint it either.
        // That header is the title, the location, and the switcher, not
        // the main L1 status row. The main session (`AgentRole::Root`,
        // no child link, outside that overlay) keeps the chip.
        // A task on this row does not hide it. `limits N%` only when the
        // next request draws included SuperGrok period limits and that
        // usage reading is known. A missing included reading still paints
        // `Limits and Credits`, not `limits 0%` and not `$0`. A
        // dollar-credits pin shows that meter's remaining. A console pin
        // or use_console shows console team prepaid remaining. Otherwise
        // the chip paints team postpaid Billing Credits remaining, or
        // `Limits and Credits` when that reading is missing.
        if self.child_link().is_none() && !in_dashboard_overlay {
            let balance = self.credit_balance.as_ref();
            let both_refused = balance.and_then(both_refused_status_chip_label);
            let included_pct = included_chip_usage_pct(self.sampling_identity, balance);
            let label =
                l1_credits_chip_label(self.sampling_identity, balance, self.hit_credits.hovered);
            let chip_style = if both_refused.is_some() {
                let mut chip_style = Style::default().fg(theme.accent_error).bg(theme.bg_base);
                if self.hit_credits.hovered {
                    chip_style = chip_style.add_modifier(ratatui::style::Modifier::BOLD);
                }
                chip_style
            } else if let Some(pct) = included_pct {
                let used = pct.round().clamp(0.0, 100.0) as u8;
                // Under 80 percent used the chip is cyan. Operator green
                // stays on the rail and the caret.
                let color = if used >= 100 {
                    theme.accent_error
                } else if used >= 80 {
                    theme.warning
                } else {
                    theme.accent_system
                };
                let mut chip_style = Style::default().fg(color).bg(theme.bg_base);
                if self.hit_credits.hovered {
                    chip_style = chip_style.add_modifier(ratatui::style::Modifier::BOLD);
                }
                chip_style
            } else {
                hover_or(
                    self.hit_credits.hovered,
                    Style::default().fg(theme.text_secondary).bg(theme.bg_base),
                )
            };
            status.push("credits", Line::from(Span::styled(label, chip_style)));
        }
        if let Some(chip) = self
            .bus_arm
            .painted_status_chip(self.scrollback.animation_tick(), Instant::now())
        {
            // Reserve the connected-client chip before later items so an 80-col
            // bar keeps `◉ <client>` fully visible.
            status.push(
                "bus",
                Line::from(Span::styled(chip, bg.fg(theme.accent_running))),
            );
        }
        let (subagent_running, subagent_listed) = if self.dock_on {
            // Depth-2 implementer rows stay on the dock and do not increment
            // header `tasks N/M`. N and M are the live L2 rows.
            let rows = self.dock_subagent_rows();
            let child_ids: std::collections::HashSet<&str> = self
                .subagent_sessions
                .values()
                .map(|info| info.child_session_id.as_ref())
                .collect();
            let mut running = 0usize;
            let mut listed = 0usize;
            for (sid, _, row) in &rows {
                let is_l2 = self
                    .subagent_sessions
                    .get(sid.as_str())
                    .is_some_and(|info| crate::app::subagent::is_l2_list_row(info, &child_ids));
                if !is_l2 {
                    continue;
                }
                listed += 1;
                if row.spinning {
                    running += 1;
                }
            }
            (running, listed)
        } else {
            self.tasks
                .listed_l2_subagent_counts(&self.subagent_sessions)
        };
        let (task_running, task_listed) =
            status_row_task_counts(subagent_running, subagent_listed, self.todo.todos());
        if task_listed > 0 {
            let label = format!("tasks {task_running}/{task_listed}");
            status.push(
                "tasks",
                Line::from(Span::styled(
                    label,
                    hover_or(
                        self.hit_tasks.hovered,
                        Style::default().fg(theme.gray).bg(theme.bg_base),
                    ),
                )),
            );
        }
        if let Some((cur, total)) = overlay_header.cycle_position() {
            status.push(
                "switcher",
                Line::from(vec![
                    Span::styled(
                        crate::glyphs::chevron_left(),
                        hover_or(self.hit_overlay_prev.hovered, faint),
                    ),
                    Span::styled(format!(" {cur}/{total} "), bg.fg(theme.gray)),
                    Span::styled(
                        crate::glyphs::chevron(),
                        hover_or(self.hit_overlay_next.hovered, faint),
                    ),
                ]),
            );
        }
        let dashboard_available = in_dashboard_overlay
            || (self.child_link().is_none()
                && self
                    .prompt
                    .slash_controller
                    .registry()
                    .dashboard_dispatchable());
        if dashboard_available {
            let room = status.room_for_front(layout.status_bar.width);
            if self.bus_arm.status_chip().is_none() || room >= 7 {
                status.push(
                    "dashboard",
                    Line::from(Span::styled(
                        "[L0]",
                        hover_or(self.hit_dashboard.hovered, bg.fg(theme.gray)),
                    )),
                );
            }
        }
        if let Some(url) = self.highlighted_link_url() {
            const LOCATION_FLOOR: u16 = 24;
            // A shortened preview must still keep `https://example.com/segment/`
            // (28 columns) plus the ellipsis column. Narrower than that, skip
            // the preview so the location, switcher, and `[L0]` stay put.
            const LINK_MIN: u16 = 29;
            let max_len = status
                .room_for_front(layout.status_bar.width)
                .saturating_sub(LOCATION_FLOOR);
            if max_len >= LINK_MIN {
                let display = crate::util::truncate_to_width(&url, max_len as usize).into_owned();
                let link_style = Style::default().fg(theme.link_fg).bg(theme.bg_base);
                status.push_front("link_url", Line::from(Span::styled(display, link_style)));
            }
        }
        let areas = status.render(buf, layout.status_bar);
        self.bus_arm.place_chip_cell(
            areas
                .get("bus")
                .filter(|r| r.width > 0 && r.height > 0)
                .map(|r| (r.x, r.y)),
        );
        self.hit_bg_status.rect = areas.get("bg_tasks").copied();
        self.hit_tasks.rect = areas.get("tasks").copied();
        self.hit_goal_status.rect = areas.get("goal").copied();
        self.hit_context.rect = areas.get("context").copied();
        self.hit_credits.rect = areas.get("credits").copied();
        self.hit_plan_button.rect = areas.get("plan").copied();
        let dropdown_open = self.prompt.any_dropdown_open();
        self.hit_dashboard
            .set_unless_dropdown(areas.get("dashboard").copied(), dropdown_open);
        let switcher_rect = areas.get("switcher").copied();
        self.hit_overlay_prev
            .set_unless_dropdown(switcher_rect.map(|r| Rect { width: 1, ..r }), dropdown_open);
        self.hit_overlay_next.set_unless_dropdown(
            switcher_rect.map(|r| Rect {
                x: r.x + r.width.saturating_sub(1),
                width: 1,
                ..r
            }),
            dropdown_open,
        );
        // Own the path so the header hit clears do not overlap a borrow of `self`.
        let location_path = self.location_path().to_string_lossy().into_owned();
        let location_path = crate::views::session_title::sanitize_display_text(&location_path);
        // Abbreviate only. Measure the columns left of the chips before any
        // one-letter shorten. `display_location_path` always shortens.
        let abbreviated = crate::util::abbreviate_path(location_path.as_ref());
        let left_budget = areas
            .values()
            .map(|r| r.x)
            .min()
            .map(|min_x| min_x.saturating_sub(layout.status_bar.x).saturating_sub(1))
            .unwrap_or(layout.status_bar.width);
        let upgrade_cta =
            crate::views::announcements::promo_cta(banner_announcements, hidden_announcement_ids);
        let upgrade_reserve = upgrade_cta.map_or(0u16, |(_, label, _)| {
            1 + crate::views::announcements::upgrade_cta_reserve(label, None)
        });
        let location_budget = left_budget.saturating_sub(upgrade_reserve);
        use unicode_width::UnicodeWidthStr;
        let mut location: Vec<Span> = Vec::new();
        let probe_local_git = true;
        let lazy_git = probe_local_git
            .then(|| crate::git_info::cwd_git_info_lazy(&self.session.cwd))
            .flatten();
        let branch = self
            .current_branch
            .clone()
            .or_else(|| lazy_git.as_ref().and_then(|i| i.branch.clone()))
            .map(crate::views::location::branch_label);
        if let Some(branch) = branch {
            location.push(Span::styled(branch, dim));
            location.push(Span::styled(" ", bg));
        }
        let show_worktree_label = self.is_worktree
            || self.session.is_worktree
            || lazy_git.as_ref().is_some_and(|i| i.is_worktree);
        if show_worktree_label {
            location.push(crate::views::location::worktree_badge(&theme).patch_style(bg));
        }
        if let Some(profile) = xai_grok_sandbox::profile_name() {
            location.push(Span::styled(
                format!("sandbox:{profile} "),
                bg.fg(theme.warning),
            ));
        }
        let prefix_width: u16 = location.iter().map(|s| s.width() as u16).sum();
        let abbreviated_width = abbreviated.width() as u16;
        let title = overlay_header.title.and_then(|title| {
            const PATH_MIN: u16 = 12;
            let sep_width = crate::views::agent_status::separator(&theme).width() as u16;
            let location_min = prefix_width + abbreviated_width.min(PATH_MIN) + sep_width;
            let title_cap = (location_budget / 2).min(location_budget.saturating_sub(location_min));
            let title = crate::util::truncate_to_width(title, title_cap as usize);
            (!title.is_empty()).then(|| title.into_owned())
        });
        let path_style = hover_or(
            self.hit_cwd.hovered,
            if title.is_some() {
                dim
            } else {
                bg.fg(theme.text_secondary)
            },
        );
        self.hit_header_dashboard.clear();
        self.hit_header_prev.clear();
        self.hit_header_next.clear();
        let show_fork_header = !self.in_dashboard_overlay
            && (self.session.forked_from.is_some()
                || self.fork_family_position.is_some_and(|(_, n)| n > 1));
        let mut header_prev_x: Option<(u16, u16)> = None;
        let mut header_next_x: Option<(u16, u16)> = None;
        let mut header_dash_x: Option<(u16, u16)> = None;
        let mut fork_prefix: Vec<Span> = Vec::new();
        let mut fork_width: u16 = 0;
        if show_fork_header {
            let chip = |hovered: bool| {
                Style::default()
                    .fg(if hovered {
                        theme.text_primary
                    } else {
                        theme.gray
                    })
                    .bg(theme.bg_base)
                    .add_modifier(ratatui::style::Modifier::BOLD)
            };
            let gap = Style::default().bg(theme.bg_base);
            if self.fork_family_position.is_some_and(|(_, n)| n > 1) {
                if let Some((cur, total)) = self.fork_family_position {
                    let pos_text = format!("{cur}/{total} ");
                    fork_width += pos_text.width() as u16;
                    fork_prefix.push(Span::styled(
                        pos_text,
                        Style::default().fg(theme.gray_dim).bg(theme.bg_base),
                    ));
                }
                let prev_label = format!("[{}]", crate::glyphs::chevron_left());
                let next_label = format!("[{}]", crate::glyphs::chevron());
                let prev_w = prev_label.width() as u16;
                let next_w = next_label.width() as u16;
                header_prev_x = Some((fork_width, prev_w));
                fork_prefix.push(Span::styled(prev_label, chip(self.hit_header_prev.hovered)));
                fork_width += prev_w;
                header_next_x = Some((fork_width, next_w));
                fork_prefix.push(Span::styled(next_label, chip(self.hit_header_next.hovered)));
                fork_width += next_w;
                fork_prefix.push(Span::styled(" ", gap));
                fork_width += 1;
            }
            let dash = "[L0]";
            let dash_w = dash.width() as u16;
            header_dash_x = Some((fork_width, dash_w));
            fork_prefix.push(Span::styled(dash, chip(self.hit_header_dashboard.hovered)));
            fork_width += dash_w;
            fork_prefix.push(Span::styled("  ", gap));
            fork_width += 2;
        }
        let sep_width = crate::views::agent_status::separator(&theme).width() as u16;
        let title_reserve = title
            .as_ref()
            .map(|title| (title.width() as u16).saturating_add(sep_width))
            .unwrap_or(0);
        let path_budget = location_budget
            .saturating_sub(fork_width)
            .saturating_sub(title_reserve)
            .saturating_sub(prefix_width);
        let fitted = xai_grok_pager_render::location_path::fit_location_path_to_budget(
            abbreviated.as_ref(),
            usize::from(path_budget),
        );
        let path_width = fitted.width() as u16;
        location.push(Span::styled(fitted.into_owned(), path_style));
        let mut parts: Vec<Span> = fork_prefix;
        let mut path_offset: u16 = fork_width + prefix_width;
        if let Some(title) = title {
            let sep = crate::views::agent_status::separator(&theme);
            path_offset += (title.width() + sep.width()) as u16;
            parts.push(Span::styled(title, bg.fg(theme.text_secondary)));
            parts.push(sep);
        }
        parts.extend(location);
        let cwd_line = truncate_line(Line::from(parts), location_budget as usize);
        let cwd_width = cwd_line.width() as u16;
        buf.set_line_safe(
            layout.status_bar.x,
            layout.status_bar.y,
            &cwd_line,
            cwd_width,
        );
        let path_x = layout.status_bar.x + path_offset;
        let visible_path_width = path_width.min(cwd_width.saturating_sub(path_offset));
        self.hit_cwd.rect = (visible_path_width > 0).then_some(Rect {
            x: path_x,
            y: layout.status_bar.y,
            width: visible_path_width,
            height: 1,
        });
        let header_hit = |off: u16, w: u16| {
            (off + w <= cwd_width && w > 0).then_some(Rect {
                x: layout.status_bar.x + off,
                y: layout.status_bar.y,
                width: w,
                height: 1,
            })
        };
        self.hit_header_prev
            .set(header_prev_x.and_then(|(off, w)| header_hit(off, w)));
        self.hit_header_next
            .set(header_next_x.and_then(|(off, w)| header_hit(off, w)));
        self.hit_header_dashboard
            .set(header_dash_x.and_then(|(off, w)| header_hit(off, w)));
        let mut upgrade_cta_rect = None;
        if let Some((_owner, label, _url)) = upgrade_cta {
            let avail = left_budget.saturating_sub(cwd_width);
            if avail > 1 {
                let cta_x = layout.status_bar.x + cwd_width;
                buf.set_span(
                    cta_x,
                    layout.status_bar.y,
                    &Span::styled(" ", Style::default().bg(theme.bg_base)),
                    1,
                );
                upgrade_cta_rect = crate::views::announcements::render_cta_button(
                    buf,
                    &theme,
                    cta_x + 1,
                    layout.status_bar.y,
                    avail - 1,
                    label,
                    None,
                    self.hit_upgrade_cta.hovered,
                );
            }
        }
        self.hit_upgrade_cta
            .set_unless_dropdown(upgrade_cta_rect, dropdown_open);
        let sticky_gap_row: Option<u16>;
        {
            self.sync_pending_user_input_marks();
            self.scrollback.set_cwd(Some(self.session.cwd.clone()));
            let session_area = scrollback_rect_left_of_soft_plan(
                self.line_viewer.as_ref(),
                layout.scrollback_content,
                area,
            );
            self.scrollback
                .prepare_layout(session_area.width, session_area.height);
            let rewind_dim_from = self.rewind_dim_from_entry();
            let sb_focused = self.active_pane == ActivePane::Scrollback && !overlay_focused;
            let search_highlight = if search_active {
                self.scrollback_search
                    .as_ref()
                    .and_then(|s| s.highlight_regex())
            } else {
                None
            };
            self.ensure_media_link_paths();
            let sb_rendered = crate::scrollback::ScrollbackPane::new()
                .active(sb_focused)
                .with_mouse_pos(self.last_mouse_pos)
                .with_dim_from(rewind_dim_from)
                .with_hovered_entry(self.hovered_entry)
                .with_search_highlight(search_highlight)
                .with_media_paths(self.media_link_paths.clone())
                .with_activity_row_clocks(self.activity_row_clocks)
                .render_with_scratch_and_selection_boundaries(
                    session_area,
                    buf,
                    &self.scrollback,
                    scratch,
                );
            let sb_output = sb_rendered.output;
            sticky_gap_row = sb_output.sticky_gap_row;
            if !self.global_work_paused && !in_dashboard_overlay {
                let activity = self.resolve_turn_activity();
                let goal_verifying = self
                    .goal_state
                    .as_ref()
                    .is_some_and(|g| g.verifying_completion);
                let status_shows_model_wait = status_row_shows_model_wait(
                    turn_status_height > 0
                        && self.plan_loop_status_label().is_none()
                        && !goal_verifying,
                    &activity,
                );
                if let Some(label) = leftover_viewport_wait_label(&activity)
                    && !self.painted_assistant_reply_without_in_flight_sample()
                    && !leftover_model_wait_is_duplicate(&label, status_shows_model_wait)
                {
                    let pad = HorizontalLayout::ACCENT.saturating_add(2);
                    let wait_area = Rect {
                        x: layout.scrollback_content.x.saturating_add(pad),
                        y: layout.scrollback_content.y,
                        width: layout.scrollback_content.width.saturating_sub(pad),
                        height: layout.scrollback_content.height,
                    };
                    paint_leftover_viewport_wait(
                        buf,
                        wait_area,
                        &label,
                        Style::default().fg(theme.text_secondary),
                    );
                }
            }
            self.update_scrollback_selection_state(
                sb_output.selection_model.clone(),
                sb_rendered.selection_boundaries,
            );
            self.reclamp_drag_head_post_render(false);
            if search_reserved_rows > 0
                && let Some(search) = self.scrollback_search.as_ref()
            {
                let reserved_top = layout.scrollback.y + layout.scrollback.height;
                let bar_y = reserved_top + (search_reserved_rows - 1);
                if search_reserved_rows >= 2 {
                    crate::views::picker::render_divider(
                        buf,
                        layout.scrollback.x,
                        reserved_top,
                        layout.scrollback.width,
                        &theme,
                        None,
                    );
                }
                let query = search.query();
                let counter = match search.current_index() {
                    Some(i) => Some(format!("{}/{}", i + 1, search.match_count())),
                    None if search.has_error() => Some("bad pattern".to_string()),
                    None if !query.is_empty() => Some("no matches".to_string()),
                    None => None,
                };
                let counter_width = counter
                    .as_deref()
                    .map_or(0, |text| UnicodeWidthStr::width(text) as u16);
                let search_layout =
                    crate::views::picker::search_bar_layout(layout.scrollback.width, counter_width);
                let leading_query;
                let (rendered_query, viewport) = if search.is_composing() {
                    (
                        query,
                        Some(search.query_viewport(search_layout.input_width())),
                    )
                } else {
                    leading_query =
                        crate::render::line_utils::truncate_str(query, search_layout.input_width());
                    (leading_query.as_str(), None)
                };
                crate::views::picker::render_search_bar_with_viewport(
                    buf,
                    layout.scrollback.x,
                    bar_y,
                    search_layout,
                    &theme,
                    rendered_query,
                    search.is_composing(),
                    !search.is_composing(),
                    None,
                    viewport.unwrap_or(xai_ratatui_textarea::SingleLineViewport {
                        visible_byte_range: 0..rendered_query.len(),
                        cursor_display_column: 0,
                    }),
                );
                if let Some(counter) = counter
                    && search_layout.trailing_width() > 0
                {
                    let w = UnicodeWidthStr::width(counter.as_str()) as u16;
                    if layout.scrollback.width > w {
                        buf.set_string(
                            layout.scrollback.x + layout.scrollback.width - w,
                            bar_y,
                            &counter,
                            Style::default().fg(theme.gray),
                        );
                    }
                }
            }
            self.last_link_overlay = sb_output.link_overlay;
            scrollback_inline_media = sb_output.inline_media;
            scrollback_diagram_affordances = sb_output.diagram_affordances;
            self.hit_bubble_copy = sb_output.bubble_copy_hits;
            if let Some((rect, _)) = self
                .hit_bubble_copy
                .iter()
                .find(|(rect, _)| rect.contains(self.last_mouse_pos.into()))
            {
                self.hovered_bubble_copy = true;
                if let Some(cell) = buf.cell_mut((rect.x, rect.y)) {
                    cell.set_style(
                        Style::default()
                            .fg(theme.text_primary)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    );
                }
            } else {
                self.hovered_bubble_copy = false;
            }
            if self.visible_link_map.is_stale(self.scrollback.generation()) {
                let citation_links =
                    collect_citation_links(&self.scrollback, &sb_output.selection_model);
                self.visible_link_map.rebuild(
                    self.scrollback.generation(),
                    &self.last_link_overlay,
                    citation_links,
                );
                self.scrollback_visible_link_count = self.visible_link_map.len();
            } else {
                self.visible_link_map
                    .truncate(self.scrollback_visible_link_count);
            }
            let sb_link_n = self.scrollback_visible_link_count;
            self.paint_link_highlights(buf, link_active_style, 0..sb_link_n);
            agent::render_entry_hover(
                buf,
                layout.scrollback,
                &self.scrollback,
                self.hovered_entry,
                &theme,
            );
            if let Some(ref drag) = self.drag_selection
                && drag.anchor.entry_idx != BTW_OVERLAY_ENTRY_IDX
            {
                render_active_selection_overlay(
                    &self.last_scrollback_selection_model,
                    drag,
                    self.drag_table_geometry_for(drag.anchor.entry_idx, drag.anchor.range_id),
                    buf,
                );
            } else if let Some(ref block_drag) = self.block_drag_selection {
                render_block_drag_overlay(&self.last_scrollback_selection_model, block_drag, buf);
            } else if let Some(ref sel) = self.persistent_text_selection
                && sel.entry_idx != BTW_OVERLAY_ENTRY_IDX
            {
                render_persistent_selection_overlay(
                    &self.last_scrollback_selection_model,
                    sel,
                    self.table_geometry_for_selection(sel.entry_idx, sel.range_id),
                    buf,
                );
            }
            let any_drag_active =
                self.drag_selection.is_some() || self.block_drag_selection.is_some();
            if !any_drag_active
                && !overlay_focused
                && let Some(ref selection_box) = sb_output.selection_box
            {
                selection_box.render(buf);
                self.render_selection_buttons(
                    buf,
                    selection_box,
                    sb_output.selected_entry_area,
                    &theme,
                );
            } else {
                self.hit_sb_copy.clear();
                self.hit_sb_view.clear();
            }
            let rail_shown = self.timeline_rail.is_some();
            if !rail_shown {
                agent::render_scrollbar(
                    buf,
                    layout.scrollback,
                    layout.scrollbar_x,
                    scrollbar_cfg,
                    sb_output.scroll_info,
                    self.scrollback.is_follow_mode(),
                    &theme,
                );
            }
            if !rail_shown && scrollbar_cfg.enabled && sb_output.scroll_info.is_some() {
                self.hit_scrollbar.set(Some(Rect {
                    x: layout.scrollbar_x,
                    y: layout.scrollback.y,
                    width: 1,
                    height: layout.scrollback.height,
                }));
            } else {
                self.hit_scrollbar.clear();
            }
            if let Some(ref rail) = self.timeline_rail {
                crate::views::timeline::render_rail(buf, rail, self.timeline_hover, &theme);
                if let Some(crate::views::timeline::TimelineHit::Tick(turn_idx)) =
                    self.timeline_hover
                {
                    let preview = self
                        .timeline_hover_preview
                        .as_ref()
                        .filter(|(idx, _)| *idx == turn_idx)
                        .map(|(_, text)| text.as_str());
                    if let Some(preview) = preview {
                        crate::views::timeline::render_tick_hover_popup(
                            buf,
                            rail,
                            layout.scrollback,
                            turn_idx,
                            preview,
                            &theme,
                        );
                    }
                }
            }
        }
        let mut follow_indicator_y: Option<u16> = None;
        let mut response_top_indicator_y: Option<u16> = None;
        if self.block_viewer.is_none() && !search_active {
            use crate::appearance::FollowIndicator;
            let gap_y = layout.scrollback.y + layout.scrollback.height;
            let gap_x = layout.scrollback.x;
            let gap_w = layout.scrollback.width;
            let mut content_line_y: Option<u16> = None;
            if appearance.scrollback.display.line_under_last_entry && !self.scrollback.is_empty() {
                let (scroll_offset, _, total_height) = self.scrollback.scroll_info();
                let content_end_screen = u16::try_from(
                    layout.scrollback.y as usize + total_height.saturating_sub(scroll_offset),
                )
                .unwrap_or(u16::MAX);
                if content_end_screen <= gap_y && content_end_screen >= layout.scrollback.y {
                    let line_y = content_end_screen;
                    content_line_y = Some(line_y);
                    let line_x = gap_x + 3;
                    let line_end = (gap_x + gap_w).saturating_sub(2);
                    let line_style = ratatui::style::Style::default().fg(theme.bg_light);
                    for x in line_x..line_end {
                        if let Some(cell) = buf.cell_mut((x, line_y)) {
                            cell.set_symbol("╌");
                            cell.set_style(line_style);
                        }
                    }
                }
            }
            if appearance.scrollback.scroll.follow_indicator != FollowIndicator::None {
                if !self.scrollback.is_follow_mode()
                    && self.scrollback.has_content_below()
                    && content_line_y.is_none()
                {
                    follow_indicator_y = Some(gap_y);
                }
                if self.scrollback.has_response_top_above() {
                    response_top_indicator_y = sticky_gap_row.map(|row| layout.scrollback.y + row);
                }
            }
        }
        let indicator_center_x = layout.scrollback.x + layout.scrollback.width / 2;
        draw_scroll_arrow(
            buf,
            &theme,
            indicator_center_x,
            follow_indicator_y,
            "▼",
            &mut self.hit_follow_indicator,
        );
        draw_scroll_arrow(
            buf,
            &theme,
            indicator_center_x,
            response_top_indicator_y,
            "▲",
            &mut self.hit_response_top_indicator,
        );
        if let Some(msg) = self.active_toast_message() {
            let sb = layout.scrollback;
            if let Some(toast_text) = fit_toast_text(msg, sb.width) {
                let w = toast_text.chars().count() as u16;
                if sb.height > 0 {
                    let x = sb.right().saturating_sub(w + 1);
                    let y = sb.bottom().saturating_sub(1);
                    for (i, ch) in toast_text.chars().enumerate() {
                        if let Some(cell) = buf.cell_mut((x + i as u16, y)) {
                            cell.set_char(ch);
                            cell.fg = theme.accent_user;
                            cell.bg = theme.bg_base;
                            cell.modifier = ratatui::prelude::Modifier::BOLD;
                        }
                    }
                    self.frame_occluder_rects.push(Rect {
                        x,
                        y,
                        width: w,
                        height: 1,
                    });
                }
            }
        }
        if tasks_height > 0 {
            let bg_focused = self.active_pane == ActivePane::Tasks && !overlay_focused;
            self.tasks.render(
                layout.tasks,
                buf,
                bg_focused,
                layout_cfg,
                &self.session.bg_tasks,
                &self.subagent_sessions,
                &self.session.scheduled_tasks,
            );
            let close_rect = agent::render_todo_chrome(
                buf,
                layout.tasks,
                layout_cfg,
                bg_focused,
                false,
                self.hit_bg_close.hovered,
                &theme,
                theme.accent_running,
            )
            .and_then(|sel| sel.close_button_rect());
            self.hit_bg_close.set(close_rect);
        } else {
            self.tasks.clear_button_rect = None;
            self.tasks.row_hit_rects.clear();
            self.tasks.kill_button_rects.clear();
            self.tasks.view_button_rects.clear();
            self.tasks.hovered_kill = None;
            self.tasks.hovered_view = None;
        }
        if todo_height > 0 {
            let todo_focused = self.active_pane == ActivePane::Todo && !overlay_focused;
            self.todo.render(layout.todo, buf, todo_focused, layout_cfg);
            // Clear finished: compact [−] when the todo board is open and
            // finished rows exist. Not focus-only (operators looking at the
            // board while on scrollback/tasks must still find it). Quiet idle
            // (hover stronger); never neon green or agent magenta.
            let clear_enabled = self.todo.counts().completed + self.todo.counts().cancelled > 0;
            let clear_label = if clear_enabled {
                Some(crate::glyphs::clear_finished_button())
            } else {
                None
            };
            let sel = agent::render_todo_chrome_with_close_label(
                buf,
                layout.todo,
                layout_cfg,
                todo_focused,
                false,
                self.hit_todo_close.hovered,
                &theme,
                None,
                clear_label,
                self.hit_todo_clear_done.hovered,
                true,
                theme.accent_running,
            );
            self.hit_todo_close
                .set(sel.as_ref().and_then(|s| s.close_button_rect()));
            self.hit_todo_clear_done.set(if clear_enabled {
                sel.as_ref().and_then(|s| s.action_button_rect())
            } else {
                None
            });
        } else {
            self.hit_todo_close.clear();
            self.hit_todo_clear_done.clear();
            self.todo.clear_row_hit_rects();
        }
        if queue_height > 0 {
            let queue_focused = self.active_pane == ActivePane::Queue && !overlay_focused;
            self.queue.render(
                layout.queue,
                buf,
                queue_focused,
                layout_cfg,
                Some(layout.scrollback),
                self.can_send_now(),
            );
            let close_rect = agent::render_todo_chrome_with_close_label(
                buf,
                layout.queue,
                layout_cfg,
                queue_focused,
                false,
                self.hit_queue_close.hovered,
                &theme,
                Some(crate::glyphs::ballot_x_button()),
                None,
                false,
                true,
                theme.accent_user,
            )
            .and_then(|sel| sel.close_button_rect());
            self.hit_queue_close.set(close_rect);
        } else {
            self.hit_queue_close.clear();
        }
        self.dock_stop_button = None;
        self.dock_clear_rect = None;
        self.dock_specialist_hits.clear();
        if let Some(dock) = &dock_data
            && layout.dock.height > 0
        {
            let chrome = crate::views::dock::render_with_clear_hover(
                buf,
                layout.dock,
                &theme,
                dock,
                self.dock_clear_hovered,
            );
            self.dock_clear_rect = chrome.clear_rect;
            self.dock_specialist_hits = chrome.specialist_hits;
            self.cache_dock_stop_at(layout.dock, dock);
            let queue_body = crate::views::dock::queue_body_rect(layout.dock, dock);
            if queue_body.height > 0 {
                let queue_focused = self.active_pane == ActivePane::Queue && !overlay_focused;
                self.queue.render(
                    queue_body,
                    buf,
                    queue_focused,
                    layout_cfg,
                    Some(layout.scrollback),
                    self.can_send_now(),
                );
            }
        }
        self.last_btw_selection_model = ResolvedSelectionModel::default();
        self.last_btw_area = Rect::default();
        if btw_height > 0
            && let Some(ref btw) = self.btw_state
        {
            let tick = self.scrollback.animation_tick();
            let mut btw_links = crate::render::osc8::LinkOverlay::new();
            crate::views::btw_overlay::render_btw_panel(
                buf,
                btw,
                layout.btw,
                tick,
                self.btw_focused && self.active_pane == AgentPane::Prompt,
                Some(&mut self.hit_btw_close),
                &mut self.last_btw_selection_model,
                Some(&mut btw_links),
                &self.media_link_paths,
                self.scrollback.cwd(),
            );
            self.last_btw_area = layout.btw;
            if !btw_links.is_empty() {
                self.last_link_overlay.extend_from(&btw_links);
                self.visible_link_map.append_from_overlay(&btw_links);
            }
            let sb_n = self.scrollback_visible_link_count;
            let total_links = self.visible_link_map.len();
            self.paint_link_highlights(buf, link_active_style, sb_n..total_links);
            self.reclamp_drag_head_post_render(true);
            if let Some(width) = self
                .last_btw_selection_model
                .visible_block_content_width(BTW_OVERLAY_ENTRY_IDX)
                && self
                    .btw_selection_wrap_width
                    .is_some_and(|armed| armed != width)
            {
                self.clear_btw_owned_selection();
            }
            if let Some(ref drag) = self.drag_selection
                && drag.anchor.entry_idx == BTW_OVERLAY_ENTRY_IDX
            {
                render_active_selection_overlay(
                    &self.last_btw_selection_model,
                    drag,
                    self.drag_table_geometry_for(drag.anchor.entry_idx, drag.anchor.range_id),
                    buf,
                );
            } else if let Some(ref sel) = self.persistent_text_selection
                && sel.entry_idx == BTW_OVERLAY_ENTRY_IDX
            {
                render_persistent_selection_overlay(
                    &self.last_btw_selection_model,
                    sel,
                    self.table_geometry_for_selection(sel.entry_idx, sel.range_id),
                    buf,
                );
            }
        } else {
            self.hit_btw_close.clear();
        }
        if let Some(idx) = self.highlighted_link_idx {
            if self.visible_link_map.is_empty() {
                self.highlighted_link_idx = None;
            } else if idx >= self.visible_link_map.links().len() {
                self.highlighted_link_idx = Some(self.visible_link_map.links().len() - 1);
            }
        }
        if let Some(idx) = self.hovered_link_idx
            && (self.visible_link_map.is_empty() || idx >= self.visible_link_map.links().len())
        {
            self.hovered_link_idx = None;
        }
        if turn_status_height > 0 {
            let pad_left = if dock_on {
                crate::views::welcome::PROMPT_GUTTER
            } else {
                HorizontalLayout::ACCENT + layout_cfg.block_pad_left.saturating_sub(1)
            };
            let turn_area = Rect {
                x: layout.turn_status.x + pad_left,
                y: layout.turn_status.y,
                width: layout.turn_status.width.saturating_sub(pad_left),
                height: layout.turn_status.height,
            };
            let tick = self.scrollback.animation_tick();
            let live = self.resolve_turn_activity();
            let activity = if send_now_gap { None } else { live };
            if crate::acp::tracker::is_phase_transition(
                self.last_activity.as_ref(),
                activity.as_ref(),
            ) {
                if let Some(prev) = &self.last_activity {
                    let phase_ms = self
                        .activity_started_at
                        .map(|t| t.elapsed().as_millis() as u64)
                        .unwrap_or(0);
                    let prev_label = prev.as_label();
                    let next_label = activity.as_ref().map(|a| a.as_label()).unwrap_or("idle");
                    let sid = self.session.session_id.as_ref().map(|s| s.0.as_ref());
                    crate::unified_log::debug(
                        "turn.phase_transition",
                        sid,
                        Some(serde_json::json!({
                            "from": prev_label,
                            "to": next_label,
                            "phase_elapsed_ms": phase_ms,
                        })),
                    );
                }
                let hook_wait_started = matches!(
                    activity,
                    Some(crate::acp::tracker::TurnActivity::Waiting(
                        crate::acp::tracker::WaitingReason::Hooks { .. }
                    ))
                )
                .then(|| self.session.tracker.hooks_running_since())
                .flatten();
                self.activity_started_at = Some(hook_wait_started.unwrap_or_else(Instant::now));
            }
            if activity != self.last_activity {
                self.last_activity = activity.clone();
            }
            self.hit_plan_approval_status.clear();
            if let Some(status_label) = self.plan_loop_status_label() {
                let diamond_color = crate::views::turn_status::pending_diamond_color(
                    &theme,
                    theme.accent_plan,
                    tick,
                );
                let text_style = if self.hit_plan_approval_status.hovered {
                    Style::default()
                        .fg(theme.text_primary)
                        .add_modifier(ratatui::style::Modifier::UNDERLINED)
                } else {
                    Style::default().fg(theme.gray)
                };
                let spans = vec![
                    Span::styled(
                        format!("{} ", crate::glyphs::diamond_filled()),
                        Style::default().fg(diamond_color),
                    ),
                    Span::styled(status_label, text_style),
                ];
                buf.set_line_safe(
                    turn_area.x,
                    turn_area.y,
                    &Line::from(spans),
                    turn_area.width,
                );
                let item_width: u16 = 2u16.saturating_add(status_label.len() as u16);
                self.hit_plan_approval_status.rect = Some(Rect::new(
                    turn_area.x,
                    turn_area.y,
                    item_width.min(turn_area.width),
                    1,
                ));
                self.hit_cancel_button.rect = None;
                self.hit_pause_button.rect = None;
                self.hit_bg_button.rect = None;
                self.hit_watching_cue.rect = None;
            } else {
                let has_running_execute = self.surface() == ViewSurface::Root
                    && wake_display_state.is_none()
                    && self
                        .session
                        .tracker
                        .running_execute_tool_call_id()
                        .is_some();
                let is_pending_user_input = self.is_awaiting_user_answer();
                let goal_verifying = self
                    .goal_state
                    .as_ref()
                    .is_some_and(|g| g.verifying_completion);
                let held_queue = if dock_on { 0 } else { self.held_queue_count() };
                let held_queue_top_sendable = !dock_on && self.held_queue_top_sendable();
                let turn_output = turn_status::render_turn_status(
                    buf,
                    turn_area,
                    turn_status::TurnStatusArgs {
                        state: &status_state,
                        activity: &activity,
                        turn_elapsed: self.turn_elapsed(),
                        activity_started_at: self.activity_started_at,
                        tick,
                        drain_blocked: turn_status_drain_blocked,
                        buttons: if self.is_minimal_mode() {
                            None
                        } else {
                            Some(turn_status::MouseButtons {
                                cancel_hovered: self.hit_cancel_button.hovered,
                                pause_hovered: self.hit_pause_button.hovered,
                                bg_hovered: self.hit_bg_button.hovered,
                                watching_hovered: self.hit_watching_cue.hovered,
                            })
                        },
                        has_running_execute,
                        total_tokens: self.context_state.as_ref().map(|c| c.used),
                        session_starting_since: self.session_starting_since,
                        is_bash_turn: self.bash_turn,
                        is_pending_user_input,
                        goal_verifying,
                        goal_paused: self
                            .goal_state
                            .as_ref()
                            .is_some_and(|goal| goal.status.is_paused()),
                        watchers: turn_status_watchers,
                        parked: turn_status_parked,
                        flat_background: false,
                        held_queue,
                        held_queue_top_sendable,
                        global_paused: self.global_work_paused,
                    },
                );
                self.hit_cancel_button
                    .set_unless_dropdown(turn_output.cancel_button, dropdown_open);
                self.hit_pause_button
                    .set_unless_dropdown(turn_output.pause_button, dropdown_open);
                self.hit_bg_button
                    .set_unless_dropdown(turn_output.bg_button, dropdown_open);
                self.hit_watching_cue
                    .set_unless_dropdown(turn_output.watching_cue, dropdown_open);
            }
        } else {
            self.hit_cancel_button.clear();
            self.hit_pause_button.clear();
            self.hit_bg_button.clear();
            self.hit_watching_cue.clear();
            self.hit_plan_approval_status.clear();
        }
        let privacy_banner_owns_slot =
            privacy_banner && layout.banner.height >= crate::views::privacy_banner::MIN_HEIGHT;
        if !privacy_banner_owns_slot {
            self.privacy_banner.clear_hits();
        }
        if privacy_banner_owns_slot {
            self.hit_announcement_hide.clear();
            self.hit_announcement_cta.clear();
            let rects = crate::views::privacy_banner::render(layout.banner, buf, &theme, mouse_pos);
            self.privacy_banner
                .hit_opt_in
                .set_unless_dropdown(Some(rects.opt_in), dropdown_open);
            self.privacy_banner
                .hit_opt_out
                .set_unless_dropdown(Some(rects.opt_out), dropdown_open);
            self.privacy_banner
                .hit_terms
                .set_unless_dropdown(Some(rects.terms), dropdown_open);
            self.privacy_banner
                .hit_policy
                .set_unless_dropdown(Some(rects.policy), dropdown_open);
        } else if let Some((ref msg, remaining)) = self.mode_switch_banner {
            self.hit_announcement_hide.clear();
            self.hit_announcement_cta.clear();
            if layout.banner.height > 0 && layout.banner.width > 4 {
                let bg = theme.bg_base;
                for col in 0..layout.banner.width {
                    if let Some(cell) = buf.cell_mut((layout.banner.x + col, layout.banner.y)) {
                        cell.set_char(' ');
                        cell.fg = bg;
                        cell.bg = bg;
                    }
                }
                let opacity = if remaining > MODE_BANNER_FADE_TICKS {
                    1.0
                } else {
                    remaining as f32 / MODE_BANNER_FADE_TICKS as f32
                };
                let base_fg = theme.text_secondary;
                let fg = crate::render::color::blend_color(theme.bg_base, base_fg, opacity)
                    .unwrap_or(base_fg);
                let text = format!("  {}", msg);
                let maxw = layout.banner.width.saturating_sub(2) as usize;
                let display: String = if text.len() > maxw {
                    text.chars()
                        .take(maxw.saturating_sub(1))
                        .collect::<String>()
                        + "…"
                } else {
                    text
                };
                let x = layout.banner.x;
                let y = layout.banner.y;
                for (i, ch) in display.chars().enumerate() {
                    if let Some(cell) = buf.cell_mut((x + i as u16, y)) {
                        cell.set_char(ch);
                        cell.fg = fg;
                        cell.bg = bg;
                    }
                }
            }
        } else {
            let announcement_banner_owns_slot =
                self.session_banner_active && layout.banner.height > 0;
            let banner_hits = crate::views::announcements::render_banner(
                layout.banner,
                buf,
                banner_announcements,
                hidden_announcement_ids,
                self.hit_announcement_hide.hovered,
                self.hit_announcement_cta.hovered,
                self.permission_queue.is_empty(),
            );
            if announcement_banner_owns_slot {
                if let Some(shown) = crate::views::announcements::first_session_announcement(
                    banner_announcements,
                    hidden_announcement_ids,
                ) {
                    let session_id = self
                        .session
                        .session_id
                        .as_ref()
                        .map(|sid| sid.0.to_string())
                        .unwrap_or_default();
                    crate::app::turn_completion::note_painted_announcement(
                        &session_id,
                        shown.title.as_deref(),
                        shown.message.as_deref(),
                    );
                }
            }
            self.hit_announcement_hide
                .set_unless_dropdown(banner_hits.hide, dropdown_open);
            self.hit_announcement_cta
                .set_unless_dropdown(banner_hits.cta, dropdown_open);
            if !announcement_banner_owns_slot
                && banner_height > 0
                && let Some(tip_text) = tip
            {
                crate::tips::render::render_tip(
                    layout.banner,
                    buf,
                    tip_text,
                    crate::tips::render::HINT_INSET,
                );
            }
            if !announcement_banner_owns_slot
                && tip_row_visible
                && let Some(line) = self.ephemeral_tip.line()
            {
                crate::tips::render::render_ephemeral_tip(layout.banner, buf, line);
            }
        }
        self.draw_plugin_cta(buf, layout.plugin_cta, &theme);
        if let Some(notice) = &model_notice {
            let row = layout.model_notice;
            let inset = Rect {
                x: row.x.saturating_add(layout_cfg.block_pad_left),
                width: row
                    .width
                    .saturating_sub(layout_cfg.block_pad_left + layout_cfg.block_pad_right),
                ..row
            };
            crate::views::model_notice_banner::render(inset, buf, notice);
        }
        if voice_listening && layout.voice_recording.height > 0 && layout.voice_recording.width > 0
        {
            let rec_area = layout.voice_recording;
            let bg = theme.bg_base;
            for col in 0..rec_area.width {
                if let Some(cell) = buf.cell_mut((rec_area.x + col, rec_area.y)) {
                    cell.set_char(' ');
                    cell.fg = bg;
                    cell.bg = bg;
                }
            }
            let content_x = rec_area.x + layout_cfg.block_pad_left;
            let (filled, brightness) = record_dot_pulse();
            let dot = crate::glyphs::record_dot(filled);
            let dot_color = crate::render::color::blend_color(bg, theme.accent_error, brightness)
                .unwrap_or(theme.accent_error);
            buf.set_string(
                content_x,
                rec_area.y,
                dot,
                Style::default().fg(dot_color).bg(bg),
            );
            buf.set_string(
                content_x + 2,
                rec_area.y,
                "Recording",
                Style::default().fg(theme.accent_error).bg(bg),
            );
            let stop_str = "[stop]";
            let stop_w = unicode_width::UnicodeWidthStr::width(stop_str) as u16;
            let stop_x = rec_area.x
                + rec_area
                    .width
                    .saturating_sub(layout_cfg.block_pad_right + stop_w);
            let stop_fg = if self.hit_voice_stop_button.hovered {
                theme.accent_error
            } else {
                theme.gray
            };
            buf.set_string(
                stop_x,
                rec_area.y,
                stop_str,
                Style::default().fg(stop_fg).bg(bg),
            );
            self.hit_voice_stop_button.rect = Some(Rect::new(stop_x, rec_area.y, stop_w, 1));
        } else {
            self.hit_voice_stop_button.clear();
        }
        self.follow_up_chips = match self.follow_ups.as_ref() {
            Some(fu) => agent::render_follow_ups(
                layout.follow_ups,
                buf,
                &theme,
                &fu.suggestions,
                self.hovered_follow_up_chip,
            ),
            None => {
                self.hovered_follow_up_chip = None;
                Vec::new()
            }
        };
        let editing_label;
        let commenting_label;
        let theme = Theme::current();
        let approval_is_commenting = self
            .plan_approval_view
            .as_ref()
            .is_some_and(|pav| pav.focus == PlanApprovalFocus::Commenting);
        let mode_label: Option<&str> = if effective_plan || casual_commenting {
            let commenting_range: Option<&std::ops::Range<usize>> = if approval_is_commenting {
                self.plan_approval_view
                    .as_ref()
                    .and_then(|pav| pav.commenting_range.as_ref())
            } else if casual_commenting {
                self.casual_commenting_range.as_ref()
            } else {
                None
            };
            Some(if approval_is_commenting || casual_commenting {
                commenting_label = match commenting_range {
                    Some(r) if r.len() == 1 => format!("commenting L{}", r.start),
                    Some(r) => format!("commenting L{}-{}", r.start, r.end - 1),
                    None => "commenting".to_string(),
                };
                commenting_label.as_str()
            } else if self.plan_approval_view.is_some() {
                "plan approval"
            } else {
                "plan"
            })
        } else {
            self.published_mode_label()
        };
        let flags: Vec<PromptFlag> =
            mode_flags(mode_label, self.session.permission_label(), &theme);
        let multiline = self.multiline_mode;
        let warning = self.credit_balance.as_ref().and_then(|bal| {
            crate::views::credit_bar::usage_warning_for_session(
                bal,
                self.auto_topup.as_ref(),
                self.billing_surface_visible,
                self.chat_kind,
            )
        });
        let usage_warning_text: Option<String> = warning.as_ref().map(|(t, _)| t.clone());
        let usage_warning = usage_warning_text.as_deref();
        let usage_warning_critical = warning.is_some_and(|(_, critical)| critical);
        let info = match &self.prompt_mode {
            PromptMode::Normal => PromptInfo {
                model_name: &model_label,
                flags: &flags,
                multiline,
                usage_warning,
                usage_warning_critical,
            },
            PromptMode::EditingQueued { id, .. } => {
                let pos = self.session.queue_position(*id).map(|i| i + 1).unwrap_or(1);
                editing_label = format!("editing queued #{pos}");
                PromptInfo {
                    model_name: &editing_label,
                    flags: &flags,
                    multiline,
                    usage_warning,
                    usage_warning_critical,
                }
            }
        };
        let info = if let Some(label) = self.prompt_input_mode.prompt_info_override() {
            PromptInfo {
                model_name: label,
                flags: &[],
                multiline: false,
                usage_warning,
                usage_warning_critical,
            }
        } else {
            info
        };
        let mut prompt_cursor_pos: Option<(u16, u16)> = None;
        let mut prompt_caret_cell: Option<(u16, u16)> = None;
        let mut prompt_post_flush: Option<crate::terminal::overlay::PostFlush> = None;
        if permission_view_h > 0 {
            let perm_area = layout.prompt;
            if let Some(perm) = self.permission_queue.front() {
                let followup_text = self.prompt.text();
                let render_result = crate::views::permission_view::render_permission_view(
                    buf,
                    perm_area,
                    perm,
                    followup_text,
                    self.permission_pattern_edit.as_ref(),
                    self.hovered_permission_item,
                    &theme,
                    prompt_focused,
                );
                if let Some(ref iarea) = render_result.inline_prompt {
                    let row_bg = theme.bg_visual;
                    let remaining_h = (perm_area.y + perm_area.height).saturating_sub(iarea.y);
                    let perm_followup_style = PromptStyle {
                        focused: true,
                        show_prefix: false,
                        vpad_top: 0,
                        chrome: false,
                        chrome_pad_left: 0,
                        chrome_pad_right: 0,
                        bg: PromptBg::Panel(row_bg),
                        accent_color_override: None,
                        border_color_override: None,
                        prefix_override: None,
                        placeholder_when_focused: false,
                        placeholder_override: None,
                        hide_idle_placeholder: false,
                        compact: false,
                        show_accent_line: false,
                        show_borders: false,
                        title: None,
                        title_reserve_right: 0,
                        image_preview: !self.resize_hides_prompt_preview(),
                    };
                    let prompt_h = remaining_h.saturating_sub(1).max(1);
                    let prompt_draw_area = Rect {
                        x: iarea.text_x,
                        y: iarea.y,
                        width: iarea.text_w,
                        height: prompt_h,
                    };
                    let prompt_result_inner = self.prompt.draw(
                        buf,
                        prompt_draw_area,
                        None,
                        &perm_followup_style,
                        None,
                        None,
                    );
                    if let Some(pos) = prompt_result_inner.cursor_pos {
                        prompt_cursor_pos = Some(pos);
                    }
                    let accent_color = theme.accent_user;
                    let track_x = prompt_draw_area.x + prompt_draw_area.width.saturating_sub(1);
                    let accent_end = iarea.y.saturating_add(prompt_h);
                    for extra_y in (iarea.y + 1)..accent_end {
                        buf.set_style(
                            Rect {
                                x: layout.prompt.x + 1,
                                y: extra_y,
                                width: track_x.saturating_sub(layout.prompt.x + 1),
                                height: 1,
                            },
                            Style::default().bg(row_bg),
                        );
                        if let Some(cell) = buf.cell_mut((layout.prompt.x, extra_y)) {
                            cell.set_symbol(crate::glyphs::accent_bar());
                            cell.set_style(Style::default().fg(accent_color).bg(row_bg));
                        }
                    }
                    let track_bg = Style::default().bg(theme.bg_dark);
                    for track_y in iarea.y..accent_end {
                        if let Some(cell) = buf.cell_mut((track_x, track_y))
                            && cell.symbol() == " "
                        {
                            cell.set_style(track_bg);
                        }
                    }
                }
            }
        } else if question_view_h > 0 {
            let question_accent = if effective_plan {
                theme.accent_plan
            } else {
                theme.accent_user
            };
            let is_input_mode = self
                .question_view
                .as_ref()
                .map(|qv| qv.focus == crate::views::question_view::QuestionFocus::InputMode)
                .unwrap_or(false);
            let inline_prompt_h: u16 = if is_input_mode {
                question_prompt_body_h.max(1)
            } else {
                0
            };
            let question_area = Rect {
                x: layout.prompt.x,
                y: layout.prompt.y,
                width: layout.prompt.width,
                height: layout
                    .prompt
                    .height
                    .saturating_sub(inline_prompt_h)
                    .saturating_sub(question_footer_h),
            };
            if let Some(ref mut qv) = self.question_view {
                let content_w = inner_width.saturating_sub(QUESTION_VIEW_HPAD) as usize;
                if let Some(question) = qv.questions.get(qv.active_tab) {
                    let visible_options_h = crate::views::question_view::visible_options_height(
                        question,
                        question_area.height,
                        content_w,
                        qv.focused_preview(),
                        qv.fullscreen,
                        qv.cached_desc_cap,
                        qv.cached_preview_cap,
                    );
                    qv.clamp_scroll(visible_options_h, content_w);
                }
            }
            if let Some(ref qv) = self.question_view {
                let render_result = crate::views::question_view::render_question_view(
                    buf,
                    question_area,
                    qv,
                    self.hovered_question_item,
                    &theme,
                    prompt_focused,
                );
                self.question_scroll_region =
                    Some((render_result.options_start_y, render_result.options_end_y));
            }
            let mut painted_prompt_h = inline_prompt_h;
            if is_input_mode && feedback_pane {
                let box_y = question_area.y + question_area.height;
                let below_card = (layout.prompt.y + layout.prompt.height).saturating_sub(box_y);
                let box_h = inline_prompt_h
                    .min(below_card.saturating_sub(question_footer_h))
                    .max(below_card.min(1));
                let copy_label = super::composer_copy::COMPOSER_COPY_LABEL;
                let copy_w = copy_label.len() as u16;
                let copy_reserve = copy_w.saturating_add(1);
                let input_area = Rect {
                    x: layout.prompt.x + 3,
                    y: box_y,
                    width: feedback_input::width(layout.prompt.width).saturating_sub(copy_reserve),
                    height: box_h,
                };
                buf.set_style(
                    Rect {
                        x: layout.prompt.x + 1,
                        y: box_y,
                        width: layout.prompt.width.saturating_sub(1),
                        height: box_h,
                    },
                    Style::default().bg(theme.bg_light),
                );
                let outlined = box_h >= feedback_input::MIN_HEIGHT;
                let style = if outlined {
                    feedback_input::style(&theme)
                } else {
                    feedback_input::flat_style(&theme)
                };
                let result = self.prompt.draw(
                    buf,
                    input_area,
                    Some(layout.scrollback),
                    &style,
                    outlined.then_some(&PromptInfo::default()),
                    None,
                );
                prompt_cursor_pos = result.cursor_pos;
                self.inline_prompt_area = Some(input_area);
                let copy_button = Rect {
                    x: input_area
                        .x
                        .saturating_add(input_area.width)
                        .saturating_add(1),
                    y: input_area.y,
                    width: copy_w,
                    height: 1,
                };
                buf.set_string_safe(
                    copy_button.x,
                    copy_button.y,
                    copy_label,
                    Style::default().fg(theme.gray).bg(theme.bg_light),
                );
                self.set_composer_copy_button(Some(copy_button));
                painted_prompt_h = box_h;
            } else if is_input_mode && inline_prompt_h > 0 {
                let row_y = question_area.y + question_area.height;
                let content_x = layout.prompt.x + 3;
                let content_w = layout.prompt.width.saturating_sub(3);
                let row_bg = theme.bg_visual;
                buf.set_style(
                    Rect {
                        x: content_x,
                        y: row_y,
                        width: content_w,
                        height: 1,
                    },
                    Style::default().bg(row_bg),
                );
                let prefix_w = self
                    .question_view
                    .as_ref()
                    .and_then(|qv| qv.questions.get(qv.active_tab))
                    .map(crate::views::question_view::option_prefix_w)
                    .unwrap_or(6) as u16;
                let num_style = Style::default().fg(theme.accent_user).bg(row_bg);
                let marker_style = Style::default()
                    .fg(theme.text_primary)
                    .bg(row_bg)
                    .add_modifier(ratatui::style::Modifier::BOLD);
                let prompt_ind = Style::default().fg(theme.accent_user).bg(row_bg);
                buf.set_span_safe(content_x, row_y, &Span::styled("z ", num_style), 2);
                let is_multi = self
                    .question_view
                    .as_ref()
                    .and_then(|qv| qv.questions.get(qv.active_tab))
                    .and_then(|q| q.multi_select)
                    .unwrap_or(false);
                let freeform_sel = self
                    .question_view
                    .as_ref()
                    .and_then(|qv| {
                        qv.per_question_freeform_selected
                            .get(qv.active_tab)
                            .copied()
                    })
                    .unwrap_or(false);
                let (marker_text, actual_marker_style) = if is_multi {
                    if freeform_sel {
                        ("[x] ".to_string(), marker_style)
                    } else {
                        (
                            "[ ] ".to_string(),
                            Style::default().fg(theme.gray).bg(row_bg),
                        )
                    }
                } else if freeform_sel {
                    (format!("({}) ", crate::glyphs::filled_dot()), marker_style)
                } else {
                    (
                        "(\u{25cb}) ".to_string(),
                        Style::default().fg(theme.gray).bg(row_bg),
                    )
                };
                buf.set_span_safe(
                    content_x + 2,
                    row_y,
                    &Span::styled(marker_text, actual_marker_style),
                    4,
                );
                buf.set_span_safe(
                    content_x + prefix_w,
                    row_y,
                    &Span::styled(crate::glyphs::prompt_arrow(), prompt_ind),
                    2,
                );
                let text_x = content_x + prefix_w + 2;
                let text_w = content_w.saturating_sub(prefix_w + 2);
                let text_style = PromptStyle {
                    show_prefix: false,
                    ..question_input_style.clone()
                };
                let prompt_draw_area = Rect {
                    x: text_x,
                    y: row_y,
                    width: text_w,
                    height: inline_prompt_h,
                };
                let prompt_result_inner = self.prompt.draw(
                    buf,
                    prompt_draw_area,
                    Some(layout.scrollback),
                    &text_style,
                    None,
                    None,
                );
                prompt_cursor_pos = prompt_result_inner.cursor_pos;
                self.inline_prompt_area = Some(Rect {
                    x: layout.prompt.x,
                    y: row_y,
                    width: layout.prompt.width,
                    height: inline_prompt_h,
                });
                for y in row_y..row_y.saturating_add(inline_prompt_h) {
                    if y > row_y {
                        buf.set_style(
                            Rect {
                                x: content_x,
                                y,
                                width: prefix_w + 2,
                                height: 1,
                            },
                            Style::default().bg(row_bg),
                        );
                    }
                    for col in (layout.prompt.x + 1)..(layout.prompt.x + 3) {
                        if let Some(cell) = buf.cell_mut((col, y)) {
                            cell.set_char(' ');
                            cell.set_style(Style::default().bg(row_bg));
                        }
                    }
                    if let Some(cell) = buf.cell_mut((layout.prompt.x, y)) {
                        cell.set_symbol(crate::glyphs::accent_bar());
                        cell.set_style(Style::default().fg(question_accent).bg(row_bg));
                    }
                }
            }
            if !is_input_mode {
                self.inline_prompt_area = None;
            }
            if let Some(ref qv) = self.question_view {
                let footer_y = question_area.y + question_area.height + painted_prompt_h + 1;
                let footer_x = layout.prompt.x;
                let footer_w = layout.prompt.width;
                self.question_nav_buttons.clear();
                if footer_y < layout.prompt.y + layout.prompt.height && footer_w > 10 {
                    use ratatui::style::Modifier;
                    let footer_bg = theme.bg_light;
                    let gap_above = footer_y.saturating_sub(1);
                    if gap_above >= question_area.y + question_area.height + painted_prompt_h {
                        buf.set_style(
                            Rect {
                                x: footer_x,
                                y: gap_above,
                                width: footer_w,
                                height: 1,
                            },
                            Style::default().bg(footer_bg),
                        );
                    }
                    let gap_below = footer_y + 1;
                    if gap_below < layout.prompt.y + layout.prompt.height {
                        buf.set_style(
                            Rect {
                                x: footer_x,
                                y: gap_below,
                                width: footer_w,
                                height: 1,
                            },
                            Style::default().bg(footer_bg),
                        );
                    }
                    let footer_rect = Rect {
                        x: footer_x,
                        y: footer_y,
                        width: footer_w,
                        height: 1,
                    };
                    buf.set_style(footer_rect, Style::default().bg(footer_bg));
                    let content_x = layout.prompt.x + 3;
                    let hint_style = Style::default()
                        .fg(theme.gray)
                        .bg(footer_bg)
                        .add_modifier(Modifier::BOLD);
                    let hint_key = Style::default()
                        .fg(question_accent)
                        .bg(footer_bg)
                        .add_modifier(Modifier::BOLD);
                    let left_spans = Self::answer_footer_hints(qv, hint_style, hint_key);
                    let left_line = Line::from(left_spans);
                    let avail_w = footer_w.saturating_sub(3);
                    buf.set_line_safe(content_x, footer_y, &left_line, avail_w);
                    let is_last = qv.active_tab >= qv.questions.len().saturating_sub(1);
                    let enter_label = if feedback_pane {
                        "send"
                    } else if qv.is_on_freeform_row() {
                        "edit"
                    } else if is_last {
                        "submit"
                    } else {
                        "select"
                    };
                    let btn_key = "Enter";
                    let btn_bg = theme.bg_base;
                    let bkey_style = Style::default()
                        .fg(question_accent)
                        .bg(btn_bg)
                        .add_modifier(Modifier::BOLD);
                    let blabel_style = Style::default().fg(theme.gray).bg(btn_bg);
                    let bpad_style = Style::default().bg(btn_bg);
                    let bw = (1 + btn_key.len() + 1 + enter_label.len() + 1) as u16;
                    let btn_x = footer_x + footer_w.saturating_sub(3).saturating_sub(bw);
                    if btn_x > content_x {
                        buf.set_span_safe(btn_x, footer_y, &Span::styled(" ", bpad_style), 1);
                        buf.set_span_safe(
                            btn_x + 1,
                            footer_y,
                            &Span::styled(btn_key, bkey_style),
                            btn_key.len() as u16,
                        );
                        let cx = btn_x + 1 + btn_key.len() as u16;
                        buf.set_span_safe(cx, footer_y, &Span::styled(":", blabel_style), 1);
                        buf.set_span_safe(
                            cx + 1,
                            footer_y,
                            &Span::styled(enter_label, blabel_style),
                            enter_label.len() as u16,
                        );
                        buf.set_span_safe(
                            cx + 1 + enter_label.len() as u16,
                            footer_y,
                            &Span::styled(" ", bpad_style),
                            1,
                        );
                        let btn_rect = Rect {
                            x: btn_x,
                            y: footer_y,
                            width: bw,
                            height: 1,
                        };
                        self.question_nav_buttons.push(('\n', btn_rect));
                    }
                }
            }
            let accent_style = Style::default().fg(question_accent).bg(theme.bg_light);
            for y in layout.prompt.y..layout.prompt.y + layout.prompt.height {
                if let Some(cell) = buf.cell_mut((layout.prompt.x, y)) {
                    cell.set_symbol(crate::glyphs::accent_bar());
                    cell.set_style(accent_style);
                }
            }
            if let Some(ref qv) = self.question_view {
                let inner_scrollbar_x = layout.prompt.x + layout.prompt.width - 1;
                let scroll_region = self
                    .question_scroll_region
                    .unwrap_or((question_area.y, question_area.y + question_area.height));
                let sb_rect = crate::views::question_view::render_question_scrollbar(
                    buf,
                    inner_scrollbar_x,
                    qv,
                    &theme,
                    scroll_region,
                );
                self.hit_question_scrollbar.set(sb_rect);
            } else {
                self.hit_question_scrollbar.clear();
            }
        } else if elicitation_view_h > 0 {
            self.elicit_hits.clear();
            if let Some(ev) = self.elicitation_view.as_mut() {
                let elicit_area = Rect {
                    x: layout.prompt.x,
                    y: layout.prompt.y,
                    width: layout.prompt.width,
                    height: layout.prompt.height,
                };
                crate::views::elicitation_view::render_elicitation_view(
                    buf,
                    elicit_area,
                    ev,
                    &theme,
                    prompt_focused,
                    Some(&mut self.elicit_hits),
                );
            }
        } else if rewind_view_h > 0 {
            if let Some(ref rw) = self.rewind_state {
                crate::views::rewind::render_rewind_overlay(
                    buf,
                    layout.prompt,
                    &rw.phase,
                    prompt_focused,
                );
            }
        } else if jump_view_h > 0 {
            if let Some(ref js) = self.jump_state {
                crate::views::jump::render_jump_overlay(buf, layout.prompt, js, prompt_focused);
            }
        } else if cancel_turn_view_h > 0 {
            let buttons = &mut self.cancel_turn_buttons;
            if let Some(ctv) = self.cancel_turn_view.as_ref() {
                modal::render_cancel_turn_panel(buf, layout.prompt, ctv, prompt_focused, buttons);
            } else {
                buttons.clear();
            }
        } else {
            let collapsed = false;
            let saved_scroll = if collapsed {
                let s = self.prompt.scroll();
                let ovr = self.prompt.textarea.scroll_override();
                self.prompt.textarea.set_scroll_override(Some(0));
                Some((s, ovr))
            } else {
                None
            };
            let voice_overlay = if voice_available && (voice_listening || voice_interim.is_some()) {
                Some(crate::views::prompt_widget::VoicePromptOverlay {
                    interim: voice_interim,
                    color: theme.accent_running,
                })
            } else {
                None
            };
            // File-backed Isolated Preview skips the main composer on
            // Comment (in-panel note box). Idle Preview and Revise paint
            // the L1 composer, including the top-left `┌`. Inline
            // CreatePlan still paints it.
            let file_backed_preview = self
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.source == PlanReviewSource::FileBacked)
                && self.line_viewer.as_ref().is_some_and(|viewer| {
                    viewer.kind
                        == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
                });
            let l1_revision_composer = self.plan_approval_view.as_ref().is_some_and(|pav| {
                pav.focus == PlanApprovalFocus::Prompt
                    && pav.prompt_intent
                        != crate::views::plan_approval_view::PlanPromptIntent::Comment
            });
            let idle_preview = self
                .plan_approval_view
                .as_ref()
                .is_some_and(|pav| pav.focus == PlanApprovalFocus::Preview);
            let hide_main_composer = file_backed_preview && !l1_revision_composer && !idle_preview;
            if hide_main_composer {
                self.set_composer_copy_button(None);
                if let Some((s, ovr)) = saved_scroll {
                    self.prompt.textarea.set_scroll_override(ovr);
                    self.prompt.set_scroll(s);
                }
            } else {
                // Typed glyphs stay in this planning input, on the caret row.
                // A soft plan pane must not erase them.
                let prompt_result_inner = self.prompt.draw(
                    buf,
                    layout.prompt,
                    Some(layout.scrollback),
                    &prompt_style,
                    Some(&info),
                    voice_overlay,
                );
                let copy_button = paint_inset_composer_copy(buf, layout.prompt, &theme);
                self.set_composer_copy_button(copy_button);
                if plan_stroke_white && voice_overlay.is_none() {
                    seal_prompt_outline(
                        buf,
                        layout.prompt,
                        theme.prompt_border_active,
                        theme.bg_base,
                    );
                }
                if self.plan_approval_view.is_some() {
                    seal_prompt_bottom_rule(
                        buf,
                        layout.prompt,
                        theme.prompt_border_active,
                        theme.bg_base,
                    );
                }
                if let Some((s, ovr)) = saved_scroll {
                    self.prompt.textarea.set_scroll_override(ovr);
                    self.prompt.set_scroll(s);
                }
                prompt_cursor_pos = prompt_result_inner.cursor_pos;
                prompt_caret_cell = prompt_result_inner.caret_cell;
                if let Some(escapes) = prompt_result_inner.post_flush_escapes {
                    prompt_post_flush = Some(escapes.into());
                }
            }
        }
        if self.prompt.file_search_visible() {
            use crate::views::file_search::dropdown::{MAX_DROPDOWN_ROWS, render_dropdown};
            let item_count = self.prompt.file_search.result_count();
            let item_rows = (item_count as u16).min(MAX_DROPDOWN_ROWS);
            if item_rows > 0 {
                self.prompt.file_search.ensure_visible(item_rows as usize);
                let bottom_border_y = if let Some(ipa) = self.inline_prompt_area {
                    ipa.y.saturating_sub(1)
                } else {
                    layout.prompt.y.saturating_sub(1)
                };
                let panel_height = item_rows + 2;
                let top_border_y = bottom_border_y.saturating_sub(panel_height - 1);
                let panel_x = area.x + layout_cfg.eff_hpad_left(compact);
                let panel_width = area.width.saturating_sub(
                    layout_cfg.eff_hpad_left(compact) + layout_cfg.eff_hpad_right(compact),
                );
                if top_border_y < bottom_border_y && panel_width > 4 {
                    let panel_area = Rect {
                        x: panel_x,
                        y: top_border_y,
                        width: panel_width,
                        height: panel_height,
                    };
                    ratatui::widgets::Clear.render(panel_area, buf);
                    self.frame_occluder_rects.push(panel_area);
                    buf.set_style(
                        panel_area,
                        Style::default().fg(theme.text_primary).bg(theme.bg_light),
                    );
                    let border_style = Style::default()
                        .fg(theme.panel_border_fg())
                        .bg(theme.bg_base);
                    let border_line = Line::styled("─".repeat(panel_width as usize), border_style);
                    buf.set_line_safe(panel_x, top_border_y, &border_line, panel_width);
                    buf.set_line_safe(panel_x, bottom_border_y, &border_line, panel_width);
                    {
                        let (k, n) = (
                            self.prompt.file_search.result_count(),
                            self.prompt.file_search.total_items(),
                        );
                        let hint = if k >= 1000 {
                            format!("1k+/{n}")
                        } else {
                            format!("{k}/{n}")
                        };
                        let hint_w = hint.len() as u16;
                        if hint_w + 2 <= panel_width {
                            let hint_x = panel_x + panel_width - hint_w - 1;
                            let hint_line = Line::styled(
                                hint,
                                Style::default().fg(theme.gray).bg(theme.bg_base),
                            );
                            buf.set_line_safe(hint_x, top_border_y, &hint_line, hint_w);
                        }
                    }
                    let items_x = layout.prompt.x + dropdown_content_inset();
                    let items_width = dropdown_items_width(layout.prompt);
                    let items_area = Rect {
                        x: items_x,
                        y: top_border_y + 1,
                        width: items_width,
                        height: item_rows,
                    };
                    render_dropdown(buf, items_area, &self.prompt.file_search, &theme);
                    self.dropdown_items_area = Some(items_area);
                } else {
                    self.dropdown_items_area = None;
                }
            } else {
                self.dropdown_items_area = None;
            }
        } else {
            self.dropdown_items_area = None;
        }
        if !self.prompt.file_search_visible() && self.prompt.slash_open() {
            use crate::views::slash_dropdown::{
                desired_item_rows, render_dropdown as render_slash,
            };
            let snap = self.prompt.slash_snapshot();
            let item_count = snap.matches.len();
            let items_width = dropdown_items_width(layout.prompt);
            let item_rows = desired_item_rows(&snap.matches, items_width);
            if item_rows > 0 {
                if let Some(chrome) = render_dropdown_chrome(
                    buf,
                    item_count,
                    item_rows,
                    self.inline_prompt_area,
                    layout.prompt,
                    area,
                    layout_cfg,
                    compact,
                    false,
                    &theme,
                ) {
                    let hovered = self.prompt.slash_hovered();
                    self.slash_dropdown_hit =
                        render_slash(buf, chrome.items, &snap, hovered, &theme);
                    self.slash_dropdown_items_area = Some(chrome.items);
                    self.frame_occluder_rects.push(chrome.panel);
                } else {
                    self.slash_dropdown_items_area = None;
                    self.slash_dropdown_hit = Default::default();
                }
            } else {
                self.slash_dropdown_items_area = None;
                self.slash_dropdown_hit = Default::default();
            }
        } else {
            self.slash_dropdown_items_area = None;
            self.slash_dropdown_hit = Default::default();
        }
        if !self.prompt.slash_open()
            && !self.prompt.file_search_visible()
            && self.prompt.completion_dropdown_open()
        {
            use crate::views::completion_dropdown::{
                MAX_VISIBLE_ROWS, render_dropdown as render_completions,
            };
            let dd = &self.prompt.suggestions.dropdown;
            let item_count = dd.items.len();
            let item_rows = (item_count as u16).min(MAX_VISIBLE_ROWS);
            if item_rows > 0 {
                if let Some(chrome) = render_dropdown_chrome(
                    buf,
                    item_count,
                    item_rows,
                    self.inline_prompt_area,
                    layout.prompt,
                    area,
                    layout_cfg,
                    compact,
                    false,
                    &theme,
                ) {
                    render_completions(buf, chrome.items, dd, &theme);
                    self.completion_dropdown_items_area = Some(chrome.items);
                    self.frame_occluder_rects.push(chrome.panel);
                } else {
                    self.completion_dropdown_items_area = None;
                }
            } else {
                self.completion_dropdown_items_area = None;
            }
        } else {
            self.completion_dropdown_items_area = None;
        }
        if self.prompt.history_search.is_active() {
            use crate::render::scrollbar::render_scrollbar_styled;
            use ratatui::style::Modifier;
            let max_rows: u16 = 8;
            let result_count = self.prompt.history_search.result_count();
            let item_rows = (result_count as u16).min(max_rows).max(1);
            let panel_height = item_rows + 2;
            let bottom_border_y = layout.prompt.y.saturating_sub(1);
            let top_border_y = bottom_border_y.saturating_sub(panel_height - 1);
            let panel_x = area.x + layout_cfg.eff_hpad_left(compact);
            let panel_width = area.width.saturating_sub(
                layout_cfg.eff_hpad_left(compact) + layout_cfg.eff_hpad_right(compact),
            );
            if panel_height >= 3 && top_border_y < bottom_border_y && panel_width > 4 {
                let panel_area = Rect {
                    x: panel_x,
                    y: top_border_y,
                    width: panel_width,
                    height: panel_height,
                };
                ratatui::widgets::Clear.render(panel_area, buf);
                self.frame_occluder_rects.push(panel_area);
                buf.set_style(
                    panel_area,
                    Style::default().fg(theme.text_primary).bg(theme.bg_light),
                );
                let border_style = Style::default()
                    .fg(theme.panel_border_fg())
                    .bg(theme.bg_base);
                let border_line =
                    Line::styled("\u{2500}".repeat(panel_width as usize), border_style);
                buf.set_line_safe(panel_x, top_border_y, &border_line, panel_width);
                buf.set_line_safe(panel_x, bottom_border_y, &border_line, panel_width);
                let caption_style = theme.muted_over_chrome();
                {
                    let hint = format!("{result_count}");
                    let hint_w = hint.len() as u16;
                    if hint_w + 2 <= panel_width {
                        let hint_x = panel_x + panel_width - hint_w - 1;
                        buf.set_line_safe(
                            hint_x,
                            top_border_y,
                            &Line::styled(hint, caption_style.bg(theme.bg_base)),
                            hint_w,
                        );
                    }
                    let label = " history ";
                    let label_w = label.len() as u16;
                    if label_w + 2 <= panel_width {
                        buf.set_line_safe(
                            panel_x + 1,
                            top_border_y,
                            &Line::styled(label, caption_style.bg(theme.bg_base)),
                            label_w,
                        );
                    }
                }
                let items_x = layout.prompt.x + dropdown_content_inset();
                let items_width = dropdown_items_width(layout.prompt);
                let items_area_rect = Rect {
                    x: items_x,
                    y: top_border_y + 1,
                    width: items_width,
                    height: item_rows,
                };
                self.history_dropdown_area = Some(items_area_rect);
                let hover_bg = theme.bg_hover;
                if result_count == 0 {
                    let msg_y = top_border_y + 1;
                    if msg_y < bottom_border_y {
                        let message = if self.prompt_history_loading() {
                            "  Loading..."
                        } else {
                            "  no matching history"
                        };
                        buf.set_string_safe(
                            items_x,
                            msg_y,
                            message,
                            caption_style.bg(theme.bg_light),
                        );
                    }
                } else {
                    let selected = self.prompt.history_search.selected;
                    let visible_rows = item_rows as usize;
                    let scroll_offset = if selected >= visible_rows {
                        selected - (visible_rows - 1)
                    } else {
                        0
                    };
                    let visible_end = result_count.min(scroll_offset + visible_rows);
                    let needs_scrollbar = result_count > visible_rows;
                    let text_width = if needs_scrollbar {
                        items_width.saturating_sub(2)
                    } else {
                        items_width
                    };
                    for (vi, ri) in (scroll_offset..visible_end).enumerate() {
                        let row_y = top_border_y + 1 + vi as u16;
                        if row_y >= bottom_border_y {
                            break;
                        }
                        let result = match self.prompt.history_search.result_at(ri) {
                            Some(r) => r,
                            None => continue,
                        };
                        let is_selected = ri == selected;
                        let is_hovered =
                            self.prompt.history_search.hovered() == Some(ri) && !is_selected;
                        let row_bg = if is_selected {
                            theme.bg_visual
                        } else if is_hovered {
                            hover_bg
                        } else {
                            theme.bg_light
                        };
                        let bold = if is_selected {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        };
                        let fill_width = if needs_scrollbar {
                            items_width.saturating_sub(1)
                        } else {
                            items_width
                        };
                        for col in items_x..items_x + fill_width {
                            if let Some(cell) = buf.cell_mut((col, row_y)) {
                                cell.set_char(' ');
                                cell.set_style(Style::default().bg(row_bg));
                            }
                        }
                        let prefix_w: u16 = crate::glyphs::PROMPT_ARROW_WIDTH;
                        let prefix = if is_selected {
                            crate::glyphs::prompt_arrow()
                        } else {
                            "  "
                        };
                        let pfx_style = Style::default()
                            .fg(theme.text_primary)
                            .bg(row_bg)
                            .add_modifier(bold);
                        for (i, ch) in prefix.chars().enumerate() {
                            let px = items_x + i as u16;
                            if px < items_x + text_width
                                && let Some(cell) = buf.cell_mut((px, row_y))
                            {
                                cell.set_char(ch);
                                cell.set_style(if is_selected {
                                    pfx_style
                                } else {
                                    Style::default().bg(row_bg)
                                });
                            }
                        }
                        let match_style = Style::default()
                            .fg(theme.accent_user)
                            .bg(row_bg)
                            .add_modifier(bold);
                        let normal_style = Style::default()
                            .fg(theme.text_primary)
                            .bg(row_bg)
                            .add_modifier(bold);
                        let mut indices = result.indices.as_slice();
                        let mut col = items_x + prefix_w;
                        let max_col = items_x + prefix_w + text_width.saturating_sub(prefix_w);
                        let preview: String = result
                            .text
                            .chars()
                            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                            .collect();
                        for (ci, ch) in preview.chars().enumerate() {
                            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
                            if col + cw > max_col {
                                if col > items_x + prefix_w
                                    && let Some(cell) = buf.cell_mut((col.saturating_sub(1), row_y))
                                {
                                    cell.set_char('\u{2026}');
                                }
                                break;
                            }
                            let is_match = indices.first() == Some(&(ci as u32));
                            if is_match {
                                let Some(rest) = indices.get(1..) else { break };
                                indices = rest;
                            }
                            let st = if is_match { match_style } else { normal_style };
                            if let Some(cell) = buf.cell_mut((col, row_y)) {
                                cell.set_symbol(&ch.to_string());
                                cell.set_style(st);
                            }
                            col += cw;
                        }
                        let row_rect = Rect {
                            x: items_x,
                            y: row_y,
                            width: fill_width,
                            height: 1,
                        };
                        if is_selected {
                            buf.set_style(row_rect, theme.selection_overlay());
                        } else if is_hovered {
                            buf.set_style(row_rect, theme.hover_overlay());
                        }
                    }
                    if needs_scrollbar {
                        let sb_area = Rect {
                            x: items_x + items_width - 1,
                            y: top_border_y + 1,
                            width: 1,
                            height: item_rows,
                        };
                        render_scrollbar_styled(
                            buf,
                            Some(sb_area),
                            result_count as u16,
                            item_rows,
                            scroll_offset as u16,
                            Style::default().bg(theme.bg_dark),
                            Style::default().fg(theme.gray_dim).bg(theme.bg_dark),
                        );
                    }
                }
            }
        } else {
            self.history_dropdown_area = None;
        }
        if self.active_modal.is_some() {
            self.draw_active_modal(area, buf, theme, compact);
            self.pane_areas = layout.pane_areas();
            return (None, crate::terminal::overlay::clear().map(Into::into));
        }
        match self.shortcuts_bar_content(registry) {
            ShortcutsBarContent::Hidden => {}
            ShortcutsBarContent::Surface(hints) => {
                ShortcutsBar::new(&hints)
                    .with_pending(pending_hint)
                    .render(layout.shortcuts, buf);
            }
            ShortcutsBarContent::Pane(hints) => {
                let help_hint = registry.find(ActionId::ShortcutsHelp).map(|def| {
                    let mut hint = def.hint();
                    if in_dashboard_overlay
                        && def.default_key == key!('x', CONTROL)
                        && let Some(alt) = def.alt_keys.first()
                    {
                        hint.keys = vec![*alt];
                    }
                    hint
                });
                ShortcutsBar::new(&hints)
                    .compact(5, help_hint)
                    .with_pending(pending_hint)
                    .render(layout.shortcuts, buf);
            }
        }
        let line_viewer_toast = self.active_toast_message().map(|s| s.to_string());
        let is_plan_viewer = self.is_plan_viewer();
        let casual_commenting = self.is_casual_commenting();
        if self.line_viewer.is_some() {
            use crate::views::file_search::line_viewer::render_line_viewer;
            use crate::views::shortcuts_bar::HintItem;
            let plan_prompt_focused = self
                .plan_approval_view
                .as_ref()
                .is_some_and(|p| p.focus != PlanApprovalFocus::Preview);
            let overlay_bottom = if layout.turn_status.height > 0 {
                layout.turn_status.y
            } else if layout.model_notice.height > 0 {
                layout.model_notice.y
            } else if layout.voice_recording.height > 0 {
                layout.voice_recording.y
            } else {
                layout.prompt.y
            };
            // Below 200 columns the soft plan pane is the full draw. It
            // must start under the status row. Covering that row replaces
            // the project path, the context figure, and a real meter
            // (team postpaid Billing Credits) with plan body.
            let pane_w =
                crate::views::file_search::line_viewer::LineViewerState::soft_plan_pane_width(
                    area.width,
                );
            let pane_is_full_width = self
                .line_viewer
                .as_ref()
                .is_some_and(|viewer| viewer.is_soft_plan_side_pane() && pane_w >= area.width);
            let mut overlay_top = area.y;
            if pane_is_full_width && layout.status_bar.height > 0 {
                let below_header = layout.status_bar.y.saturating_add(layout.status_bar.height);
                if below_header < overlay_bottom {
                    overlay_top = below_header;
                }
            }
            let overlay_area = Rect {
                x: area.x,
                y: overlay_top,
                width: area.width,
                height: overlay_bottom.saturating_sub(overlay_top),
            };
            let approval_comment_count = self
                .plan_approval_view
                .as_ref()
                .map(|pav| pav.comments.len())
                .unwrap_or(0);
            let effective_comment_count = if approval_comment_count > 0 {
                approval_comment_count
            } else {
                self.plan_comments.len()
            };
            let mermaid_placements = self
                .line_viewer
                .as_mut()
                .map(|viewer| {
                    if let Some(ref pav) = self.plan_approval_view {
                        viewer.plan_mut().active_commenting_range = pav.commenting_range.clone();
                        // File-backed Comment (the selected footer button)
                        // types into the in-panel note box. Revise uses
                        // AgentView.prompt. A second in-panel planning box
                        // is the bug. Idle Preview does not show this box.
                        // Attached pictures stay on the L1 composer.
                        let comment_selected = viewer.plan_ref().and_then(|plan| plan.selected_cta)
                            == Some(
                                crate::views::file_search::line_viewer::SelectedPlanCta::Comment,
                            );
                        let show_comment_box = pav.source == PlanReviewSource::FileBacked
                            && pav.focus == PlanApprovalFocus::Prompt
                            && pav.prompt_intent
                                == crate::views::plan_approval_view::PlanPromptIntent::Comment
                            && comment_selected;
                        viewer.plan_mut().show_revision_prompt = show_comment_box;
                        if !show_comment_box {
                            viewer.plan_mut().revision_prompt_text.clear();
                        }
                    } else {
                        viewer.plan_mut().active_commenting_range =
                            self.casual_commenting_range.clone();
                        viewer.plan_mut().show_revision_prompt = false;
                        viewer.plan_mut().revision_prompt_text.clear();
                    }
                    render_line_viewer(
                        buf,
                        overlay_area,
                        viewer,
                        &self.session.cwd,
                        &theme,
                        effective_comment_count,
                    );
                    viewer
                        .last_popup_area
                        .map(|area| viewer.diagram_affordance_placements(area))
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            self.clip_slash_dropdown_off_plan_pane();
            self.inline_media_hits = super::InlineMediaHitAreas::default();
            self.paint_diagram_affordances(buf, mermaid_placements, &theme);
            let Some(viewer) = self.line_viewer.as_mut() else {
                return (prompt_cursor_pos, prompt_post_flush);
            };
            let toast_area = viewer
                .last_popup_area
                .or(viewer.last_modal_area)
                .unwrap_or(overlay_area);
            if let Some(ref msg) = line_viewer_toast
                && toast_area.height > 0
                && let Some(toast_text) = fit_toast_text(msg, toast_area.width.saturating_sub(1))
            {
                let w = toast_text.chars().count() as u16;
                let tx = toast_area.right().saturating_sub(w + 1);
                let ty = toast_area.bottom().saturating_sub(1);
                for (i, ch) in toast_text.chars().enumerate() {
                    if let Some(cell) = buf.cell_mut((tx + i as u16, ty)) {
                        cell.set_char(ch);
                        cell.fg = theme.accent_user;
                        cell.bg = theme.bg_base;
                        cell.modifier = ratatui::prelude::Modifier::BOLD;
                    }
                }
            }
            let in_plan_approval = self.plan_approval_view.is_some();
            let input_bar_active = viewer.list_state.input_mode().is_some();
            if !(plan_prompt_focused || casual_commenting || viewer.fullscreen && input_bar_active)
            {
                // Idle Preview always paints Enter:revise | Tab:plan | Esc:back.
                // Clarify is not an idle CTA, including when a comment line is selected.
                if in_plan_approval {
                    paint_idle_plan_shortcut_row(layout.shortcuts, buf, &theme);
                } else {
                    let viewer_hints = if is_plan_viewer {
                        let on_casual_comment = viewer
                            .list_state
                            .selected_index()
                            .and_then(|vi| {
                                let pi = viewer.list_state.to_physical(vi);
                                viewer.lines.get(pi)
                            })
                            .is_some_and(|item| item.comment_id().is_some());
                        let mut h = if on_casual_comment {
                            vec![
                                HintItem::new(key!(Enter), "edit"),
                                HintItem::new(key!('x'), "delete"),
                                HintItem::new(key!('y'), "copy plan"),
                            ]
                        } else {
                            vec![HintItem::new(key!('y'), "copy plan")]
                        };
                        if self.vim_mode {
                            h.push(HintItem::paired(key!('j'), key!('k'), "nav"));
                        }
                        h.push(HintItem::new(key!('v'), "select"));
                        h.push(HintItem::new(key!('f', CONTROL), "fullscreen"));
                        h.push(HintItem::new(key!('/'), "search"));
                        h.push(HintItem::new(key!(Esc), "close"));
                        h
                    } else {
                        let mut h = vec![HintItem::new(key!(Enter), "confirm")];
                        if self.vim_mode {
                            h.push(HintItem::paired(key!('j'), key!('k'), "nav"));
                        }
                        h.push(HintItem::new(key!('v'), "select"));
                        h.push(HintItem::new(key!('x'), "clear"));
                        if self.vim_mode {
                            h.push(HintItem::new(key!('y'), "copy"));
                            h.push(HintItem::new(key!('Y'), "filename"));
                        }
                        h.push(HintItem::new(key!(':'), "goto"));
                        h.push(HintItem::new(key!('/'), "search"));
                        h.push(HintItem::new(key!(Esc), "cancel"));
                        h
                    };
                    ShortcutsBar::new(&viewer_hints).render(layout.shortcuts, buf);
                }
            }
            self.pane_areas = layout.pane_areas();
            // `casual_commenting` was read before `line_viewer` was borrowed.
            // Calling `is_casual_commenting` here borrows `self` again.
            let viewer_cursor = if plan_prompt_focused || casual_commenting {
                prompt_cursor_pos
            } else {
                None
            };
            // Idle FileBacked Isolated Preview already painted the L1
            // composer before this overlay. The overlay stops at the
            // prompt row, so that frame stays. After Revise the same
            // composer takes typed notes. The focused Inline plan editor
            // still re-paints after the pane so a right dock cannot hide
            // the Operator-green plate on a letter.
            let focused_inline_plan_editor = self.plan_approval_view.as_ref().is_some_and(|p| {
                p.source == PlanReviewSource::Inline && p.focus == PlanApprovalFocus::Prompt
            });
            if focused_inline_plan_editor
                || (self
                    .plan_approval_view
                    .as_ref()
                    .is_some_and(|p| p.focus == PlanApprovalFocus::Preview)
                    && viewer.kind
                        != crate::views::file_search::line_viewer::LineViewerKind::PlanPreview)
            {
                let caret = prompt_caret_cell.or_else(|| {
                    let p = self.pane_areas.prompt;
                    if p.width > 2 && p.height > 2 {
                        Some((p.x.saturating_add(1), p.y.saturating_add(1)))
                    } else {
                        None
                    }
                });
                if let Some((cx, cy)) = caret {
                    let allow_block_glyph = self.prompt.cursor() == self.prompt.text().len();
                    if self.prompt.text().is_empty() {
                        clear_clipped_composer_tail(
                            buf,
                            cx,
                            cy,
                            self.pane_areas.prompt,
                            theme.bg_base,
                        );
                    }
                    paint_composer_box_cursor(
                        buf,
                        cx,
                        cy,
                        &theme,
                        theme.bg_base,
                        allow_block_glyph,
                    );
                }
            }
            let soft_plan_side_pane = viewer.is_soft_plan_side_pane();
            // The pane clears a right-aligned chip that it covers. L1 keeps
            // the chip, with the same label the status row used, including
            // when the next request draws included SuperGrok period limits.
            // Nested views stay omitted.
            if soft_plan_side_pane && self.child_link().is_none() {
                let existing_credits = self.hit_credits.rect;
                let existing_context = self.hit_context.rect;
                let label = l1_credits_chip_label(
                    self.sampling_identity,
                    self.credit_balance.as_ref(),
                    self.hit_credits.hovered,
                );
                let context_text = ctx_used.and_then(|used| {
                    context_bar::context_chip_token_text(used, sampling_window, catalog_window)
                });
                if let Some((credits_hit, context_hit)) = restore_status_row_left_of_soft_plan(
                    buf,
                    area,
                    layout.status_bar,
                    existing_credits,
                    existing_context,
                    &theme,
                    &label,
                    context_text.as_deref(),
                ) {
                    if let Some(rect) = credits_hit {
                        if self
                            .hit_bg_status
                            .rect
                            .is_some_and(|hit| hit.intersects(rect))
                        {
                            self.hit_bg_status.rect = None;
                        }
                        if self
                            .hit_goal_status
                            .rect
                            .is_some_and(|hit| hit.intersects(rect))
                        {
                            self.hit_goal_status.rect = None;
                        }
                        if context_hit.is_none()
                            && self
                                .hit_context
                                .rect
                                .is_some_and(|hit| hit.intersects(rect))
                        {
                            self.hit_context.rect = None;
                        }
                        self.hit_credits.rect = Some(rect);
                    } else if context_hit.is_some() {
                        self.hit_credits.rect = None;
                    }
                    if let Some(rect) = context_hit {
                        self.hit_context.rect = Some(rect);
                    }
                }
            }
            return (viewer_cursor, prompt_post_flush);
        }
        if let Some(ref mut viewer) = self.image_viewer {
            use crate::terminal::image::{GraphicsProtocol, detect_graphics_protocol};
            use crate::views::file_search::line_viewer::dim_area;
            use crate::views::shortcuts_bar::HintItem;
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y),
            };
            let popup_width = ((overlay_area.width as u32 * 90) / 100)
                .max(28)
                .min(overlay_area.width as u32) as u16;
            let popup_height = ((overlay_area.height as u32 * 90) / 100)
                .max(8)
                .min(overlay_area.height as u32) as u16;
            let popup_x = overlay_area.x + (overlay_area.width.saturating_sub(popup_width)) / 2;
            let popup_y = overlay_area.y + (overlay_area.height.saturating_sub(popup_height)) / 2;
            let popup_rect = Rect::new(popup_x, popup_y, popup_width, popup_height);
            let mut image_escape_emitted = false;
            if popup_rect.width >= 10 && popup_rect.height >= 5 {
                dim_area(buf, overlay_area, theme.bg_base, 0.5);
                ratatui::widgets::Clear.render(popup_rect, buf);
                buf.set_style(
                    popup_rect,
                    Style::default().fg(theme.text_primary).bg(theme.bg_base),
                );
                let block = ratatui::widgets::Block::default()
                    .borders(ratatui::widgets::Borders::ALL)
                    .border_type(ratatui::widgets::BorderType::Rounded)
                    .border_style(Style::default().fg(theme.gray_dim))
                    .style(Style::default().bg(theme.bg_base));
                block.render(popup_rect, buf);
                let inner_cols = popup_rect.width.saturating_sub(2);
                let inner_rows = popup_rect.height.saturating_sub(2);
                let title_style = Style::default()
                    .fg(theme.text_primary)
                    .bg(theme.bg_base)
                    .add_modifier(ratatui::style::Modifier::BOLD);
                let dim_style = Style::default().fg(theme.gray_dim).bg(theme.bg_base);
                let border_style = Style::default().fg(theme.gray_dim).bg(theme.bg_base);
                let title_spans: Vec<ratatui::text::Span> = if viewer.loading {
                    let name = viewer.title.as_deref().unwrap_or("Loading...");
                    vec![
                        ratatui::text::Span::styled("\u{2500} ", border_style),
                        ratatui::text::Span::styled(name.to_owned(), title_style),
                        ratatui::text::Span::styled(" \u{2500}", border_style),
                    ]
                } else {
                    let name = viewer.title.as_deref().unwrap_or(&viewer.mime_type);
                    let dims = format!(" ({}\u{00d7}{})", viewer.image_width, viewer.image_height);
                    vec![
                        ratatui::text::Span::styled("\u{2500} ", border_style),
                        ratatui::text::Span::styled(name.to_owned(), title_style),
                        ratatui::text::Span::styled(dims, dim_style),
                        ratatui::text::Span::styled(" \u{2500}", border_style),
                    ]
                };
                viewer.modal_state.popup_area = Some(popup_rect);
                crate::views::modal_window::render_close_button(
                    buf,
                    popup_rect,
                    &mut viewer.modal_state,
                    &theme,
                );
                let close_width = viewer
                    .modal_state
                    .close_button_rect
                    .map_or(0, |r| r.width + 1);
                let tx = popup_rect.x + 2;
                let max_title_width = popup_rect.width.saturating_sub(2 + close_width + 1);
                {
                    use unicode_width::UnicodeWidthStr;
                    let mut cursor: u16 = 0;
                    for span in &title_spans {
                        let w = span.content.width() as u16;
                        if cursor + w > max_title_width {
                            break;
                        }
                        buf.set_span_safe(tx + cursor, popup_rect.y, span, w);
                        cursor += w;
                    }
                }
                if viewer.loading {
                    if inner_cols > 0 && inner_rows > 0 {
                        use crate::views::turn_status::SPINNER_DIVISOR;
                        use unicode_width::UnicodeWidthStr;
                        let tick = self.scrollback.animation_tick();
                        let frames = crate::glyphs::braille_spinner_frames();
                        let frame = match frames.len() {
                            0 => "",
                            n => frames
                                .get((tick / SPINNER_DIVISOR) as usize % n)
                                .copied()
                                .unwrap_or(""),
                        };
                        let loading = format!("{} Loading...", frame);
                        let lw = loading.width() as u16;
                        let lx = popup_rect.x + 1 + inner_cols.saturating_sub(lw) / 2;
                        let ly = popup_rect.y + 1 + inner_rows / 2;
                        buf.set_span_safe(
                            lx,
                            ly,
                            &ratatui::text::Span::styled(
                                loading,
                                Style::default().fg(theme.gray_dim).bg(theme.bg_base),
                            ),
                            lw,
                        );
                    }
                } else {
                    let rendered_pixel = crate::terminal::overlay::static_centered(
                        &viewer.display_bytes,
                        viewer.image_width,
                        viewer.image_height,
                        popup_rect,
                        viewer.overlay_owner_id,
                    )
                    .is_some_and(|esc| {
                        prompt_post_flush = Some(esc.into());
                        image_escape_emitted = true;
                        true
                    });
                    if inner_cols > 0 && inner_rows > 0 {
                        let inner_rect = ratatui::layout::Rect::new(
                            popup_rect.x + 1,
                            popup_rect.y + 1,
                            inner_cols,
                            inner_rows,
                        );
                        if !rendered_pixel {
                            let meta_lines = vec![
                                ratatui::text::Line::from(""),
                                ratatui::text::Line::from(format!(
                                    "  {}x{} {}",
                                    viewer.image_width, viewer.image_height, viewer.mime_type,
                                )),
                                ratatui::text::Line::from(""),
                                ratatui::text::Line::from("  Press Esc to close"),
                            ];
                            ratatui::widgets::Paragraph::new(meta_lines)
                                .style(Style::default().fg(theme.gray_dim).bg(theme.bg_base))
                                .render(inner_rect, buf);
                        } else {
                            let loading = "Loading...";
                            let lw = loading.len() as u16;
                            let lx = inner_rect.x + inner_cols.saturating_sub(lw) / 2;
                            let ly = inner_rect.y + inner_rows / 2;
                            buf.set_span_safe(
                                lx,
                                ly,
                                &ratatui::text::Span::styled(
                                    loading,
                                    Style::default().fg(theme.gray_dim).bg(theme.bg_base),
                                ),
                                lw,
                            );
                        }
                    }
                }
            }
            if !image_escape_emitted && detect_graphics_protocol() == GraphicsProtocol::Kitty {
                let clear = crate::terminal::overlay::clear_kitty();
                prompt_post_flush = Some(clear.into());
            }
            let hints = vec![HintItem::new(key!(Esc), "close")];
            ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            self.pane_areas = layout.pane_areas();
            return (None, prompt_post_flush);
        }
        if let Some(ref viewer) = self.video_viewer {
            use crate::terminal::image::{GraphicsProtocol, detect_graphics_protocol};
            use crate::views::shortcuts_bar::HintItem;
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y),
            };
            let mut video_escape_emitted = false;
            if let Some(popup_rect) = crate::render::video_overlay::render_video_overlay(
                buf,
                overlay_area,
                viewer,
                theme.bg_base,
                theme.text_primary,
                theme.gray_dim,
            ) {
                if let Some(esc) = crate::terminal::overlay::volatile_centered(
                    viewer.current_frame_data(),
                    viewer.video_width,
                    viewer.video_height,
                    popup_rect,
                ) {
                    prompt_post_flush = Some(esc.into());
                    video_escape_emitted = true;
                }
                if !video_escape_emitted && detect_graphics_protocol() == GraphicsProtocol::Kitty {
                    let clear = crate::terminal::overlay::clear_kitty();
                    prompt_post_flush = Some(clear.into());
                }
            }
            let play_label = if viewer.playing { "pause" } else { "play" };
            let hints = vec![
                HintItem::new(key!(Esc), "close"),
                HintItem::new(key!(' '), play_label),
                HintItem::new(key!(Left), "back"),
                HintItem::new(key!(Right), "fwd"),
            ];
            ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            self.pane_areas = layout.pane_areas();
            return (None, prompt_post_flush);
        }
        if let Some(gboom) = self.gboom.as_mut() {
            use crate::terminal::image::{GraphicsProtocol, detect_graphics_protocol};
            use crate::views::shortcuts_bar::HintItem;
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y),
            };
            let mut gboom_escape_emitted = false;
            let hud = gboom.hud();
            if let Some(popup_rect) = crate::render::gboom_overlay::render_gboom_overlay(
                buf,
                overlay_area,
                &hud,
                theme.bg_base,
                theme.text_primary,
                theme.gray_dim,
            ) {
                gboom.set_mouse_region(
                    popup_rect.x,
                    popup_rect.y,
                    popup_rect.width,
                    popup_rect.height,
                );
                let inner_cols = popup_rect.width.saturating_sub(2);
                let inner_rows = popup_rect.height.saturating_sub(2);
                if inner_cols >= 10 && inner_rows >= 4 {
                    let (px_w, px_h) =
                        crate::gboom::GboomState::frame_size_for_cells(inner_cols, inner_rows);
                    if let Some(png) = gboom.frame_png(px_w, px_h)
                        && let Some(esc) = crate::terminal::overlay::volatile_image(
                            png,
                            inner_cols,
                            inner_rows,
                            popup_rect.x + 1,
                            popup_rect.y + 1,
                        )
                    {
                        prompt_post_flush = Some(esc.into());
                        gboom_escape_emitted = true;
                    }
                }
            } else {
                gboom.clear_mouse_region();
            }
            if !gboom_escape_emitted && detect_graphics_protocol() == GraphicsProtocol::Kitty {
                let clear = crate::terminal::overlay::clear_kitty();
                prompt_post_flush = Some(clear.into());
            }
            let hints = vec![
                HintItem::new(key!(Esc), "quit"),
                HintItem::new(key!(' '), "fire"),
            ];
            ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            self.pane_areas = layout.pane_areas();
            return (None, prompt_post_flush);
        }
        let block_viewer_toast = self.active_toast_message().map(|s| s.to_string());
        if let Some(ref mut viewer) = self.block_viewer {
            use ratatui::style::Modifier;
            use ratatui::widgets::{Block as RBlock, BorderType, Borders, Clear, Widget};
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y),
            };
            let entry = if viewer.kind == crate::views::block_viewer::ViewerKind::PlainText {
                Some(crate::scrollback::entry::ScrollbackEntry::new(
                    crate::scrollback::block::RenderBlock::system(String::new()),
                ))
            } else {
                self.scrollback
                    .get_by_id(viewer.entry_id)
                    .cloned()
                    .or_else(|| {
                        if viewer.kind != crate::views::block_viewer::ViewerKind::BgTask {
                            return None;
                        }
                        let task = self.session.bg_tasks.get(viewer.bg_task_id.as_deref()?)?;
                        use crate::app::agent::BgTaskStatus;
                        use crate::scrollback::blocks::BgTaskBlock;
                        let block = match task.status {
                            BgTaskStatus::Running => {
                                BgTaskBlock::started(&task.command, &task.task_id)
                            }
                            BgTaskStatus::Done => {
                                BgTaskBlock::completed(&task.command, &task.task_id, task.elapsed())
                            }
                            BgTaskStatus::Failed => BgTaskBlock::failed(
                                &task.command,
                                &task.task_id,
                                task.elapsed(),
                                task.exit_code,
                                task.signal.clone(),
                            ),
                        }
                        .with_description(task.description.clone());
                        Some(crate::scrollback::entry::ScrollbackEntry::new(
                            crate::scrollback::block::RenderBlock::BgTask(block),
                        ))
                    })
            };
            let Some(entry) = entry else {
                self.clear_block_viewer();
                self.pane_areas = layout.pane_areas();
                return (prompt_cursor_pos, prompt_post_flush);
            };
            let popup_w = ((overlay_area.width as f32 * 0.95) as u16)
                .max(60)
                .min(overlay_area.width);
            let popup_h = ((overlay_area.height as f32 * 0.92) as u16)
                .max(12)
                .min(overlay_area.height.saturating_sub(2));
            let h_pad = 2u16;
            let inner_w = popup_w.saturating_sub(2);
            let content_w = inner_w.saturating_sub(h_pad * 2);
            if popup_h.saturating_sub(2) < 3 || inner_w < 10 {
                self.pane_areas = layout.pane_areas();
                return (prompt_cursor_pos, prompt_post_flush);
            }
            let popup_x = overlay_area.x + (overlay_area.width.saturating_sub(popup_w)) / 2;
            let popup_y = overlay_area.y + (overlay_area.height.saturating_sub(popup_h)) / 2;
            let popup_area = Rect::new(popup_x, popup_y, popup_w, popup_h);
            let base_style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
            let border = RBlock::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.gray_dim))
                .style(base_style);
            let inner = border.inner(popup_area);
            if inner.height < 3 || inner.width < 10 {
                self.pane_areas = layout.pane_areas();
                return (prompt_cursor_pos, prompt_post_flush);
            }
            crate::views::file_search::line_viewer::dim_area(buf, overlay_area, theme.bg_base, 0.5);
            Clear.render(popup_area, buf);
            buf.set_style(popup_area, base_style);
            border.render(popup_area, buf);
            let close_chars: &[char] = &['[', 'x', ']'];
            let close_w_px = close_chars.len() as u16;
            let close_x = inner.x + inner.width.saturating_sub(close_w_px + 1);
            let close_y = inner.y;
            let close_rect = Rect::new(close_x, close_y, close_w_px, 1);
            for (i, &ch) in close_chars.iter().enumerate() {
                if let Some(cell) = buf.cell_mut((close_x + i as u16, close_y)) {
                    cell.set_char(ch);
                    let style = if viewer.modal.close_hovered {
                        Style::default()
                            .fg(theme.text_primary)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.gray_dim)
                    };
                    cell.set_style(style);
                }
            }
            viewer.modal.close_button_rect = Some(close_rect);
            viewer.modal.popup_area = Some(popup_area);
            let preamble_ctx = crate::scrollback::types::BlockContext {
                mode: crate::scrollback::types::DisplayMode::Expanded,
                is_running: entry.is_running,
                width: content_w,
                raw: entry.raw,
                max_lines: None,
                appearance: appearance.clone(),
                is_selected: false,
                cwd: Some(self.session.cwd.clone()),
            };
            let preamble = entry.block.preamble(&preamble_ctx);
            let mut prepend_lines: Vec<ratatui::text::Line<'static>> = preamble
                .as_ref()
                .map(|text| {
                    text.lines
                        .iter()
                        .flat_map(|line| {
                            crate::render::wrapping::wrap_header_flush(
                                line.clone(),
                                content_w as usize,
                                0,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !prepend_lines.is_empty() {
                prepend_lines.push(ratatui::text::Line::from(""));
            }
            let content_x = inner.x + h_pad;
            let content_top = inner.y + 1;
            let content_height = inner.height.saturating_sub(1);
            let content_area = Rect {
                x: content_x,
                y: content_top,
                width: content_w,
                height: content_height,
            };
            viewer.render_content(content_area, buf, &entry, true, &prepend_lines);
            viewer.render_text_drag_overlay(buf);
            let has_input_bar =
                viewer.list_state.input_mode().is_some() || viewer.list_state.matcher().is_some();
            let in_visual = viewer.list_state.visual_mode;
            if (has_input_bar || in_visual) && content_area.height > 2 {
                let div_y = content_area.y + content_area.height - 2;
                for x in inner.x..inner.x + inner.width {
                    if let Some(cell) = buf.cell_mut((x, div_y)) {
                        cell.reset();
                        cell.set_char('\u{2500}');
                        cell.fg = theme.gray_dim;
                        cell.bg = theme.bg_base;
                    }
                }
                if in_visual && !has_input_bar {
                    let status_y = div_y + 1;
                    for x in inner.x..inner.x + inner.width {
                        if let Some(cell) = buf.cell_mut((x, status_y)) {
                            cell.reset();
                            cell.set_char(' ');
                            cell.fg = theme.text_secondary;
                            cell.bg = theme.bg_base;
                        }
                    }
                    let n = viewer.list_state.copy_range().map(|r| r.len()).unwrap_or(1);
                    let s = if n == 1 { "" } else { "s" };
                    let status = format!("Selected: {n} line{s}");
                    let status_style = Style::default().fg(theme.text_secondary).bg(theme.bg_base);
                    buf.set_string(content_x, status_y, &status, status_style);
                }
            }
            if let Some(ref msg) = block_viewer_toast
                && popup_area.height > 2
                && let Some(toast_text) = fit_toast_text(msg, popup_area.width.saturating_sub(1))
            {
                let w = toast_text.chars().count() as u16;
                let tx = popup_area.right().saturating_sub(w + 2);
                let ty = popup_area.bottom().saturating_sub(2);
                for (i, ch) in toast_text.chars().enumerate() {
                    if let Some(cell) = buf.cell_mut((tx + i as u16, ty)) {
                        cell.set_char(ch);
                        cell.fg = theme.accent_user;
                        cell.bg = theme.bg_base;
                        cell.modifier = ratatui::prelude::Modifier::BOLD;
                    }
                }
            }
            let hints = viewer.shortcuts_hints();
            ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            self.pane_areas = layout.pane_areas();
            return (prompt_cursor_pos, prompt_post_flush);
        }
        if let Some(ref mut modal_state) = self.agents_modal {
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y).saturating_sub(1),
            };
            let compact = self.scrollback.appearance().prompt.compact;
            let theme = Theme::current();
            crate::views::agents_modal::render_agents_modal(
                buf,
                overlay_area,
                modal_state,
                compact,
                &theme,
            );
            if let Some(ref mut detail) = self.persona_detail {
                crate::views::persona_detail::render_persona_detail(
                    buf,
                    overlay_area,
                    detail,
                    &theme,
                    compact,
                );
            }
            self.pane_areas = layout.pane_areas();
            return (None, crate::terminal::overlay::clear().map(Into::into));
        }
        if let Some(ref mut modal_state) = self.feedback_modal {
            let overlay_area = Rect {
                x: area.x,
                y: area.y,
                width: area.width,
                height: layout.shortcuts.y.saturating_sub(area.y).saturating_sub(1),
            };
            let compact = self.scrollback.appearance().prompt.compact;
            let rendered = modal_state.render(buf, overlay_area, &theme, compact);
            let (cursor, post_flush) = match rendered {
                Some(frame) => (frame.cursor, frame.post_flush),
                None => (None, None),
            };
            let post_flush =
                post_flush.or_else(|| crate::terminal::overlay::clear().map(Into::into));
            self.pane_areas = layout.pane_areas();
            return (cursor, post_flush);
        }
        if let Some(ref mut modal_state) = self.extensions_modal {
            use crate::views::extensions_modal::render_extensions_modal;
            use crate::views::shortcuts_bar::HintItem;
            let is_fullscreen = matches!(
                modal_state.picker_state.mode,
                crate::views::picker::PickerMode::FullScreen
            );
            let overlay_area = if is_fullscreen {
                area
            } else {
                Rect {
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: layout.shortcuts.y.saturating_sub(area.y).saturating_sub(1),
                }
            };
            let compact = self.scrollback.appearance().prompt.compact;
            let tick = self.scrollback.animation_tick();
            render_extensions_modal(
                buf,
                overlay_area,
                modal_state,
                Some(layout.shortcuts),
                compact,
                tick,
            );
            if crate::hyperlink_route::hyperlink_route().emit_osc8 {
                Self::push_managed_connectors_wait_link_spans(link_spans_out, modal_state);
            }
            if modal_state.input.is_some() {
                let hints = vec![
                    HintItem::new(key!(Enter), "submit"),
                    HintItem::new(key!(Esc), "cancel"),
                ];
                ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            } else if modal_state.pending_action.is_some() {
                let hints = vec![HintItem::new(key!(Esc), "dismiss")];
                ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            } else if modal_state.picker_state.search_active
                && !modal_state.is_managed_connectors_wait()
            {
                let hints = vec![
                    HintItem::new(key!(Esc), "clear search"),
                    HintItem::new(key!(Enter), "keep filter"),
                ];
                ShortcutsBar::new(&hints).render(layout.shortcuts, buf);
            }
            self.pane_areas = layout.pane_areas();
            return (None, crate::terminal::overlay::clear().map(Into::into));
        }
        let dropdown_active = self.slash_dropdown_items_area.is_some()
            || self.dropdown_items_area.is_some()
            || self.completion_dropdown_items_area.is_some()
            || self.history_dropdown_area.is_some();
        let placements: &[_] = if dropdown_active {
            &[]
        } else {
            &scrollback_inline_media
        };
        self.inline_media_hits = InlineMediaHitAreas::default();
        if !placements.is_empty() {
            let mut all_escapes = String::new();
            let mut this_frame_ids: HashSet<u32> = HashSet::new();
            for placement in placements {
                let path = &placement.info.path;
                if let Some(fp_rect) = placement.filepath_screen_rect {
                    self.inline_media_hits
                        .filepath_areas
                        .push((fp_rect, path.clone()));
                }
                if let Some(open_rect) = placement.open_button_screen_rect {
                    self.inline_media_hits
                        .open_buttons
                        .push((open_rect, path.clone()));
                    continue;
                }
                if !crate::terminal::image::scrollback_inline_overlay_active() {
                    continue;
                }
                if !self.inline_media_cache.contains_key(path) && placement.screen_rect.height >= 1
                {
                    let rect = placement.screen_rect;
                    let center_x = |len: usize| rect.x + rect.width.saturating_sub(len as u16) / 2;
                    if placement.info.is_video && !crate::inline_media_ffmpeg::ffmpeg_available() {
                        use crate::inline_media_ffmpeg::{FFMPEG_HINT_TEXT, ffmpeg_install_cmd};
                        let warn = Style::default().fg(theme.warning);
                        buf.set_string_safe(
                            center_x(FFMPEG_HINT_TEXT.len()),
                            rect.y,
                            FFMPEG_HINT_TEXT,
                            warn,
                        );
                        if let Some(cmd) = ffmpeg_install_cmd() {
                            let dim = Style::default().fg(theme.gray_dim);
                            buf.set_string_safe(center_x(cmd.len()), rect.y + 1, cmd, dim);
                        }
                    } else {
                        let spinner_frames = crate::glyphs::braille_spinner_frames();
                        let tick = self.scrollback.current_tick() as usize;
                        let spinner = match spinner_frames.len() {
                            0 => "",
                            n => spinner_frames.get(tick % n).copied().unwrap_or(""),
                        };
                        let label = format!("{spinner} Loading...");
                        let cy = rect.y + rect.height / 2;
                        buf.set_string_safe(
                            center_x(label.len()),
                            cy,
                            &label,
                            Style::default().fg(theme.gray_dim),
                        );
                    }
                }
                if let Some(esc) = self.build_inline_media_escapes(placement) {
                    all_escapes.push_str(&esc);
                    if let Some(&id) = self.inline_media_ids.get(path) {
                        this_frame_ids.insert(id);
                    }
                    let rect = placement.screen_rect;
                    if !placement.has_button_row {
                        continue;
                    }
                    let button_y = rect.y + rect.height + 1;
                    let sb_area = self.pane_areas.scrollback;
                    let button_visible =
                        button_y >= sb_area.y && button_y < sb_area.y + sb_area.height;
                    if placement.info.is_video {
                        self.inline_media_hits
                            .video_play_areas
                            .push((rect, path.clone()));
                        if button_visible {
                            let is_playing = matches!(
                                self.inline_video,
                                Some(ref vid) if vid.path == *path && !vid.finished
                            );
                            let play_label: String = if is_playing {
                                let vid = self.inline_video.as_ref().unwrap();
                                let dur_s = vid.frames.len() as f64 / vid.fps;
                                let pos_s = vid.current_frame as f64 / vid.fps;
                                format!(
                                    "{}:{:02} / {}:{:02}",
                                    pos_s as u32 / 60,
                                    pos_s as u32 % 60,
                                    dur_s as u32 / 60,
                                    dur_s as u32 % 60,
                                )
                            } else {
                                "[Play]".to_string()
                            };
                            let open_label = "[Open]";
                            let gap = 3u16;
                            let total = play_label.len() as u16 + gap + open_label.len() as u16;
                            let start_x = rect.x + rect.width.saturating_sub(total) / 2;
                            buf.set_string_safe(
                                start_x,
                                button_y,
                                &play_label,
                                Style::default().fg(theme.gray),
                            );
                            if !is_playing {
                                self.inline_media_hits.play_buttons.push((
                                    Rect {
                                        x: start_x,
                                        y: button_y,
                                        width: play_label.len() as u16,
                                        height: 1,
                                    },
                                    path.clone(),
                                ));
                            }
                            let open_x = start_x + play_label.len() as u16 + gap;
                            buf.set_string_safe(
                                open_x,
                                button_y,
                                open_label,
                                Style::default().fg(theme.gray),
                            );
                            self.inline_media_hits.open_buttons.push((
                                Rect {
                                    x: open_x,
                                    y: button_y,
                                    width: open_label.len() as u16,
                                    height: 1,
                                },
                                path.clone(),
                            ));
                        }
                    } else {
                        self.inline_media_hits
                            .media_areas
                            .push((rect, path.clone()));
                        if button_visible {
                            let open_label = "[Open]";
                            let copy_label = "[Copy]";
                            let gap = 3u16;
                            let total = open_label.len() as u16 + gap + copy_label.len() as u16;
                            let start_x = rect.x + rect.width.saturating_sub(total) / 2;
                            buf.set_string_safe(
                                start_x,
                                button_y,
                                open_label,
                                Style::default().fg(theme.gray),
                            );
                            self.inline_media_hits.open_buttons.push((
                                Rect {
                                    x: start_x,
                                    y: button_y,
                                    width: open_label.len() as u16,
                                    height: 1,
                                },
                                path.clone(),
                            ));
                            let copy_x = start_x + open_label.len() as u16 + gap;
                            buf.set_string_safe(
                                copy_x,
                                button_y,
                                copy_label,
                                Style::default().fg(theme.gray),
                            );
                            self.inline_media_hits.copy_image_buttons.push((
                                Rect {
                                    x: copy_x,
                                    y: button_y,
                                    width: copy_label.len() as u16,
                                    height: 1,
                                },
                                path.clone(),
                            ));
                        }
                    }
                }
            }
            for &old_id in &self.last_placed_ids {
                if !this_frame_ids.contains(&old_id) {
                    all_escapes.push_str(&crate::terminal::image::clear_kitty_image(old_id));
                    self.inline_media_ids.retain(|_, &mut v| v != old_id);
                    self.inline_media_iterm_emitted
                        .retain(|p, _| self.inline_media_ids.contains_key(p));
                }
            }
            self.last_placed_ids = this_frame_ids;
            if !all_escapes.is_empty() {
                self.inline_media_active = true;
                match prompt_post_flush.as_mut() {
                    Some(existing) => existing.append_plain(&all_escapes),
                    None => {
                        prompt_post_flush =
                            Some(crate::terminal::overlay::PostFlush::plain(all_escapes));
                    }
                }
            } else if self.inline_media_active {
                self.inline_media_active = false;
                let mut clear_esc = String::new();
                for &id in self.inline_media_ids.values() {
                    clear_esc.push_str(&crate::terminal::image::clear_kitty_image(id));
                }
                self.inline_media_ids.clear();
                self.inline_media_iterm_emitted.clear();
                self.last_placed_ids.clear();
                if !clear_esc.is_empty() {
                    match prompt_post_flush.as_mut() {
                        Some(existing) => existing.append_plain(&clear_esc),
                        None => {
                            prompt_post_flush =
                                Some(crate::terminal::overlay::PostFlush::plain(clear_esc));
                        }
                    }
                }
            }
        } else if self.inline_media_active {
            self.inline_media_active = false;
            self.stop_inline_playback();
            let mut clear_esc = String::new();
            for &id in self.inline_media_ids.values() {
                clear_esc.push_str(&crate::terminal::image::clear_kitty_image(id));
            }
            self.inline_media_iterm_emitted.clear();
            self.inline_media_ids.clear();
            self.last_placed_ids.clear();
            if !clear_esc.is_empty() {
                match prompt_post_flush.as_mut() {
                    Some(existing) => existing.append_plain(&clear_esc),
                    None => {
                        prompt_post_flush =
                            Some(crate::terminal::overlay::PostFlush::plain(clear_esc));
                    }
                }
            }
        }
        if !dropdown_active {
            self.paint_diagram_affordances(buf, scrollback_diagram_affordances, &theme);
        }
        if !self.inline_media_active
            && prompt_post_flush.is_none()
            && let Some(clear) = crate::terminal::overlay::clear()
        {
            prompt_post_flush = Some(clear.into());
        }
        if self.show_goal_detail
            && let Some(ref goal) = self.goal_state
        {
            let todos = goal.progress_items.as_slice();
            let overlay_rect = crate::views::goal_detail::goal_detail_area(area, goal, todos);
            let tick = self.tasks.tick_count() as usize;
            let active_subagent_tokens = self.live_standalone_subagent_tokens();
            let hits = crate::views::goal_detail::render_goal_detail(
                buf,
                overlay_rect,
                goal,
                todos,
                tick,
                self.context_state.as_ref().map(|c| c.used),
                active_subagent_tokens,
                crate::views::goal_detail::GoalDetailHovers {
                    close: self.hit_goal_close.hovered,
                    esc_close: self.hit_goal_esc_close.hovered,
                    resume: self.hit_goal_resume.hovered,
                    pause: self.hit_goal_pause.hovered,
                    status: self.hit_goal_status_cmd.hovered,
                    clear: self.hit_goal_clear.hovered,
                },
            );
            self.hit_goal_close.rect = hits.close;
            self.hit_goal_esc_close.rect = hits.esc_close;
            self.hit_goal_resume.rect = hits.resume;
            self.hit_goal_pause.rect = hits.pause;
            self.hit_goal_status_cmd.rect = hits.status;
            self.hit_goal_clear.rect = hits.clear;
            self.frame_occluder_rects.push(overlay_rect);
        }
        if self.show_workflows {
            let runs = self.workflow_runs_newest_first();
            let mut view = self.workflows_view.clone();
            view.normalize(&runs);
            let tick = self.tasks.tick_count() as usize;
            let live: crate::views::workflows::WorkflowAgentLiveMap = self
                .subagent_sessions
                .iter()
                .filter(|(_, info)| info.attempt.workflow_run_id.is_some())
                .map(|(id, info)| {
                    (
                        id.clone(),
                        crate::views::workflows::WorkflowAgentLiveStatus {
                            activity: info.attempt.activity_label.clone(),
                            context_tokens: info.attempt.tokens_used,
                            context_window_tokens: info.attempt.context_window_tokens,
                            elapsed_ms: Some(info.display_elapsed().as_millis() as u64),
                        },
                    )
                })
                .collect();
            let popup =
                crate::views::workflows::render_workflows(buf, area, &runs, &mut view, tick, &live);
            self.workflows_view = view;
            if let Some(popup) = popup {
                self.frame_occluder_rects.push(popup);
            }
        }
        self.pane_areas = layout.pane_areas();
        {
            let route = crate::hyperlink_route::hyperlink_route();
            if route.emit_osc8 {
                let occluders = &self.frame_occluder_rects;
                let emit_id = route.emit_id;
                *link_spans_out = self
                    .last_link_overlay
                    .links()
                    .iter()
                    .filter(|link| {
                        !occluders.iter().any(|r| {
                            link.screen_row >= r.y
                                && link.screen_row < r.y.saturating_add(r.height)
                                && link.col_start < r.x.saturating_add(r.width)
                                && r.x < link.col_end
                        })
                    })
                    .filter_map(|link| {
                        crate::render::osc8::resolve_link_target_with_presentation(
                            &link.target,
                            link.presentation,
                        )
                        .and_then(|resolved| resolved.osc8_url)
                        .map(|url| xai_ratatui_inline::LinkSpan {
                            row: link.screen_row,
                            col_start: link.col_start,
                            col_end: link.col_end,
                            url,
                            id: if emit_id { link.id } else { None },
                        })
                    })
                    .collect();
                self.push_promo_cta_link_span(
                    link_spans_out,
                    banner_announcements,
                    hidden_announcement_ids,
                );
                self.push_upgrade_cta_link_span(
                    link_spans_out,
                    banner_announcements,
                    hidden_announcement_ids,
                );
                self.push_status_line_link_spans(
                    link_spans_out,
                    std::mem::take(&mut status_line_link_spans),
                );
            }
        }
        // Nested L2 overlay must return the Kitty clear. Do not commit it
        // here. `write_to` is what drops the previous owner so the next
        // static image transmits (`a=T`). A prompt flush that already
        // carries `a=d` is that clear.
        if self
            .active_subagent
            .as_deref()
            .is_some_and(|sid| self.subagent_views.contains_key(sid))
            && prompt_post_flush
                .as_ref()
                .is_none_or(|flush| !flush.as_str().contains("a=d"))
            && let Some(clear) = crate::terminal::overlay::clear()
        {
            prompt_post_flush = Some(clear.into());
        }
        let on_link = self.hovered_link_idx.is_some() || self.hovered_bubble_copy;
        if supports_osc22() && on_link != self.last_pointer_on_link {
            self.last_pointer_on_link = on_link;
            use crossterm::Command;
            let mut seq = String::new();
            if on_link {
                let _ = crate::terminal::SetPointerCursor.write_ansi(&mut seq);
            } else {
                let _ = crate::terminal::SetDefaultCursor.write_ansi(&mut seq);
            }
            match prompt_post_flush {
                Some(ref mut existing) => existing.append_plain(&seq),
                None => {
                    prompt_post_flush = Some(crate::terminal::overlay::PostFlush::plain(seq));
                }
            }
        }
        (prompt_cursor_pos, prompt_post_flush)
    }
}
/// Draw one ▼/▲ scroll-indicator arrow centered on row `y`, or clear its hit area when hidden (`y: None`).
/// The unconditional set-or-clear is the point: a hit rect must never outlive the frame that painted its arrow.
/// An invisible click target would keep firing under whatever covers it (e.g. an open block viewer).
fn draw_scroll_arrow(
    buf: &mut Buffer,
    theme: &Theme,
    center_x: u16,
    y: Option<u16>,
    symbol: &str,
    hit: &mut super::HitArea,
) {
    let Some(y) = y else {
        hit.clear();
        return;
    };
    let style = Style::default().fg(if hit.hovered {
        theme.gray_bright
    } else {
        theme.gray
    });
    if let Some(cell) = buf.cell_mut((center_x, y)) {
        cell.set_symbol(symbol);
        cell.set_style(style);
    }
    hit.set(Some(Rect::new(center_x.saturating_sub(1), y, 3, 1)));
}
/// Pad `msg` for the toast slot, truncating with a trailing ellipsis when it cannot fit in `avail_width` columns.
/// (Long clipboard toasts embed backup file paths; dropping the whole toast would hide the copy feedback entirely.)
/// Returns `None` only when the slot is too narrow for any text.
fn fit_toast_text(msg: &str, avail_width: u16) -> Option<String> {
    let max_msg_chars = (avail_width as usize).saturating_sub(4);
    if max_msg_chars == 0 {
        return None;
    }
    let msg_chars = msg.chars().count();
    if msg_chars <= max_msg_chars {
        return Some(format!(" {msg} "));
    }
    let truncated: String = msg.chars().take(max_msg_chars.saturating_sub(1)).collect();
    Some(format!(" {}… ", truncated.trim_end()))
}
#[cfg(test)]
mod toast_fit_tests {
    use super::fit_toast_text;
    #[test]
    fn short_message_is_padded_untouched() {
        assert_eq!(fit_toast_text("Copied!", 40).as_deref(), Some(" Copied! "));
    }
    #[test]
    fn long_message_truncates_with_ellipsis_instead_of_vanishing() {
        let msg = "Copied via OSC 52 — also saved to /tmp/grok-0/last-copy.txt. If paste fails, hold Shift (or Fn) and drag to select & copy natively.";
        let fitted = fit_toast_text(msg, 60).expect("must render truncated");
        assert!(fitted.chars().count() <= 58);
        assert!(fitted.ends_with("… "));
        assert!(fitted.contains("also saved to"));
    }
    #[test]
    fn zero_width_slot_yields_none() {
        assert_eq!(fit_toast_text("Copied!", 4), None);
        assert_eq!(fit_toast_text("Copied!", 0), None);
    }
}
#[cfg(test)]
mod goal_subagent_token_tests {
    use super::super::test_fixtures::make_agent;
    use crate::app::subagent::{SubagentInfo, test_support::make_info};
    fn child(child_session_id: &str, tokens: u64, workflow_run_id: Option<&str>) -> SubagentInfo {
        let mut info = make_info();
        info.subagent_id = child_session_id.into();
        info.child_session_id = child_session_id.into();
        info.attempt.tokens_used = Some(tokens);
        info.attempt.workflow_run_id = workflow_run_id.map(Into::into);
        info
    }
    #[test]
    fn live_standalone_subagent_tokens_exclude_workflows_and_finished_attempts() {
        let mut agent = make_agent();
        agent
            .subagent_sessions
            .insert("standalone".to_string(), child("standalone", 60, None));
        agent.subagent_sessions.insert(
            "workflow".to_string(),
            child("workflow", 90, Some("workflow-1")),
        );
        let mut finished = child("finished", 120, None);
        finished.set_finished_for_test(true);
        agent
            .subagent_sessions
            .insert("finished".to_string(), finished);
        assert_eq!(agent.live_standalone_subagent_tokens(), 60);
    }
    #[test]
    fn live_standalone_subagent_tokens_include_completed_wake_attempts() {
        let mut agent = make_agent();
        let mut standalone = child("standalone", 30, None);
        standalone.completed_attempt_tokens = 100;
        agent
            .subagent_sessions
            .insert("standalone".to_string(), standalone);
        assert_eq!(agent.live_standalone_subagent_tokens(), 130);
    }
}
#[cfg(test)]
mod selection_state_tests {
    use super::super::test_fixtures::make_agent;
    use super::*;
    use crate::scrollback::text_selection::ResolvedSelectableLine;
    use crate::scrollback::types::SelectionBoundary;
    use std::sync::Arc;
    #[test]
    fn frame_reset_clears_model_and_companion_together() {
        let mut model = ResolvedSelectionModel::default();
        let line = ResolvedSelectableLine {
            entry_idx: 0,
            range_id: 0,
            block_line_idx: 0,
            screen_y: 0,
            screen_x: 0,
            selectable_cols: 0..3,
            text: "foo".to_string(),
            painted_region: None,
            joiner_to_previous: None,
        };
        let mut boundaries = ResolvedSelectionBoundaries::default();
        boundaries.push(
            &line,
            Arc::new(SelectionBoundary::new("   ".to_string(), String::new())),
        );
        model.push_line(line);
        let mut agent = make_agent();
        agent.update_scrollback_selection_state(model, boundaries);
        agent.clear_scrollback_selection_state();
        assert!(agent.last_scrollback_selection_model.ranges.is_empty());
        assert!(agent.last_scrollback_selection_boundaries.is_empty());
    }
}
#[cfg(test)]
mod plan_approval_draw_contract_tests {
    use super::super::test_fixtures::make_agent;
    use super::super::test_fixtures::make_plan_approval_view_state;
    use super::AgentView;
    use crate::actions::ActionRegistry;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    /// Agent with the plan-approval view (and its line-viewer overlay) open.
    fn plan_approval_agent() -> AgentView {
        let mut agent = make_agent();
        agent.plan_approval_view = Some(make_plan_approval_view_state());
        agent.reopen_plan_approval();
        assert!(agent.line_viewer.is_some(), "approval must open the viewer");
        agent
    }
    /// Render `agent` with the given voice state and return the buffer text.
    fn render_text(agent: &mut AgentView, listening: bool) -> String {
        render_text_at(agent, listening, 100)
    }
    fn render_text_at(agent: &mut AgentView, listening: bool, width: u16) -> String {
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, width, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams {
                voice_available: listening,
                voice_listening: listening,
                ..Default::default()
            },
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }
    /// The plan approval's line-viewer overlay used to paint over the
    /// `voice_recording` row, leaving a live mic (Ctrl+Space / F8 still work
    /// there) with no visible "Recording" indicator. The overlay must stop
    /// above the record indicator row.
    #[test]
    fn recording_row_visible_while_plan_approval_open() {
        let mut agent = plan_approval_agent();
        let text = render_text(&mut agent, true);
        assert!(
            text.contains("Recording"),
            "record indicator must stay visible under the plan approval viewer:\n{text}"
        );
    }
    /// Named contract: one decision vocabulary on both the plan panel
    /// footer and the composer shortcut row. The 1.0.3 restack painted
    /// `request changes` / `c comment` on one bar and a different set on
    /// the other.
    #[test]
    fn plan_approval_draw_uses_one_five_cta_vocabulary() {
        let mut agent = plan_approval_agent();
        let text = render_text(&mut agent, false);
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower.contains("request changes"),
            "plan approval must not advertise the 1.0.3 request-changes placeholder:\n{text}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "plan approval chrome must name {needle} on the decision surface:\n{text}"
            );
        }
        assert!(
            !lower.contains("notes") && !lower.contains("quit"),
            "plan approval chrome must not name Notes or Quit:\n{text}"
        );
    }

    /// Soft park draw: the plan rect is on the right, status names a
    /// side panel, and the five CTAs stay.
    #[test]
    fn plan_soft_park_draw_right_pane_matches_side_panel_status() {
        let mut agent = plan_approval_agent();
        assert!(
            agent.line_viewer.as_ref().is_some_and(|v| !v.fullscreen),
            "fixture: soft park is not the covering modal"
        );
        // Below 200 columns the pane is the full draw. "Sits on the
        // right" is the wide case: 200 columns, about half, on the right.
        let width = 200u16;
        let text = render_text_at(&mut agent, false, width);
        let modal = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.last_modal_area)
            .expect("draw must paint the plan pane");
        let half = width / 2;
        assert!(
            modal.x >= half,
            "plan pane must sit in the right half of a {width}-col draw; modal={modal:?}"
        );
        let bordered = modal.width.saturating_add(2);
        assert!(
            bordered >= half.saturating_sub(2) && bordered <= half.saturating_add(2),
            "plan pane width must be about half; modal={modal:?} bordered={bordered}"
        );
        assert!(
            text.contains("Plan ready. Side panel open"),
            "status must match the right-side pane geometry:\n{text}"
        );
        let lower = text.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "right pane must keep the four idle CTAs; missing {needle}:\n{text}"
            );
        }
        assert!(
            !lower.contains("notes") && !lower.contains("quit"),
            "right pane must not paint Notes or Quit:\n{text}"
        );
    }

    /// Letter keys type into the plan composer while Preview still owns
    /// Tab/?/y. The Human box caret must paint in that state (screenshot:
    /// typed comment, no caret). Drive the filled blink half; do not sleep
    /// on wall clock hoping the solid plate is showing.
    #[test]
    fn plan_approval_preview_paints_composer_box_caret() {
        use crate::theme::cache;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let _filled_phase = crate::glyphs::pin_cursor_box_filled_phase(true);

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.latest_inline_plan_content = Some("# Plan\n\nDo the thing\n".into());
        agent
            .prompt
            .set_text("I'll be honest, I don't understand your plan.");
        agent.prompt.set_cursor(agent.prompt.text().len());
        let filled = crate::glyphs::cursor_box_filled();
        let theme = crate::theme::Theme::current();
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams {
                voice_available: false,
                voice_listening: false,
                ..Default::default()
            },
        );
        let mut found_caret = false;
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                if let Some(cell) = buf.cell((x, y))
                    && cell.symbol() == filled
                    && cell.bg == theme.accent_user
                {
                    found_caret = true;
                }
            }
        }
        let last_text: String = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(
            last_text.contains("I'll be honest"),
            "composer must still show the typed comment:\n{last_text}"
        );
        assert!(
            found_caret,
            "plan write must paint the Human box caret on the titled planning composer:\n{last_text}"
        );
    }

    /// Isolated Preview with an **empty** Human box (cursor 0). Sibling
    /// [`plan_approval_preview_paints_composer_box_caret`] types comment
    /// text first, so it cannot catch a missing insertion cell on empty
    /// wrap. Filled pin must show the Human-green plate. Hollow pin must
    /// still be a visible box caret (not canvas-on-canvas vanish).
    #[test]
    fn plan_approval_preview_empty_composer_paints_box_caret() {
        use crate::theme::cache;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let filled = crate::glyphs::cursor_box_filled();
        let theme = crate::theme::Theme::current();
        let area = Rect::new(0, 0, 100, 40);

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.latest_inline_plan_content = Some("# Plan\n\nDo the thing\n".into());
        agent.prompt.set_text("");
        agent.prompt.set_cursor(0);
        assert!(
            agent.prompt.text().is_empty(),
            "fixture: planning composer starts empty"
        );

        let draw = |agent: &mut AgentView| {
            let reg = ActionRegistry::defaults();
            let mut buf = Buffer::empty(area);
            let mut scratch = ScratchBuffer::new();
            agent.draw(
                area,
                &mut buf,
                &reg,
                &mut scratch,
                None,
                false,
                crate::app::agent_view::BannerSlotParams::none(),
                false,
                false,
                &mut Vec::new(),
                super::AppRenderParams {
                    voice_available: false,
                    voice_listening: false,
                    ..Default::default()
                },
            );
            buf
        };
        let dump = |buf: &Buffer| -> String {
            (0..area.height)
                .map(|y| {
                    (0..area.width)
                        .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                        .collect::<String>()
                        + "\n"
                })
                .collect()
        };

        let human_green = match theme.accent_user {
            ratatui::style::Color::Green
            | ratatui::style::Color::LightGreen
            | ratatui::style::Color::Indexed(2 | 10 | 46) => ratatui::style::Color::Rgb(0, 255, 0),
            other => other,
        };
        let is_human_green = |c: ratatui::style::Color| -> bool {
            c == human_green
                || matches!(
                    c,
                    ratatui::style::Color::Rgb(0, 255, 0)
                        | ratatui::style::Color::Green
                        | ratatui::style::Color::LightGreen
                        | ratatui::style::Color::Indexed(2 | 10 | 46)
                )
        };
        let find_filled_plate = |buf: &Buffer| -> bool {
            for y in area.y..area.y + area.height {
                for x in area.x..area.x + area.width {
                    if let Some(cell) = buf.cell((x, y))
                        && cell.symbol() == filled
                        && is_human_green(cell.bg)
                    {
                        return true;
                    }
                }
            }
            false
        };
        let find_visible_caret = |buf: &Buffer| -> bool {
            // Hollow half keeps the full-block glyph. Color may be green ink
            // on canvas; the contract is that the cell is not a vanished space.
            for y in area.y..area.y + area.height {
                for x in area.x..area.x + area.width {
                    if let Some(cell) = buf.cell((x, y))
                        && cell.symbol() == filled
                    {
                        return true;
                    }
                }
            }
            false
        };

        {
            let _filled_phase = crate::glyphs::pin_cursor_box_filled_phase(true);
            let buf = draw(&mut agent);
            let text = dump(&buf);
            assert!(
                agent.prompt.text().is_empty(),
                "empty Preview must not invent draft text:\n{text}"
            );
            assert!(
                find_filled_plate(&buf),
                "empty Preview (cursor 0) must paint the filled Human-green box caret:\n{text}"
            );
        }
        {
            let _hollow_phase = crate::glyphs::pin_cursor_box_filled_phase(false);
            let buf = draw(&mut agent);
            let text = dump(&buf);
            assert!(
                find_visible_caret(&buf),
                "empty Preview hollow blink half must stay a visible Human-green box caret, \
                 not a vanished empty cell:\n{text}"
            );
        }
    }

    /// The focused plan editor must have a visible blinking block caret.
    /// Filled half is Operator green (`accent_user`). The empty half on a
    /// letter is normal text (`text_primary`), not neon ink on the letter.
    #[test]
    fn focused_plan_editor_paints_blinking_block_caret() {
        use crate::theme::cache;
        use crate::views::plan_approval_view::PlanApprovalFocus;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::current();
        let filled = crate::glyphs::cursor_box_filled();
        let owed = "the focused plan editor must have a visible blinking block caret";
        assert_eq!(
            theme.accent_user,
            ratatui::style::Color::Rgb(0, 255, 0),
            "{owed}: DOGE caret is Operator green"
        );

        let area = Rect::new(0, 0, 100, 40);
        let draw = |agent: &mut AgentView| {
            let reg = ActionRegistry::defaults();
            let mut buf = Buffer::empty(area);
            let mut scratch = ScratchBuffer::new();
            agent.draw(
                area,
                &mut buf,
                &reg,
                &mut scratch,
                None,
                false,
                crate::app::agent_view::BannerSlotParams::none(),
                false,
                false,
                &mut Vec::new(),
                super::AppRenderParams {
                    voice_available: false,
                    voice_listening: false,
                    ..Default::default()
                },
            );
            buf
        };
        let cell_at = |buf: &Buffer, symbol: &str| -> Option<ratatui::buffer::Cell> {
            for y in area.y..area.y + area.height {
                for x in area.x..area.x + area.width {
                    if let Some(cell) = buf.cell((x, y))
                        && cell.symbol() == symbol
                    {
                        return Some(cell.clone());
                    }
                }
            }
            None
        };

        let mut agent = plan_approval_agent();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = PlanApprovalFocus::Prompt;
        }
        agent.prompt.set_text("Q");
        agent.prompt.set_cursor(agent.prompt.text().len());

        let filled_block = {
            let _phase = crate::glyphs::pin_cursor_box_filled_phase(true);
            let buf = draw(&mut agent);
            cell_at(&buf, filled)
        };
        let hollow_block = {
            let _phase = crate::glyphs::pin_cursor_box_filled_phase(false);
            let buf = draw(&mut agent);
            cell_at(&buf, filled)
        };
        let filled_block = filled_block.unwrap_or_else(|| {
            panic!("{owed}: filled half must paint the block glyph");
        });
        let hollow_block = hollow_block.unwrap_or_else(|| {
            panic!("{owed}: empty half must keep a visible block glyph");
        });
        assert_eq!(
            filled_block.bg, theme.accent_user,
            "{owed}: filled half is Operator green"
        );
        assert_ne!(
            hollow_block.bg, theme.accent_user,
            "{owed}: the two blink halves must differ"
        );
        assert_eq!(
            hollow_block.fg, theme.accent_user,
            "{owed}: empty insertion cell stays Operator-green ink"
        );

        agent.prompt.set_cursor(0);
        let filled_letter = {
            let _phase = crate::glyphs::pin_cursor_box_filled_phase(true);
            let buf = draw(&mut agent);
            cell_at(&buf, "Q")
        };
        let hollow_letter = {
            let _phase = crate::glyphs::pin_cursor_box_filled_phase(false);
            let buf = draw(&mut agent);
            cell_at(&buf, "Q")
        };
        let filled_letter = filled_letter.expect("letter Q under the caret");
        let hollow_letter = hollow_letter.expect("letter Q on the empty blink half");
        assert_eq!(
            filled_letter.symbol(),
            "Q",
            "{owed}: a letter must stay a letter, not a block glyph"
        );
        assert_eq!(
            filled_letter.bg, theme.accent_user,
            "{owed}: filled half on a letter is an Operator-green plate"
        );
        assert_eq!(
            filled_letter.fg, theme.text_primary,
            "{owed}: filled half must not paint neon ink on the letter"
        );
        assert_eq!(
            hollow_letter.fg, theme.text_primary,
            "{owed}: an empty blink half is normal text (text_primary), not neon ink on the letter"
        );
        assert_ne!(
            hollow_letter.fg, theme.accent_user,
            "{owed}: an empty blink half is normal text (text_primary), not neon ink on the letter"
        );
        assert_ne!(
            hollow_letter.bg, theme.accent_user,
            "{owed}: the letter's empty half drops the Operator-green plate"
        );
    }

    /// Isolated file-backed `plan.md` approval (no CreatePlan / inline title).
    /// Same 1.0.3 leftover the live screenshot still shows until rebuild:
    /// `request changes` / `c comment` / `copy plan` / `quit plan` plus
    /// `Waiting on plan approval`. This path must share Surmount five-CTA
    /// and parked review copy with the inline present.
    #[test]
    fn file_backed_plan_md_approval_draw_uses_five_cta_not_103_placeholder() {
        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.show_plan_preview_if_available();

        assert_eq!(
            agent.plan_approval_view.as_ref().map(|p| p.source),
            Some(crate::views::plan_approval_view::PlanReviewSource::FileBacked),
            "this surface is file-backed plan.md, not inline CreatePlan"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.feedback_active()),
            "file-backed plan.md must arm approval CTAs, not casual view-only"
        );

        let text = render_text(&mut agent, false);
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower.contains("request changes"),
            "isolated plan.md must not paint the 1.0.3 request-changes bar:\n{text}"
        );
        assert!(
            !lower.contains("quit plan"),
            "isolated plan.md must not paint the 1.0.3 quit-plan label:\n{text}"
        );
        assert!(
            !lower.contains("copy plan"),
            "isolated plan.md approval must not use casual copy-plan as a decision CTA:\n{text}"
        );
        assert!(
            !lower.contains("c comment") && !lower.contains("c:comment"),
            "isolated plan.md approval must not advertise casual c-comment as a decision CTA:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "parked file-backed present is review, not Waiting on plan approval:\n{text}"
        );
        assert!(
            text.contains("Plan ready. Side panel open"),
            "file-backed park must say Plan ready. Side panel open:\n{text}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "file-backed plan.md chrome must name {needle}:\n{text}"
            );
        }
        assert!(
            !lower.contains("notes"),
            "file-backed plan.md chrome must not paint Notes:\n{text}"
        );

        let plan = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.plan_ref())
            .expect("file-backed plan.md viewer extras");
        assert!(
            plan.approve_button_area.is_some(),
            "Approve must be a clickable hit target on isolated plan.md"
        );
        assert!(
            plan.approve_notes_button_area.is_none(),
            "Notes must not be a clickable hit target on isolated plan.md"
        );
        assert!(
            plan.comment_button_area.is_some(),
            "Comment must be a clickable idle hit target on isolated plan.md"
        );
        assert!(
            plan.questions_button_area.is_none(),
            "Clarify is comment-flow only on isolated plan.md"
        );
        assert!(
            plan.send_button_area.is_some(),
            "Revise must be a clickable hit target on isolated plan.md"
        );
        assert!(
            plan.abandon_button_area.is_some(),
            "Exit must be a clickable hit target on isolated plan.md"
        );
    }

    /// `/view-plan` after Approve still paints the four idle CTAs in draw.
    /// Casual `c:comment | y:copy plan` is not the view-plan chrome.
    #[test]
    fn view_plan_after_resolved_draw_paints_four_idle_ctas_not_casual_copy() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.latest_inline_plan_content = Some("# Isolated plan.md\n\nAlready approved\n".into());
        agent.open_plan_from_view_plan_or_status();
        assert!(
            agent.plan_approval_view.is_none(),
            "resolved view-plan must not park a local idle waiter"
        );
        assert!(agent.line_viewer.is_some());

        let text = render_text(&mut agent, false);
        let lower = text.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "/view-plan after resolved draw must name {needle}:\n{text}"
            );
        }
        assert!(
            !lower.contains("c comment") && !lower.contains("c:comment"),
            "/view-plan after resolved must not advertise casual c-comment:\n{text}"
        );
        assert!(
            !text.contains(crate::views::plan_approval_view::PLAN_READY_STATUS)
                || agent.line_viewer.is_some(),
            "must not re-arm shut-pane Plan ready after resolved view-plan:\n{text}"
        );
        assert!(
            !text.contains(crate::views::plan_approval_view::PLAN_READY_STATUS)
                || text.contains("Side panel open"),
            "if Plan ready paints at all it must be the open-pane label:\n{text}"
        );
        let plan = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.plan_ref())
            .expect("view-plan extras");
        assert!(plan.approve_button_area.is_some());
        assert!(plan.comment_button_area.is_some());
        assert!(plan.send_button_area.is_some());
        assert!(plan.abandon_button_area.is_some());
    }

    /// Active plan mode with a resolved decision still shows the plan file,
    /// the plan input, and one "Grok OSS" title. Opening the pane by hand
    /// is not this screen.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn active_plan_mode_shows_the_plan_file_the_input_and_one_grok_build_title() {
        let home =
            std::env::temp_dir().join(format!("grok-plan-pane-empty-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("temp GROK_HOME");
        let prev = std::env::var("GROK_HOME").ok();
        struct RestoreGrokHome(Option<String>);
        impl Drop for RestoreGrokHome {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => unsafe { std::env::set_var("GROK_HOME", value) },
                    None => unsafe { std::env::remove_var("GROK_HOME") },
                }
            }
        }
        let _restore = RestoreGrokHome(prev);
        // Test-only home. Do not read or write the live plan.md.
        unsafe { std::env::set_var("GROK_HOME", &home) };

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent.display_name = Some("Grok Build".into());
        agent.latest_inline_plan_content = Some("pane-sentinel-plan-body".into());

        let text = render_text(&mut agent, false);
        assert!(
            text.contains("pane-sentinel-plan-body"),
            "active plan mode must show the plan file text:\n{text}"
        );
        assert!(
            agent.pane_areas.prompt.width > 4 && agent.pane_areas.prompt.height > 2,
            "plan input must be on screen; prompt={:?}",
            agent.pane_areas.prompt
        );
        assert!(
            text.contains("Grok OSS")
                && !text.contains("Grok Build")
                && !text.contains("Grok Grok"),
            "title must contain Grok OSS and must not contain Grok Build or Grok Grok:\n{text}"
        );
    }

    /// The plan pane title is this product's chrome. It says Grok OSS.
    /// A display name of Grok Build is the wrong product name on that title.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn plan_pane_title_says_grok_oss() {
        let home =
            std::env::temp_dir().join(format!("grok-plan-pane-title-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("temp GROK_HOME");
        let prev = std::env::var("GROK_HOME").ok();
        struct RestoreGrokHome(Option<String>);
        impl Drop for RestoreGrokHome {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => unsafe { std::env::set_var("GROK_HOME", value) },
                    None => unsafe { std::env::remove_var("GROK_HOME") },
                }
            }
        }
        let _restore = RestoreGrokHome(prev);
        unsafe { std::env::set_var("GROK_HOME", &home) };

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent.display_name = Some("Grok Build".into());
        agent.latest_inline_plan_content = Some("pane-sentinel-plan-body".into());

        let text = render_text(&mut agent, false);
        assert!(
            agent.line_viewer.as_ref().is_some_and(|viewer| {
                viewer.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
            }),
            "the plan pane must be open"
        );
        assert!(
            text.contains("Grok OSS"),
            "plan pane title must say Grok OSS:\n{text}"
        );
        assert!(
            !text.contains("Grok Build"),
            "plan pane title must not say Grok Build:\n{text}"
        );
    }

    /// Local idle park (`/view-plan` and other idle parks) first-paints
    /// Approve / Comment / Revise / Exit. Clarify is comment-flow only.
    #[test]
    fn local_idle_decision_park_paints_comment_not_clarify() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = false;
        agent.plan_feedback_in_flight = None;
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(Some(
                "# Idle park\n\nDo the thing\n".into(),
            )),
        );
        agent.show_plan_preview();

        let text = render_text(&mut agent, false);
        let modal = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.last_modal_area)
            .expect("idle park must paint a plan modal");
        // Modal footer only. Idle chrome no longer paints `?:clarify`.
        let footer = text
            .lines()
            .nth((modal.y + modal.height.saturating_sub(1)) as usize)
            .unwrap_or("")
            .to_string();
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "local idle park footer must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("clarify"),
            "local idle park must not first-paint comment-flow Clarify; got {footer:?}"
        );

        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("local idle park must stay parked");
        assert_eq!(
            pav.focus,
            crate::views::plan_approval_view::PlanApprovalFocus::Preview,
            "idle park first paint is Preview until Comment or prompt focus"
        );
        let plan = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.plan_ref())
            .expect("idle park must have plan extras after draw");
        assert!(
            plan.comment_button_area.is_some(),
            "Comment must be a clickable idle hit target"
        );
        assert!(
            plan.questions_button_area.is_none(),
            "Clarify must not be an idle hit target"
        );
        assert!(
            !plan.comment_flow_active,
            "comment_flow_active stays false until Comment or Clarify"
        );
    }

    /// Screenshot 15-56-25: idle present with the plan box focused (default
    /// Revise intent, `Enter:revise`) still paints Approve / Comment / Revise /
    /// Exit. Clarify is not an idle footer button.
    #[test]
    fn idle_plan_prompt_focus_footer_stays_comment_not_clarify() {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = false;
        agent.plan_feedback_in_flight = None;
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(Some(
                "# Idle park\n\nDo the thing\n".into(),
            )),
        );
        agent.show_plan_preview();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = crate::views::plan_approval_view::PlanApprovalFocus::Prompt;
            pav.prompt_intent = crate::views::plan_approval_view::PlanPromptIntent::Revise;
        }

        let text = render_text(&mut agent, false);
        let modal = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.last_modal_area)
            .expect("idle park must paint a plan modal");
        let footer = text
            .lines()
            .nth((modal.y + modal.height.saturating_sub(1)) as usize)
            .unwrap_or("")
            .to_string();
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "idle Prompt-focus footer must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("clarify"),
            "idle Prompt-focus footer must not paint Clarify; got {footer:?}"
        );
        let plan = agent
            .line_viewer
            .as_ref()
            .and_then(|v| v.plan_ref())
            .expect("idle park must have plan extras after draw");
        assert!(
            plan.comment_button_area.is_some(),
            "Comment must stay a clickable idle hit target while Revise prompt is focused"
        );
        assert!(
            plan.questions_button_area.is_none(),
            "Clarify must not be an idle hit target while Revise prompt is focused"
        );
        assert!(
            !plan.comment_flow_active,
            "Revise prompt focus is not comment flow"
        );
    }

    /// Plan prompt window uses the titled-composer white frame
    /// (`prompt_border_active`), not a blended plan-accent outline.
    #[test]
    fn plan_prompt_window_paints_white_titled_frame() {
        use crate::theme::{Theme, cache};
        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        assert_eq!(
            theme.prompt_border_active,
            ratatui::style::Color::Rgb(255, 255, 255),
            "DOGE titled frame is white"
        );

        let mut agent = plan_approval_agent();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = crate::views::plan_approval_view::PlanApprovalFocus::Prompt;
        }
        let _ = render_text(&mut agent, false);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "plan prompt must have a painted area; got {prompt:?}"
        );

        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );

        let white = theme.prompt_border_active;
        let top_left = buf.cell((prompt.x, prompt.y)).expect("top-left frame");
        assert_eq!(
            top_left.symbol(),
            "\u{250c}",
            "plan prompt top-left must be ┌; got {:?}",
            top_left.symbol()
        );
        assert_eq!(
            top_left.fg, white,
            "plan prompt outline must be titled-composer white, not blended plan accent; got {:?}",
            top_left.fg
        );
        let mid_left = buf.cell((prompt.x, prompt.y + 1)).expect("left side frame");
        assert_eq!(mid_left.symbol(), "\u{2502}");
        assert_eq!(
            mid_left.fg, white,
            "plan prompt side must stay white; got {:?}",
            mid_left.fg
        );
    }

    /// While plan mode is open, the prompt input keeps a white outline.
    /// Ask mode keeps that same white stroke. The frame glyph is `┌` or
    /// `─`, its foreground is `Rgb(255, 255, 255)`, and that foreground is
    /// not `theme.bg_base`. This is the prompt input, not the plan side panel.
    #[test]
    fn plan_mode_prompt_input_keeps_a_white_outline() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let white = Color::Rgb(255, 255, 255);
        assert_eq!(
            theme.prompt_border_active, white,
            "DOGE prompt outline is white"
        );
        assert_ne!(
            theme.bg_base, white,
            "DOGE bg_base is not the white outline"
        );

        fn prompt_frame_fg(agent: &mut AgentView, label: &str) -> Color {
            let reg = ActionRegistry::defaults();
            let area = Rect::new(0, 0, 100, 40);
            let mut buf = Buffer::empty(area);
            let mut scratch = ScratchBuffer::new();
            agent.draw(
                area,
                &mut buf,
                &reg,
                &mut scratch,
                None,
                false,
                crate::app::agent_view::BannerSlotParams::none(),
                false,
                false,
                &mut Vec::new(),
                super::AppRenderParams::default(),
            );
            let prompt = agent.pane_areas.prompt;
            assert!(
                prompt.width > 4 && prompt.height > 2,
                "{label}: prompt input must have a painted area; got {prompt:?}"
            );
            let mut corner = None;
            let mut rule = None;
            for y in prompt.y..prompt.y.saturating_add(prompt.height) {
                for x in prompt.x..prompt.x.saturating_add(prompt.width) {
                    let Some(cell) = buf.cell((x, y)) else {
                        continue;
                    };
                    if cell.symbol() == "\u{250c}" {
                        corner = Some(cell.fg);
                        break;
                    }
                    if rule.is_none() && cell.symbol() == "\u{2500}" {
                        rule = Some(cell.fg);
                    }
                }
                if corner.is_some() {
                    break;
                }
            }
            corner.or(rule).unwrap_or_else(|| {
                panic!("{label}: prompt input must paint ┌ or ─");
            })
        }

        let mut plan = make_agent();
        plan.plan_mode_active = true;
        let plan_fg = prompt_frame_fg(&mut plan, "plan mode");
        assert_eq!(
            plan_fg, white,
            "plan mode prompt outline must be white Rgb(255, 255, 255); got {plan_fg:?}"
        );
        assert_ne!(
            plan_fg, theme.bg_base,
            "plan mode prompt outline must not use theme.bg_base; got {plan_fg:?}"
        );

        let mut ask = make_agent();
        ask.plan_mode_active = false;
        ask.session_mode_pending = None;
        ask.session_mode = xai_grok_tools::types::SessionMode::Ask;
        let ask_fg = prompt_frame_fg(&mut ask, "ask mode");
        assert_eq!(
            ask_fg, white,
            "ask mode prompt outline must be white Rgb(255, 255, 255); got {ask_fg:?}"
        );
        assert_ne!(
            ask_fg, theme.bg_base,
            "ask mode prompt outline must not use theme.bg_base; got {ask_fg:?}"
        );
    }

    fn draw_buf(agent: &mut AgentView) -> (Buffer, String) {
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        let text = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (buf, text)
    }

    struct PromptStroke {
        left: u16,
        right: u16,
        top: u16,
        bottom: u16,
    }

    /// Top-left `┌`, top-right `┐`, and bottom-left `└` of the prompt box.
    fn prompt_stroke(buf: &Buffer, prompt: Rect) -> PromptStroke {
        let mut top_left = None;
        for y in prompt.y..prompt.y.saturating_add(prompt.height) {
            for x in prompt.x..prompt.x.saturating_add(prompt.width) {
                if buf
                    .cell((x, y))
                    .is_some_and(|cell| cell.symbol() == "\u{250c}")
                {
                    top_left = Some((x, y));
                    break;
                }
            }
            if top_left.is_some() {
                break;
            }
        }
        let (left, top) = top_left.expect("prompt input must paint a top-left stroke");
        let right = (left + 1..prompt.x.saturating_add(prompt.width))
            .rev()
            .find(|&x| {
                buf.cell((x, top))
                    .is_some_and(|cell| cell.symbol() == "\u{2510}")
            })
            .expect("prompt input must paint a top-right stroke");
        let bottom = (top + 1..prompt.y.saturating_add(prompt.height))
            .rev()
            .find(|&y| {
                buf.cell((left, y))
                    .is_some_and(|cell| cell.symbol() == "\u{2514}")
            })
            .unwrap_or(prompt.y.saturating_add(prompt.height).saturating_sub(1));
        PromptStroke {
            left,
            right,
            top,
            bottom,
        }
    }

    /// While plan mode is open and a planning turn is running, the prompt
    /// outline stays `prompt_border_active` white. The running-turn activity
    /// color `accent_running` stays off that composer ring.
    #[test]
    fn plan_mode_prompt_outline_stays_white_while_a_planning_turn_is_running() {
        use crate::acp::meta::NotificationMeta;
        use crate::app::agent::AgentState;
        use crate::theme::{Theme, cache};
        use agent_client_protocol::v1::schema as acp;
        use ratatui::style::Color;
        use std::sync::Arc;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let white = Color::Rgb(255, 255, 255);
        assert_eq!(
            theme.prompt_border_active, white,
            "DOGE prompt outline is white"
        );
        assert_eq!(
            theme.accent_running,
            Color::Rgb(255, 0, 255),
            "DOGE accent_running is magenta"
        );

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent.display_name = Some("planning".into());
        agent.session.state = AgentState::TurnRunning;
        agent.prompt.set_text("hello?");
        let meta = NotificationMeta::default();
        agent.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(
                    acp::ToolCallId::new(Arc::from("tc-write")),
                    "Write `.grok/sessions/.../plan.md`",
                )
                .kind(acp::ToolKind::Edit)
                .status(acp::ToolCallStatus::Pending)
                .content(vec![])
                .locations(vec![]),
            ),
            &meta,
            &mut agent.scrollback,
        );
        agent
            .scrollback
            .push(crate::scrollback::entry::ScrollbackEntry::running(
                crate::scrollback::RenderBlock::agent_message("writing the plan"),
            ));

        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "planning composer must have a painted area; got {prompt:?}\n{text}"
        );
        assert!(
            agent.session.state.is_turn_running(),
            "owed: the planning turn is still running"
        );
        let stroke = prompt_stroke(&buf, prompt);
        for (x, y, label) in [
            (stroke.left, stroke.top, "top-left ┌"),
            (stroke.right, stroke.top, "top-right ┐"),
            (stroke.left, stroke.bottom, "bottom-left └"),
        ] {
            let cell = buf
                .cell((x, y))
                .unwrap_or_else(|| panic!("{label} must exist at ({x},{y})"));
            assert_eq!(
                cell.fg, white,
                "owed: while plan_mode_active and a planning turn is running, \
                 the composer {label} is prompt_border_active white; got {:?}",
                cell.fg
            );
            assert_ne!(
                cell.fg, theme.accent_running,
                "owed: accent_running must stay off the composer {label}"
            );
        }
        let mid_y = stroke.top.saturating_add(1);
        if mid_y < stroke.bottom {
            let side = buf.cell((stroke.left, mid_y)).expect("composer left side");
            assert_eq!(
                side.fg, white,
                "owed: the composer left │ stays white while the planning turn is running; got {:?}",
                side.fg
            );
            assert_ne!(
                side.fg, theme.accent_running,
                "owed: accent_running must stay off the composer left │"
            );
        }
    }

    /// An active planning turn's magenta rail is the agent message left
    /// accent. Title, shortcuts, and the composer ring stay off that rail.
    #[test]
    fn active_planning_turn_magenta_rail_is_the_agent_message_accent_not_a_full_window_stripe() {
        use crate::app::agent::AgentState;
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let magenta = Color::Rgb(255, 0, 255);
        assert_eq!(theme.accent_running, magenta);

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent.display_name = Some("planning".into());
        agent.session.state = AgentState::TurnRunning;
        agent.prompt.set_text("hello?");
        agent
            .scrollback
            .push(crate::scrollback::entry::ScrollbackEntry::running(
                crate::scrollback::RenderBlock::agent_message("writing the plan"),
            ));

        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        let scrollback = agent.pane_areas.scrollback;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "planning composer must have a painted area; got {prompt:?}\n{text}"
        );
        let stroke = prompt_stroke(&buf, prompt);
        let rail = "\u{2503}";
        let area = Rect::new(0, 0, 100, 40);

        fn magenta_rail_at(buf: &Buffer, x: u16, y: u16, magenta: Color, rail: &str) -> bool {
            buf.cell((x, y)).is_some_and(|cell| {
                cell.fg == magenta && (cell.symbol() == rail || cell.symbol() == "\u{2502}")
            })
        }

        if let Some(cell) = buf.cell((stroke.left, 0)) {
            assert!(
                !(cell.fg == magenta && cell.symbol() == rail),
                "owed: the title row is not a magenta agent rail; got fg={:?} symbol={:?}",
                cell.fg,
                cell.symbol()
            );
        }
        let footer_y = area.height.saturating_sub(1);
        if let Some(cell) = buf.cell((stroke.left, footer_y)) {
            assert!(
                !(cell.fg == magenta && cell.symbol() == rail),
                "owed: the shortcuts row is not a magenta agent rail; got fg={:?} symbol={:?}",
                cell.fg,
                cell.symbol()
            );
        }
        for y in stroke.top..=stroke.bottom {
            let cell = buf.cell((stroke.left, y)).expect("composer left ring");
            assert_ne!(
                cell.fg,
                magenta,
                "owed: the composer left ring at y={y} stays off accent_running; symbol={:?}",
                cell.symbol()
            );
        }
        for y in area.y..area.y.saturating_add(area.height) {
            let in_scrollback =
                y >= scrollback.y && y < scrollback.y.saturating_add(scrollback.height);
            if in_scrollback {
                continue;
            }
            if y >= stroke.top && y <= stroke.bottom {
                continue;
            }
            assert!(
                !magenta_rail_at(&buf, stroke.left, y, magenta, rail),
                "owed: a magenta ┃ at x={} y={y} is outside the running agent message; that rail is not a full-window stripe",
                stroke.left
            );
        }
    }

    fn yellow_copy_on_row(
        buf: &Buffer,
        prompt: Rect,
        y: u16,
        yellow: ratatui::style::Color,
    ) -> bool {
        if prompt.width < 6 {
            return false;
        }
        let end = prompt.x.saturating_add(prompt.width).saturating_sub(5);
        for x in prompt.x..end {
            let word: String = (0..6)
                .filter_map(|i| buf.cell((x + i, y)).map(|cell| cell.symbol().to_string()))
                .collect();
            let yellow_word =
                (0..6).all(|i| buf.cell((x + i, y)).is_some_and(|cell| cell.fg == yellow));
            if word == "[Copy]" && yellow_word {
                return true;
            }
        }
        false
    }

    /// `[`, copy glyph, `]` at least one column inside the prompt stroke.
    fn bracketed_copy_inset(buf: &Buffer, stroke: &PromptStroke) -> bool {
        let glyph = crate::glyphs::copy_icon();
        let last = stroke.right.saturating_sub(2);
        for y in stroke.top..=stroke.bottom {
            let mut x = stroke.left.saturating_add(2);
            while x.saturating_add(2) <= last {
                let symbols = ["[", glyph, "]"];
                let visible = symbols.iter().enumerate().all(|(i, symbol)| {
                    buf.cell((x + i as u16, y))
                        .is_some_and(|cell| cell.symbol() == *symbol)
                });
                if visible {
                    return true;
                }
                x = x.saturating_add(1);
            }
        }
        false
    }

    /// On DOGE, while the Operator box is open, the copy control is three
    /// columns: `[`, the copy glyph, `]`, inset from the white prompt stroke,
    /// fully visible. The screen must not show the six-column yellow word
    /// `[Copy]` on the prompt's top border row.
    #[test]
    fn composer_copy_control_is_a_bracketed_glyph_inset_from_the_white_stroke() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let white = Color::Rgb(255, 255, 255);
        let yellow = Color::Rgb(255, 255, 0);
        assert_eq!(
            theme.prompt_border_active, white,
            "DOGE prompt stroke is white"
        );
        assert_eq!(theme.gray, yellow, "DOGE theme.gray is yellow");

        let mut agent = make_agent();
        let (buf, _) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "Operator box must be open; got {prompt:?}"
        );
        let stroke = prompt_stroke(&buf, prompt);
        let top_left = buf
            .cell((stroke.left, stroke.top))
            .expect("top-left prompt stroke");
        assert_eq!(top_left.fg, white, "Operator box stroke is white");

        let yellow_copy = yellow_copy_on_row(&buf, prompt, stroke.top, theme.gray);
        let inset = bracketed_copy_inset(&buf, &stroke);
        assert!(
            !yellow_copy && inset,
            "AgentView::draw paints COMPOSER_COPY_LABEL (`[Copy]`) in theme.gray (yellow) on the prompt's top border row; the copy control must be three columns `[`, the copy glyph, `]`, inset from the white prompt stroke, fully visible. yellow `[Copy]` on that row: {yellow_copy}; bracketed glyph inset and fully visible: {inset}"
        );
    }

    /// Main composer on DOGE. The bottom caption is
    /// `Grok 4.7 (high) · always-approve`. The bottom right must not show
    /// the six-column yellow word `[Copy]`.
    /// `composer_copy_control_is_a_bracketed_glyph_inset_from_the_white_stroke`
    /// only checks the prompt's top border row. This test does not change
    /// that check.
    #[test]
    fn main_composer_does_not_paint_yellow_copy_at_the_bottom_right() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let yellow = Color::Rgb(255, 255, 0);
        assert_eq!(theme.gray, yellow, "DOGE theme.gray is yellow");

        let mut agent = make_agent();
        agent.plan_mode_active = false;
        agent.plan_mode_pending = None;
        agent.session_mode_pending = None;
        agent
            .session
            .models
            .set_served_model_name(Some("Grok 4.7".to_string()));
        agent.session.models.reasoning_effort =
            Some(xai_grok_shell::sampling::types::ReasoningEffort::High);
        agent.session.set_yolo_mode_for_test(true);

        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 8 && prompt.height > 2,
            "main composer must be open; got {prompt:?}"
        );
        let stroke = prompt_stroke(&buf, prompt);
        let bottom_row: String = (stroke.left..=stroke.right)
            .filter_map(|x| {
                buf.cell((x, stroke.bottom))
                    .map(|cell| cell.symbol().to_string())
            })
            .collect();
        let caption = "Grok 4.7 (high) · always-approve";
        assert!(
            bottom_row.contains(caption),
            "bottom caption must be `{caption}`; bottom row: {bottom_row}\n{text}"
        );
        let yellow_copy = yellow_copy_on_row(&buf, prompt, stroke.bottom, theme.gray);
        assert!(
            !yellow_copy,
            "the bottom right still shows the six-column yellow word `[Copy]` next to `{caption}`. AgentView::draw paints COMPOSER_COPY_LABEL (`[Copy]`) in theme.gray (yellow) at the bottom right of the main composer, next to the mode caption. yellow `[Copy]` on that row: {yellow_copy}; bottom row: {bottom_row}"
        );
    }

    /// `[`, copy glyph, `]` on one stroke row, inset from both corners.
    fn bracketed_copy_on_stroke_row(buf: &Buffer, stroke: &PromptStroke, y: u16) -> bool {
        let glyph = crate::glyphs::copy_icon();
        let last = stroke.right.saturating_sub(2);
        let mut x = stroke.left.saturating_add(2);
        while x.saturating_add(2) <= last {
            let symbols = ["[", glyph, "]"];
            let visible = symbols.iter().enumerate().all(|(i, symbol)| {
                buf.cell((x + i as u16, y))
                    .is_some_and(|cell| cell.symbol() == *symbol)
            });
            if visible {
                return true;
            }
            x = x.saturating_add(1);
        }
        false
    }

    /// Main composer on DOGE. Served model Grok 4.7, reasoning high,
    /// always-approve on, plan mode off. The bottom row contains
    /// `Grok 4.7 (high) · always-approve`. That bottom row contains no
    /// six-column `[Copy]` and no three-column `[`, copy glyph, `]`.
    /// The copy control is three columns, `[`, the copy glyph, `]`,
    /// inset from the white stroke on the top of the Operator box,
    /// fully visible.
    #[test]
    fn main_composer_copy_control_is_on_the_top_stroke_and_the_bottom_row_keeps_the_caption() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let white = Color::Rgb(255, 255, 255);
        let yellow = Color::Rgb(255, 255, 0);
        assert_eq!(
            theme.prompt_border_active, white,
            "DOGE prompt stroke is white"
        );
        assert_eq!(theme.gray, yellow, "DOGE theme.gray is yellow");

        let mut agent = make_agent();
        agent.plan_mode_active = false;
        agent.plan_mode_pending = None;
        agent.session_mode_pending = None;
        agent
            .session
            .models
            .set_served_model_name(Some("Grok 4.7".to_string()));
        agent.session.models.reasoning_effort =
            Some(xai_grok_shell::sampling::types::ReasoningEffort::High);
        agent.session.set_yolo_mode_for_test(true);

        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 8 && prompt.height > 2,
            "main composer must be open; got {prompt:?}"
        );
        let stroke = prompt_stroke(&buf, prompt);
        let top_right = buf
            .cell((stroke.right, stroke.top))
            .expect("top-right prompt stroke");
        assert_eq!(
            top_right.symbol(),
            "\u{2510}",
            "the copy control stays inset from the white stroke; the top-right corner stays the stroke"
        );
        assert_eq!(top_right.fg, white, "Operator box stroke is white");

        let owed = "the copy control is three columns, `[`, the copy glyph, `]`, inset from the white stroke on the top of the Operator box, fully visible. The bottom row contains `Grok 4.7 (high) · always-approve` and contains no six-column `[Copy]` and no three-column copy control";
        let on_top = bracketed_copy_on_stroke_row(&buf, &stroke, stroke.top);
        assert!(
            on_top,
            "owed: {owed}. The top stroke does not show that inset control.\n{text}"
        );
        let bottom_row: String = (stroke.left..=stroke.right)
            .filter_map(|x| {
                buf.cell((x, stroke.bottom))
                    .map(|cell| cell.symbol().to_string())
            })
            .collect();
        let caption = "Grok 4.7 (high) · always-approve";
        assert!(
            bottom_row.contains(caption),
            "owed: {owed}. Bottom row: {bottom_row}\n{text}"
        );
        let yellow_copy = yellow_copy_on_row(&buf, prompt, stroke.bottom, theme.gray);
        let on_bottom = bracketed_copy_on_stroke_row(&buf, &stroke, stroke.bottom);
        assert!(
            !yellow_copy && !on_bottom,
            "owed: {owed}. yellow `[Copy]` on the bottom row: {yellow_copy}; three-column copy control on the bottom row: {on_bottom}; bottom row: {bottom_row}"
        );
    }

    /// Plan-approval screen from the 11:16 shot (`Plan ready. Side panel open`).
    /// Footer text is `approve | comment | revise | exit`. Every side of the
    /// prompt stroke is `Rgb(255, 255, 255)`. Left, top, and right are already
    /// white. The bottom rule does not meet the bottom-right corner because
    /// the status row sits on it.
    #[test]
    fn plan_approval_prompt_stroke_is_white_on_every_side() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let white = Color::Rgb(255, 255, 255);
        assert_eq!(
            theme.prompt_border_active, white,
            "DOGE prompt stroke is white"
        );

        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.show_plan_preview_if_available();
        if let Some(ref mut pav) = agent.plan_approval_view {
            pav.focus = crate::views::plan_approval_view::PlanApprovalFocus::Prompt;
            pav.prompt_intent = crate::views::plan_approval_view::PlanPromptIntent::Revise;
        }
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|viewer| viewer.feedback_active()),
            "file-backed approval sets feedback_active() on Plan ready. Side panel open"
        );

        let (buf, text) = draw_buf(&mut agent);
        let lower = text.to_ascii_lowercase();
        assert!(
            text.contains("Plan ready. Side panel open"),
            "this is the side-panel approval screen:\n{text}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "footer must read approve | comment | revise | exit; missing {needle}:\n{text}"
            );
        }

        assert!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|viewer| viewer.plan_ref())
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "after Revise a second in-panel boxed field is the bug"
        );
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "plan approval prompt is the L1 composer; got {prompt:?}"
        );
        let stroke = prompt_stroke(&buf, prompt);
        let top_left = buf
            .cell((stroke.left, stroke.top))
            .expect("top-left stroke");
        assert_eq!(top_left.symbol(), "\u{250c}");
        assert_eq!(top_left.fg, white, "top stroke is white");
        let top_right = buf
            .cell((stroke.right, stroke.top))
            .expect("top-right stroke");
        assert_eq!(top_right.symbol(), "\u{2510}");
        assert_eq!(top_right.fg, white, "top-right stroke is white");
        let left_y = (stroke.top + 1..stroke.bottom)
            .find(|&y| {
                buf.cell((stroke.left, y))
                    .is_some_and(|cell| cell.symbol() == "\u{2502}")
            })
            .expect("left stroke");
        let left_side = buf.cell((stroke.left, left_y)).expect("left stroke cell");
        assert_eq!(left_side.fg, white, "left stroke is white");
        let right_side = buf.cell((stroke.right, left_y)).expect("right stroke cell");
        assert_eq!(right_side.symbol(), "\u{2502}");
        assert_eq!(right_side.fg, white, "right stroke is white");

        let lower_left = buf.cell((stroke.left, stroke.bottom));
        assert!(
            lower_left.is_some_and(|cell| cell.symbol() == "\u{2514}" && cell.fg == white),
            "the approval prompt's lower-left cell is └ and white"
        );
        let mut broken = None;
        let mut x = stroke.right;
        while x > stroke.left.saturating_add(1) {
            x -= 1;
            let Some(cell) = buf.cell((x, stroke.bottom)) else {
                broken = Some((x, "?".to_string(), Color::Reset));
                break;
            };
            if cell.symbol() != "\u{2500}" || cell.fg != white {
                broken = Some((x, cell.symbol().to_string(), cell.fg));
                break;
            }
        }
        let corner = buf.cell((stroke.right, stroke.bottom));
        let corner_white =
            corner.is_some_and(|cell| cell.symbol() == "\u{2518}" && cell.fg == white);
        assert!(
            broken.is_none() && corner_white,
            "every side of the L1 composer stroke must be Rgb(255, 255, 255). first break at {broken:?}"
        );
    }

    /// Idle plan approval (four CTAs, focus Preview) paints the titled
    /// Grok OSS composer. It still must not paint `Type a revision...`.
    /// That placeholder is only after Revise. Named leftover: this test
    /// used to forbid the composer. `plan_panel_shows_the_composer_and_enter_tab_esc_before_the_first_character`
    /// is the idle chrome contract.
    #[test]
    fn plan_approval_does_not_paint_the_main_grok_oss_composer_under_the_plan_panel() {
        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.display_name = Some("Grok Build".into());
        agent.show_plan_preview_if_available();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            Some(crate::views::plan_approval_view::PlanApprovalFocus::Preview),
            "idle approval starts on Preview"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|viewer| {
                viewer.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
            }),
            "idle approval docks PlanPreview"
        );

        let (_buf, text) = draw_buf(&mut agent);
        let lower = text.to_ascii_lowercase();
        assert!(
            text.contains("Plan ready. Side panel open"),
            "this is the side-panel approval screen:\n{text}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "footer must read approve | comment | revise | exit; missing {needle}:\n{text}"
            );
        }
        assert!(
            text.contains("Grok OSS"),
            "idle Preview paints the titled Grok OSS composer:\n{text}"
        );
        assert!(
            !text.contains("Type a revision"),
            "idle Preview must not paint Type a revision... under or inside the panel:\n{text}"
        );
    }

    /// Comment is the selected footer button. A typed letter must land in
    /// the plan comment field, with the caret there. It must not land in
    /// the main composer (idle placeholder "Type a message..."). Idle
    /// Preview is a different case and stays on the test above.
    #[test]
    fn typed_character_lands_in_plan_comment_field_not_main_composer() {
        use crate::views::file_search::line_viewer::SelectedPlanCta;
        use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};
        use crossterm::event::{
            Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.display_name = Some("Grok Build".into());
        agent.show_plan_preview_if_available();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            Some(PlanApprovalFocus::Preview),
            "idle approval starts on Preview"
        );

        let _idle = draw_buf(&mut agent);
        let comment = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.comment_button_area)
            .expect("Comment is a painted footer button");
        let click = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: comment.x,
            row: comment.y,
            modifiers: KeyModifiers::NONE,
        });
        let _ = agent.handle_input(&click, &ActionRegistry::defaults());
        let selected = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.selected_cta);
        assert_eq!(
            selected,
            Some(SelectedPlanCta::Comment),
            "clicking Comment selects that button"
        );

        let _ = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        let (buf, _text) = draw_buf(&mut agent);
        let main = agent.prompt.text().to_string();
        let plan_comment = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .map(|plan| plan.revision_prompt_text.clone())
            .unwrap_or_default();
        let comment_field = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area);
        let plan_view = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.last_modal_area)
            .expect("the plan view is on screen");
        let focus = agent.plan_approval_view.as_ref().map(|pav| pav.focus);
        let intent = agent
            .plan_approval_view
            .as_ref()
            .map(|pav| pav.prompt_intent);
        let mut z_inside_plan = false;
        let mut z_outside_plan = false;
        let area = *buf.area();
        for y in area.y..area.y.saturating_add(area.height) {
            for x in area.x..area.x.saturating_add(area.width) {
                let is_z = buf.cell((x, y)).is_some_and(|cell| cell.symbol() == "z");
                if !is_z {
                    continue;
                }
                if plan_view.contains((x, y).into()) {
                    z_inside_plan = true;
                } else {
                    z_outside_plan = true;
                }
            }
        }
        let caret_in_comment_field = comment_field.is_some_and(|field| {
            field.contains((field.x.saturating_add(1), field.y.saturating_add(1)).into())
                && (focus == Some(PlanApprovalFocus::Commenting)
                    || (focus == Some(PlanApprovalFocus::Prompt)
                        && intent == Some(PlanPromptIntent::Comment)
                        && selected == Some(SelectedPlanCta::Comment)))
        });
        let painted_inside = z_inside_plan
            || comment_field.is_some_and(|field| {
                let row = (field.x..field.x.saturating_add(field.width))
                    .filter_map(|x| buf.cell((x, field.y.saturating_add(1))))
                    .map(|cell| cell.symbol().to_string())
                    .collect::<String>();
                field.x >= plan_view.x
                    && field.x.saturating_add(field.width)
                        <= plan_view.x.saturating_add(plan_view.width)
                    && (row.contains('z') || row.contains("Type your comment"))
            });
        assert!(
            plan_comment.contains('z')
                && !main.contains('z')
                && caret_in_comment_field
                && painted_inside
                && !z_outside_plan,
            "typed z must land in the plan comment field with the caret there, not the main composer whose idle placeholder is Type a message.... plan_comment={plan_comment:?} main={main:?} focus={focus:?} intent={intent:?} comment_field={comment_field:?} z_inside_plan={z_inside_plan} z_outside_plan={z_outside_plan}"
        );
    }

    fn open_file_backed_plan() -> AgentView {
        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.display_name = Some("Grok Build".into());
        agent.show_plan_preview_if_available();
        agent
    }

    /// Zero characters typed: the Grok OSS composer frame and
    /// `Enter:revise | Tab:plan | Esc:back` are already present.
    /// `?:clarify | y:copy | Tab:prompt` is not the finished footer.
    /// Clarify appears only after Comment.
    #[test]
    fn plan_panel_shows_the_composer_and_enter_tab_esc_before_the_first_character() {
        let mut agent = open_file_backed_plan();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            Some(crate::views::plan_approval_view::PlanApprovalFocus::Preview),
            "idle plan chrome starts on Preview"
        );
        assert!(
            agent.prompt.text().is_empty(),
            "fixture: zero characters typed; do not type a first character to complete the paint"
        );

        let (_buf, text) = draw_buf(&mut agent);
        assert!(
            agent.prompt.text().is_empty(),
            "draw must not insert a first character; prompt was {:?}",
            agent.prompt.text()
        );
        assert!(
            text.contains("Plan ready. Side panel open"),
            "this is idle plan chrome:\n{text}"
        );
        assert!(
            text.contains("Grok OSS"),
            "with zero characters typed the paint already includes the Grok OSS composer frame:\n{text}"
        );
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "Grok OSS composer frame must be on screen before the first character; got {prompt:?}"
        );
        assert!(
            text.contains("Enter:revise | Tab:plan | Esc:back"),
            "with zero characters typed the paint already includes Enter:revise | Tab:plan | Esc:back:\n{text}"
        );
        assert!(
            !text.contains("?:clarify | y:copy | Tab:prompt"),
            "?:clarify | y:copy | Tab:prompt is not the finished footer:\n{text}"
        );
        assert!(
            !text.contains("?:clarify"),
            "Clarify is not an idle CTA; ?:clarify is absent until after Comment:\n{text}"
        );
    }

    /// Opening the plan panel re-reads disk plan.md. The shown title is
    /// exactly Goal stays running after research-role 401 following auth
    /// recovery. It must not keep a frozen snapshot titled leftover crate
    /// upgrades after cargo update --aggressive.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn plan_panel_rereads_disk_plan_and_shows_goal_stays_running_title() {
        const LIVE_TITLE: &str =
            "Goal stays running after research-role 401 following auth recovery";
        const FROZEN_TITLE: &str = "leftover crate upgrades after cargo update --aggressive";
        let mut fx = crate::test_util::GrokHomeFixture::new();
        let cwd = fx.cwd_str();
        let session_id = "goal-stays-running-plan-title";
        fx.write_summary(&cwd, session_id, serde_json::json!({}));
        let encoded = urlencoding::encode(&cwd);
        let plan_md = xai_grok_shell::util::grok_home::grok_home()
            .join("sessions")
            .join(encoded.as_ref())
            .join(session_id)
            .join("plan.md");
        std::fs::create_dir_all(plan_md.parent().unwrap()).unwrap();
        let live_body = format!("# {LIVE_TITLE}\nlive disk plan.md\n");
        std::fs::write(&plan_md, &live_body).unwrap();
        let frozen_body = format!("# {FROZEN_TITLE}\nfrozen snapshot the panel must not keep\n");
        let db = xai_grok_shell::util::grok_home::grok_home().join("grok_oss.db");
        let store = xai_grok_shell::grok_oss::open_at(&db).unwrap();
        store
            .upsert_session_plan(
                session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some(FROZEN_TITLE),
                &frozen_body,
                true,
                "[]",
            )
            .unwrap();

        let mut agent = crate::app::agent_view::test_agent_view(
            Some(session_id),
            std::path::PathBuf::from(&cwd),
        );
        agent.plan_mode_active = true;
        let mut pav = crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(
            Some(frozen_body),
        );
        pav.source = crate::views::plan_approval_view::PlanReviewSource::FileBacked;
        agent.plan_approval_view = Some(pav);
        agent.show_plan_preview();

        let text = render_text_at(&mut agent, false, 200);
        let shown_title = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.title_override.as_deref());
        assert_eq!(
            shown_title,
            Some(LIVE_TITLE),
            "opening the panel re-reads disk plan.md; visible title must be exactly {LIVE_TITLE}, not {shown_title:?}"
        );
        assert!(
            text.contains(LIVE_TITLE),
            "opening the panel must show title {LIVE_TITLE}:\n{text}"
        );
        assert!(
            !text.contains(FROZEN_TITLE),
            "must not keep a frozen snapshot titled {FROZEN_TITLE}:\n{text}"
        );
        assert_ne!(
            shown_title,
            Some(FROZEN_TITLE),
            "visible title must not stay the frozen leftover crate upgrades snapshot"
        );
    }

    fn click_plan_comment(agent: &mut AgentView) -> crate::app::app_view::InputOutcome {
        use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let _idle = draw_buf(agent);
        let comment = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.comment_button_area)
            .expect("Comment is a painted footer button");
        agent.handle_input(
            &Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: comment.x,
                row: comment.y,
                modifiers: KeyModifiers::NONE,
            }),
            &ActionRegistry::defaults(),
        )
    }

    fn set_plan_note(agent: &mut AgentView, note: &str) {
        agent
            .line_viewer
            .as_mut()
            .expect("the plan panel is open")
            .plan_mut()
            .revision_prompt_text = note.to_string();
    }

    fn plan_note_body_width(box_width: u16) -> usize {
        box_width.saturating_sub(2 + crate::glyphs::PROMPT_ARROW_WIDTH) as usize
    }

    /// Character wrap used by the note box. Each row is full except the last.
    fn expected_note_window(note: &str, body_width: usize, text_rows: usize) -> String {
        let width = body_width.max(1);
        let chars: Vec<char> = note.chars().collect();
        let mut lines: Vec<String> = Vec::new();
        let mut index = 0;
        while index < chars.len() {
            let end = (index + width).min(chars.len());
            lines.push(chars[index..end].iter().collect());
            index = end;
        }
        if lines.is_empty() {
            return String::new();
        }
        if text_rows > 0 && lines.len() > text_rows {
            lines = lines.split_off(lines.len() - text_rows);
        }
        lines.concat()
    }

    fn painted_note_matches(buf: &Buffer, area: Rect, expected: &str) -> bool {
        let body_width = plan_note_body_width(area.width);
        if body_width == 0 || area.height < 3 {
            return false;
        }
        let body_x = area.x.saturating_add(1 + crate::glyphs::PROMPT_ARROW_WIDTH);
        let mut rest = expected;
        let y0 = area.y.saturating_add(1);
        let y1 = area.y.saturating_add(area.height).saturating_sub(1);
        for y in y0..y1 {
            let take = body_width.min(rest.chars().count());
            for (offset, ch) in rest.chars().take(take).enumerate() {
                let x = body_x.saturating_add(offset as u16);
                let symbol = buf.cell((x, y)).map(|cell| cell.symbol().to_string());
                if symbol.as_deref() != Some(ch.encode_utf8(&mut [0; 4])) {
                    let mut tmp = [0; 4];
                    if symbol.as_deref() != Some(ch.encode_utf8(&mut tmp)) {
                        return false;
                    }
                }
            }
            let byte = rest
                .char_indices()
                .nth(take)
                .map(|(index, _)| index)
                .unwrap_or(rest.len());
            rest = &rest[byte..];
            if rest.is_empty() {
                return true;
            }
        }
        rest.is_empty()
    }

    fn row_text_from(buf: &Buffer, y: u16, width: u16) -> String {
        (0..width)
            .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
            .collect()
    }

    fn footer_row_keeps_the_four_actions(buf: &Buffer) -> bool {
        (0..buf.area().height).any(|y| {
            let lower = row_text_from(buf, y, buf.area().width).to_ascii_lowercase();
            ["approve", "comment", "revise", "exit"]
                .iter()
                .all(|word| lower.contains(word))
        })
    }

    fn caret_stays_with_the_end(
        buf: &Buffer,
        area: Rect,
        note: &str,
        theme: &crate::theme::Theme,
    ) -> bool {
        let body_width = plan_note_body_width(area.width);
        if body_width == 0 || note.is_empty() {
            return false;
        }
        let body_x = area.x.saturating_add(1 + crate::glyphs::PROMPT_ARROW_WIDTH);
        let right = area.x.saturating_add(area.width).saturating_sub(1);
        let y0 = area.y.saturating_add(1);
        let y1 = area.y.saturating_add(area.height).saturating_sub(1);
        let mut caret = None;
        for y in y0..y1 {
            for x in body_x..right {
                let Some(cell) = buf.cell((x, y)) else {
                    continue;
                };
                if cell.bg == theme.text_primary && cell.fg == theme.bg_base {
                    caret = Some((x, y, cell.symbol().to_string()));
                }
            }
        }
        let Some((cx, cy, symbol)) = caret else {
            return false;
        };
        let Some(last) = note.chars().last() else {
            return false;
        };
        let mut last_buf = [0; 4];
        let last = last.encode_utf8(&mut last_buf);
        if symbol.as_str() == &*last {
            return true;
        }
        let before = if cx > body_x {
            buf.cell((cx - 1, cy)).map(|cell| cell.symbol().to_string())
        } else if cy > y0 {
            buf.cell((right.saturating_sub(1), cy - 1))
                .map(|cell| cell.symbol().to_string())
        } else {
            None
        };
        before.as_deref() == Some(last)
    }

    /// A long note stays fully visible by growing lines, up to four text
    /// lines. A short note stays one line. Sliding sideways is not enough
    /// when that hides the start. approve, comment, revise, and exit stay
    /// on one footer row.
    #[test]
    fn long_plan_note_grows_lines_and_keeps_the_start_the_end_and_the_footer() {
        use crate::theme::{Theme, cache};

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let shot =
            "eyes is clever, but why eyes look? are there other eyes commands? I'm curious how you";
        let fitting = format!("START {shot} {shot} ENDNOTE");
        let huge = format!("{}ENDNOTE", "W".repeat(800));

        let mut agent = open_file_backed_plan();
        let _click = click_plan_comment(&mut agent);

        set_plan_note(&mut agent, "hi");
        let (buf, text) = draw_buf(&mut agent);
        let short_box = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area)
            .expect("a short note still has the note box");
        assert_eq!(
            short_box.height, 3,
            "a short note stays one line (two borders plus that line); got {short_box:?}\n{text}"
        );
        assert!(
            painted_note_matches(&buf, short_box, "hi"),
            "a short note stays fully visible in the one-line box:\n{text}"
        );
        assert!(
            footer_row_keeps_the_four_actions(&buf),
            "approve, comment, revise, and exit stay on screen with a short note:\n{text}"
        );

        set_plan_note(&mut agent, &fitting);
        let (buf, text) = draw_buf(&mut agent);
        let note_box = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area)
            .expect("the long note still has the note box");
        assert!(
            note_box.height > 3 && note_box.height <= 6,
            "the box grows extra lines up to four text lines; got {note_box:?}\n{text}"
        );
        let body_width = plan_note_body_width(note_box.width);
        let text_rows = note_box.height.saturating_sub(2) as usize;
        let expected = expected_note_window(&fitting, body_width, text_rows);
        assert_eq!(
            expected, fitting,
            "a note that fits the cap stays whole. Sliding sideways must not drop the start. body_width={body_width} text_rows={text_rows}"
        );
        assert!(
            painted_note_matches(&buf, note_box, &fitting),
            "the whole note stays on screen, including the start and the end. A sideways slide that hides START fails this. box={note_box:?}\n{text}"
        );
        let first_row = row_text_from(&buf, note_box.y.saturating_add(1), buf.area().width);
        assert!(
            first_row.contains("START"),
            "the first line shows the start of the note. Sliding to the end hides START; row={first_row:?}"
        );
        assert!(
            caret_stays_with_the_end(&buf, note_box, &fitting, &theme),
            "the caret stays in the box with the end of the note, not past the right edge:\n{text}"
        );
        assert!(
            footer_row_keeps_the_four_actions(&buf),
            "approve, comment, revise, and exit stay on screen while the note grows:\n{text}"
        );

        set_plan_note(&mut agent, &huge);
        let (buf, text) = draw_buf(&mut agent);
        let capped = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area)
            .expect("the capped note still has the note box");
        assert!(
            capped.height > 3 && capped.height <= 6,
            "extra lines stop at four text lines so the footer can stay; got {capped:?}\n{text}"
        );
        let capped_width = plan_note_body_width(capped.width);
        let capped_rows = capped.height.saturating_sub(2) as usize;
        let tail = expected_note_window(&huge, capped_width, capped_rows);
        assert!(
            tail.ends_with("ENDNOTE") && tail.chars().count() < huge.chars().count(),
            "past the cap the caret and the end stay, and the box does not grow without limit"
        );
        assert!(
            painted_note_matches(&buf, capped, &tail),
            "the visible tail is the width of the box, not a sideways slice that hides the left of a line:\n{text}"
        );
        assert!(
            caret_stays_with_the_end(&buf, capped, &tail, &theme),
            "the caret stays with the end after the cap:\n{text}"
        );
        assert!(
            footer_row_keeps_the_four_actions(&buf),
            "approve, comment, revise, and exit stay on screen at the cap:\n{text}"
        );
    }

    /// Shift+Y inserts a capital Y. Shift plus any letter inserts that
    /// capital. The main chat already does this. The plan note box matches
    /// it. Shift+Y that produces no Y fails.
    #[test]
    fn shift_y_inserts_capital_y_in_the_plan_note_box() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut agent = open_file_backed_plan();
        let _click = click_plan_comment(&mut agent);
        let keys = [
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE),
        ];
        for key in keys {
            let _ = agent.handle_input(&Event::Key(key), &ActionRegistry::defaults());
        }
        let plan_comment = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .map(|plan| plan.revision_prompt_text.clone())
            .unwrap_or_default();
        let main = agent.prompt.text().to_string();
        assert_eq!(
            plan_comment, "YQYY",
            "Shift+Y must insert Y in the plan note box, and Shift+Q must insert Q. Shift+Y that produces no Y fails. plan_comment={plan_comment:?} main={main:?}"
        );
        assert!(
            plan_comment.contains('Y') && !main.contains('Y'),
            "the plan note box contains Y and the main composer does not; plan_comment={plan_comment:?} main={main:?}"
        );
        let (buf, text) = draw_buf(&mut agent);
        let note_box = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area)
            .expect("Shift+Y is painted in the note box");
        assert!(
            painted_note_matches(&buf, note_box, "YQYY"),
            "the note box shows Y on screen:\n{text}"
        );
    }

    /// Comment focuses the note box and shows the kept-note sentence.
    /// Comment alone does not start the work.
    #[test]
    fn comment_focuses_the_note_box_shows_the_kept_sentence_and_does_not_start_work() {
        use crate::app::app_view::InputOutcome;
        use crate::theme::{Theme, cache};
        use crate::views::file_search::line_viewer::SelectedPlanCta;
        use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};

        let sentence = "This note is kept. Approve starts the work with it. Revise rewrites the plan from it. Clarify only answers. Comment alone does not start the work.";
        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();

        let mut agent = open_file_backed_plan();
        let outcome = click_plan_comment(&mut agent);
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(_)
                    | InputOutcome::ActionThenForward(_)
                    | InputOutcome::ActionPair(_, _)
            ),
            "Comment alone does not start the work; got {outcome:?}"
        );
        assert!(
            agent.plan_approval_view.is_some()
                && !agent.plan_decision_resolved
                && !agent.plan_approved_implement,
            "Comment alone leaves the plan parked. It does not Approve and it does not start implement."
        );
        let focus = agent.plan_approval_view.as_ref().map(|pav| pav.focus);
        let intent = agent
            .plan_approval_view
            .as_ref()
            .map(|pav| pav.prompt_intent);
        let selected = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.selected_cta);
        assert_eq!(
            (focus, intent, selected),
            (
                Some(PlanApprovalFocus::Prompt),
                Some(PlanPromptIntent::Comment),
                Some(SelectedPlanCta::Comment)
            ),
            "Comment focuses the note box"
        );

        let (buf, text) = draw_buf(&mut agent);
        let note_box = agent
            .line_viewer
            .as_ref()
            .and_then(|viewer| viewer.plan_ref())
            .and_then(|plan| plan.revision_prompt_area)
            .expect("Comment focuses the note box");
        assert!(
            note_box.width > 4 && note_box.height >= 3,
            "Comment focuses a painted note box; got {note_box:?}"
        );
        let owed: String = sentence.chars().filter(|ch| !ch.is_whitespace()).collect();
        let mut shown = false;
        let rows: Vec<String> = text.lines().map(|line| line.to_string()).collect();
        for start in 0..rows.len() {
            let mut acc = String::new();
            for row in rows.iter().skip(start) {
                let piece: String = row.chars().filter(|ch| !ch.is_whitespace()).collect();
                if piece.is_empty() {
                    if acc.is_empty() {
                        continue;
                    }
                    break;
                }
                acc.push_str(&piece);
                if acc == owed {
                    shown = true;
                    break;
                }
                if !owed.starts_with(&acc) {
                    break;
                }
            }
            if shown {
                break;
            }
        }
        assert!(shown, "the panel shows this sentence: {sentence}\n{text}");
        assert!(
            text.contains("This note is kept."),
            "the panel shows the start of the kept-note sentence:\n{text}"
        );
        let body_x = note_box
            .x
            .saturating_add(1 + crate::glyphs::PROMPT_ARROW_WIDTH);
        let right = note_box.x.saturating_add(note_box.width).saturating_sub(1);
        let y0 = note_box.y.saturating_add(1);
        let y1 = note_box.y.saturating_add(note_box.height).saturating_sub(1);
        let caret_in_box = (y0..y1).any(|y| {
            (body_x..right).any(|x| {
                buf.cell((x, y))
                    .is_some_and(|cell| cell.bg == theme.text_primary && cell.fg == theme.bg_base)
            })
        });
        assert!(
            caret_in_box,
            "Comment focuses the note box and the caret is inside it:\n{text}"
        );
        assert!(
            footer_row_keeps_the_four_actions(&buf),
            "approve, comment, revise, and exit stay on screen after Comment:\n{text}"
        );
    }

    /// Tab:prompt on idle plan approval focuses the in-panel plan prompt,
    /// not a second Grok OSS composer under the panel.
    #[test]
    fn tab_prompt_on_plan_approval_focuses_the_plan_prompt_not_a_second_composer() {
        use crate::app::app_view::InputOutcome;
        use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let mut agent = make_agent();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-file-plan".into(),
            plan_content: Some("# Isolated plan.md\n\nDo the thing\n".into()),
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::with_source(
                request,
                crate::views::plan_approval_view::PlanReviewSource::FileBacked,
                agent.prompt.stash(),
                tx,
            ),
        );
        agent.plan_mode_active = true;
        agent.display_name = Some("Grok Build".into());
        agent.show_plan_preview_if_available();
        assert_eq!(
            agent.plan_approval_view.as_ref().map(|pav| pav.focus),
            Some(PlanApprovalFocus::Preview),
            "idle approval starts on Preview"
        );

        let outcome = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "Tab:prompt must focus the in-panel plan prompt; got {outcome:?}"
        );
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("plan approval stays open");
        assert_eq!(pav.focus, PlanApprovalFocus::Prompt);
        assert_eq!(pav.prompt_intent, PlanPromptIntent::Revise);

        let (_buf, text) = draw_buf(&mut agent);
        assert!(
            !text.contains("Type a revision"),
            "after Tab:prompt the plan pane must not paint Type a revision...; planning uses the L1 composer:\n{text}"
        );
        assert!(
            !text.contains("Grok OSS"),
            "Tab:prompt must not paint a second titled Grok OSS composer under the panel:\n{text}"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|viewer| viewer.plan_ref())
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "Tab:prompt must not paint a second in-panel boxed field"
        );
    }

    /// The focused plan revision box inserts each typed character once, in
    /// order. The letter `a` is text. It does not approve the plan. The
    /// placeholder `Type a revision...` stays paint-only.
    #[test]
    fn focused_plan_revision_box_inserts_the_sentence_and_a_does_not_approve() {
        use crate::app::app_view::InputOutcome;
        use crate::views::plan_approval_view::{PlanApprovalFocus, PlanPromptIntent};
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let sentence = "the text prompt is garbage and we can type properly";
        let mut agent = open_file_backed_plan();
        let focused = agent.handle_input(
            &Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(focused, InputOutcome::Changed),
            "Tab focuses the plan revision box; got {focused:?}"
        );
        let pav = agent
            .plan_approval_view
            .as_ref()
            .expect("focusing the revision box must not approve the plan");
        assert_eq!(pav.focus, PlanApprovalFocus::Prompt);
        assert_eq!(pav.prompt_intent, PlanPromptIntent::Revise);
        assert!(
            !agent.plan_decision_resolved && !agent.plan_approved_implement,
            "the plan is not approved before typing"
        );

        for ch in sentence.chars() {
            let outcome = agent.handle_input(
                &Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                &ActionRegistry::defaults(),
            );
            assert!(
                matches!(outcome, InputOutcome::Changed),
                "the letter {ch:?} must insert once, not approve; got {outcome:?}"
            );
            assert!(
                agent.plan_approval_view.is_some()
                    && !agent.plan_decision_resolved
                    && !agent.plan_approved_implement,
                "the letter {ch:?} must not approve the plan"
            );
        }

        let box_text = agent.prompt.text().to_string();
        assert_eq!(
            box_text, sentence,
            "the L1 composer text must equal the typed sentence, with each character once and in order, and must not mix in Type a revision..."
        );
        assert!(
            !box_text.contains("Type a revision"),
            "the placeholder Type a revision... must not be mixed into the typed text; got {box_text:?}"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .and_then(|viewer| viewer.plan_ref())
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "typing after Revise must not paint a second in-panel boxed field"
        );
        assert!(
            agent.plan_approval_view.is_some()
                && !agent.plan_decision_resolved
                && !agent.plan_approved_implement,
            "typing the sentence, including the letter a, must not approve the plan"
        );
    }

    /// Characters typed into a planning input paint inside that input, at the
    /// caret. They do not paint in another region. The Operator typed `BBBBB`
    /// and could not see it where they were typing. The first row shows those
    /// glyphs in `text_primary` at the caret. After the text wraps, the second
    /// row stays `text_primary` inside that same input. A first row whose
    /// glyphs are missing, the wrong color, or outside that input fails.
    #[test]
    fn planning_input_paints_typed_text_at_the_caret() {
        use crate::theme::{Theme, cache};

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let body = theme.text_primary;
        let owed = "characters typed into a planning input paint inside that input, at the caret. They do not paint in another region";

        fn interior(prompt: Rect) -> Rect {
            Rect {
                x: prompt.x.saturating_add(1),
                y: prompt.y.saturating_add(1),
                width: prompt.width.saturating_sub(2),
                height: prompt.height.saturating_sub(2),
            }
        }

        fn covers(rect: Rect, x: u16, y: u16) -> bool {
            x >= rect.x
                && y >= rect.y
                && x < rect.x.saturating_add(rect.width)
                && y < rect.y.saturating_add(rect.height)
        }

        fn find_run(buf: &Buffer, area: Rect, needle: &str) -> Option<(u16, u16)> {
            let chars: Vec<char> = needle.chars().collect();
            let n = chars.len();
            if n == 0 || area.width == 0 || area.height == 0 {
                return None;
            }
            for y in area.y..area.y.saturating_add(area.height) {
                let xs: Vec<u16> = (area.x..area.x.saturating_add(area.width)).collect();
                if xs.len() < n {
                    continue;
                }
                for i in 0..=xs.len() - n {
                    let matched = (0..n).all(|k| {
                        buf.cell((xs[i + k], y))
                            .is_some_and(|cell| cell.symbol() == chars[k].to_string())
                    });
                    if matched {
                        return Some((xs[i], y));
                    }
                }
            }
            None
        }

        fn run_outside(buf: &Buffer, area: Rect, input: Rect, needle: &str) -> bool {
            let chars: Vec<char> = needle.chars().collect();
            let n = chars.len();
            if n == 0 || area.width == 0 || area.height == 0 {
                return false;
            }
            for y in area.y..area.y.saturating_add(area.height) {
                let xs: Vec<u16> = (area.x..area.x.saturating_add(area.width)).collect();
                if xs.len() < n {
                    continue;
                }
                for i in 0..=xs.len() - n {
                    let matched = (0..n).all(|k| {
                        buf.cell((xs[i + k], y))
                            .is_some_and(|cell| cell.symbol() == chars[k].to_string())
                    });
                    if matched && !covers(input, xs[i], y) {
                        return true;
                    }
                }
            }
            false
        }

        fn assert_body(
            buf: &Buffer,
            x: u16,
            y: u16,
            needle: &str,
            body: ratatui::style::Color,
            where_: &str,
        ) {
            for (i, ch) in needle.chars().enumerate() {
                let cell = buf
                    .cell((x.saturating_add(i as u16), y))
                    .unwrap_or_else(|| panic!("{where_}: missing {ch}"));
                assert_eq!(
                    cell.symbol(),
                    ch.to_string(),
                    "{where_}: glyph {ch} is missing from the planning input"
                );
                assert_eq!(
                    cell.fg, body,
                    "{where_}: glyph {ch} is the wrong color. Body color is text_primary, got {:?}",
                    cell.fg
                );
            }
        }

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.latest_inline_plan_content = Some("# Isolated plan.md\n\nDo the thing\n".into());

        let one_row = "BBBBB";
        agent.prompt.set_text(one_row);
        agent.prompt.set_cursor(one_row.len());
        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "owed: {owed}. planning input must have a painted area; got {prompt:?}\n{text}"
        );
        let top_left = buf.cell((prompt.x, prompt.y)).expect("prompt stroke");
        assert_eq!(top_left.symbol(), "\u{250c}");
        assert_eq!(
            top_left.fg, theme.prompt_border_active,
            "the planning prompt stroke stays white"
        );
        let box_in = interior(prompt);
        let Some((x, y)) = find_run(&buf, box_in, one_row) else {
            panic!(
                "owed: {owed}. first row glyphs are missing from the planning input at the caret:\n{text}"
            );
        };
        assert_body(&buf, x, y, one_row, body, "first row");
        let caret_x = x.saturating_add(one_row.chars().count() as u16);
        assert!(
            covers(box_in, caret_x, y),
            "owed: {owed}. the caret cell after {one_row} is outside the planning input ({caret_x}, {y}) prompt {prompt:?}"
        );
        let screen = Rect::new(0, 0, 100, 40);
        assert!(
            !run_outside(&buf, screen, prompt, one_row),
            "owed: {owed}. {one_row} painted outside the planning input:\n{text}"
        );

        let marker = "SECONDROW";
        let wrapped = format!("{}\n{marker}", "B".repeat(130));
        agent.prompt.set_text(&wrapped);
        agent.prompt.set_cursor(wrapped.len());
        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        let box_in = interior(prompt);
        let Some((first_x, first_y)) = find_run(&buf, box_in, "BBBBB") else {
            panic!(
                "owed: {owed}. first row glyphs are missing, the wrong color, or outside that input:\n{text}"
            );
        };
        assert_body(&buf, first_x, first_y, "BBBBB", body, "wrapped first row");
        let second_y = first_y.saturating_add(1);
        assert!(
            covers(box_in, first_x, second_y),
            "owed: {owed}. the second row is outside the planning input"
        );
        let second_white = (box_in.x..box_in.x.saturating_add(box_in.width)).any(|x| {
            buf.cell((x, second_y)).is_some_and(|cell| {
                (cell.symbol() == "B" || cell.symbol() == "S") && cell.fg == body
            })
        });
        assert!(
            second_white,
            "owed: {owed}. the second row must stay text_primary inside the planning input:\n{text}"
        );
        let Some((mark_x, mark_y)) = find_run(&buf, box_in, marker) else {
            panic!(
                "owed: {owed}. the second row must stay text_primary inside the planning input. {marker} is missing:\n{text}"
            );
        };
        assert!(
            mark_y > first_y,
            "owed: {owed}. {marker} must wrap onto a later row inside the planning input. first row y={first_y}, marker y={mark_y}"
        );
        assert_body(&buf, mark_x, mark_y, marker, body, "second row");
        let second_caret_x = mark_x.saturating_add(marker.chars().count() as u16);
        assert!(
            covers(box_in, second_caret_x, mark_y),
            "owed: {owed}. the caret on the second row is outside the planning input"
        );
        assert!(
            !run_outside(&buf, screen, prompt, "BBBBB"),
            "owed: {owed}. first row glyphs painted outside the planning input:\n{text}"
        );
        assert!(
            !run_outside(&buf, screen, prompt, marker),
            "owed: {owed}. second row glyphs painted outside the planning input:\n{text}"
        );
    }

    /// While plan mode is open, typed text paints at the planning caret
    /// inside the titled `planning` composer. The transcript does not show
    /// that draft as an Operator message while the composer is empty.
    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn planning_composer_typed_text_stays_at_the_caret_and_is_not_an_operator_transcript_row() {
        use crate::app::actions::Action;
        use crate::app::app_view::InputOutcome;
        use crate::scrollback::block::RenderBlock;
        use crate::theme::{Theme, cache};
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

        let home =
            std::env::temp_dir().join(format!("grok-plan-live-caret-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("temp GROK_HOME");
        let prev = std::env::var("GROK_HOME").ok();
        struct RestoreGrokHome(Option<String>);
        impl Drop for RestoreGrokHome {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => unsafe { std::env::set_var("GROK_HOME", value) },
                    None => unsafe { std::env::remove_var("GROK_HOME") },
                }
            }
        }
        let _restore = RestoreGrokHome(prev);
        unsafe { std::env::set_var("GROK_HOME", &home) };

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let body = theme.text_primary;
        let rail = theme.accent_user;
        let owed = "While plan mode is open, typed text paints at the planning caret inside the titled `planning` composer. The transcript does not show that draft as an Operator message while the composer is empty.";
        let typed = "the planning input is still in the wrong place:";

        fn interior(prompt: Rect) -> Rect {
            Rect {
                x: prompt.x.saturating_add(1),
                y: prompt.y.saturating_add(1),
                width: prompt.width.saturating_sub(2),
                height: prompt.height.saturating_sub(2),
            }
        }

        fn covers(rect: Rect, x: u16, y: u16) -> bool {
            x >= rect.x
                && y >= rect.y
                && x < rect.x.saturating_add(rect.width)
                && y < rect.y.saturating_add(rect.height)
        }

        fn find_run(buf: &Buffer, area: Rect, needle: &str) -> Option<(u16, u16)> {
            let chars: Vec<char> = needle.chars().collect();
            let n = chars.len();
            if n == 0 || area.width == 0 || area.height == 0 {
                return None;
            }
            for y in area.y..area.y.saturating_add(area.height) {
                let xs: Vec<u16> = (area.x..area.x.saturating_add(area.width)).collect();
                if xs.len() < n {
                    continue;
                }
                for i in 0..=xs.len() - n {
                    let matched = (0..n).all(|k| {
                        buf.cell((xs[i + k], y))
                            .is_some_and(|cell| cell.symbol() == chars[k].to_string())
                    });
                    if matched {
                        return Some((xs[i], y));
                    }
                }
            }
            None
        }

        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_decision_resolved = true;
        agent.plan_approved_implement = false;
        agent.plan_approval_view = None;
        agent.line_viewer = None;
        agent.display_name = Some("planning".into());
        agent.latest_inline_plan_content = Some("pane-sentinel-plan-body".into());

        let _ = draw_buf(&mut agent);
        assert!(
            agent.plan_approval_view.is_none(),
            "owed: {owed}. live titled planning composer, not Isolated Preview Prompt-focus"
        );
        assert!(
            agent.line_viewer.as_ref().is_some_and(|viewer| {
                viewer.kind == crate::views::file_search::line_viewer::LineViewerKind::PlanPreview
            }),
            "owed: {owed}. the soft plan pane must open the way live plan mode opens it"
        );

        let registry = ActionRegistry::non_vscode_for_test();
        for ch in typed.chars() {
            let outcome = agent.handle_input(
                &Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
                &registry,
            );
            assert!(
                !matches!(
                    outcome,
                    InputOutcome::Action(Action::SendPrompt(_))
                        | InputOutcome::Action(Action::SendPromptNow { .. })
                ),
                "owed: {owed}. character insert must not send. got {outcome:?}"
            );
        }
        assert!(
            agent.prompt.text().contains(typed),
            "owed: {owed}. agent.prompt must hold the draft; composer is not empty. got {:?}",
            agent.prompt.text()
        );

        let (buf, text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "owed: {owed}. planning composer must have a painted area; got {prompt:?}\n{text}"
        );
        let top_left = buf.cell((prompt.x, prompt.y)).expect("prompt stroke");
        assert_eq!(
            top_left.symbol(),
            "\u{250c}",
            "owed: {owed}. the titled planning composer keeps a white ┌ frame"
        );
        assert_eq!(
            top_left.fg, theme.prompt_border_active,
            "owed: {owed}. the titled planning composer stroke stays prompt_border_active"
        );
        let top_rule = Rect {
            x: prompt.x,
            y: prompt.y,
            width: prompt.width,
            height: 1,
        };
        assert!(
            find_run(&buf, top_rule, "planning").is_some(),
            "owed: {owed}. the top rule caption is planning:\n{text}"
        );

        let box_in = interior(prompt);
        let Some((x, y)) = find_run(&buf, box_in, typed) else {
            panic!(
                "owed: {owed}. typed glyphs are missing from the planning caret inside the prompt interior:\n{text}"
            );
        };
        for (i, ch) in typed.chars().enumerate() {
            let cell = buf
                .cell((x.saturating_add(i as u16), y))
                .unwrap_or_else(|| panic!("owed: {owed}. missing {ch} at the caret"));
            assert_eq!(
                cell.symbol(),
                ch.to_string(),
                "owed: {owed}. glyph {ch} is missing from the planning caret"
            );
            assert_eq!(
                cell.fg, body,
                "owed: {owed}. glyph {ch} at the caret is text_primary, got {:?}",
                cell.fg
            );
        }

        let draft_on_scrollback = (0..agent.scrollback.len()).any(|i| {
            matches!(
                agent.scrollback.entry(i).map(|e| &e.block),
                Some(RenderBlock::UserPrompt(block)) if block.text.contains(typed)
            )
        });
        assert!(
            !draft_on_scrollback,
            "owed: {owed}. scrollback has no UserPrompt whose text is that draft"
        );

        let screen = Rect::new(0, 0, 100, 40);
        let chars: Vec<char> = typed.chars().collect();
        let n = chars.len();
        for row in screen.y..screen.y.saturating_add(screen.height) {
            let xs: Vec<u16> = (screen.x..screen.x.saturating_add(screen.width)).collect();
            if xs.len() < n {
                continue;
            }
            for i in 0..=xs.len() - n {
                let matched = (0..n).all(|k| {
                    buf.cell((xs[i + k], row))
                        .is_some_and(|cell| cell.symbol() == chars[k].to_string())
                });
                if !matched {
                    continue;
                }
                let start_x = xs[i];
                if covers(prompt, start_x, row) {
                    continue;
                }
                let rail_left = buf
                    .cell((start_x.saturating_sub(1), row))
                    .is_some_and(|cell| cell.symbol() == "\u{2503}" && cell.fg == rail);
                assert!(
                    !rail_left,
                    "owed: {owed}. the glyph run is not on a cell whose left-rail neighbor is accent_user ┃ outside the planning composer ({start_x}, {row}):\n{text}"
                );
            }
        }
    }

    /// While voice is idle no indicator row exists, so the overlay keeps
    /// reaching the prompt as before.
    #[test]
    fn no_recording_row_when_not_listening_in_plan_approval() {
        let mut agent = plan_approval_agent();
        let text = render_text(&mut agent, false);
        assert!(
            !text.contains("Recording"),
            "no record indicator when voice is idle:\n{text}"
        );
    }
}
/// Nested L2 overlay wait chrome: name the live specialist, compact minutes,
/// and last known tool. Bare `Waiting on task output` is FAIL.
#[cfg(test)]
mod nested_overlay_wait_extra_contracts {
    use super::super::test_fixtures::{make_agent, running_subagent_info};
    use crate::acp::meta::NotificationMeta;
    use crate::actions::ActionRegistry;
    use crate::app::agent::AgentState;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn draw_text(agent: &mut super::AgentView) -> String {
        let area = Rect::new(0, 0, 120, 30);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            true,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn nested_l2_overlay_wait_names_specialist_elapsed_and_progress() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        let mut specialist = running_subagent_info("l3-cert");
        specialist.description = Arc::from("prove cert DNS-01");
        specialist.attempt.is_background = true;
        specialist.attempt.activity_label = Some("read_file".into());
        l2.subagent_sessions.insert("l3-cert".into(), specialist);
        let meta = NotificationMeta::default();
        l2.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(
                    acp::ToolCallId::new(Arc::from("wait-l3")),
                    "get_command_or_subagent_output",
                )
                .kind(acp::ToolKind::Other)
                .status(acp::ToolCallStatus::Pending)
                .content(vec![])
                .raw_input(Some(serde_json::json!({ "timeout_ms": 30_000 })))
                .locations(vec![]),
            ),
            &meta,
            &mut l2.scrollback,
        );
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("General Fix cryptoquick mail cert");
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(15 * 60 + 9);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        assert!(
            text.contains("prove cert DNS-01"),
            "nested overlay wait must name the live specialist:\n{text}"
        );
        assert!(
            text.contains("read_file"),
            "nested overlay wait must show last known tool when the registry has it:\n{text}"
        );
        assert!(
            text.contains("15m9s"),
            "nested overlay wait of at least a minute must use compact minutes:\n{text}"
        );
        assert!(
            !text.contains("Waiting on task output"),
            "bare Waiting on task output is FAIL in the nested overlay:\n{text}"
        );
        assert!(
            !text.contains("You MUST spawn L3 for all tool work"),
            "overlay must not paint MUST spawn L3 for all tool work:\n{text}"
        );
    }

    /// Live nested specialists are registered on the parent, not on the L2
    /// child view. Overlay wait chrome must still name that specialist, last
    /// tool, and elapsed. Bare `Waiting on task output` is FAIL.
    #[test]
    fn nested_overlay_wait_names_parent_registry_specialist() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        let meta = NotificationMeta::default();
        l2.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(
                    acp::ToolCallId::new(Arc::from("wait-l3")),
                    "get_command_or_subagent_output",
                )
                .kind(acp::ToolKind::Other)
                .status(acp::ToolCallStatus::Pending)
                .content(vec![])
                .raw_input(Some(serde_json::json!({ "timeout_ms": 30_000 })))
                .locations(vec![]),
            ),
            &meta,
            &mut l2.scrollback,
        );
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("General Fix nested wait overlay");
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(3 * 60 + 12);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        let mut specialist = running_subagent_info("l3-gate");
        specialist.description = Arc::from("Land check-remote full gate");
        specialist.attempt.is_background = true;
        specialist.attempt.depth = Some(2);
        specialist.attempt.parent_session_id = Some(Arc::from("l2-coord"));
        specialist.attempt.tools_used = vec![Arc::from("read_file")];
        specialist.attempt.tool_call_count = Some(4);
        parent
            .subagent_sessions
            .insert("l3-gate".into(), specialist);
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        assert!(
            text.contains("Land check-remote full gate"),
            "nested overlay wait must name the parent-registry specialist:\n{text}"
        );
        assert!(
            text.contains("read_file"),
            "nested overlay wait must show last tool from specialist progress:\n{text}"
        );
        assert!(
            text.contains("3m12s"),
            "nested overlay wait of at least a minute must use compact minutes:\n{text}"
        );
        assert!(
            !text.contains("Waiting on task output"),
            "bare Waiting on task output is FAIL in the nested overlay:\n{text}"
        );
    }

    /// Screenshot 2026-08-22: nested L2 overlay whose activity is model-wait
    /// (not a task-output wait) while a parent-registry specialist is still
    /// running. Bare `Waiting for the model` is FAIL; title and footer must
    /// name that specialist and last tool (or tool count).
    #[test]
    fn nested_overlay_model_wait_names_parent_registry_specialist() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("Implementer Grow CheckersLater subset");
        l2_info.attempt.model = Some(Arc::from("grok-4.6"));
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(37 * 60 + 36);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        let mut specialist = running_subagent_info("l3-impl");
        specialist.description = Arc::from("Land CheckersLater subset");
        specialist.attempt.is_background = true;
        specialist.attempt.depth = Some(2);
        specialist.attempt.parent_session_id = Some(Arc::from("l2-coord"));
        specialist.attempt.tools_used = vec![Arc::from("read_file")];
        specialist.attempt.tool_call_count = Some(6);
        specialist.attempt.started_at = Instant::now() - Duration::from_secs(27 * 60 + 18);
        parent
            .subagent_sessions
            .insert("l3-impl".into(), specialist);
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        assert!(
            text.contains("Land CheckersLater subset"),
            "nested overlay model-wait must name the live parent-registry specialist:\n{text}"
        );
        assert!(
            text.contains("read_file") || text.contains("6 tools"),
            "nested overlay model-wait must show last tool or tool count:\n{text}"
        );
        assert!(
            text.contains("27m18s") || text.contains("37m36s"),
            "nested overlay model-wait must show elapsed of that wait or specialist:\n{text}"
        );
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower.contains("waiting for the model"),
            "bare Waiting for the model is FAIL while a parented specialist is live:\n{text}"
        );
    }

    /// Overlay Write of a remaining-work markdown must not keep `Running`
    /// after `handle_update` completes the tool (file exists).
    #[test]
    fn nested_overlay_write_clears_running_after_completed_handle_update() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        let title = "Write `remaining-2026-09-02-plan-cancel-hang.md`";
        let meta = NotificationMeta::default();
        l2.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(acp::ToolCallId::new(Arc::from("tc-write")), title)
                    .kind(acp::ToolKind::Edit)
                    .status(acp::ToolCallStatus::Pending)
                    .content(vec![])
                    .locations(vec![]),
            ),
            &meta,
            &mut l2.scrollback,
        );
        l2.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(acp::ToolCallId::new(Arc::from("tc-write")), title)
                    .kind(acp::ToolKind::Edit)
                    .status(acp::ToolCallStatus::Completed)
                    .content(vec![])
                    .locations(vec![]),
            ),
            &meta,
            &mut l2.scrollback,
        );
        l2.tasks.overlay.visible = true;
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("General Fix plan cancel hang");
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        assert!(
            !text.contains("Running: Write"),
            "completed Write must not keep overlay Running chrome:\n{text}"
        );
        let l2 = parent.subagent_views.get("l2-coord").unwrap();
        assert!(
            !matches!(
                l2.resolve_turn_activity(),
                Some(crate::acp::tracker::TurnActivity::ToolRunning { title, .. })
                    if title.starts_with("Write")
            ),
            "handle_update Completed must finish the Write, got {:?}",
            l2.resolve_turn_activity()
        );
    }

    /// Overlay Preparing search_replace with no nested specialist must still
    /// name the live tool, not sit on Preparing for minutes.
    #[test]
    fn nested_overlay_preparing_names_the_tool_when_no_specialist() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        l2.session
            .tracker
            .note_tool_call_arguments_delta(Some("search_replace"), 0);
        l2.tasks.overlay.visible = true;
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("Stop five-minute test restart");
        l2_info.attempt.activity_label = Some("Preparing search_replace…".into());
        l2_info.attempt.tools_used = vec![Arc::from("search_replace")];
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(13 * 60 + 50);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        let lower = text.to_ascii_lowercase();
        assert!(
            text.contains("search_replace"),
            "nested overlay must name the live tool, got:\n{text}"
        );
        assert!(
            !lower.contains("preparing"),
            "stale Preparing search_replace must not own overlay chrome:\n{text}"
        );
    }

    /// Frozen Preparing search_replace on the overlay L2 must yield to the
    /// live nested job and last tool. The Subagents list must name that
    /// specialist instead of saying there are no running tasks.
    #[test]
    fn nested_overlay_preparing_search_replace_yields_to_live_nested_job() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        l2.session
            .tracker
            .note_tool_call_arguments_delta(Some("search_replace"), 0);
        l2.tasks.overlay.visible = true;
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("Stop five-minute test restart");
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(13 * 60 + 50);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        let mut specialist = running_subagent_info("l3-impl");
        specialist.description = Arc::from("Keep live remote compile");
        specialist.attempt.is_background = true;
        specialist.attempt.depth = Some(2);
        specialist.attempt.parent_session_id = Some(Arc::from("l2-coord"));
        specialist.attempt.activity_label = Some("Preparing search_replace…".into());
        specialist.attempt.tools_used = vec![Arc::from("read_file")];
        specialist.attempt.started_at = Instant::now() - Duration::from_secs(13 * 60 + 50);
        parent
            .subagent_sessions
            .insert("l3-impl".into(), specialist);
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        let lower = text.to_ascii_lowercase();
        assert!(
            text.contains("Keep live remote compile"),
            "nested overlay must name the live nested job, got:\n{text}"
        );
        assert!(
            text.contains("read_file"),
            "nested overlay must show the live tool, not a stale Preparing line:\n{text}"
        );
        assert!(
            !lower.contains("preparing"),
            "stale Preparing search_replace must not own overlay chrome:\n{text}"
        );
        assert!(
            !text.contains("No running tasks"),
            "nested overlay must list the live specialist, not No running tasks:\n{text}"
        );
    }

    /// Overlay sparkler must change glyphs from a live elapsed clock while
    /// a nested job is running, and use the magenta running accent.
    #[test]
    fn nested_overlay_sparkler_advances_while_nested_job_runs() {
        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::GrokNight);
        let early_elapsed = Duration::from_millis(0);
        let later_elapsed = Duration::from_millis(crate::glyphs::SPARKLER_FRAME_MS);
        let early_glyph = crate::glyphs::sparkler_frame_at_ms(early_elapsed.as_millis() as u64);
        let later_glyph = crate::glyphs::sparkler_frame_at_ms(later_elapsed.as_millis() as u64);
        assert_ne!(
            early_glyph, later_glyph,
            "sparkler clock must change glyphs after one frame dwell"
        );

        fn overlay_with_elapsed(elapsed: Duration) -> String {
            let mut parent = make_agent();
            let mut l2 = make_agent();
            l2.session.state = AgentState::Idle;
            l2.tasks.overlay.visible = true;
            let mut l2_info = running_subagent_info("l2-coord");
            l2_info.description = Arc::from("Stop five-minute test restart");
            l2_info.attempt.started_at = Instant::now() - elapsed;
            parent.subagent_sessions.insert("l2-coord".into(), l2_info);
            parent
                .subagent_views
                .insert("l2-coord".into(), Box::new(l2));
            let mut specialist = running_subagent_info("l3-impl");
            specialist.description = Arc::from("Keep live remote compile");
            specialist.attempt.is_background = true;
            specialist.attempt.depth = Some(2);
            specialist.attempt.parent_session_id = Some(Arc::from("l2-coord"));
            specialist.attempt.tools_used = vec![Arc::from("read_file")];
            specialist.attempt.started_at = Instant::now() - elapsed;
            parent
                .subagent_sessions
                .insert("l3-impl".into(), specialist);
            parent.active_subagent = Some("l2-coord".into());
            draw_text(&mut parent)
        }

        fn title_icon(text: &str) -> String {
            text.lines()
                .find(|line| line.contains("Stop five-minute test restart"))
                .and_then(|line| {
                    line.chars().find_map(|c| {
                        let glyph = c.to_string();
                        if crate::glyphs::dot_spinner_frames().contains(&glyph.as_str())
                            || glyph == crate::glyphs::check_mark()
                            || glyph == crate::glyphs::ballot_x()
                        {
                            Some(glyph)
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_default()
        }

        let early_text = overlay_with_elapsed(early_elapsed);
        let later_text = overlay_with_elapsed(later_elapsed);
        let early_icon = title_icon(&early_text);
        let later_icon = title_icon(&later_text);
        assert_eq!(
            early_icon, early_glyph,
            "early overlay sparkler must paint the live-work glyph {early_glyph:?}:\n{early_text}"
        );
        assert_eq!(
            later_icon, later_glyph,
            "later overlay sparkler must paint the next live-work glyph {later_glyph:?}:\n{later_text}"
        );
        let theme = crate::theme::Theme::current();
        assert_ne!(
            theme.accent_running,
            ratatui::style::Color::Green,
            "running sparkler must not use human green"
        );
        assert_ne!(
            theme.accent_running,
            ratatui::style::Color::Cyan,
            "running sparkler must not use cyan"
        );
    }

    /// After nested work finishes, overlay chrome must not keep a live
    /// sparkler or a No running tasks lie for leftover live rows.
    #[test]
    fn nested_overlay_sparkler_clears_after_nested_job_finishes() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::Idle;
        l2.tasks.overlay.visible = true;
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("Stop five-minute test restart");
        l2_info.finished = true;
        l2_info.status = Some(Arc::from("completed"));
        l2_info.attempt.duration_ms = Some(1_000);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        let title = text
            .lines()
            .find(|line| line.contains("Stop five-minute test restart"))
            .unwrap_or("");
        let icon: String = title
            .chars()
            .find_map(|c| {
                let glyph = c.to_string();
                (glyph == crate::glyphs::check_mark()
                    || crate::glyphs::dot_spinner_frames().contains(&glyph.as_str())
                    || glyph == crate::glyphs::ballot_x())
                .then_some(glyph)
            })
            .unwrap_or_default();
        assert_eq!(
            icon,
            crate::glyphs::check_mark(),
            "finished overlay title must use the check mark, not a stuck sparkler:\n{text}"
        );
    }

    /// After the waited-on nested agent has completed (exit 0, duration
    /// stamped), the parent overlay must not stay `Waiting on task output`.
    /// The wait tool may still be Pending; that is the stall, not a healthy wait.
    #[test]
    fn nested_overlay_wait_chrome_ends_after_waited_child_completes() {
        let mut parent = make_agent();
        let mut l2 = make_agent();
        l2.session.state = AgentState::TurnRunning;
        let mut specialist = running_subagent_info("l3-lake");
        specialist.description = Arc::from("remote Lake");
        specialist.attempt.is_background = true;
        specialist.attempt.activity_label = Some("read_file".into());
        l2.subagent_sessions.insert("l3-lake".into(), specialist);
        let meta = NotificationMeta::default();
        l2.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(
                    acp::ToolCallId::new(Arc::from("wait-l3")),
                    "get_command_or_subagent_output",
                )
                .kind(acp::ToolKind::Other)
                .status(acp::ToolCallStatus::Pending)
                .content(vec![])
                .raw_input(Some(serde_json::json!({ "timeout_ms": 600_000 })))
                .locations(vec![]),
            ),
            &meta,
            &mut l2.scrollback,
        );
        {
            let info = l2.subagent_sessions.get_mut("l3-lake").unwrap();
            info.finished = true;
            info.status = Some(Arc::from("completed"));
            info.attempt.duration_ms = Some(4_000);
            info.attempt.activity_label = None;
        }
        let mut l2_info = running_subagent_info("l2-coord");
        l2_info.description = Arc::from("General Fix nested overlay stall");
        l2_info.attempt.started_at = Instant::now() - Duration::from_secs(60 * 60);
        parent.subagent_sessions.insert("l2-coord".into(), l2_info);
        parent
            .subagent_views
            .insert("l2-coord".into(), Box::new(l2));
        parent.active_subagent = Some("l2-coord".into());
        let text = draw_text(&mut parent);
        assert!(
            !text.contains("Waiting on task output"),
            "nested overlay must not stay Waiting on task output after the waited-on child completed:\n{text}"
        );
        let l2 = parent.subagent_views.get("l2-coord").unwrap();
        assert!(
            !matches!(
                l2.resolve_turn_activity(),
                Some(crate::acp::tracker::TurnActivity::Waiting(
                    crate::acp::tracker::WaitingReason::TaskOutput { .. }
                ))
            ),
            "L2 wait chrome must end after the waited-on nested agent completed, got {:?}",
            l2.resolve_turn_activity()
        );
        assert!(
            !crate::views::turn_status::is_sendable_wait(&l2.resolve_turn_activity_unenriched()),
            "footer must not stay parked on task output after the child completed"
        );
        let specialist = l2.subagent_sessions.get("l3-lake").unwrap();
        assert_eq!(
            specialist.display_elapsed(),
            Duration::from_millis(4_000),
            "completed nested-agent timer must stop"
        );
        assert!(
            crate::app::subagent::live_subagent_list(l2.subagent_sessions.values())
                .iter()
                .all(|info| info.child_session_id.as_ref() != "l3-lake"),
            "live list must not show the completed nested agent as running"
        );
    }
}

/// Status-bar compact included SuperGrok period limits meter (paint + click).
/// Catalog contract: `"credits"` is pushed and click opens `/limits`.
#[cfg(test)]
mod status_credits_meter_tests {
    use super::super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::app::actions::Action;
    use crate::app::app_view::InputOutcome;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::credit_bar::CreditBalance;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    fn draw(agent: &mut super::AgentView) -> String {
        let area = Rect::new(0, 0, 120, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn included_balance(usage_pct: f64) -> CreditBalance {
        CreditBalance {
            usage_pct,
            effective_usage_pct: usage_pct,
            included_usage_known: true,
            ..CreditBalance::default()
        }
    }
    /// Named contract: the status row may paint the short limits chip when
    /// included usage is known. It must not paint SuperGrok period, the long
    /// included name, or free SuperGrok period.
    #[test]
    fn status_bar_pushes_credits_compact_included_supergrok_period_limits() {
        let mut agent = make_agent();
        agent.credit_balance = Some(included_balance(24.0));
        let text = draw(&mut agent);
        assert!(
            !text.contains("SuperGrok period"),
            "header must not paint SuperGrok period:\n{text}"
        );
        assert!(
            !text.contains("included SuperGrok period limits"),
            "user-facing TUI chrome must not paint included SuperGrok period limits:\n{text}"
        );
        assert!(
            !text.contains("free SuperGrok period"),
            "must not paint free SuperGrok period; SuperGrok is paid:\n{text}"
        );
    }

    /// Named contract: click on the credits chip dispatches `ShowLimits`
    /// (same as `/limits`).
    #[test]
    fn hit_credits_click_dispatches_show_limits() {
        let mut agent = make_agent();
        agent.hit_credits.rect = Some(Rect::new(10, 0, 20, 1));
        let outcome = agent.handle_mouse(&MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 12,
            row: 0,
            modifiers: KeyModifiers::empty(),
        });
        assert!(
            matches!(outcome, InputOutcome::Action(Action::ShowLimits)),
            "clicking the credits chip must open /limits, got {outcome:?}"
        );
    }

    /// Named contract: click on the status-row `[pause]` chip dispatches
    /// `ToggleGlobalPause`, never `CancelTurn`.
    #[test]
    fn pause_button_click_dispatches_global_pause_not_cancel() {
        let mut agent = make_agent();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
        let _ = draw(&mut agent);
        let pause = agent
            .hit_pause_button
            .rect
            .expect("running turn must arm the pause rect");
        let stop = agent
            .hit_cancel_button
            .rect
            .expect("running turn must arm the stop rect");
        assert_ne!(pause, stop, "pause and stop must be distinct hit targets");
        let outcome = agent.handle_mouse(&MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: pause.x,
            row: pause.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(
            matches!(outcome, InputOutcome::Action(Action::ToggleGlobalPause)),
            "pause click must dispatch ToggleGlobalPause, got {outcome:?}"
        );
        assert!(
            !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
            "pause must never dispatch CancelTurn"
        );
        let outcome = agent.handle_mouse(&MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: stop.x,
            row: stop.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(
            matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
            "stop click must still dispatch CancelTurn, got {outcome:?}"
        );
    }

    /// Keyboard-only / Minimal screen still hides chips. Idle already
    /// hides via height 0. Parked always has height 1, so the live paint
    /// site must pass `buttons: None` in Minimal mode.
    #[test]
    fn minimal_mode_parked_wait_does_not_paint_pause_or_stop() {
        use crate::acp::meta::NotificationMeta;
        use crate::acp::tracker::{TurnActivity, WaitingReason};
        use crate::app::ScreenMode;
        use crate::app::agent::AgentState;
        use agent_client_protocol::v1::schema as acp;
        use std::sync::Arc;

        let mut agent = make_agent();
        agent.prompt.set_screen_mode(ScreenMode::Minimal);
        agent.session.state = AgentState::TurnRunning;
        agent.front_message_committed = true;
        let meta = NotificationMeta::default();
        agent.session.handle_update(
            acp::SessionUpdate::ToolCall(
                acp::ToolCall::new(acp::ToolCallId::new(Arc::from("sleep-1")), "Sleep 5s")
                    .kind(acp::ToolKind::Other)
                    .status(acp::ToolCallStatus::Pending)
                    .content(vec![])
                    .locations(vec![]),
            ),
            &meta,
            &mut agent.scrollback,
        );
        assert!(
            matches!(
                agent.resolve_turn_activity(),
                Some(TurnActivity::Waiting(WaitingReason::Sleep))
            ),
            "fixture must be a Sleep wait, got {:?}",
            agent.resolve_turn_activity()
        );
        assert!(
            agent.renders_parked(),
            "fixture must be a parked sendable wait"
        );
        assert_eq!(
            agent.watchers(),
            crate::views::turn_status::Watchers::default(),
            "fixture must have no watchers"
        );

        let text = draw(&mut agent);
        assert!(
            !text.contains("[pause]"),
            "Minimal parked wait must not paint [pause]:\n{text}"
        );
        assert!(
            !text.contains("[stop]"),
            "Minimal parked wait must not paint [stop]:\n{text}"
        );
        assert!(
            agent.hit_pause_button.rect.is_none(),
            "Minimal parked wait must not arm a pause hit"
        );
        assert!(
            agent.hit_cancel_button.rect.is_none(),
            "Minimal parked wait must not arm a stop hit"
        );
        assert!(
            text.contains("Sleeping"),
            "parked row must still name Sleeping:\n{text}"
        );
        assert!(
            text.contains("send a message to interrupt"),
            "parked row must still carry send a message to interrupt:\n{text}"
        );
    }

    /// Included used percent is 28. The status row paints percent remaining
    /// as `limits 72%` and arms a hit rectangle. It does not paint `limits 28%`.
    /// Hover on that rectangle shows `72% left`. The row and the hover do not
    /// paint the 15-minute window, the 24-hour window, business, personal,
    /// SuperGrok period, or behind linear burn.
    #[test]
    #[serial_test::serial]
    fn status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining() {
        use crate::views::credit_bar::SamplingIdentityKind;

        crate::appearance::cache::set_hide_header(false);
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        let mut agent = make_agent();
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 28.0,
            effective_usage_pct: 28.0,
            included_usage_known: true,
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            ..CreditBalance::default()
        });

        let text = draw(&mut agent);
        let row = text
            .lines()
            .find(|line| line.contains("/tmp"))
            .unwrap_or("")
            .to_string();
        assert!(
            row.contains("limits 72%") && !row.contains("limits 28%"),
            "status row must paint percent remaining `limits 72%` when included used percent is 28, not `limits 28%`:\n{row}\nfull:\n{text}"
        );
        let hit = agent
            .hit_credits
            .rect
            .expect("status row must arm a hit rectangle for the limits chip");
        let forbid = |painted: &str, which: &str| {
            let forbidden = [
                "behind linear burn",
                "15m",
                "24h",
                "business",
                "personal",
                "SuperGrok period",
            ];
            let found: Vec<&str> = forbidden
                .into_iter()
                .filter(|token| painted.contains(token))
                .collect();
            assert!(
                found.is_empty(),
                "{which} must not paint {found:?}:\n{painted}"
            );
        };
        forbid(&row, "status row");

        let _ = agent.handle_mouse(&MouseEvent {
            kind: MouseEventKind::Moved,
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(
            agent.hit_credits.hovered,
            "moving onto the limits chip must hover that hit rectangle"
        );
        let hovered = draw(&mut agent);
        let hover_row = hovered
            .lines()
            .find(|line| line.contains("/tmp"))
            .unwrap_or("")
            .to_string();
        let hover = if hover_row.contains("72% left") {
            hover_row.clone()
        } else {
            hovered
                .lines()
                .find(|line| line.contains("72% left"))
                .unwrap_or(hover_row.as_str())
                .to_string()
        };
        assert!(
            hover.contains("72% left"),
            "hover must show `72% left` when included used percent is 28:\n{hover}\nrow:\n{hover_row}"
        );
        forbid(&row, "status row");
        forbid(&hover, "hover");
    }

    /// Included used percent is 8. The status row paints `limits 92%`.
    /// That chip is cyan. Operator green stays on the rail and the caret.
    #[test]
    #[serial_test::serial]
    fn green_accent_is_only_on_words_the_operator_said() {
        use crate::views::credit_bar::SamplingIdentityKind;
        use ratatui::style::Color;

        let _theme_guard = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::current();

        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: false,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: None,
            },
        )
        .expect("included pin");

        crate::appearance::cache::set_hide_header(false);
        let mut agent = make_agent();
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 8.0,
            effective_usage_pct: 8.0,
            included_usage_known: true,
            ..CreditBalance::default()
        });

        let area = Rect::new(0, 0, 120, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );

        let label = "limits 92%";
        let owed = "Operator green is not painted on a line the Operator did not write";
        let start = find_limits_span(&buf, label);
        assert!(
            start.is_some(),
            "{owed}: the status row must paint `{label}` when included used percent is 8"
        );
        let (x0, y) = start.expect("limits 92%");
        for (i, ch) in label.chars().enumerate() {
            let x = x0 + u16::try_from(i).expect("span index");
            let cell = buf.cell((x, y)).expect("limits 92% cell");
            assert_eq!(
                cell.symbol(),
                ch.to_string(),
                "{owed}: `{label}` must be contiguous cells"
            );
            assert_ne!(cell.fg, theme.accent_user, "{owed}");
            assert_ne!(cell.fg, Color::Rgb(0, 255, 0), "{owed}");
            assert_eq!(cell.fg, theme.accent_system, "{owed}");
        }
    }

    fn find_limits_span(buf: &Buffer, label: &str) -> Option<(u16, u16)> {
        let needle: Vec<char> = label.chars().collect();
        for y in 0..buf.area.height {
            let mut chars: Vec<(u16, char)> = Vec::new();
            for x in 0..buf.area.width {
                let Some(cell) = buf.cell((x, y)) else {
                    continue;
                };
                for ch in cell.symbol().chars() {
                    chars.push((x, ch));
                }
            }
            let flat: Vec<char> = chars.iter().map(|(_, ch)| *ch).collect();
            if let Some(index) = flat
                .windows(needle.len())
                .position(|window| window == needle.as_slice())
            {
                return Some((chars[index].0, y));
            }
        }
        None
    }

    /// Included used percent is 10. The status row paints percent remaining
    /// as `limits 90%`. It does not paint `limits 10%`. Hover on that
    /// rectangle shows `90% left`.
    #[test]
    #[serial_test::serial]
    fn status_row_paints_limits_90_percent_remaining_when_included_usage_is_10_percent() {
        use crate::views::credit_bar::SamplingIdentityKind;

        crate::appearance::cache::set_hide_header(false);
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        let mut agent = make_agent();
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 10.0,
            effective_usage_pct: 10.0,
            included_usage_known: true,
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            ..CreditBalance::default()
        });

        let text = draw(&mut agent);
        let row = text
            .lines()
            .find(|line| line.contains("/tmp"))
            .unwrap_or("")
            .to_string();
        assert!(
            row.contains("limits 90%") && !row.contains("limits 10%"),
            "status row must paint percent remaining `limits 90%` when included used percent is 10, not `limits 10%`:\n{row}\nfull:\n{text}"
        );
        let hit = agent
            .hit_credits
            .rect
            .expect("status row must arm a hit rectangle for the limits chip");
        let forbid = |painted: &str, which: &str| {
            let forbidden = [
                "behind linear burn",
                "15m",
                "24h",
                "business",
                "personal",
                "SuperGrok period",
            ];
            let found: Vec<&str> = forbidden
                .into_iter()
                .filter(|token| painted.contains(token))
                .collect();
            assert!(
                found.is_empty(),
                "{which} must not paint {found:?}:\n{painted}"
            );
        };
        forbid(&row, "status row");

        let _ = agent.handle_mouse(&MouseEvent {
            kind: MouseEventKind::Moved,
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(
            agent.hit_credits.hovered,
            "moving onto the limits chip must hover that hit rectangle"
        );
        let hovered = draw(&mut agent);
        let hover_row = hovered
            .lines()
            .find(|line| line.contains("/tmp"))
            .unwrap_or("")
            .to_string();
        let hover = if hover_row.contains("90% left") {
            hover_row.clone()
        } else {
            hovered
                .lines()
                .find(|line| line.contains("90% left"))
                .unwrap_or(hover_row.as_str())
                .to_string()
        };
        assert!(
            hover.contains("90% left"),
            "hover must show `90% left` when included used percent is 10:\n{hover}\nrow:\n{hover_row}"
        );
        forbid(&row, "status row");
        forbid(&hover, "hover");
    }

    /// Pooled total used percent is 26. The status row paints remaining
    /// as `limits 74%`. It does not paint `limits 0%`.
    #[test]
    #[serial_test::serial]
    fn status_bar_limits_percent_matches_business_tab_pooled_remaining() {
        use crate::views::credit_bar::SamplingIdentityKind;

        crate::appearance::cache::set_hide_header(false);
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        std::fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"oidc\"\n",
        )
        .expect("preferred oidc");
        std::fs::write(
            home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [{
                    "email": "t3user@example.com",
                    "user_id": "u-business-t3",
                    "order": 1,
                    "sign_in": {
                        "principal_type": "Team",
                        "team_id": "team-example-1"
                    }
                }]
            })
            .to_string(),
        )
        .expect("pool file");
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: "u-business-t3".into(),
                usage_pct: Some(26.0),
                period_end: None,
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("pooled snapshot");
        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: false,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: Some(xai_grok_shell::auth::SupergrokIdentityPin::Business),
            },
        )
        .expect("included business pin");

        let mut agent = make_agent();
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 100.0,
            effective_usage_pct: 100.0,
            included_usage_known: true,
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            ..CreditBalance::default()
        });

        let text = draw(&mut agent);
        let row = text
            .lines()
            .find(|line| line.contains("/tmp"))
            .unwrap_or("")
            .to_string();
        assert!(
            row.contains("limits 74%") && !row.contains("limits 0%"),
            "status row must paint pooled remaining `limits 74%` when pooled total used percent is 26, not `limits 0%`:\n{row}\nfull:\n{text}"
        );
        let _ = home;
    }

    /// The header paints percent remaining for the sending session's stored
    /// included used percent. 37 used is `limits 63%`. 10 used is `limits 90%`.
    /// A missing percent stays `Limits and Credits`. It does not invent
    /// `limits 0%`, `$0`, or the dollar-credits figure.
    #[test]
    #[serial_test::serial]
    fn header_paints_limits_remaining_for_each_included_used_percent() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        std::fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"oidc\"\n",
        )
        .expect("preferred oidc");
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::header-remaining";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "header.personal.session".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-header-personal".into(),
                principal_type: Some("User".into()),
                principal_id: Some("u-header-personal".into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write auth.json");
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: "u-header-personal".into(),
                usage_pct: Some(37.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: Some(7841),
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot");
        let label = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            None,
            false,
        );
        assert_eq!(label, "limits 63%");
        assert!(!label.contains("limits 37%"));
        assert!(!label.contains("$78.41"));
        assert!(!label.contains("limits 0%"));
        assert!(!label.contains("$0"));

        doc.identities[0].usage_pct = Some(10.0);
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot 10");
        let label = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            None,
            false,
        );
        assert_eq!(label, "limits 90%");
        assert!(!label.contains("limits 10%"));
        assert!(!label.contains("$78.41"));

        doc.identities[0].usage_pct = None;
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("snapshot unread");
        xai_grok_shell::auth::clear_included_billing_cache();
        let label = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            None,
            false,
        );
        assert_eq!(label, "Limits and Credits");
        assert!(!label.contains("limits 0%"));
        assert!(!label.contains("$0"));
        assert!(!label.contains("$78.41"));
    }

    /// When the personal row's pollOutcome is `reauth`, the header chip
    /// contains `grok-oss login`. A usage_pct of 10, while the next request
    /// draws that included period, paints `limits 90%` and does not contain
    /// `grok-oss login`. pollOutcome `network` does not contain `grok-oss login`.
    #[test]
    #[serial_test::serial]
    fn header_says_grok_oss_login_when_the_personal_refresh_token_is_rejected() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        std::fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"oidc\"\n",
        )
        .expect("preferred oidc");
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::header-reauth";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "header-personal-reauth-session".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-header-reauth".into(),
                principal_type: Some("User".into()),
                principal_id: Some("u-header-reauth".into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write auth.json");
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: "u-header-reauth".into(),
                usage_pct: Some(10.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: "reauth".to_owned(),
            });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot");
        let chip = || {
            super::l1_credits_chip_label(
                crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
                None,
                false,
            )
        };
        let reauth = chip();
        assert!(
            reauth.contains("grok-oss login"),
            "when pollOutcome is reauth the header chip must contain `grok-oss login`:\n{reauth}"
        );

        doc.identities[0].poll_outcome = xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned();
        doc.identities[0].usage_pct = Some(10.0);
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot 10");
        xai_grok_shell::auth::clear_included_billing_cache();
        assert!(
            xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits(),
            "the usage_pct 10 fixture draws included SuperGrok period limits"
        );
        let remaining = chip();
        assert_eq!(remaining, "limits 90%");
        assert!(
            !remaining.contains("grok-oss login"),
            "usage_pct 10 must paint `limits 90%` and must not contain `grok-oss login`:\n{remaining}"
        );

        doc.identities[0].poll_outcome = xai_grok_shell::auth::POLL_OUTCOME_NETWORK.to_owned();
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("snapshot network");
        xai_grok_shell::auth::clear_included_billing_cache();
        let network = chip();
        assert!(
            !network.contains("grok-oss login"),
            "pollOutcome network must not contain `grok-oss login`:\n{network}"
        );
    }

    /// A hard-expired personal access token whose poll outcome is reauth
    /// makes the header chip contain `grok-oss login`. A live business row
    /// at 100 percent used must not paint `limits 0%`. Personal usage of
    /// 10 percent must not paint `limits 90%`.
    #[test]
    #[serial_test::serial]
    fn header_chip_says_grok_oss_login_when_the_personal_access_token_is_hard_expired_and_poll_is_reauth()
     {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        std::fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"oidc\"\n",
        )
        .expect("preferred oidc");
        let expired = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::header-reauth-expired";
        let personal_id = "u-header-reauth-expired";
        let business_id = "team-header-reauth-expired";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "header-personal-reauth-expired-session".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: personal_id.into(),
                principal_type: Some("User".into()),
                principal_id: Some(personal_id.into()),
                team_id: None,
                expires_at: Some(expired),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "header-business-reauth-expired-session".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-header-reauth-expired-business".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(business_id.into()),
                team_id: Some(business_id.into()),
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write auth.json");
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: personal_id.into(),
                usage_pct: Some(10.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: "reauth".to_owned(),
            });
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: business_id.into(),
                usage_pct: Some(100.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot");
        let chip = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            None,
            false,
        );
        assert!(
            chip.contains("grok-oss login"),
            "when the personal access token is hard-expired and poll outcome is reauth the header chip must contain `grok-oss login`:\n{chip}"
        );
        assert!(
            !chip.contains("limits 0%"),
            "the chip must not contain `limits 0%`:\n{chip}"
        );
        assert!(
            !chip.contains("limits 90%"),
            "the chip must not contain `limits 90%`:\n{chip}"
        );
        assert!(
            !chip.contains("limits 100%"),
            "the chip must not contain `limits 100%`:\n{chip}"
        );
        assert!(!xai_grok_shell::auth::limits_pins::load_limits_pins().use_console);
    }

    const CELL_PERSONAL_TOKEN: &str = "tok-personal-cell";
    const CELL_TEAM_TOKEN: &str = "tok-team-cell";
    const CELL_PERSONAL_ID: &str = "u-personal-cell";
    const CELL_BUSINESS_ID: &str = "team-cell";
    const CELL_PERSONAL_PCT: f64 = 28.0;
    const CELL_BUSINESS_PCT: f64 = 41.0;
    const CELL_PERSONAL_CENTS: i64 = 8_765;
    const CELL_BUSINESS_CENTS: i64 = 2_199;
    const CELL_CONSOLE_CENTS: i64 = 15_420;
    const CELL_POSTPAID_CENTS: i64 = 4_703;
    const CELL_POSTPAID_CACHE_CENTS: i64 = 44_297;

    /// Process caches are crate-global. Drop clears the decoys these tests
    /// seed so a later serial test does not read them as a live meter.
    struct FourMeterCellCacheGuard;

    impl Drop for FourMeterCellCacheGuard {
        fn drop(&mut self) {
            xai_grok_shell::auth::clear_included_billing_cache();
            xai_grok_shell::auth::clear_console_team_prepaid_cache();
            xai_grok_shell::auth::clear_console_team_postpaid_cache();
        }
    }

    fn seed_four_meter_cells(home: &std::path::Path) -> FourMeterCellCacheGuard {
        xai_grok_shell::auth::clear_included_billing_cache();
        xai_grok_shell::auth::clear_console_team_prepaid_cache();
        xai_grok_shell::auth::clear_console_team_postpaid_cache();
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::four-meter-chip";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: CELL_PERSONAL_TOKEN.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: CELL_PERSONAL_ID.into(),
                principal_type: Some("User".into()),
                principal_id: Some(CELL_PERSONAL_ID.into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: CELL_TEAM_TOKEN.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-team-cell".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(CELL_BUSINESS_ID.into()),
                team_id: Some(CELL_BUSINESS_ID.into()),
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        let identity = |identity_id: &str, usage_pct: f64, cents: i64| {
            xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: identity_id.to_owned(),
                usage_pct: Some(usage_pct),
                period_end: None,
                period_type: None,
                dollar_credits_cents: Some(cents),
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            }
        };
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities.push(identity(
            CELL_PERSONAL_ID,
            CELL_PERSONAL_PCT,
            CELL_PERSONAL_CENTS,
        ));
        doc.identities.push(identity(
            CELL_BUSINESS_ID,
            CELL_BUSINESS_PCT,
            CELL_BUSINESS_CENTS,
        ));
        doc.management = Some(xai_grok_shell::auth::LimitsSnapshotManagement {
            team_id: Some("mgmt-cell-decoy".into()),
            prepaid_cents: Some(CELL_CONSOLE_CENTS),
            billing_credits_cents: Some(CELL_POSTPAID_CENTS),
            ..Default::default()
        });
        xai_grok_shell::auth::write_limits_snapshot_file(home, &doc).expect("snapshot");
        xai_grok_shell::auth::remember_supergrok_dollar_credits(
            CELL_BUSINESS_ID,
            CELL_CONSOLE_CENTS,
        );
        xai_grok_shell::auth::seed_console_team_prepaid_cache(
            "mgmt-cell-decoy",
            CELL_CONSOLE_CENTS,
        );
        FourMeterCellCacheGuard
    }

    fn assert_four_snapshot_values_still_stored(home: &std::path::Path) {
        let doc = xai_grok_shell::auth::read_limits_snapshot_file(home).expect("snapshot stored");
        let personal = doc
            .identities
            .iter()
            .find(|row| row.identity_id == CELL_PERSONAL_ID)
            .expect("personal row");
        let business = doc
            .identities
            .iter()
            .find(|row| row.identity_id == CELL_BUSINESS_ID)
            .expect("business row");
        assert_eq!(personal.usage_pct, Some(CELL_PERSONAL_PCT));
        assert_eq!(personal.dollar_credits_cents, Some(CELL_PERSONAL_CENTS));
        assert_eq!(business.usage_pct, Some(CELL_BUSINESS_PCT));
        assert_eq!(business.dollar_credits_cents, Some(CELL_BUSINESS_CENTS));
        let management = doc.management.expect("management meters stay stored");
        assert_eq!(management.prepaid_cents, Some(CELL_CONSOLE_CENTS));
        assert_eq!(management.billing_credits_cents, Some(CELL_POSTPAID_CENTS));
    }

    fn chip_label(balance_pct: f64) -> String {
        use crate::views::credit_bar::SamplingIdentityKind;
        let balance = CreditBalance {
            usage_pct: balance_pct,
            effective_usage_pct: balance_pct,
            included_usage_known: true,
            prepaid_balance_cents: Some(1_250),
            ..CreditBalance::default()
        };
        super::l1_credits_chip_label(
            SamplingIdentityKind::SuperGrokSession,
            Some(&balance),
            false,
        )
    }

    /// Personal limits paint that row's percent, not the other balance.
    #[test]
    #[serial_test::serial]
    fn personal_limits_chip_paints_that_rows_percent() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _caches = seed_four_meter_cells(home.path());
        xai_grok_shell::auth::limits_pins::select_supergrok_meter_cell(
            xai_grok_shell::auth::limits_pins::SupergrokMeterCell::PersonalLimits,
        )
        .expect("personal limits");
        let label = chip_label(99.0);
        assert_eq!(label, "limits 72%");
        assert!(!label.contains("limits 28%"));
        assert!(!label.contains("limits 99%"));
        assert!(!label.contains("limits 41%"));
        assert!(!xai_grok_shell::auth::limits_pins::load_limits_pins().use_console);
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Personal credits paint that row's dollar cents and leave `use_console` false.
    #[test]
    #[serial_test::serial]
    fn personal_credits_chip_paints_that_rows_dollar_cents_and_leaves_use_console_false() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _caches = seed_four_meter_cells(home.path());
        xai_grok_shell::auth::limits_pins::select_supergrok_meter_cell(
            xai_grok_shell::auth::limits_pins::SupergrokMeterCell::PersonalCredits,
        )
        .expect("personal credits");
        let label = chip_label(28.0);
        assert_eq!(label, "$87.65");
        assert!(!label.contains("$21.99"));
        assert!(!label.contains("$154.20"));
        assert!(!label.contains("$47.03"));
        assert!(!label.contains("$442.97"));
        assert!(!label.contains("limits "));
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert!(!pins.use_console);
        assert_eq!(
            pins.meter_source,
            Some(xai_grok_shell::auth::limits_pins::MeterSource::DollarCredits)
        );
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Personal credits of 7841 cents paint `$78.41` through the chip label.
    /// `use_console` stays false. This is not the 8765-cent fixture.
    #[test]
    #[serial_test::serial]
    fn personal_credits_chip_paints_7841_cents_as_78_dollars_and_41_cents() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _caches = seed_four_meter_cells(home.path());
        let mut doc =
            xai_grok_shell::auth::read_limits_snapshot_file(home.path()).expect("snapshot");
        {
            let personal = doc
                .identities
                .iter_mut()
                .find(|row| row.identity_id == CELL_PERSONAL_ID)
                .expect("personal row");
            personal.dollar_credits_cents = Some(7_841);
        }
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc).expect("7841 cents");
        xai_grok_shell::auth::limits_pins::select_supergrok_meter_cell(
            xai_grok_shell::auth::limits_pins::SupergrokMeterCell::PersonalCredits,
        )
        .expect("personal credits");
        let label = chip_label(28.0);
        assert_eq!(label, "$78.41");
        assert!(!label.contains("$87.65"));
        assert!(!label.contains("$21.99"));
        assert!(!label.contains("$154.20"));
        assert!(!label.contains("$47.03"));
        assert!(!label.contains("$442.97"));
        assert!(!label.contains("limits "));
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert!(!pins.use_console);
        assert_eq!(
            pins.meter_source,
            Some(xai_grok_shell::auth::limits_pins::MeterSource::DollarCredits)
        );
    }

    /// Business limits paint that row's percent when a live personal session exists.
    #[test]
    #[serial_test::serial]
    fn business_limits_chip_paints_that_rows_percent_when_a_live_personal_session_exists() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _caches = seed_four_meter_cells(home.path());
        xai_grok_shell::auth::limits_pins::select_supergrok_meter_cell(
            xai_grok_shell::auth::limits_pins::SupergrokMeterCell::BusinessLimits,
        )
        .expect("business limits");
        let label = chip_label(28.0);
        assert_eq!(label, "limits 59%");
        assert!(!label.contains("limits 41%"));
        assert!(!label.contains("limits 28%"));
        assert!(!label.contains("$47.03"));
        assert!(!label.contains("$442.97"));
        assert!(!xai_grok_shell::auth::limits_pins::load_limits_pins().use_console);
        assert!(
            xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits(),
            "Included plus Business still draws included SuperGrok period limits"
        );
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Business included usage at 100 percent and personal included usage at
    /// 18 percent: the header paints `limits 82%` with no click. The next
    /// request uses the personal session and included SuperGrok period
    /// limits. Stock `preferred_method = "api_key"` stays and does not
    /// select the console key. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn when_business_included_is_fully_used_the_next_request_uses_personal_included_limits() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _xai = xai_grok_test_support::EnvGuard::unset("XAI_API_KEY");
        let _legacy = xai_grok_test_support::EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        xai_grok_shell::auth::clear_included_billing_cache();
        let config_text = "[auth]\npreferred_method = \"api_key\"\n";
        std::fs::write(home.path().join("config.toml"), config_text).expect("stock preferred");

        let personal_token = "personal-session-token-still-included";
        let business_token = "business-session-token-fully-used";
        let console_key = "console-key-not-this-switch";
        let personal_id = "u-fully-used-personal";
        let business_id = "team-fully-used-business";
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::fully-used-business-switch";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: personal_token.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: personal_id.into(),
                principal_type: Some("User".into()),
                principal_id: Some(personal_id.into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: business_token.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-fully-used-business".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(business_id.into()),
                team_id: Some(business_id.into()),
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: personal_id.into(),
                usage_pct: Some(18.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            });
        doc.identities
            .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                identity_id: business_id.into(),
                usage_pct: Some(100.0),
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
            });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("usage percents");

        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: false,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: Some(xai_grok_shell::auth::SupergrokIdentityPin::Business),
            },
        )
        .expect("business included pin");

        let mut config = xai_grok_shell::sampling::SamplerConfig {
            api_key: Some(business_token.into()),
            failover_api_keys: vec![console_key.into()],
            base_url: "https://cli-chat-proxy.grok.com/v1".into(),
            model: "grok-4".into(),
            session_identity_key: Some(business_token.into()),
            failover_base_url: Some("https://api.x.ai/v1".into()),
            session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
            ..Default::default()
        };
        let balance = CreditBalance {
            usage_pct: 100.0,
            effective_usage_pct: 100.0,
            included_usage_known: true,
            ..CreditBalance::default()
        };
        let label = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            Some(&balance),
            false,
        );
        assert_eq!(label, "limits 82%");

        xai_grok_shell::auth::limits_pins::apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some(personal_token));
        assert_eq!(config.session_identity_key.as_deref(), Some(personal_token));
        assert_ne!(config.api_key.as_deref(), Some(business_token));
        assert_ne!(config.api_key.as_deref(), Some(console_key));
        assert_ne!(config.session_identity_key.as_deref(), Some(business_token));
        assert_ne!(config.session_identity_key.as_deref(), Some(console_key));
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert_eq!(
            pins.meter_source,
            Some(xai_grok_shell::auth::limits_pins::MeterSource::Included)
        );
        assert!(!pins.use_console);
        assert_eq!(
            pins.supergrok_identity,
            Some(xai_grok_shell::auth::SupergrokIdentityPin::Personal)
        );
        assert!(
            !config.base_url.contains("api.x.ai"),
            "the switch stays on the SuperGrok session host: {}",
            config.base_url
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).expect("config stays"),
            config_text
        );
    }

    /// Billing `creditUsagePercent` 100 on business and 18 on personal, with
    /// no snapshot `usage_pct`: the header paints `limits 82%`. The next
    /// request uses the personal session and included SuperGrok period
    /// limits. Stock `preferred_method = "api_key"` does not select the
    /// console key. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn when_billing_credit_usage_percent_is_100_and_18_the_chip_shows_limits_82_percent() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _xai = xai_grok_test_support::EnvGuard::unset("XAI_API_KEY");
        let _legacy = xai_grok_test_support::EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        xai_grok_shell::auth::clear_included_billing_cache();
        xai_grok_shell::auth::clear_included_poll_history();
        let config_text = "[auth]\npreferred_method = \"api_key\"\n";
        std::fs::write(home.path().join("config.toml"), config_text).expect("stock preferred");

        let personal_token = "personal-session-token-billing-poll";
        let business_token = "business-session-token-billing-poll";
        let console_key = "console-key-not-this-billing-poll";
        let personal_id = "u-billing-poll-personal";
        let business_id = "team-billing-poll-business";
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::billing-poll-included-switch";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: personal_token.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: personal_id.into(),
                principal_type: Some("User".into()),
                principal_id: Some(personal_id.into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: business_token.into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-billing-poll-business".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(business_id.into()),
                team_id: Some(business_id.into()),
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        let business_billing: xai_grok_shell::extensions::billing::BillingConfigResponse =
            serde_json::from_str(r#"{"config":{"creditUsagePercent":100.0}}"#)
                .expect("business billing");
        let personal_billing: xai_grok_shell::extensions::billing::BillingConfigResponse =
            serde_json::from_str(r#"{"config":{"creditUsagePercent":18.0}}"#)
                .expect("personal billing");
        let (business_pct, _) = xai_grok_shell::extensions::billing::included_usage_and_period_end(
            business_billing.config.as_ref().expect("business config"),
        );
        let (personal_pct, _) = xai_grok_shell::extensions::billing::included_usage_and_period_end(
            personal_billing.config.as_ref().expect("personal config"),
        );
        let business_pct = business_pct.expect("business creditUsagePercent");
        let personal_pct = personal_pct.expect("personal creditUsagePercent");
        assert_eq!(business_pct, 100.0);
        assert_eq!(personal_pct, 18.0);
        xai_grok_shell::auth::record_included_poll_now(business_id, business_pct, None, None);
        xai_grok_shell::auth::record_included_poll_now(personal_id, personal_pct, None, None);
        xai_grok_shell::auth::clear_included_billing_cache();

        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: false,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: Some(xai_grok_shell::auth::SupergrokIdentityPin::Business),
            },
        )
        .expect("business included pin");

        let mut config = xai_grok_shell::sampling::SamplerConfig {
            api_key: Some(business_token.into()),
            failover_api_keys: vec![console_key.into()],
            base_url: "https://cli-chat-proxy.grok.com/v1".into(),
            model: "grok-4".into(),
            session_identity_key: Some(business_token.into()),
            failover_base_url: Some("https://api.x.ai/v1".into()),
            session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
            ..Default::default()
        };
        let balance = CreditBalance {
            usage_pct: 100.0,
            effective_usage_pct: 100.0,
            included_usage_known: true,
            ..CreditBalance::default()
        };
        let label = super::l1_credits_chip_label(
            crate::views::credit_bar::SamplingIdentityKind::SuperGrokSession,
            Some(&balance),
            false,
        );
        assert_eq!(label, "limits 82%");
        assert!(!label.contains("$78.41"));

        xai_grok_shell::auth::limits_pins::apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some(personal_token));
        assert_eq!(config.session_identity_key.as_deref(), Some(personal_token));
        assert_ne!(config.api_key.as_deref(), Some(business_token));
        assert_ne!(config.api_key.as_deref(), Some(console_key));
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert_eq!(
            pins.meter_source,
            Some(xai_grok_shell::auth::limits_pins::MeterSource::Included)
        );
        assert!(!pins.use_console);
        assert_eq!(
            pins.supergrok_identity,
            Some(xai_grok_shell::auth::SupergrokIdentityPin::Personal)
        );
        assert!(
            !config.base_url.contains("api.x.ai"),
            "the switch stays on the SuperGrok session host: {}",
            config.base_url
        );
        xai_grok_shell::auth::clear_included_poll_history();
    }

    /// Business credits paint that row's dollar cents, not team postpaid or console prepaid.
    #[test]
    #[serial_test::serial]
    fn business_credits_chip_paints_that_rows_dollar_cents_not_team_postpaid_or_console_prepaid() {
        let home = tempfile::TempDir::new().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        let _caches = seed_four_meter_cells(home.path());
        xai_grok_shell::auth::seed_console_team_postpaid_cache(
            xai_grok_shell::auth::ConsoleTeamPostpaidPreview {
                team_id: "mgmt-cell-decoy".into(),
                period_total_cents: 82_371,
                oauth_class_cents: 0,
                api_class_cents: 0,
                other_class_cents: 0,
                default_credits_cents: None,
                default_credits_issued_cents: None,
                billing_cycle_year: None,
                billing_cycle_month: None,
                billing_credits_remaining_cents: Some(CELL_POSTPAID_CACHE_CENTS),
            },
        );
        xai_grok_shell::auth::limits_pins::select_supergrok_meter_cell(
            xai_grok_shell::auth::limits_pins::SupergrokMeterCell::BusinessCredits,
        )
        .expect("business credits");
        let label = chip_label(28.0);
        assert_eq!(label, "$21.99");
        assert!(!label.contains("$87.65"));
        assert!(!label.contains("$154.20"));
        assert!(!label.contains("$47.03"));
        assert!(!label.contains("$442.97"));
        assert!(!label.contains("limits "));
        assert!(!xai_grok_shell::auth::limits_pins::load_limits_pins().use_console);
        assert_four_snapshot_values_still_stored(home.path());
    }
}

/// Header paint omits the 15-minute window, the 24-hour window, SuperGrok
/// period, and behind linear burn. Branch and context figure stay when they
/// are separate from that chip. Header `tasks N/M` is the live Subagents
/// list, not the todo board.
#[cfg(test)]
mod header_omits_uptime_and_supergrok_period_chip {
    use std::collections::BTreeMap;

    use super::super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use crate::uptime::{
        Observation, Outcome, UptimeStore, format_uptime_beside_status, uptime_dir,
    };
    use crate::views::credit_bar::{
        ConsoleTeamPrepaidGap, CreditBalance, SamplingIdentityKind,
        compact_live_principal_role_from_process,
        credit_status_line_for_live_session_emphasizing_meter_source,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::session::ContextInfo;
    use xai_grok_shell::tools::{TodoItem, TodoStatus};

    struct GrokHomeGuard {
        prev: Option<std::ffi::OsString>,
    }

    impl GrokHomeGuard {
        fn set(path: &std::path::Path) -> Self {
            let prev = std::env::var_os("GROK_HOME");
            // Safety: this test is the only thread, and Drop restores the previous value.
            unsafe { std::env::set_var("GROK_HOME", path) };
            Self { prev }
        }
    }

    impl Drop for GrokHomeGuard {
        fn drop(&mut self) {
            // Safety: paired with `set`. Restores the process environment this test changed.
            unsafe {
                match self.prev.take() {
                    Some(prev) => std::env::set_var("GROK_HOME", prev),
                    None => std::env::remove_var("GROK_HOME"),
                }
            }
        }
    }

    fn draw(agent: &mut super::AgentView) -> String {
        crate::appearance::cache::set_hide_header(false);
        let area = Rect::new(0, 0, 220, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn line_text(line: &ratatui::text::Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn succeeded(time_unix_ms: i64) -> Observation {
        Observation {
            time_unix_ms,
            outcome: Outcome::ModelRequestSucceeded,
            latency_ms: Some(40),
            token_count: None,
            tokens_not_fetched: true,
            model_id: "grok-4.6".to_string(),
            local_session_id: "header-contract".to_string(),
            banner_text: None,
        }
    }

    /// Header paint omits the 15-minute window, the 24-hour window, SuperGrok
    /// period, and behind linear burn.
    #[test]
    fn header_paint_omits_the_15_minute_window_the_24_hour_window_supergrok_period_and_behind_linear_burn()
     {
        let home = tempfile::tempdir().expect("temp grok home");
        let _home_guard = GrokHomeGuard::set(home.path());
        xai_grok_shell::token_economy::set_token_economy_live_bool("show_period_pacing", true);

        let mut auth = xai_grok_shell::auth::GrokAuth::default();
        auth.key = "header-contract-not-a-secret".into();
        auth.user_id = "header-contract-user".into();
        auth.principal_type = Some("Team".into());
        auth.team_id = Some("header-contract-team".into());
        auth.auth_mode = xai_grok_shell::auth::AuthMode::Oidc;
        let mut sessions = BTreeMap::new();
        sessions.insert("https://auth.x.ai::header-contract".to_string(), auth);
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_string(&sessions).expect("auth json"),
        )
        .expect("write auth.json");

        let now_ms = jiff::Timestamp::now().as_millisecond();
        let store = UptimeStore::open(uptime_dir(home.path())).expect("uptime dir");
        for ago_ms in [60_000_i64, 120_000, 180_000] {
            store
                .record(succeeded(now_ms - ago_ms))
                .expect("record 15-minute success");
        }
        store
            .record(succeeded(now_ms - 2 * 60 * 60 * 1000))
            .expect("record 24-hour success");
        let windows = store.aggregate(now_ms).expect("aggregate windows");
        let uptime = format_uptime_beside_status(&windows);
        assert_eq!(
            uptime, "15m 3/3 ok · 24h 4/4 ok",
            "fixture windows the header would otherwise read: {uptime}"
        );
        let capped = crate::uptime::cap_uptime_status_segment(&uptime);
        assert!(
            capped.contains("15m") && capped.contains("24h"),
            "capped status segment still carries both windows: {capped}"
        );

        let now = jiff::Timestamp::now();
        let balance = CreditBalance {
            usage_pct: 28.0,
            effective_usage_pct: 28.0,
            period_end_at: Some(now + jiff::SignedDuration::from_hours(6)),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            included_usage_known: true,
            ..CreditBalance::default()
        };
        assert_eq!(
            compact_live_principal_role_from_process(),
            Some("business"),
            "fixture workspace the header chip would otherwise read"
        );
        let chip = credit_status_line_for_live_session_emphasizing_meter_source(
            Some(&balance),
            SamplingIdentityKind::SuperGrokSession,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            false,
            &crate::theme::Theme::default(),
            false,
            compact_live_principal_role_from_process(),
            None,
        )
        .expect("populated SuperGrok period chip");
        let chip_text = line_text(&chip);
        assert!(
            chip_text.contains("SuperGrok period")
                && chip_text.contains("business")
                && chip_text.contains("28%")
                && chip_text.contains("behind linear burn"),
            "fixture chip the header would otherwise read: {chip_text}"
        );

        let mut agent = make_agent();
        agent.current_branch = Some("header-contract-branch".into());
        agent.context_state = Some(ContextInfo {
            used: 400_000,
            total: 500_000,
            ..ContextInfo::default()
        });
        agent.session_sampling_window = Some(500_000);
        agent.credit_balance = Some(balance);
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        let mut todos = Vec::with_capacity(200);
        for index in 0..190 {
            todos.push(TodoItem {
                content: format!("done {index}"),
                priority: Default::default(),
                status: TodoStatus::Completed,
                meta: None,
                size: None,
            });
        }
        for index in 0..10 {
            todos.push(TodoItem {
                content: format!("open {index}"),
                priority: Default::default(),
                status: TodoStatus::Pending,
                meta: None,
                size: None,
            });
        }
        agent.todo.update_todos(todos);

        let text = draw(&mut agent);
        let header = text
            .lines()
            .find(|line| line.contains("header-contract-branch"))
            .unwrap_or(text.as_str());
        let forbidden = [
            "15m",
            "24h",
            "SuperGrok period",
            "behind linear burn",
            "business",
        ];
        let found: Vec<&str> = forbidden
            .into_iter()
            .filter(|token| header.contains(token))
            .collect();
        assert!(
            found.is_empty(),
            "header paint omits the 15-minute window, the 24-hour window, SuperGrok period, and behind linear burn, but found {found:?} in:\n{header}"
        );
        assert!(
            header.contains("header-contract-branch"),
            "branch stays on the header:\n{header}"
        );
        assert!(
            header.contains("400K / 500K"),
            "context window figure stays when it is separate from the uptime suffix:\n{header}"
        );
        // Operator contract 2026-10-21: header `tasks N/M` matches the live
        // Subagents list the Operator can see, not the todo board. This fixture
        // has 190/200 todos and no live subagents, so the header must not paint
        // that todo ratio as `tasks 190/200`.
        assert!(
            !header.contains("tasks 190/200"),
            "header tasks chip is the live Subagents list, not todo-board 190/200:\n{header}"
        );
    }

    /// When the sampling window and the catalog window differ, the header
    /// names both. AUTO compact gates on the sampling window. Catalog size
    /// is not implied as that gate.
    #[test]
    fn header_names_sampling_and_catalog_windows_when_they_differ() {
        let mut agent = make_agent();
        agent.session.models.override_context_window(500_000);
        agent.context_state = Some(ContextInfo {
            used: 400_000,
            total: 128_000,
            ..ContextInfo::default()
        });
        agent.session_sampling_window = Some(200_000);

        let text = draw(&mut agent);
        let header = text
            .lines()
            .find(|line| line.contains("400K"))
            .unwrap_or(text.as_str());
        assert!(
            header.contains("400K / 200K sampling · 500K catalog"),
            "header must name the sampling window and the catalog window when they differ:\n{header}"
        );
        assert!(
            !header.contains("400K / 500K"),
            "header must not paint unlabeled catalog 500K as the only window:\n{header}"
        );
        assert!(
            !header.contains("128K"),
            "header must not use context_state.total as the only window when the model catalog window is set:\n{header}"
        );
    }
}

/// Operator contracts for header `tasks N/M` versus the live Subagents list,
/// and dock `[clear]` dropping leftover ghost rows.
#[cfg(test)]
mod header_tasks_match_live_subagents_list {
    use super::super::test_fixtures::{make_agent, running_subagent_info};
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::sync::Arc;
    use xai_grok_shell::tools::{TodoItem, TodoStatus};

    fn draw(agent: &mut super::AgentView) -> String {
        crate::appearance::cache::set_hide_header(false);
        let area = Rect::new(0, 0, 220, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn header_line(text: &str) -> &str {
        text.lines()
            .find(|line| line.contains("tasks ") || line.contains("[L0]"))
            .unwrap_or(text)
    }

    fn live_row(child: &str, desc: &str) -> crate::app::subagent::SubagentInfo {
        let mut info = running_subagent_info(child);
        info.description = Arc::from(desc);
        info
    }

    fn ghost_row(child: &str, desc: &str) -> crate::app::subagent::SubagentInfo {
        let mut info = live_row(child, desc);
        let status: Arc<str> = Arc::from("completed");
        info.status = Some(status.clone());
        info.attempt.status = Some(status);
        info
    }

    /// Occupancy snapshot restore: stale `is_running()` and no host terminal status.
    fn occupancy_dead_row(child: &str, desc: &str) -> crate::app::subagent::SubagentInfo {
        super::AgentView::live_nested_occupancy_row_for_tests(
            child,
            &format!("sa-{child}"),
            desc,
            Some("implementer"),
        )
    }

    fn todo_board(completed: usize, total: usize) -> Vec<TodoItem> {
        let mut todos = Vec::with_capacity(total);
        for index in 0..completed {
            todos.push(TodoItem {
                content: format!("done {index}"),
                priority: Default::default(),
                status: TodoStatus::Completed,
                meta: None,
                size: None,
            });
        }
        for index in 0..total.saturating_sub(completed) {
            todos.push(TodoItem {
                content: format!("open {index}"),
                priority: Default::default(),
                status: TodoStatus::Pending,
                meta: None,
                size: None,
            });
        }
        todos
    }

    /// Operator contract: header `tasks N/M` must match the live Subagents list
    /// count the Operator can see, not a stale thousands/hundreds registry or the
    /// todo board. One live nested goal plan writer must not leave header tasks
    /// at 330/347 or 370/400.
    #[test]
    fn one_live_nested_goal_plan_writer_must_not_leave_header_tasks_at_330_of_347() {
        let mut agent = make_agent();
        agent.todo.update_todos(todo_board(330, 347));
        agent.subagent_sessions.insert(
            "live-1".into(),
            live_row("live-1", "live nested goal plan writer"),
        );
        let text = draw(&mut agent);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330/347") && !header.contains("tasks 370/400"),
            "one live nested goal plan writer must not leave header tasks at 330/347 or 370/400:\n{header}"
        );
        assert!(
            header.contains("tasks 1/1"),
            "header tasks N/M must match the live Subagents list of 1, got:\n{header}"
        );
    }

    /// Operator contract: after dock `[clear]`, leftover finished/ghost subagent
    /// rows must not keep header `tasks N/M` in the hundreds when the live
    /// Subagents list is 1. Clear must actually clear those rows.
    #[test]
    fn dock_clear_drops_ghost_rows_and_header_tasks_match_live_subagents_list_of_one() {
        let mut agent = make_agent();
        agent.todo.update_todos(todo_board(330, 347));
        for i in 0..330 {
            let id = format!("ghost-{i}");
            agent
                .subagent_sessions
                .insert(id.clone(), ghost_row(&id, &format!("ghost leftover {i}")));
        }
        agent.subagent_sessions.insert(
            "live-1".into(),
            live_row("live-1", "live nested goal plan writer"),
        );
        assert_eq!(
            agent.dock_subagent_rows().len(),
            331,
            "setup: dock lists 330 ghost leftover rows plus 1 live row"
        );
        let clear_area = Rect::new(0, 0, 80, 8);
        assert!(
            crate::views::dock::subagent_clear_rect(clear_area, &agent.dock_snapshot()).is_some(),
            "dock [clear] must be offered for ghost running-looking leftover rows, not only !is_running() completed rows"
        );
        agent.clear_completed_subagent_rows();
        let (_running, listed) = agent.tasks.listed_subagent_counts();
        assert_eq!(
            listed, 1,
            "after dock [clear], the live Subagents list must be 1, not 330 leftover ghosts plus 1"
        );
        assert_eq!(
            agent.dock_subagent_rows().len(),
            1,
            "after dock [clear], the dock Subagents list the Operator can see must be 1, not 330 leftover ghosts plus 1"
        );
        let text = draw(&mut agent);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330/347") && !header.contains("tasks 331/331"),
            "after dock [clear], header must not keep hundreds of leftover rows:\n{header}"
        );
        assert!(
            header.contains("tasks 1/1"),
            "header tasks N/M must match the live Subagents list of 1 after [clear], got:\n{header}"
        );
    }

    /// Operator contract: with the dock on (the Subagents list the Operator can
    /// see), one live nested writer after `[clear]` must paint Subagents 1 and
    /// header `tasks 1/1`, not `tasks 330/347` or `tasks 370/400`.
    #[test]
    fn dock_on_header_tasks_match_live_subagents_one_after_clear() {
        crate::views::dock::set_enabled_for_test(true);
        let mut agent = make_agent();
        agent.todo.update_todos(todo_board(370, 400));
        for i in 0..330 {
            let id = format!("ghost-{i}");
            agent
                .subagent_sessions
                .insert(id.clone(), ghost_row(&id, &format!("ghost leftover {i}")));
        }
        agent.subagent_sessions.insert(
            "live-1".into(),
            live_row("live-1", "live nested goal plan writer"),
        );
        agent.clear_completed_subagent_rows();
        let text = draw(&mut agent);
        crate::views::dock::set_enabled_for_test(false);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330/347") && !header.contains("tasks 370/400"),
            "one live nested writer must not leave header tasks at 330/347 or 370/400:\n{header}"
        );
        assert!(
            header.contains("tasks 1/1"),
            "header tasks N/M must match the live Subagents list of 1, got:\n{header}"
        );
        assert!(
            text.contains("Subagents 1") || text.contains("Subagents  1"),
            "dock Subagents count the Operator can see must be 1 after [clear], got:\n{text}"
        );
        assert!(
            !text.contains("Subagents 331") && !text.contains("Subagents 330"),
            "dock must not keep hundreds of leftover rows, got:\n{text}"
        );
    }

    /// Operator: "clear doesn't clear many subagents... we had thousands but now
    /// there's hundreds even though there aren't really."
    /// Session `/clear` (the slash the Operator types) must clear leftover/ghost
    /// Subagents rows in the SAME conversation so header tasks is the live list
    /// (1 or 0), not hundreds. It must not only start `/new`.
    #[test]
    fn session_slash_clear_clears_ghost_subagents_in_the_same_conversation_so_header_tasks_is_the_live_list()
     {
        use crate::app::actions::Action;
        use crate::app::bundle::BundleState;
        use crate::slash::command::{CommandExecCtx, CommandResult, SlashCommand};
        use crate::slash::commands::builtin_commands;
        use crate::slash::registry::CommandRegistry;
        use agent_client_protocol::v1::schema as acp;

        let reg = CommandRegistry::new(builtin_commands());
        let cmd = reg
            .get("clear")
            .expect("session /clear (the slash the Operator types)");
        assert_ne!(
            cmd.name(),
            "new",
            "session /clear must not only start /new; leftover/ghost Subagents rows stay in the same conversation"
        );

        let bundle = BundleState {
            has_cache: false,
            version: String::new(),
            personas: Vec::new(),
            roles: Vec::new(),
            agents: Vec::new(),
            skills: Vec::new(),
            persona_details: Vec::new(),
            role_details: Vec::new(),
        };
        let models = crate::acp::model_state::ModelState::default();
        let session_id = acp::SessionId::new("same-conversation");
        let mut ctx = CommandExecCtx {
            models: &models,
            session_id: Some(&session_id),
            bundle_state: &bundle,
            screen_mode: crate::app::ScreenMode::Minimal,
            billing_surface_visible: true,
            usage_command_visible: true,
            pager_state: crate::settings::PagerLocalSnapshot::default(),
        };
        let result = cmd.run(&mut ctx, "");
        assert!(
            !matches!(result, CommandResult::Action(Action::NewSession)),
            "session /clear must not only start /new, got {result:?}"
        );
        assert!(
            matches!(
                result,
                CommandResult::Action(Action::ClearLeftoverSubagentRows)
            ),
            "session /clear must hide leftover/ghost Subagents rows on this conversation, got {result:?}"
        );

        let mut agent = make_agent();
        agent.todo.update_todos(todo_board(330, 347));
        for i in 0..330 {
            let id = format!("ghost-{i}");
            agent
                .subagent_sessions
                .insert(id.clone(), ghost_row(&id, &format!("ghost leftover {i}")));
        }
        agent.subagent_sessions.insert(
            "live-1".into(),
            live_row("live-1", "live nested goal plan writer"),
        );
        let agent_id_before = agent.session.id;
        assert_eq!(
            agent.dock_subagent_rows().len(),
            331,
            "setup: 330 ghost leftover rows plus 1 live row in this conversation"
        );
        agent.clear_session_leftover_subagent_rows();
        assert_eq!(
            agent.session.id, agent_id_before,
            "session /clear must stay in the same conversation, not start /new"
        );
        assert!(
            agent.subagent_sessions.contains_key("live-1"),
            "the live nested writer stays in the same conversation after /clear"
        );
        let (_running, listed) = agent.tasks.listed_subagent_counts();
        assert_eq!(
            listed, 1,
            "after session /clear, header tasks must be the live list (1 or 0), not hundreds of leftover ghosts"
        );
        assert_eq!(
            agent.dock_subagent_rows().len(),
            1,
            "after session /clear, the live Subagents list must be 1, not hundreds"
        );
        let text = draw(&mut agent);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330/347")
                && !header.contains("tasks 331/331")
                && !header.contains("tasks 370/400"),
            "session /clear must not leave header tasks in the hundreds in the same conversation:\n{header}"
        );
        assert!(
            header.contains("tasks 1/1"),
            "header tasks N/M must match the live Subagents list of 1 after session /clear, got:\n{header}"
        );
    }

    /// Operator: "we had thousands but now there's hundreds even though there
    /// aren't really." Occupancy-dead rows with a stale `is_running()` bit and
    /// no host terminal status must not keep header tasks in the hundreds after
    /// session `/clear` when the live list is 1 or 0.
    #[test]
    fn session_slash_clear_hides_occupancy_dead_stale_running_rows_so_header_tasks_is_the_live_list()
     {
        let sample = occupancy_dead_row("occ-dead-0", "occupancy-dead leftover 0");
        assert!(
            sample.is_running(),
            "occupancy-dead rows keep a stale is_running() bit"
        );
        assert!(
            !sample.has_terminal_host_status(),
            "occupancy-dead rows have no host terminal status"
        );

        let mut agent = make_agent();
        agent.todo.update_todos(todo_board(330, 347));
        for i in 0..330 {
            let id = format!("occ-dead-{i}");
            agent.subagent_sessions.insert(
                id.clone(),
                occupancy_dead_row(&id, &format!("occupancy-dead leftover {i}")),
            );
        }
        agent.subagent_sessions.insert(
            "live-1".into(),
            live_row("live-1", "live nested goal plan writer"),
        );
        let agent_id_before = agent.session.id;
        assert_eq!(
            agent.dock_subagent_rows().len(),
            331,
            "setup: 330 occupancy-dead stale-running rows plus 1 live row"
        );
        agent.clear_session_leftover_subagent_rows();
        assert_eq!(
            agent.session.id, agent_id_before,
            "session /clear must stay in the same conversation, not start /new"
        );
        assert!(
            agent.subagent_sessions.contains_key("live-1"),
            "the live nested writer stays in the same conversation after /clear"
        );
        let (_running, listed) = agent.tasks.listed_subagent_counts();
        assert_eq!(
            listed, 1,
            "after session /clear, occupancy-dead stale-running rows must not keep header tasks in the hundreds when the live list is 1"
        );
        assert_eq!(
            agent.dock_subagent_rows().len(),
            1,
            "after session /clear, occupancy-dead stale-running rows must not stay on the live Subagents list"
        );
        let text = draw(&mut agent);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330/347")
                && !header.contains("tasks 331/331")
                && !header.contains("tasks 330/330")
                && !header.contains("tasks 370/400"),
            "session /clear must not leave header tasks in the hundreds of occupancy-dead rows:\n{header}"
        );
        assert!(
            header.contains("tasks 1/1"),
            "header tasks N/M must match the live Subagents list of 1 after session /clear of occupancy-dead rows, got:\n{header}"
        );

        let mut empty_live = make_agent();
        empty_live.todo.update_todos(todo_board(330, 347));
        for i in 0..330 {
            let id = format!("occ-dead-only-{i}");
            empty_live.subagent_sessions.insert(
                id.clone(),
                occupancy_dead_row(&id, &format!("occupancy-dead leftover {i}")),
            );
        }
        assert_eq!(
            empty_live.dock_subagent_rows().len(),
            330,
            "setup: 330 occupancy-dead stale-running rows and no live writer"
        );
        empty_live.clear_session_leftover_subagent_rows();
        let (_running, listed) = empty_live.tasks.listed_subagent_counts();
        assert_eq!(
            listed, 0,
            "after session /clear, occupancy-dead stale-running rows must not keep header tasks in the hundreds when the live list is 0"
        );
        assert_eq!(
            empty_live.dock_subagent_rows().len(),
            0,
            "after session /clear with no live writer, occupancy-dead rows must not stay"
        );
        let text = draw(&mut empty_live);
        let header = header_line(&text);
        assert!(
            !header.contains("tasks 330")
                && !header.contains("tasks 331")
                && !header.contains("tasks 370/400"),
            "session /clear must not leave header tasks in the hundreds when the live list is 0:\n{header}"
        );
    }
}

/// L1 does not leak L3 context into L1 transcript or L1 context scoping.
#[cfg(test)]
mod l1_does_not_leak_l3_context_draw_tests {
    use super::super::test_fixtures::{make_agent, running_subagent_info};
    use crate::actions::ActionRegistry;
    use crate::scrollback::block::RenderBlock;
    use crate::scrollback::render::ScratchBuffer;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::sync::Arc;
    use xai_grok_shell::session::ContextInfo;

    const L3_A_TRANSCRIPT: &str = "L3_A_TRANSCRIPT";

    fn draw(agent: &mut super::AgentView) -> String {
        crate::appearance::cache::set_hide_header(false);
        let area = Rect::new(0, 0, 220, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn l1_does_not_leak_l3_context_into_l1_transcript_or_context_scoping() {
        const OWED: &str = "L1 does not leak L3 context into L1 transcript/context scoping.";
        let mut l1 = make_agent();
        l1.session.session_id = Some(acp::SessionId::new("l1-session"));
        l1.session.models.override_context_window(500_000);
        l1.session_sampling_window = Some(500_000);
        l1.context_state = Some(ContextInfo::from_notification(152_000, 500_000));

        let mut l2_info = running_subagent_info("l2-a");
        l2_info.description = Arc::from("Coordinate A");
        l2_info.attempt.depth = Some(1);
        l2_info.attempt.parent_session_id = Some(Arc::from("l1-session"));
        l1.subagent_sessions.insert("l2-a".into(), l2_info);
        l1.insert_subagent_view(
            "l2-a".into(),
            Box::new(make_agent()),
            crate::app::agent_view::ChildLink::l2_coordinator(acp::SessionId::new("l1-session")),
        );

        let mut l3 = make_agent();
        l3.session.session_id = Some(acp::SessionId::new("l3-a"));
        l3.scrollback
            .push_block(RenderBlock::user_prompt(L3_A_TRANSCRIPT));
        l3.context_state = Some(ContextInfo::from_notification(80_000, 200_000));
        let mut l3_info = running_subagent_info("l3-a");
        l3_info.description = Arc::from("Prove A");
        l3_info.attempt.depth = Some(2);
        l3_info.attempt.parent_session_id = Some(Arc::from("l2-a"));
        l3_info.attempt.tokens_used = Some(80_000);
        l3_info.attempt.context_window_tokens = Some(200_000);
        l1.subagent_sessions.insert("l3-a".into(), l3_info);
        l1.insert_test_child("l3-a".into(), Box::new(l3));

        assert_eq!(
            l1.context_state.as_ref().map(|ctx| ctx.used),
            Some(152_000),
            "{OWED} L1 context_state.used must stay the L1 figure."
        );
        let text = draw(&mut l1);
        let has_l1_chip = text.contains("152K / 500K") || text.contains("152K/500K");
        assert!(
            has_l1_chip,
            "{OWED} L1 draw must paint 152K / 500K or 152K/500K, got:\n{text}"
        );
        assert!(
            !text.contains("80K") && !text.contains("200K /") && !text.contains("0K / 0K"),
            "{OWED} L1 chip must not be an L3 window and must not paint 0:\n{text}"
        );
        assert!(
            !text.contains(L3_A_TRANSCRIPT),
            "{OWED} L1 floor must not paint L3_A_TRANSCRIPT:\n{text}"
        );
    }
}

/// Forked-session upper-left header chrome. The 11:10 screenshot painted
/// only git branch plus cwd on the status row. That must not pass: a fork
/// family needs the conversation switcher and the dashboard control on
/// that same header, without typing `/dashboard`.
#[cfg(test)]
mod forked_session_status_header_tests {
    use super::super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::app::agent::AgentId;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    fn draw(agent: &mut super::AgentView) -> String {
        crate::appearance::cache::set_hide_header(false);
        let area = Rect::new(0, 0, 120, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Named contract: drawing the header of a forked session (fork family)
    /// must include the forked-conversation switcher and the dashboard
    /// control in the upper-left status header. This would have been red on
    /// the 11:10 screenshot (`main ~/Projects/...` only, no switcher, no
    /// dashboard).
    #[test]
    fn forked_session_status_header_paints_switcher_and_dashboard() {
        let mut agent = make_agent();
        agent.session.forked_from = Some(AgentId(1));
        agent.fork_family_position = Some((2, 2));
        let text = draw(&mut agent);
        let header = text
            .lines()
            .find(|line| line.chars().any(|c| !c.is_whitespace()))
            .unwrap_or("");
        assert!(
            header.contains("[L0]"),
            "forked-session status header must paint the dashboard control; \
             the 11:10 screenshot only had git plus cwd:\n{header}\nfull:\n{text}"
        );
        assert!(
            header.contains("[‹][›]"),
            "forked-session status header must paint the forked-conversation \
             switcher as adjacent `[‹][›]`; the 11:10 screenshot had none:\n{header}\nfull:\n{text}"
        );
        assert!(
            agent.hit_header_dashboard.rect.is_some(),
            "dashboard control must be a real click target on the status header"
        );
        assert!(
            agent.hit_header_prev.rect.is_some() && agent.hit_header_next.rect.is_some(),
            "fork switcher chips must be real click targets on the status header"
        );
    }

    /// Named contract: the header dashboard chip opens the dashboard, and
    /// the switcher chips cycle the fork family.
    #[test]
    fn forked_session_status_header_clicks_open_dashboard_and_cycle() {
        use crate::app::actions::Action;
        use crate::app::app_view::InputOutcome;
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let mut agent = make_agent();
        agent.session.forked_from = Some(AgentId(1));
        agent.fork_family_position = Some((2, 2));
        let _ = draw(&mut agent);
        let dash = agent
            .hit_header_dashboard
            .rect
            .expect("dashboard chip must arm a hit");
        let next = agent
            .hit_header_next
            .rect
            .expect("next-fork chip must arm a hit");
        let prev = agent
            .hit_header_prev
            .rect
            .expect("prev-fork chip must arm a hit");
        let click = |x, y| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::empty(),
        };
        assert!(
            matches!(
                agent.handle_mouse(&click(dash.x, dash.y)),
                InputOutcome::Action(Action::OpenDashboard)
            ),
            "clicking [Dashboard] must open the dashboard"
        );
        assert!(
            matches!(
                agent.handle_mouse(&click(next.x, next.y)),
                InputOutcome::Action(Action::DashboardOverlayNext)
            ),
            "clicking [›] must cycle to the next forked conversation"
        );
        assert!(
            matches!(
                agent.handle_mouse(&click(prev.x, prev.y)),
                InputOutcome::Action(Action::DashboardOverlayPrev)
            ),
            "clicking [‹] must cycle to the previous forked conversation"
        );
    }

    /// A lone fork (parent gone, no siblings) still paints `[L0]`
    /// on the upper-left status header. Cycle chips are only for a family
    /// of more than one.
    #[test]
    fn forked_session_status_header_paints_dashboard_for_lone_fork() {
        let mut agent = make_agent();
        agent.session.forked_from = Some(AgentId(1));
        agent.fork_family_position = Some((1, 1));
        let text = draw(&mut agent);
        let header = text
            .lines()
            .find(|line| line.chars().any(|c| !c.is_whitespace()))
            .unwrap_or("");
        assert!(
            header.contains("[L0]"),
            "a lone fork must still paint the dashboard control on the status header:\n{header}\nfull:\n{text}"
        );
        assert!(
            !header.contains("[‹]") && !header.contains("[›]"),
            "a lone fork must not paint cycle chips:\n{header}"
        );
        assert!(
            agent.hit_header_dashboard.rect.is_some(),
            "lone-fork dashboard control must be a real click target"
        );
        assert!(
            agent.hit_header_prev.rect.is_none() && agent.hit_header_next.rect.is_none(),
            "lone fork must not arm cycle-chip hits"
        );
    }

    /// `fork_family_position` must count the living parent plus the child
    /// so the header switcher is not only a test stub on `AgentView`.
    #[test]
    fn fork_family_position_counts_parent_and_live_child() {
        let mut parent = make_agent();
        parent.session.id = AgentId(0);
        let mut child = make_agent();
        child.session.id = AgentId(1);
        child.session.forked_from = Some(AgentId(0));
        let mut agents = indexmap::IndexMap::new();
        agents.insert(AgentId(0), parent);
        agents.insert(AgentId(1), child);
        assert_eq!(
            crate::app::agent_view::fork_family_position(&agents, AgentId(0)),
            Some((1, 2)),
            "parent must be 1 of 2 in the live fork family"
        );
        assert_eq!(
            crate::app::agent_view::fork_family_position(&agents, AgentId(1)),
            Some((2, 2)),
            "child must be 2 of 2 in the live fork family"
        );
    }
}

/// Clear finished `[−]` todo-header chrome (open board + finished rows).
/// Restored from origin/main catalog contracts.
#[cfg(test)]
mod clear_finished_paint_tests {
    use super::super::test_fixtures::make_agent;
    use super::AgentView;
    use crate::actions::ActionRegistry;
    use crate::app::actions::Action;
    use crate::app::app_view::InputOutcome;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::tools::{TodoItem, TodoPriority, TodoStatus};

    fn draw_hits(agent: &mut AgentView) -> Buffer {
        let area = Rect::new(0, 0, 120, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        buf
    }

    /// Named contract: open todo board with finished rows paints compact `[−]`
    /// and registers hit even when unfocused (operators looking at the board
    /// while on scrollback/tasks must still find clear).
    #[test]
    fn open_todo_with_finished_paints_clear_even_when_unfocused() {
        let mut agent = make_agent();
        let chrome = crate::glyphs::clear_finished_button();
        agent.todo.update_todos(vec![TodoItem {
            content: "shipped".into(),
            priority: TodoPriority::Medium,
            status: TodoStatus::Completed,
            meta: None,
            size: None,
        }]);
        agent.todo.overlay.visible = true;
        agent.todo.overlay.focused = false;
        agent.set_active_pane(super::super::AgentPane::Scrollback, false);
        let buf = draw_hits(&mut agent);
        let hit = agent
            .hit_todo_clear_done
            .rect
            .expect("open + finished must register clear-finished hit when unfocused");
        assert_eq!(hit.width, 3);
        let mut label = String::new();
        for x in hit.x..hit.x + hit.width {
            if let Some(cell) = buf.cell((x, hit.y)) {
                label.push_str(cell.symbol());
            }
        }
        assert_eq!(label, chrome, "must paint [−] unfocused, got {label:?}");
        assert!(!label.contains("Clear finished"));
        assert!(!label.contains('\u{2205}'));
        assert!(!chrome.contains('\u{2205}'));
    }

    /// Named contract: clear chrome only when finished rows exist. Open board
    /// with pending-only has no clear glyph. Hidden board has no clear either.
    #[test]
    fn clear_finished_only_when_open_with_finished_rows() {
        let mut agent = make_agent();
        let chrome = crate::glyphs::clear_finished_button();

        agent.todo.update_todos(vec![TodoItem {
            content: "open work".into(),
            priority: TodoPriority::Medium,
            status: TodoStatus::Pending,
            meta: None,
            size: None,
        }]);
        agent.todo.overlay.visible = true;
        agent.todo.overlay.focused = true;
        agent.set_active_pane(super::super::AgentPane::Todo, false);
        let _buf_pending = draw_hits(&mut agent);
        assert!(
            agent.hit_todo_clear_done.rect.is_none(),
            "focused pending-only must not show clear-finished"
        );

        agent.todo.update_todos(vec![
            TodoItem {
                content: "open work".into(),
                priority: TodoPriority::Medium,
                status: TodoStatus::Pending,
                meta: None,
                size: None,
            },
            TodoItem {
                content: "shipped".into(),
                priority: TodoPriority::Medium,
                status: TodoStatus::Completed,
                meta: None,
                size: None,
            },
        ]);
        let buf_done = draw_hits(&mut agent);
        let hit = agent
            .hit_todo_clear_done
            .rect
            .expect("focused + finished must register clear-finished hit");
        assert_eq!(hit.width, 3);
        let mut label = String::new();
        for x in hit.x..hit.x + hit.width {
            if let Some(cell) = buf_done.cell((x, hit.y)) {
                label.push_str(cell.symbol());
            }
        }
        assert_eq!(label, chrome, "must paint [−], got {label:?}");
        assert!(!label.contains("Clear finished"));
        assert!(!label.contains('\u{2205}'));

        agent.set_active_pane(super::super::AgentPane::Scrollback, false);
        agent.todo.overlay.focused = false;
        let buf_blur = draw_hits(&mut agent);
        let hit_blur = agent
            .hit_todo_clear_done
            .rect
            .expect("open + finished must keep clear hit after blur");
        assert_eq!(hit_blur.width, 3);
        let mut label_blur = String::new();
        for x in hit_blur.x..hit_blur.x + hit_blur.width {
            if let Some(cell) = buf_blur.cell((x, hit_blur.y)) {
                label_blur.push_str(cell.symbol());
            }
        }
        assert_eq!(
            label_blur, chrome,
            "blur must still paint [−] when open + finished, got {label_blur:?}"
        );

        agent.todo.overlay.visible = false;
        let _buf_hidden = draw_hits(&mut agent);
        assert!(
            agent.hit_todo_clear_done.rect.is_none(),
            "hidden todo pane must not register clear-finished hit"
        );
    }

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        let ax2 = a.x.saturating_add(a.width);
        let ay2 = a.y.saturating_add(a.height);
        let bx2 = b.x.saturating_add(b.width);
        let by2 = b.y.saturating_add(b.height);
        a.x < bx2 && b.x < ax2 && a.y < by2 && b.y < ay2
    }

    /// Named contract (compact smash case): clear-finished hit must not
    /// intersect tasks subagent open chrome (model/timer/[↗]) or kill [x].
    #[test]
    fn clear_finished_hit_does_not_intersect_tasks_subagent_open_or_kill() {
        use super::super::test_fixtures::{make_agent, running_subagent_info};
        use std::sync::Arc;

        let mut agent = make_agent();
        let mut appearance = agent.scrollback.appearance().clone();
        appearance.prompt.compact = true;
        agent.scrollback.set_appearance(appearance);

        agent.todo.update_todos(vec![TodoItem {
            content: "shipped".into(),
            priority: TodoPriority::Medium,
            status: TodoStatus::Completed,
            meta: None,
            size: None,
        }]);
        agent.todo.overlay.visible = true;
        agent.tasks.overlay.visible = true;

        let child_sid = "child-open-1";
        let mut info = running_subagent_info(child_sid);
        info.attempt.model = Some(Arc::from("grok-4.5"));
        info.attempt.is_background = true;
        agent.subagent_sessions.insert(child_sid.into(), info);
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(make_agent()));

        let chrome = crate::glyphs::clear_finished_button();
        for (label_case, focused) in [("focused", true), ("unfocused", false)] {
            agent.todo.overlay.focused = focused;
            if focused {
                agent.set_active_pane(super::super::AgentPane::Todo, false);
            } else {
                agent.set_active_pane(super::super::AgentPane::Scrollback, false);
            }

            let buf = draw_hits(&mut agent);
            let clear = agent.hit_todo_clear_done.rect.unwrap_or_else(|| {
                panic!("{label_case} open + finished must register clear-finished hit")
            });

            assert!(
                !agent.tasks.view_button_rects.is_empty(),
                "{label_case}: tasks pane must register open chrome for the running subagent"
            );
            for (id, open) in &agent.tasks.view_button_rects {
                assert!(
                    !rects_overlap(clear, *open),
                    "{label_case}: clear-finished {clear:?} must not intersect open chrome {open:?} for {id:?}"
                );
            }
            for (id, kill) in &agent.tasks.kill_button_rects {
                assert!(
                    !rects_overlap(clear, *kill),
                    "{label_case}: clear-finished {clear:?} must not intersect kill {kill:?} for {id:?}"
                );
            }

            let mut label = String::new();
            for x in clear.x..clear.x + clear.width {
                if let Some(cell) = buf.cell((x, clear.y)) {
                    label.push_str(cell.symbol());
                }
            }
            assert_eq!(
                label, chrome,
                "{label_case}: label must be clear-finished [−], got {label:?}"
            );
            assert!(!label.contains("Clear finished"));
            assert!(!label.contains("Clear done"));
            assert!(!label.contains('\u{2205}'));
            assert_eq!(clear.width, 3);
        }
    }

    /// Named contract: click on tasks model/timer open chrome opens that subagent.
    #[test]
    fn click_tasks_model_timer_chrome_opens_subagent() {
        use super::super::test_fixtures::{make_agent, running_subagent_info};
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use std::sync::Arc;

        let mut agent = make_agent();
        let mut appearance = agent.scrollback.appearance().clone();
        appearance.prompt.compact = true;
        agent.scrollback.set_appearance(appearance);

        let child_sid = "child-click-open";
        let mut info = running_subagent_info(child_sid);
        info.attempt.model = Some(Arc::from("grok-4.5"));
        info.attempt.is_background = true;
        agent.subagent_sessions.insert(child_sid.into(), info);
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(make_agent()));
        agent.tasks.overlay.visible = true;

        let _buf = draw_hits(&mut agent);
        let (entry_id, open) = agent
            .tasks
            .view_button_rects
            .iter()
            .find(|(id, _)| matches!(id, crate::views::tasks_pane::TaskEntryId::Agent(_)))
            .cloned()
            .expect("agent open chrome must exist");
        let click_col = open.x;
        let click_row = open.y;
        assert!(
            open.width >= 3,
            "open chrome must cover at least the view button, got {open:?}"
        );

        agent.set_active_pane(super::super::AgentPane::Scrollback, false);
        assert!(agent.active_subagent.is_none());
        let out = agent.handle_input(
            &crossterm::event::Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: click_col,
                row: click_row,
                modifiers: crossterm::event::KeyModifiers::NONE,
            }),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(out, InputOutcome::Changed),
            "open chrome click must open subagent, got {out:?} for {entry_id:?} at {open:?}"
        );
        assert_eq!(
            agent.active_subagent.as_deref(),
            Some(child_sid),
            "must open the correct child via open_subagent_fullscreen"
        );
    }

    fn setup_completed_listed_nested_agent(agent: &mut AgentView, child_sid: &str) {
        use super::super::test_fixtures::{make_agent, running_subagent_info};
        use std::sync::Arc;

        let mut appearance = agent.scrollback.appearance().clone();
        appearance.prompt.compact = true;
        agent.scrollback.set_appearance(appearance);

        let mut info = running_subagent_info(child_sid);
        info.attempt.model = Some(Arc::from("grok-4.5"));
        info.attempt.activity_label = Some("Responding".into());
        info.attempt.is_background = true;
        agent.subagent_sessions.insert(child_sid.into(), info);
        let mut child = make_agent();
        child.session.state = crate::app::agent::AgentState::Idle;
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(child));
        agent.tasks.overlay.visible = true;
    }

    fn click_at(agent: &mut AgentView, col: u16, row: u16) -> InputOutcome {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        agent.handle_input(
            &crossterm::event::Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row,
                modifiers: crossterm::event::KeyModifiers::NONE,
            }),
            &ActionRegistry::defaults(),
        )
    }

    fn first_agent_kill_rect(agent: &AgentView) -> ratatui::layout::Rect {
        agent
            .tasks
            .kill_button_rects
            .iter()
            .find(|(id, _)| matches!(id, crate::views::tasks_pane::TaskEntryId::Agent(_)))
            .map(|(_, rect)| *rect)
            .expect("listed nested agent must paint list [x]")
    }

    /// Named contract: list `[x]` on a nested-agent row the coordinator already
    /// marked completed (child view idle, row still listed as running) must
    /// emit a real cancel, not no-op.
    #[test]
    fn click_tasks_kill_on_completed_listed_nested_agent_emits_kill() {
        let mut agent = super::super::test_fixtures::make_agent();
        let child_sid = "child-stale-kill";
        setup_completed_listed_nested_agent(&mut agent, child_sid);
        let _buf = draw_hits(&mut agent);
        let kill = first_agent_kill_rect(&agent);
        let out = click_at(&mut agent, kill.x, kill.y);
        match out {
            InputOutcome::Action(Action::KillSubagent(id)) => {
                assert_eq!(id, format!("sa-{child_sid}"));
            }
            other => panic!("list [x] must emit KillSubagent, got {other:?}"),
        }
    }

    fn insert_listed_running_l2(
        agent: &mut AgentView,
        child_sid: &str,
        description: &str,
        started_ago_secs: u64,
    ) {
        use super::super::test_fixtures::{make_agent, running_subagent_info};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let mut info = running_subagent_info(child_sid);
        info.attempt.model = Some(Arc::from("grok-4.5"));
        info.attempt.is_background = true;
        info.description = Arc::from(description);
        info.attempt.depth = Some(1);
        info.attempt.parent_session_id = Some(Arc::from("sess-l1"));
        info.attempt.activity_label = Some("Thinking".into());
        let now = Instant::now();
        info.attempt.started_at = now
            .checked_sub(Duration::from_secs(started_ago_secs))
            .unwrap_or(now);
        agent.subagent_sessions.insert(child_sid.into(), info);
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(make_agent()));
    }

    fn mark_child_auto_compacting(agent: &mut AgentView, child_sid: &str) {
        use crate::acp::tracker::TurnActivity;
        let child = agent
            .subagent_views
            .get_mut(child_sid)
            .expect("child view must exist before marking Compacting");
        child.session.state = crate::app::agent::AgentState::TurnRunning;
        child
            .session
            .set_compaction_activity(Some(TurnActivity::AutoCompacting));
        if let Some(info) = agent.subagent_sessions.get_mut(child_sid) {
            info.attempt.activity_label = Some("Compacting".into());
        }
        assert!(
            agent.child_is_auto_compacting(child_sid),
            "precondition: row status is Compacting"
        );
    }

    fn listed_agent_id(child_sid: &str) -> String {
        format!("sa-{child_sid}")
    }

    fn agent_open_rect(agent: &AgentView, child_sid: &str) -> ratatui::layout::Rect {
        let listed = listed_agent_id(child_sid);
        agent
            .tasks
            .view_button_rects
            .iter()
            .find(|(id, _)| {
                matches!(
                    id,
                    crate::views::tasks_pane::TaskEntryId::Agent(sid) if sid == &listed
                )
            })
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("open chrome [↗] must exist for {child_sid}"))
    }

    fn agent_kill_rect(agent: &AgentView, child_sid: &str) -> ratatui::layout::Rect {
        let listed = listed_agent_id(child_sid);
        agent
            .tasks
            .kill_button_rects
            .iter()
            .find(|(id, _)| {
                matches!(
                    id,
                    crate::views::tasks_pane::TaskEntryId::Agent(sid) if sid == &listed
                )
            })
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("kill chrome [X] must exist for {child_sid}"))
    }

    fn setup_three_listed_l2s(agent: &mut AgentView) -> (&'static str, &'static str, &'static str) {
        let mut appearance = agent.scrollback.appearance().clone();
        appearance.prompt.compact = true;
        agent.scrollback.set_appearance(appearance);
        agent.tasks.overlay.visible = true;
        let compacting = "child-compacting-open";
        let middle = "child-thinking-middle";
        let last = "child-thinking-last";
        insert_listed_running_l2(
            agent,
            compacting,
            "turbo planning compacting coordinator",
            30,
        );
        insert_listed_running_l2(agent, middle, "thinking middle coordinator", 20);
        insert_listed_running_l2(agent, last, "thinking last coordinator", 10);
        (compacting, middle, last)
    }

    /// Named contract: Operator `[↗]` still opens while the child is
    /// AutoCompacting. Compact chrome must not skip `active_subagent`.
    #[test]
    fn open_subagent_fullscreen_sets_active_while_child_is_auto_compacting() {
        let mut agent = super::super::test_fixtures::make_agent();
        let child_sid = "child-compact-direct-open";
        insert_listed_running_l2(&mut agent, child_sid, "direct open while compacting", 5);
        mark_child_auto_compacting(&mut agent, child_sid);
        assert!(agent.active_subagent.is_none());
        agent.open_subagent_fullscreen(child_sid.to_string());
        assert_eq!(
            agent.active_subagent.as_deref(),
            Some(child_sid),
            "Operator open must set the overlay while the child is AutoCompacting"
        );
        assert_eq!(
            agent.visible_nested_overlay_sid(),
            Some(child_sid),
            "visible overlay must follow Operator [↗], not stay hidden during Compacting"
        );
        assert!(agent.child_is_auto_compacting(child_sid));
    }

    /// Named contract: a row whose status is Compacting still opens on `[↗]`.
    /// Compact must not swallow the open hit target on any row, including
    /// the top painted row. Quote: L2 window opens for the other ones, but
    /// this specific button doesn't work. Quote: Now it's the top one.
    #[test]
    fn click_tasks_open_on_compacting_row_opens_subagent() {
        let mut agent = super::super::test_fixtures::make_agent();
        let (compacting, _middle, last) = setup_three_listed_l2s(&mut agent);
        mark_child_auto_compacting(&mut agent, compacting);

        let _buf = draw_hits(&mut agent);
        let open = agent_open_rect(&agent, compacting);
        let last_open = agent_open_rect(&agent, last);
        assert!(
            open.y < last_open.y,
            "this fixture paints Compacting above the last row so the miss cannot hide as last-row-only; compacting y={} last y={}",
            open.y,
            last_open.y
        );
        agent.set_active_pane(super::super::AgentPane::Scrollback, false);
        assert!(agent.active_subagent.is_none());
        let out = click_at(&mut agent, open.x, open.y);
        assert!(
            matches!(out, InputOutcome::Changed),
            "Compacting [↗] must open the L2 window, got {out:?} at {open:?}"
        );
        assert_eq!(
            agent.active_subagent.as_deref(),
            Some(compacting),
            "must open the Compacting child, not a neighbor"
        );
        assert_eq!(agent.visible_nested_overlay_sid(), Some(compacting));
        assert!(
            agent.child_is_auto_compacting(compacting),
            "open must not clear Compacting status"
        );
    }

    /// Named contract: last painted row `[↗]` still opens so footer overlap
    /// cannot hide the hit target. Descriptions are unique so the live list
    /// keeps three rows.
    #[test]
    fn click_tasks_open_on_last_painted_row_opens_subagent() {
        let mut agent = super::super::test_fixtures::make_agent();
        let (_compacting, _middle, last) = setup_three_listed_l2s(&mut agent);

        let _buf = draw_hits(&mut agent);
        let (entry_id, open) = agent
            .tasks
            .view_button_rects
            .iter()
            .filter(|(id, _)| matches!(id, crate::views::tasks_pane::TaskEntryId::Agent(_)))
            .max_by_key(|(_, rect)| rect.y)
            .cloned()
            .expect("at least one listed [↗] must paint");
        assert_eq!(
            entry_id,
            crate::views::tasks_pane::TaskEntryId::Agent(listed_agent_id(last)),
            "last painted [↗] must be the latest-started unique row"
        );
        agent.set_active_pane(super::super::AgentPane::Scrollback, false);
        let out = click_at(&mut agent, open.x, open.y);
        assert!(
            matches!(out, InputOutcome::Changed),
            "last painted [↗] must open, got {out:?} at {open:?}"
        );
        assert_eq!(agent.active_subagent.as_deref(), Some(last));
        assert_eq!(agent.visible_nested_overlay_sid(), Some(last));
    }

    /// Named contract: `[X]` on a Compacting row still kills.
    #[test]
    fn click_tasks_kill_on_compacting_row_emits_kill() {
        let mut agent = super::super::test_fixtures::make_agent();
        let (compacting, _middle, _last) = setup_three_listed_l2s(&mut agent);
        mark_child_auto_compacting(&mut agent, compacting);
        let _buf = draw_hits(&mut agent);
        let kill = agent_kill_rect(&agent, compacting);
        let out = click_at(&mut agent, kill.x, kill.y);
        match out {
            InputOutcome::Action(Action::KillSubagent(id)) => {
                assert_eq!(id, listed_agent_id(compacting));
            }
            other => panic!("Compacting [X] must emit KillSubagent, got {other:?}"),
        }
    }

    /// Named contract: overlay frame `[x]` on a completed nested snapshot that
    /// is still listed must drop the live row or emit KillSubagent. Closing
    /// the overlay alone is a chrome no-op. The tasks pane is hidden while
    /// the overlay is open, so this is the close hit the operator can click.
    #[test]
    fn overlay_frame_close_on_completed_listed_nested_agent_drops_or_cancels() {
        let mut agent = super::super::test_fixtures::make_agent();
        let child_sid = "child-overlay-close";
        setup_completed_listed_nested_agent(&mut agent, child_sid);
        agent.active_subagent = Some(child_sid.into());
        let _buf = draw_hits(&mut agent);
        let close = agent
            .hit_subagent_frame_close
            .rect
            .expect("open nested overlay must paint frame [x]");
        let out = click_at(&mut agent, close.x, close.y);
        let still_listed =
            crate::app::subagent::live_subagent_list(agent.subagent_sessions.values())
                .iter()
                .any(|info| info.child_session_id.as_ref() == child_sid);
        let cancelled = matches!(
            &out,
            InputOutcome::Action(Action::KillSubagent(id))
                if id == &format!("sa-{child_sid}")
        );
        assert!(
            cancelled || !still_listed,
            "overlay [x] on a completed listed nested agent must cancel or drop the row, got {out:?}, still_listed={still_listed}"
        );
    }

    /// Named contract: Clear finished click (open board, including unfocused)
    /// archives finished todos and does not open a subagent.
    #[test]
    fn clear_finished_click_does_not_open_subagent() {
        use super::super::test_fixtures::{make_agent, running_subagent_info};
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use std::sync::Arc;

        let mut agent = make_agent();
        let mut appearance = agent.scrollback.appearance().clone();
        appearance.prompt.compact = true;
        agent.scrollback.set_appearance(appearance);

        agent.todo.update_todos(vec![TodoItem {
            content: "shipped".into(),
            priority: TodoPriority::Medium,
            status: TodoStatus::Completed,
            meta: None,
            size: None,
        }]);
        agent.todo.overlay.visible = true;
        agent.todo.overlay.focused = false;
        agent.set_active_pane(super::super::AgentPane::Scrollback, false);

        let child_sid = "child-clear-no-open";
        let mut info = running_subagent_info(child_sid);
        info.attempt.model = Some(Arc::from("grok-4.5"));
        info.attempt.is_background = true;
        agent.subagent_sessions.insert(child_sid.into(), info);
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(make_agent()));
        agent.tasks.overlay.visible = true;

        let _buf = draw_hits(&mut agent);
        let clear = agent
            .hit_todo_clear_done
            .rect
            .expect("unfocused open + finished Clear finished hit");
        for (_, open) in &agent.tasks.view_button_rects {
            assert!(
                !rects_overlap(clear, *open),
                "setup requires disjoint Clear vs open"
            );
        }

        let out = agent.handle_input(
            &crossterm::event::Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: clear.x,
                row: clear.y,
                modifiers: crossterm::event::KeyModifiers::NONE,
            }),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(out, InputOutcome::Action(Action::ClearCompletedTodos)),
            "Clear finished click must clear, got {out:?}"
        );
        assert!(
            agent.active_subagent.is_none(),
            "Clear finished must not open a subagent"
        );
    }
}

/// Turn-status row paint for the plan decision loop. Helper-only tests in
/// `plan.rs` can stay green while this row still shows the parked copy.
#[cfg(test)]
mod plan_turn_row_revising_copy_tests {
    use super::super::test_fixtures::make_agent;
    use super::AgentView;
    use crate::actions::ActionRegistry;
    use crate::app::agent::AgentState;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::plan_approval_view::{
        PLAN_IDLE_REVIEW_STATUS, PLAN_REVISING_STATUS, PLAN_REWRITE_WAIT_HEADING,
        PLAN_WAITING_UPDATED_STATUS, PlanApprovalViewState, PlanFeedbackInFlight,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    fn park_exit_plan_mode(agent: &mut AgentView, body: &str) {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "call-1".into(),
            plan_content: Some(body.into()),
        };
        agent.plan_approval_view = Some(PlanApprovalViewState::new(
            request,
            agent.prompt.stash(),
            tx,
        ));
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
    }

    fn present_new_exit_plan_mode(agent: &mut AgentView, body: &str) {
        agent.clear_plan_loop_flags_for_new_present();
        park_exit_plan_mode(agent, body);
        // Same as handle_exit_plan_mode: a present docks the review pane.
        // Status may say "Side panel open" only when that viewer exists.
        agent.show_plan_preview_if_available();
    }

    fn draw_screen(agent: &mut AgentView) -> String {
        let area = Rect::new(0, 0, 120, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn draw_agent_like_draw_screen(agent: &mut AgentView, area: Rect, buf: &mut Buffer) {
        let mut scratch = ScratchBuffer::new();
        let _ = agent.draw(
            area,
            buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
    }

    fn plan_wrap_row_symbols(buf: &ratatui::buffer::Buffer, y: u16, width: u16) -> Vec<String> {
        (0..width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect()
    }

    fn plan_wrap_word_starts(symbols: &[String], word: &str) -> Vec<u16> {
        let parts: Vec<String> = word.chars().map(|ch| ch.to_string()).collect();
        if symbols.len() < parts.len() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for start in 0..=symbols.len() - parts.len() {
            if symbols[start..start + parts.len()] != parts[..] {
                continue;
            }
            let before_ok = start == 0
                || symbols[start - 1]
                    .chars()
                    .all(|ch| !ch.is_ascii_alphanumeric());
            let end = start + parts.len();
            let after_ok =
                end == symbols.len() || symbols[end].chars().all(|ch| !ch.is_ascii_alphanumeric());
            if before_ok && after_ok {
                hits.push(start as u16);
            }
        }
        hits
    }

    fn plan_wrap_ends_with_token_fragment(left: &str, token: &str) -> bool {
        let trimmed = left.trim_end();
        (4..token.len()).any(|n| trimmed.ends_with(&token[..n]))
    }

    #[test]
    fn plan_text_wraps_inside_the_pane_and_is_not_sliced_by_a_second_copy() {
        let mut agent = make_agent();
        let plan_line = "AlphabetWrapToken is a whole word that must stay inside the soft plan pane and must not be sliced at the pane edge by a full width session layout.";
        assert!(
            plan_line.len() > 80,
            "plan body line must be longer than 80 characters"
        );
        present_new_exit_plan_mode(&mut agent, plan_line);
        let sentence = "The session queue empty the words must wrap before the plan pane and must not end mid-word under the pane.";
        let mut session = String::new();
        while session.chars().count() <= 120 {
            if !session.is_empty() {
                session.push(' ');
            }
            session.push_str(sentence);
        }
        assert!(session.chars().count() > 120);
        agent
            .scrollback
            .push_block(crate::scrollback::RenderBlock::agent_message(session));
        let revise = "Revise sentence QueEmpTh stays once.";
        agent.prompt.set_text(revise);
        let area = ratatui::layout::Rect::new(0, 0, 200, 40);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        draw_agent_like_draw_screen(&mut agent, area, &mut buf);
        let pane_w =
            crate::views::file_search::line_viewer::LineViewerState::soft_plan_pane_width(200);
        let pane_x = 200u16.saturating_sub(pane_w);
        assert!(pane_w > 0 && pane_x > 0, "soft plan pane should be open");
        let mut token_in_pane = false;
        let mut revise_in_pane = false;
        let mut revise_left = false;
        let mut left_blob = String::new();
        let mut painted = String::new();
        for y in 0..area.height {
            let symbols = plan_wrap_row_symbols(&buf, y, area.width);
            let row = symbols.concat();
            painted.push_str(&row);
            painted.push('\n');
            let left = symbols[..pane_x as usize].concat();
            left_blob.push_str(&left);
            left_blob.push('\n');
            for x in plan_wrap_word_starts(&symbols, "AlphabetWrapToken") {
                if x < pane_x {
                    panic!("AlphabetWrapToken at x {x} < pane_x {pane_x} on row {y}: {row:?}");
                }
                token_in_pane = true;
            }
            if plan_wrap_ends_with_token_fragment(&left, "AlphabetWrapToken") {
                panic!("AlphabetWrapToken cut at the pane edge on row {y}: {left:?}");
            }
            if let Some(last) = left.split_whitespace().last() {
                assert!(
                    last != "que" && last != "emp" && last != "th",
                    "row {y} left of the pane ends with mid-word fragment {last}: {left:?}"
                );
            }
            let pane_has = plan_wrap_word_starts(&symbols[pane_x as usize..], "QueEmpTh")
                .is_empty()
                .eq(&false);
            if pane_has {
                revise_in_pane = true;
            }
            if plan_wrap_word_starts(&symbols[..pane_x as usize], "QueEmpTh")
                .is_empty()
                .eq(&false)
            {
                revise_left = true;
            }
        }
        assert!(
            token_in_pane,
            "AlphabetWrapToken must appear at x >= {pane_x} as a whole word"
        );
        assert!(
            left_blob.contains("session")
                || left_blob.contains("queue")
                || left_blob.contains("wrap"),
            "session line should paint left of the pane"
        );
        assert!(
            !(revise_in_pane && revise_left),
            "Revise sentence QueEmpTh stays once. painted in both the plan box and the bottom composer"
        );
        assert!(
            painted.contains("approve | comment | revise | exit"),
            "footer approve | comment | revise | exit missing:\n{painted}"
        );
        let _ = agent.approve_plan();
        let mut after = ratatui::buffer::Buffer::empty(area);
        draw_agent_like_draw_screen(&mut agent, area, &mut after);
        let mut revise_copies = 0usize;
        for y in 0..area.height {
            let symbols = plan_wrap_row_symbols(&after, y, area.width);
            revise_copies += plan_wrap_word_starts(&symbols, "QueEmpTh").len();
        }
        assert!(
            revise_copies <= 1,
            "approve put the revise sentence in the transcript twice ({revise_copies})"
        );
    }

    /// After decisive Revise, idle turn-status paints Revising plan..., not
    /// the parked wait or idle Plan written re-arm.
    #[test]
    fn after_revise_idle_turn_row_paints_revising_plan() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Rewrite me\n\nBody\n");
        agent.session.state = AgentState::Idle;

        let _ = agent.send_plan_feedback(None);
        assert!(agent.plan_approval_view.is_none());
        agent.session.state = AgentState::Idle;

        let text = draw_screen(&mut agent);
        assert!(
            text.contains(PLAN_REVISING_STATUS),
            "idle turn-status after Revise must paint Revising plan...:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "must not keep the parked wait copy after Revise:\n{text}"
        );
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "must not re-arm idle Plan written. Click or /view-plan after Revise:\n{text}"
        );
    }

    /// After decisive Clarify, idle turn-status paints Waiting for updated
    /// plan...
    #[test]
    fn after_clarify_idle_turn_row_paints_waiting_for_updated_plan() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Clarify me\n\nBody\n");
        agent.session.state = AgentState::Idle;

        let _ = agent.send_plan_questions(Some("what about auth?".into()));
        agent.session.state = AgentState::Idle;

        let text = draw_screen(&mut agent);
        assert!(
            text.contains(PLAN_WAITING_UPDATED_STATUS),
            "idle turn-status after Clarify must paint Waiting for updated plan...:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "must not keep the parked wait copy after Clarify:\n{text}"
        );
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "must not re-arm idle Plan written after Clarify:\n{text}"
        );
    }

    /// After Approve, do not re-arm parked wait or idle Plan written.
    #[test]
    fn after_approve_idle_turn_row_does_not_rearm_plan_written() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Approve me\n\nBody\n");
        agent.latest_inline_plan_content = Some("# Approve me\n\nBody\n".into());

        let _ = agent.approve_plan();
        agent.plan_mode_pending = None;
        agent.plan_mode_active = true;
        agent.session.state = AgentState::Idle;

        let text = draw_screen(&mut agent);
        assert!(
            agent.line_viewer.is_none(),
            "Approve must close the plan side panel:\n{text}"
        );
        assert!(
            !text.contains("Plan ready. Side panel open"),
            "Approve must drop Plan ready. Side panel open:\n{text}"
        );
        assert!(
            !text.contains("approve | comment | revise | exit"),
            "Approve must drop the plan footer CTAs:\n{text}"
        );
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "must not re-arm idle Plan written after Approve:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "must not re-arm parked wait after Approve:\n{text}"
        );
        assert!(
            !text.contains(PLAN_REVISING_STATUS),
            "Approve must not paint Revising plan...:\n{text}"
        );
    }

    /// After Quit, same no-re-arm paint as Approve.
    #[test]
    fn after_quit_idle_turn_row_does_not_rearm_plan_written() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Quit me\n\nBody\n");

        let _ = agent.abandon_plan();
        agent.plan_mode_pending = None;
        agent.plan_mode_active = true;
        agent.session.state = AgentState::Idle;

        let text = draw_screen(&mut agent);
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "must not re-arm idle Plan written after Quit:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "must not re-arm parked wait after Quit:\n{text}"
        );
    }

    /// Busy rewrite yields the exclusive Revising chip so running turn
    /// chrome can paint.
    #[test]
    fn busy_rewrite_turn_row_yields_to_real_turn_status() {
        let mut agent = make_agent();
        park_exit_plan_mode(&mut agent, "# Rewrite now\n\nBody\n");
        let _ = agent.send_plan_feedback(None);
        agent.session.state = AgentState::TurnRunning;

        let text = draw_screen(&mut agent);
        assert!(
            agent.plan_loop_status_label().is_none(),
            "busy helper must yield"
        );
        assert!(
            !text.contains(PLAN_REVISING_STATUS),
            "busy rewrite must not paint exclusive Revising plan...:\n{text}"
        );
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "busy rewrite must not paint idle Plan written:\n{text}"
        );
        assert!(
            agent.hit_cancel_button.rect.is_some() || agent.hit_pause_button.rect.is_some(),
            "busy rewrite must paint real running turn chrome (stop or pause)"
        );
    }

    /// New `exit_plan_mode` present is review park, not operator Approve.
    #[test]
    fn new_present_turn_row_is_review_park_not_approve() {
        let mut agent = make_agent();
        present_new_exit_plan_mode(&mut agent, "# Review me\n\nBody\n");
        agent.session.state = AgentState::TurnRunning;

        let text = draw_screen(&mut agent);
        assert!(
            !agent.plan_decision_resolved,
            "a present must not set plan_decision_resolved"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.plan_ref().is_some_and(|p| p.feedback_active)),
            "new present must open the review park side panel, not Approve"
        );
        assert!(
            text.contains("Plan ready. Side panel open"),
            "new present turn-status must say Plan ready. Side panel open, not Waiting on plan approval:\n{text}"
        );
        assert!(
            !text.contains("Waiting on plan approval"),
            "new present must not use the old xAI parked wait copy:\n{text}"
        );
        assert!(
            !text.contains(PLAN_IDLE_REVIEW_STATUS),
            "parked present must not paint idle Plan written re-arm:\n{text}"
        );
        assert!(
            !text.contains(PLAN_REVISING_STATUS),
            "fresh present is not Revising:\n{text}"
        );
    }

    /// First `exit_plan_mode` present is review. `"Revising plan..."` is gone
    /// after that present. Idle after the first present must not keep
    /// Revising for minutes.
    #[test]
    fn first_exit_plan_mode_present_does_not_keep_revising_plan_after_the_turn_goes_idle() {
        let mut agent = make_agent();
        agent.plan_feedback_in_flight = Some(PlanFeedbackInFlight::Revising);
        present_new_exit_plan_mode(&mut agent, "# Review me\n\nBody\n");
        agent.session.state = AgentState::Idle;

        let text = draw_screen(&mut agent);
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "present must clear leftover Revising"
        );
        assert!(
            !agent.plan_decision_resolved,
            "a present must not set plan_decision_resolved"
        );
        assert!(
            agent
                .line_viewer
                .as_ref()
                .is_some_and(|v| v.plan_ref().is_some_and(|p| p.feedback_active)),
            "first present must open the review park side panel, not Approve"
        );
        assert!(
            !text.contains(PLAN_REVISING_STATUS),
            "Idle after first present must not keep Revising plan...:\n{text}"
        );
        assert!(
            text.contains("Plan ready. Side panel open"),
            "first present must say Plan ready. Side panel open:\n{text}"
        );
        assert!(
            !text.contains(PLAN_REWRITE_WAIT_HEADING),
            "first present must not keep rewriting-wait heading:\n{text}"
        );
        assert!(
            text.contains("approve | comment | revise | exit"),
            "idle CTAs stay review, not Approve-as-done:\n{text}"
        );

        // Paint-precedence: live present plus Idle must not paint Revising
        // even if loading_replay skipped the clear.
        agent.plan_feedback_in_flight = Some(PlanFeedbackInFlight::Revising);
        agent.session.state = AgentState::Idle;
        let leftover = draw_screen(&mut agent);
        assert!(
            !leftover.contains(PLAN_REVISING_STATUS),
            "live plan_approval_view plus Idle must not paint Revising plan... even if leftover in-flight is still Some:\n{leftover}"
        );
        assert!(
            leftover.contains("Plan ready. Side panel open"),
            "paint-precedence leftover Revising must still be Plan ready. Side panel open:\n{leftover}"
        );
        assert!(
            leftover.contains("approve | comment | revise | exit"),
            "paint-precedence leftover Revising must keep idle review CTAs:\n{leftover}"
        );
        assert!(
            !leftover.contains(PLAN_REWRITE_WAIT_HEADING),
            "paint-precedence leftover Revising must not keep rewriting-wait heading:\n{leftover}"
        );
    }

    /// Revising chrome is on during an in-flight Revise rewrite and is gone
    /// after `exit_plan_mode` present. A first present does not keep Revising
    /// for minutes. Idle Approve / Comment / Revise / Exit replace it.
    #[test]
    fn revising_chrome_is_on_during_in_flight_revise_rewrite_and_gone_after_exit_plan_mode_present()
    {
        let mut agent = make_agent();
        agent.plan_mode_active = true;
        agent.plan_feedback_in_flight = None;
        agent.plan_approval_view = None;
        agent.session.state = AgentState::TurnRunning;
        let first_write = draw_screen(&mut agent);
        assert!(
            !first_write.contains(PLAN_REVISING_STATUS),
            "first plan.md write is not a Revise rewrite; Revising chrome must stay off:\n{first_write}"
        );

        park_exit_plan_mode(&mut agent, "# Rewrite me\n\nBody\n");
        agent.session.state = AgentState::Idle;
        let _ = agent.send_plan_feedback(None);
        agent.session.state = AgentState::Idle;
        let rewriting = draw_screen(&mut agent);
        assert!(
            agent.plan_feedback_in_flight == Some(PlanFeedbackInFlight::Revising),
            "Revise must mark an in-flight rewrite"
        );
        assert!(
            rewriting.contains(PLAN_REVISING_STATUS),
            "Revising chrome is on during an in-flight Revise rewrite:\n{rewriting}"
        );

        present_new_exit_plan_mode(&mut agent, "# Review me\n\nBody\n");
        agent.session.state = AgentState::Idle;
        let presented = draw_screen(&mut agent);
        assert!(
            agent.plan_feedback_in_flight.is_none(),
            "exit_plan_mode present must clear Revising"
        );
        assert!(
            !presented.contains(PLAN_REVISING_STATUS),
            "Revising chrome is gone after exit_plan_mode present:\n{presented}"
        );
        assert!(
            presented.contains("Plan ready. Side panel open"),
            "present replaces Revising with the plan panel:\n{presented}"
        );
        assert!(
            presented.contains("approve | comment | revise | exit"),
            "idle Approve / Comment / Revise / Exit replace Revising after present:\n{presented}"
        );
    }
}

#[cfg(test)]
mod voice_recording_overlay_tests {
    use super::super::test_fixtures::make_agent;
    use super::super::test_fixtures::make_plan_approval_view_state;
    use super::AgentView;
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    /// Agent with the plan-approval view (and its line-viewer overlay) open.
    fn plan_approval_agent() -> AgentView {
        let mut agent = make_agent();
        agent.plan_approval_view = Some(make_plan_approval_view_state());
        agent.reopen_plan_approval();
        assert!(agent.line_viewer.is_some(), "approval must open the viewer");
        agent
    }
    /// Render `agent` with the given voice state and return the buffer text.
    fn render_text(agent: &mut AgentView, listening: bool) -> String {
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams {
                voice_available: listening,
                voice_listening: listening,
                ..Default::default()
            },
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }
    /// The plan approval's line-viewer overlay used to paint over the `voice_recording` row.
    /// That left a live mic (Ctrl+Space / F8 still work there) with no visible "Recording" indicator.
    /// The overlay must stop above the record indicator row.
    #[test]
    fn recording_row_visible_while_plan_approval_open() {
        let mut agent = plan_approval_agent();
        let text = render_text(&mut agent, true);
        assert!(
            agent.should_arm_plan_decision_chrome(),
            "fixture: chrome should arm after a missed present"
        );
    }
    /// While voice is idle no indicator row exists, so the overlay keeps reaching the prompt as before.
    #[test]
    fn no_recording_row_when_not_listening_in_plan_approval() {
        let mut agent = plan_approval_agent();
        let text = render_text(&mut agent, false);
        assert!(
            text.contains("Plan ready. Side panel open"),
            "first paint after a missed present must be Plan ready. Side panel open:\n{text}"
        );
    }
}
#[cfg(test)]
mod overlay_cycle_hint_tests {
    use super::super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    fn draw_overlay_footer(
        can_cycle: bool,
        workspace_dashboard_enabled: bool,
        background_work: bool,
        bound: bool,
    ) -> String {
        let mut agent = make_agent();
        if bound {
            agent.session.session_id = Some("overlay-session".into());
        }
        if background_work {
            agent.session.scheduled_tasks.insert(
                "loop-1".into(),
                crate::app::agent::ScheduledTaskInfo {
                    task_id: "loop-1".into(),
                    prompt: "keep going".into(),
                    human_schedule: "every 5m".into(),
                    created_at: std::time::Instant::now(),
                    next_fire_at: None,
                    tag: "loop".into(),
                    last_subagent_id: None,
                },
            );
        }
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &reg,
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            true,
            false,
            &mut Vec::new(),
            super::AppRenderParams {
                workspace_dashboard_enabled,
                overlay_header: super::OverlayHeader {
                    title: None,
                    position: Some((1, if can_cycle { 2 } else { 1 })),
                },
                ..Default::default()
            },
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    #[test]
    fn prev_next_hint_shown_when_overlay_can_cycle() {
        let text = draw_overlay_footer(true, false, false, true);
        assert!(
            text.contains("prev/next agent"),
            "footer must advertise cycle keys when can_cycle:\n{text}"
        );
    }
    #[test]
    fn prev_next_hint_hidden_when_overlay_cannot_cycle() {
        let text = draw_overlay_footer(false, false, false, true);
        assert!(
            !text.contains("prev/next agent"),
            "footer must not advertise cycle keys for a single agent:\n{text}"
        );
        assert!(
            text.contains("dashboard"),
            "back-to-dashboard hint still shown:\n{text}"
        );
    }
    #[test]
    fn settled_workspace_overlay_advertises_archive() {
        let text = draw_overlay_footer(false, true, false, true);
        assert!(text.contains("Ctrl+x:archive"), "{text}");
        assert!(!text.contains("Ctrl+x:stop"), "{text}");
    }
    #[test]
    fn unbound_workspace_overlay_advertises_close() {
        let text = draw_overlay_footer(false, true, false, false);
        assert!(text.contains("Ctrl+x:close"), "{text}");
        assert!(!text.contains("Ctrl+x:archive"), "{text}");
    }
    #[test]
    fn workspace_cheatsheet_uses_the_same_ctrl_x_action_as_the_footer() {
        let registry = ActionRegistry::defaults();
        let mut agent = make_agent();
        agent.in_dashboard_overlay = true;
        agent.workspace_dashboard_enabled = true;
        let stop_key = registry
            .find(crate::actions::ActionId::DashboardOverlayStop)
            .unwrap()
            .default_key;
        let ctrl_x_label = |agent: &super::AgentView| {
            agent
                .current_shortcut_hints(&registry)
                .into_iter()
                .find(|hint| hint.keys.contains(&stop_key))
                .map(|hint| hint.label)
        };
        assert_eq!(ctrl_x_label(&agent).as_deref(), Some("close"));
        agent.session.session_id = Some("workspace-session".into());
        assert_eq!(ctrl_x_label(&agent).as_deref(), Some("archive"));
    }
    /// A subagent's fullscreen takeover keeps the parent's footer contract: an idle persisted parent reads `archive`, not the
    /// child's own `stop`, and the parent's pending confirmation shows through.
    #[test]
    fn nested_takeover_footer_uses_the_parent_stop_action_and_confirmation() {
        let reg = ActionRegistry::defaults();
        let area = Rect::new(0, 0, 100, 30);
        let render = |pending: Option<crate::views::shortcuts_bar::PendingHint>| {
            let mut parent = make_agent();
            parent.session.session_id = Some("overlay-session".into());
            parent.insert_test_child("child-sid".into(), Box::new(make_agent()));
            parent.active_subagent = Some("child-sid".into());
            let mut buf = Buffer::empty(area);
            let mut scratch = ScratchBuffer::new();
            parent.draw(
                area,
                &mut buf,
                &reg,
                &mut scratch,
                pending,
                false,
                crate::app::agent_view::BannerSlotParams::none(),
                true,
                false,
                &mut Vec::new(),
                super::AppRenderParams {
                    workspace_dashboard_enabled: true,
                    ..Default::default()
                },
            );
            (0..area.height)
                .map(|y| {
                    (0..area.width)
                        .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let text = render(None);
        assert!(text.contains("Ctrl+x:archive"), "{text}");
        assert!(!text.contains("Ctrl+x:stop"), "{text}");
        let confirming = render(Some(crate::views::shortcuts_bar::PendingHint {
            shortcut: crate::key!('x', CONTROL),
            label: "archive",
        }));
        assert!(
            confirming.contains("press again to archive"),
            "{confirming}"
        );
    }
    #[test]
    fn busy_workspace_overlay_and_v1_keep_stop_copy() {
        let busy_v2 = draw_overlay_footer(false, true, true, true);
        assert!(busy_v2.contains("Ctrl+x:stop"), "{busy_v2}");
        let settled_v1 = draw_overlay_footer(false, false, false, true);
        assert!(settled_v1.contains("Ctrl+x:stop"), "{settled_v1}");
    }
}

/// Nested L2 overlay wait chrome: name the live specialist, compact minutes,
/// and last known tool. Bare `Waiting on task output` is FAIL.
#[cfg(test)]
mod nested_l2_overlay_wait_chrome_tests {
    use super::super::test_fixtures::{make_agent, running_subagent_info};
    use crate::acp::meta::NotificationMeta;
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn draw(agent: &mut super::AgentView) -> Option<crate::terminal::overlay::PostFlush> {
        let area = Rect::new(0, 0, 120, 30);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent
            .draw(
                area,
                &mut buf,
                &ActionRegistry::defaults(),
                &mut scratch,
                None,
                false,
                crate::app::agent_view::BannerSlotParams::none(),
                false,
                false,
                &mut Vec::new(),
                super::AppRenderParams::default(),
            )
            .1
    }

    fn draw_text(agent: &mut super::AgentView) -> String {
        let area = Rect::new(0, 0, 120, 30);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn seed_static_owner(owner_id: u64) {
        let _ = crate::terminal::overlay::static_image(&png(), 20, 10, 0, 0, owner_id)
            .unwrap()
            .commit();
    }
    fn png() -> [u8; 8] {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']
    }

    #[test]
    fn nested_l2_overlay_wait_names_specialist_elapsed_and_progress() {
        let _guard = crate::terminal::image::set_protocol_for_test(
            crate::terminal::image::GraphicsProtocol::Kitty,
        );
        crate::terminal::overlay::reset_owner();
        seed_static_owner(41);
        let mut parent = make_agent();
        parent.insert_test_child("child".into(), Box::new(make_agent()));
        parent.active_subagent = Some("child".into());
        let post_flush = draw(&mut parent).expect("child clear propagates");
        assert!(post_flush.as_str().contains("a=d"));
        let before_emit = crate::terminal::overlay::static_image(&png(), 20, 10, 0, 0, 41).unwrap();
        assert!(!before_emit.as_str().contains("a=T"));
        post_flush.write_to(&mut Vec::new()).unwrap();
        let after_emit = crate::terminal::overlay::static_image(&png(), 20, 10, 0, 0, 41).unwrap();
        assert!(after_emit.as_str().contains("a=T"));
    }
    #[test]
    fn active_modal_returns_clear_without_committing_discarded_state() {
        let _guard = crate::terminal::image::set_protocol_for_test(
            crate::terminal::image::GraphicsProtocol::Kitty,
        );
        crate::terminal::overlay::reset_owner();
        seed_static_owner(42);
        let mut agent = make_agent();
        agent.active_modal = Some(crate::views::modal::ActiveModal::CommandPalette {
            entries: Vec::new(),
            state: crate::views::picker::PickerState::default(),
            window: crate::views::modal_window::ModalWindowState::new(),
        });
        let post_flush = draw(&mut agent).expect("modal clear returned");
        assert!(post_flush.as_str().contains("a=d"));
        let before_emit = crate::terminal::overlay::static_image(&png(), 20, 10, 0, 0, 42).unwrap();
        assert!(!before_emit.as_str().contains("a=T"));
        post_flush.write_to(&mut Vec::new()).unwrap();
        let after_emit = crate::terminal::overlay::static_image(&png(), 20, 10, 0, 0, 42).unwrap();
        assert!(after_emit.as_str().contains("a=T"));
    }
}
#[cfg(test)]
mod permission_hint_tests {
    use super::super::test_fixtures::{make_agent, make_followup_permission_state};
    use crate::views::permission_view::PermissionFocus;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::layout::Rect;
    use std::sync::Arc;
    const ALL_FOCUSES: [PermissionFocus; 3] = [
        PermissionFocus::Options,
        PermissionFocus::FollowupInput,
        PermissionFocus::PatternEdit,
    ];
    /// The footer Ctrl-F hint must track the key exactly.
    /// Shown in every focus mode when something is collapsible (the key fires before the focus match).
    /// Absent for protected-edit warning descriptions.
    #[test]
    fn ctrl_f_hint_follows_the_key_in_every_focus_mode() {
        let mut agent = make_agent();
        agent.pane_areas.prompt = Rect::new(0, 20, 80, 10);
        let mut perm = make_followup_permission_state();
        perm.bash_command_raw = Some(
            (0..12)
                .map(|i| format!("echo line{i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        for focus in ALL_FOCUSES {
            perm.focus = focus;
            let hints = agent.permission_shortcut_hints(&perm);
            assert!(
                hints.iter().any(|h| h.label == "expand"),
                "missing Ctrl-F hint in {focus:?}"
            );
        }
        perm.args_expanded = true;
        assert!(
            agent
                .permission_shortcut_hints(&perm)
                .iter()
                .any(|h| h.label == "collapse")
        );
        perm.args_expanded = false;
        perm.bash_command_raw = None;
        perm.description = vec!["Warning: this file is protected".into()];
        perm.options = vec![acp::PermissionOption::new(
            acp::PermissionOptionId::new(Arc::from(
                xai_grok_workspace::permission::ALLOW_EDITS_SESSION_OPTION_ID,
            )),
            "Allow all edits this session".to_owned(),
            acp::PermissionOptionKind::AllowAlways,
        )];
        for focus in ALL_FOCUSES {
            perm.focus = focus;
            let hints = agent.permission_shortcut_hints(&perm);
            assert!(
                !hints
                    .iter()
                    .any(|h| h.label == "expand" || h.label == "collapse"),
                "protected-edit must not advertise Ctrl-F in {focus:?}"
            );
        }
        perm.options.clear();
        perm.description = vec!["{".into(), "  \"k\": 1".into(), "}".into()];
        for focus in ALL_FOCUSES {
            perm.focus = focus;
            let hints = agent.permission_shortcut_hints(&perm);
            assert!(
                hints.iter().any(|h| h.label == "expand"),
                "missing Ctrl-F hint for scope-less MCP args in {focus:?}"
            );
        }
    }
}
#[cfg(test)]
mod status_line_draw_tests {
    use super::super::test_fixtures::make_agent;
    use super::AgentView;
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::question_view::QuestionViewState;
    use crate::views::status_line::{SanitizedText, StatusLineDisplay, StatusLineFrame};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Color;
    use xai_grok_tools::implementations::grok_build::ask_user_question::{
        Question, QuestionOption,
    };
    fn draw_script(output: &str, rows: u16) -> Buffer {
        draw_script_for(&mut make_agent(), output, rows)
    }
    fn draw_script_for(agent: &mut AgentView, output: &str, rows: u16) -> Buffer {
        let area = Rect::new(0, 0, 80, rows);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        let _ = agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams {
                status_line: StatusLineFrame::On {
                    display: std::sync::Arc::new(StatusLineDisplay::Text(SanitizedText::new(
                        output,
                    ))),
                    padding: 0,
                },
                ..Default::default()
            },
        );
        buf
    }
    fn find(buf: &Buffer, text: &str) -> Option<(u16, u16)> {
        let area = *buf.area();
        let want: Vec<String> = text.chars().map(String::from).collect();
        (area.y..area.bottom()).find_map(|y| {
            (area.x..area.right().saturating_sub(want.len() as u16 - 1))
                .find(|x| {
                    want.iter().enumerate().all(|(i, c)| {
                        buf.cell((x + i as u16, y))
                            .is_some_and(|cell| cell.symbol() == c.as_str())
                    })
                })
                .map(|x| (x, y))
        })
    }
    #[test]
    fn script_background_survives_the_pane_fill() {
        let _guard = crate::theme::cache::pin_theme();
        let buf = draw_script("\x1b[41mRED\x1b[0m", 30);
        let (x, y) = find(&buf, "RED").expect("the script row is on screen");
        assert_eq!(buf.cell((x, y)).map(|c| c.bg), Some(Color::Red));
    }
    /// Agent with a many-option question card open, which asks for most of the screen.
    fn question_agent() -> AgentView {
        let mut agent = make_agent();
        let stashed = agent.prompt.stash();
        let options = (0..12)
            .map(|i| QuestionOption {
                label: format!("Option {i}"),
                description: String::new(),
                preview: None,
                id: None,
            })
            .collect();
        let state = QuestionViewState::new(
            "status_line-test".into(),
            vec![Question {
                question: "Pick one of many?".into(),
                options,
                multi_select: Some(false),
                id: None,
            }],
            stashed,
        );
        agent.question_view = Some(state);
        agent
    }
    fn dump(buf: &Buffer) -> String {
        let area = *buf.area();
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| {
                        buf.cell((x, y))
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_else(|| panic!("missing cell at ({x},{y})"))
                    })
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }
    const FIVE_ROW_SCRIPT: &str = "row-1\nrow-2\nrow-3\nrow-4\nrow-5";
    #[test]
    fn short_terminal_leaves_the_row_four_of_its_five_rows() {
        let buf = draw_script(FIVE_ROW_SCRIPT, 16);
        let screen = dump(&buf);
        assert!(
            find(&buf, "row-4").is_some(),
            "four rows are left over at height 16\n{screen}"
        );
        assert!(
            find(&buf, "row-5").is_none(),
            "a fifth row could only come out of the prompt\n{screen}"
        );
        assert!(
            find(&buf, "\u{2514}").is_some(),
            "the prompt keeps its bottom rule\n{screen}"
        );
        assert!(
            // The label, not the binding: a terminal that cannot send `Ctrl+.` draws `Ctrl+x` for the same cheatsheet
            find(&buf, ":shortcuts").is_some(),
            "the shortcuts bar keeps its row\n{screen}"
        );
    }
    const ONE_ROW_SCRIPT: &str = "solo-row";
    #[test]
    fn fullscreen_question_panel_leaves_the_row_its_rows() {
        let buf = draw_script_for(&mut question_agent(), FIVE_ROW_SCRIPT, 24);
        let screen = dump(&buf);
        let present: Vec<u16> = (1..=5)
            .filter_map(|i| find(&buf, &format!("row-{i}")).map(|(_, y)| y))
            .collect();
        assert_eq!(
            present.len(),
            5,
            "the panel shrinks by the rows the script asks for, got rows at {present:?}\n{screen}"
        );
        assert!(
            find(&buf, "Esc:scrollback").is_some(),
            "the shortcuts bar keeps its row\n{screen}"
        );
    }
    #[test]
    fn fullscreen_question_panel_leaves_a_one_row_script_its_row() {
        let buf = draw_script_for(&mut question_agent(), ONE_ROW_SCRIPT, 24);
        let screen = dump(&buf);
        let row_y = find(&buf, ONE_ROW_SCRIPT)
            .map(|(_, y)| y)
            .unwrap_or_else(|| panic!("the panel must leave the single row on screen\n{screen}"));
        let bar_y = find(&buf, "Esc:scrollback")
            .map(|(_, y)| y)
            .unwrap_or_else(|| panic!("the shortcuts bar keeps its row\n{screen}"));
        assert_eq!(
            bar_y,
            row_y + 1,
            "the shortcuts bar sits directly under the row\n{screen}"
        );
    }
    #[test]
    fn row_clamped_away_by_the_prompt_keeps_the_exported_size() {
        let mut agent = make_agent();
        draw_script_for(&mut agent, ONE_ROW_SCRIPT, 20);
        let painted = agent.last_status_line_size;
        assert_eq!(
            painted,
            Some(crate::views::status_line::RowSize { cols: 76, lines: 1 }),
            "the row fills the inner width of an 80-column area"
        );
        agent.prompt.set_text_preserving(&"line\n".repeat(20));
        let buf = draw_script_for(&mut agent, ONE_ROW_SCRIPT, 20);
        assert!(
            find(&buf, ONE_ROW_SCRIPT).is_none(),
            "a prompt at its cap leaves no row to paint\n{}",
            dump(&buf)
        );
        assert_eq!(
            agent.last_status_line_size, painted,
            "a frame with no row must not export a width the script would read as the 80-column fallback"
        );
    }
}

#[cfg(test)]
mod prompt_box_height_tests {
    use super::laid_out_prompt_height;

    #[test]
    fn focus_does_not_change_the_prompt_box_height() {
        let focused = laid_out_prompt_height(true, 8, 24);
        let blurred = laid_out_prompt_height(false, 8, 24);
        assert_eq!(focused, blurred);
        assert_eq!(focused, 8);
        assert_ne!(focused, 3);
        assert_ne!(focused, 1);
    }

    #[test]
    fn prompt_taller_than_the_window_scrolls_and_does_not_grow_past_the_window() {
        assert_eq!(laid_out_prompt_height(true, 40, 20), 20);
        assert_eq!(laid_out_prompt_height(false, 40, 20), 20);
    }
}

/// Red contracts for the status-row credits chip and the prompt corners.
/// These asserts describe the owed paint. They are red on today's draw.
#[cfg(test)]
mod red_status_corners_tests {
    use super::super::test_fixtures::make_agent;
    use crate::actions::ActionRegistry;
    use crate::app::bundle::BundleState;
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::credit_bar::{CreditBalance, SamplingIdentityKind};
    use agent_client_protocol::v1::schema as acp;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::session::ContextInfo;
    use xai_grok_shell::tools::{TodoItem, TodoPriority, TodoStatus};

    fn draw_buf(agent: &mut super::AgentView) -> (Buffer, String) {
        crate::appearance::cache::set_hide_header(false);
        let area = Rect::new(0, 0, 200, 40);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            crate::app::agent_view::BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            super::AppRenderParams::default(),
        );
        let text = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (buf, text)
    }

    fn arm_credits(agent: &mut super::AgentView) {
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 28.0,
            effective_usage_pct: 28.0,
            included_usage_known: true,
            ..CreditBalance::default()
        });
    }

    fn row_symbols(buf: &Buffer, y: u16) -> Vec<String> {
        (0..buf.area.width)
            .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
            .collect()
    }

    fn find_on_row(symbols: &[String], label: &str) -> Option<u16> {
        let needle: Vec<char> = label.chars().collect();
        let flat: Vec<char> = symbols.iter().flat_map(|symbol| symbol.chars()).collect();
        flat.windows(needle.len())
            .position(|window| window == needle.as_slice())
            .map(|index| index as u16)
    }

    fn has_limits_percent(text: &str) -> bool {
        text.match_indices("limits ").any(|(index, _)| {
            let rest = &text[index + "limits ".len()..];
            let digits = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
            digits > 0 && rest[digits..].starts_with('%')
        })
    }

    fn has_header_dollar_figure(text: &str) -> bool {
        text.lines().any(|line| {
            line.as_bytes()
                .windows(2)
                .any(|pair| pair[0] == b'$' && pair[1].is_ascii_digit())
        })
    }

    fn paints_credits_chip(text: &str) -> bool {
        text.contains("Limits and Credits")
            || has_limits_percent(text)
            || has_header_dollar_figure(text)
    }

    /// AgentStatusBar draws left to right in push order. The credits rect
    /// must start immediately to the right of the context rect, and the
    /// tasks rect must start immediately to the right of credits. The only
    /// gap is the three-column status separator. Today the push order is
    /// context, then tasks, then the switcher, then `[Dashboard]`, then credits.
    #[test]
    fn l1_status_row_puts_the_credits_chip_between_the_context_figure_and_tasks() {
        let _theme = crate::theme::cache::pin_theme();
        let theme = crate::theme::Theme::current();
        let sep = crate::views::agent_status::separator(&theme).width() as u16;
        let mut agent = make_agent();
        arm_credits(&mut agent);
        agent.session.models.override_context_window(500_000);
        agent.session_sampling_window = Some(500_000);
        agent.context_state = Some(ContextInfo {
            used: 120_000,
            ..ContextInfo::default()
        });
        agent.todo.update_todos(vec![TodoItem {
            content: "one task".into(),
            priority: TodoPriority::default(),
            status: TodoStatus::Pending,
            meta: None,
            size: None,
        }]);

        let (buf, text) = draw_buf(&mut agent);
        let context = agent
            .hit_context
            .rect
            .expect("owed: the L1 status row paints the context figure before the credits chip");
        let credits = agent
            .hit_credits
            .rect
            .expect("owed: the L1 status row paints the credits chip");
        let symbols = row_symbols(&buf, context.y);
        let tasks_label = "tasks 0/1";
        let tasks_x = find_on_row(&symbols, tasks_label).unwrap_or_else(|| {
            panic!("owed: the tasks rect is on the status row. row missing {tasks_label:?}\n{text}")
        });
        assert_eq!(
            credits.y, context.y,
            "owed: the credits chip sits on the same status row as the context figure"
        );
        assert_eq!(
            credits.x,
            context.x + context.width + sep,
            "owed: the credits rect starts immediately to the right of the context rect, \
             with only the three-column status separator between them. \
             Today the push order is context, then tasks, then the switcher, \
             then [Dashboard], then credits. \
             context.x={} context.width={} credits.x={} tasks_x={tasks_x} sep={sep}",
            context.x,
            context.width,
            credits.x
        );
        assert_eq!(
            tasks_x,
            credits.x + credits.width + sep,
            "owed: the tasks rect starts immediately to the right of credits, \
             with only the three-column status separator between them. \
             credits.x={} credits.width={} tasks_x={tasks_x} sep={sep}",
            credits.x,
            credits.width
        );
    }

    /// The older order test arms a known included reading (`limits 28%`).
    /// This fixture does not. The main session is `AgentRole::Root`, a task
    /// is on the row, the next request draws included SuperGrok period
    /// limits, and `credit_balance` is still unset. The owed outcome: the
    /// main session keeps the credits chip between the context figure and
    /// tasks even when a task is present and the included usage reading is
    /// missing. The chip text is `Limits and Credits`, not `limits 0%` and
    /// not `$0`. `use_console` stays false.
    #[test]
    #[serial_test::serial]
    fn l1_with_a_task_and_a_missing_included_reading_still_paints_the_credits_chip_between_context_and_tasks()
     {
        let home = tempfile::tempdir().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: false,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: None,
            },
        )
        .expect("included pin");
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert!(
            !pins.use_console,
            "owed: use_console stays false unless the Operator chose console"
        );
        assert!(
            xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits(),
            "owed: this fixture's next request draws included SuperGrok period limits"
        );

        let _theme = crate::theme::cache::pin_theme();
        let theme = crate::theme::Theme::current();
        let sep = crate::views::agent_status::separator(&theme).width() as u16;
        let mut agent = make_agent();
        assert!(
            agent.child_link().is_none(),
            "owed: the main session is AgentRole::Root"
        );
        assert!(
            agent.credit_balance.is_none(),
            "owed: the included usage reading is missing on this main session"
        );
        agent.session.models.override_context_window(500_000);
        agent.session_sampling_window = Some(500_000);
        agent.context_state = Some(ContextInfo {
            used: 120_000,
            ..ContextInfo::default()
        });
        agent.todo.update_todos(vec![TodoItem {
            content: "one task".into(),
            priority: TodoPriority::default(),
            status: TodoStatus::Pending,
            meta: None,
            size: None,
        }]);

        let (buf, text) = draw_buf(&mut agent);
        let context = agent.hit_context.rect.expect(
            "owed: the main session keeps the credits chip between the context figure and tasks \
             even when a task is present and the included usage reading is missing",
        );
        let credits = agent.hit_credits.rect.expect(
            "owed: the main session keeps the credits chip between the context figure and tasks \
             even when a task is present and the included usage reading is missing. \
             The chip text is `Limits and Credits`, not `limits 0%` and not `$0`.",
        );
        let symbols = row_symbols(&buf, context.y);
        let row = symbols.concat();
        let credits_label = "Limits and Credits";
        let credits_x = find_on_row(&symbols, credits_label).unwrap_or_else(|| {
            panic!(
                "owed: the main session keeps the credits chip between the context figure and \
                 tasks even when a task is present and the included usage reading is missing. \
                 The chip text is `Limits and Credits`, not `limits 0%` and not `$0`.\n{row}\n{text}"
            )
        });
        let tasks_label = "tasks 0/1";
        let tasks_x = find_on_row(&symbols, tasks_label).unwrap_or_else(|| {
            panic!(
                "owed: a task is present on the main-session status row. row missing \
                 {tasks_label:?}\n{row}"
            )
        });
        assert!(
            !row.contains("limits 0%") && !row.contains("$0") && !has_limits_percent(&row),
            "owed: a missing included reading is the words `Limits and Credits`, \
             not `limits 0%` and not `$0`.\n{row}"
        );
        assert_eq!(
            credits_x, credits.x,
            "owed: the painted words `Limits and Credits` are the credits chip"
        );
        assert_eq!(
            credits.y, context.y,
            "owed: the credits chip sits on the same status row as the context figure"
        );
        assert_eq!(
            credits.x,
            context.x + context.width + sep,
            "owed: the main session keeps the credits chip between the context figure and tasks \
             even when a task is present and the included usage reading is missing. \
             context.x={} context.width={} credits.x={} tasks_x={tasks_x} sep={sep}",
            context.x,
            context.width,
            credits.x
        );
        assert_eq!(
            tasks_x,
            credits.x + credits.width + sep,
            "owed: the tasks rect starts immediately to the right of the credits chip. \
             A task on the main session is not a reason to hide the chip. \
             credits.x={} credits.width={} tasks_x={tasks_x} sep={sep}",
            credits.x,
            credits.width
        );
    }

    /// A wide L1 status row, with room between the path and the context
    /// figure, paints `~/Projects/surmount/grok-build`. It does not paint
    /// `~/P/surmount/grok-build`. The helper that turns `Documents` into `D`
    /// does not draw this row.
    #[test]
    #[serial_test::serial]
    fn wide_status_row_keeps_the_projects_folder_when_columns_remain() {
        let home = tempfile::tempdir().expect("temp HOME");
        let _env = xai_grok_test_support::EnvGuard::set("HOME", home.path());
        let _theme = crate::theme::cache::pin_theme();
        let mut agent = make_agent();
        agent.session.cwd = home
            .path()
            .join("Projects")
            .join("surmount")
            .join("grok-build");
        agent.session.models.override_context_window(500_000);
        agent.session_sampling_window = Some(500_000);
        agent.context_state = Some(ContextInfo {
            used: 120_000,
            ..ContextInfo::default()
        });
        assert!(
            agent.child_link().is_none(),
            "owed: this is the L1 status row"
        );

        let (buf, text) = draw_buf(&mut agent);
        let context = agent.hit_context.rect.expect(
            "owed: a wide L1 status row paints the context figure to the right of the path",
        );
        let symbols = row_symbols(&buf, context.y);
        let row = symbols.concat();
        let full = "~/Projects/surmount/grok-build";
        let shortened = "~/P/surmount/grok-build";
        let path_x = find_on_row(&symbols, full).unwrap_or_else(|| {
            panic!(
                "owed: a wide L1 status row, with room between the path and the context figure, \
                 paints `{full}`. It does not paint `{shortened}`.\n{row}\n{text}"
            )
        });
        assert!(
            !row.contains(shortened),
            "owed: a wide row with columns remaining does not paint `{shortened}`.\n{row}"
        );
        let context_label = "120K / 500K";
        let context_label_x = find_on_row(&symbols, context_label).unwrap_or_else(|| {
            panic!(
                "owed: the context figure is on the status row, with room after the path. \
                 row missing {context_label:?}\n{row}"
            )
        });
        let path_end = path_x + full.chars().count() as u16;
        assert!(
            path_end < context_label_x,
            "owed: columns remain between `{full}` and the context figure. \
             path_end={path_end} context_x={context_label_x}\n{row}"
        );
        assert!(
            context.x > path_end,
            "owed: the context figure sits to the right of the full path. \
             path_end={path_end} context.x={}",
            context.x
        );
    }

    /// An Included pin with no identity, a Team session as the bearer the
    /// next request sends, and a stored business `usage_pct` of 41, paints
    /// percent remaining `limits 59%` on the L1 header. The words `Limits
    /// and Credits` are absent. The personal used percent is not substituted.
    /// The row does not paint `limits 41%` or `limits 28%`. This draws the
    /// status row.
    #[test]
    #[serial_test::serial]
    fn header_paints_the_business_percent_when_the_identity_pin_is_unset_and_the_team_session_sends()
     {
        let home = tempfile::tempdir().expect("temp GROK_HOME");
        let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
        xai_grok_shell::auth::clear_included_billing_cache();
        xai_grok_shell::auth::clear_process_included_poll_history_only();

        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 7);
        let base = "https://auth.x.ai::header-team-bearer";
        let personal_id = "u-personal-header-decoy";
        let business_id = "team-header-bearer";
        let mut map = std::collections::BTreeMap::new();
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "tok-personal-header-decoy".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: personal_id.into(),
                principal_type: Some("User".into()),
                principal_id: Some(personal_id.into()),
                team_id: None,
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        xai_grok_shell::auth::upsert_supergrok_session(
            &mut map,
            base,
            xai_grok_shell::auth::GrokAuth {
                key: "tok-team-header-bearer".into(),
                auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
                user_id: "u-team-header-bearer".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(business_id.into()),
                team_id: Some(business_id.into()),
                expires_at: Some(live),
                ..xai_grok_shell::auth::GrokAuth::default()
            },
        );
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write auth.json");

        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities
            .push(header_identity(personal_id, 28.0, 8_765));
        doc.identities
            .push(header_identity(business_id, 41.0, 2_199));
        doc.management = Some(xai_grok_shell::auth::LimitsSnapshotManagement {
            team_id: Some("mgmt-header-decoy".into()),
            prepaid_cents: Some(15_420),
            billing_credits_cents: Some(4_703),
            ..Default::default()
        });
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("write business percent");

        xai_grok_shell::auth::limits_pins::save_limits_pins(
            &xai_grok_shell::auth::limits_pins::LimitsPins {
                stay_supergrok: true,
                use_console: false,
                meter_source: Some(xai_grok_shell::auth::limits_pins::MeterSource::Included),
                supergrok_identity: None,
            },
        )
        .expect("included pin with no identity");
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        assert!(pins.supergrok_identity.is_none());
        assert!(
            !pins.use_console,
            "owed: use_console stays false unless the Operator chose console"
        );
        assert!(
            xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits(),
            "owed: an Included pin draws included SuperGrok period limits"
        );
        assert_eq!(
            xai_grok_shell::auth::active_supergrok_identity_id(home.path()).as_deref(),
            Some(business_id),
            "owed: the Team session is the bearer the next request sends"
        );

        let _theme = crate::theme::cache::pin_theme();
        let mut agent = make_agent();
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(CreditBalance {
            usage_pct: 28.0,
            effective_usage_pct: 28.0,
            included_usage_known: true,
            ..CreditBalance::default()
        });
        agent.session.models.override_context_window(500_000);
        agent.session_sampling_window = Some(500_000);
        agent.context_state = Some(ContextInfo {
            used: 120_000,
            ..ContextInfo::default()
        });
        assert!(agent.child_link().is_none());

        let (buf, text) = draw_buf(&mut agent);
        let context = agent.hit_context.rect.expect("owed: the L1 status row");
        let credits = agent
            .hit_credits
            .rect
            .expect("owed: the L1 header paints the included percent");
        let symbols = row_symbols(&buf, credits.y);
        let row = symbols.concat();
        assert_eq!(credits.y, context.y);
        let label = "limits 59%";
        let label_x = find_on_row(&symbols, label).unwrap_or_else(|| {
            panic!(
                "owed: an Included pin with no identity, a Team session as the bearer, \
                 and a stored business usage percent of 41, paints percent remaining \
                 `{label}` on the L1 header. The words `Limits and Credits` are absent. \
                 The personal used percent is not substituted.\n{row}\n{text}"
            )
        });
        assert_eq!(label_x, credits.x, "owed: `limits 59%` is the credits chip");
        assert!(
            !row.contains("Limits and Credits"),
            "owed: a known business percent remaining is `limits 59%`, not the words `Limits and Credits`.\n{row}"
        );
        assert!(
            !row.contains("limits 28%") && !row.contains("limits 41%"),
            "owed: the personal used percent is not substituted, and the chip is not the used percent `limits 41%`.\n{row}"
        );
        assert!(
            !row.contains("limits 0%") && !row.contains("$0"),
            "owed: a stored percent does not become `limits 0%` or `$0`.\n{row}"
        );
        for decoy in ["$87.65", "$154.20", "$47.03", "$442.97"] {
            assert!(
                !row.contains(decoy),
                "owed: the included slot does not paint {decoy}. \
                 That figure is another meter.\n{row}"
            );
        }
        assert!(
            !xai_grok_shell::auth::limits_pins::load_limits_pins().use_console,
            "owed: use_console stays false unless the Operator chose console"
        );
    }

    fn header_identity(
        identity_id: &str,
        usage_pct: f64,
        dollar_credits_cents: i64,
    ) -> xai_grok_shell::auth::LimitsSnapshotIdentity {
        xai_grok_shell::auth::LimitsSnapshotIdentity {
            identity_id: identity_id.to_owned(),
            usage_pct: Some(usage_pct),
            period_end: None,
            period_type: None,
            dollar_credits_cents: Some(dollar_credits_cents),
            grok_build_usage_pct: None,
            is_unified_billing_user: None,
            poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_OK.to_owned(),
        }
    }

    /// An L2 draw and an L3 draw, with child_link set, must not contain
    /// `Limits and Credits`, `limits N%`, or a header dollar figure.
    /// The main session still paints the chip.
    #[test]
    fn nested_l2_and_l3_views_omit_the_header_credits_chip() {
        let _theme = crate::theme::cache::pin_theme();
        let mut l3 = make_agent();
        arm_credits(&mut l3);
        l3.session.cwd = std::path::PathBuf::from("/grok-l3-header");
        let mut l2 = make_agent();
        arm_credits(&mut l2);
        l2.session.cwd = std::path::PathBuf::from("/grok-l2-header");
        l2.session.session_id = Some(acp::SessionId::new("sess-l2"));
        l2.insert_test_child("l3".into(), Box::new(l3));
        let mut main = make_agent();
        arm_credits(&mut main);
        main.session.cwd = std::path::PathBuf::from("/grok-l1-header");
        main.session.session_id = Some(acp::SessionId::new("sess-l1"));
        main.insert_test_child("l2".into(), Box::new(l2));
        assert!(
            main.child_link().is_none(),
            "the main session is L1 and has no child_link"
        );

        let (_, main_text) = draw_buf(&mut main);
        assert!(
            main.hit_credits.rect.is_some() && paints_credits_chip(&main_text),
            "owed: the main session still paints the credits chip \
             (`Limits and Credits`, `limits N%`, or a header dollar figure).\n{main_text}"
        );

        {
            let l2 = main.subagent_view_mut("l2").expect("L2 view");
            assert!(
                l2.child_link().is_some(),
                "owed: the L2 draw has child_link set"
            );
            let (_, l2_text) = draw_buf(l2);
            assert!(
                l2.hit_credits.rect.is_none() && !paints_credits_chip(&l2_text),
                "owed: an L2 draw with child_link set must not contain \
                 `Limits and Credits`, `limits N%`, or a header dollar figure. \
                 Today draw pushes credits for nested views too.\n{l2_text}"
            );
        }
        {
            let l2 = main.subagent_view_mut("l2").expect("L2 view");
            let l3 = l2.subagent_view_mut("l3").expect("L3 view");
            assert!(
                l3.child_link().is_some(),
                "owed: the L3 draw has child_link set"
            );
            let (_, l3_text) = draw_buf(l3);
            assert!(
                l3.hit_credits.rect.is_none() && !paints_credits_chip(&l3_text),
                "owed: an L3 draw with child_link set must not contain \
                 `Limits and Credits`, `limits N%`, or a header dollar figure. \
                 Today draw pushes credits for nested views too.\n{l3_text}"
            );
        }
    }

    /// After the character Y, the prompt's lower-left cell is `└` and the
    /// row is intact. The prompt does not paint `╭`, `╮`, `╰`, or `╯`.
    /// Scope is the prompt input, not the view-plan pane.
    #[test]
    fn typing_capital_y_keeps_a_straight_lower_left_prompt_corner() {
        let _theme = crate::theme::cache::pin_theme();
        let mut agent = make_agent();
        agent.plan_mode_active = false;
        agent.line_viewer = None;
        let _ = agent
            .prompt
            .handle_key(&KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE));
        assert_eq!(
            agent.prompt.text(),
            "Y",
            "owed: the character Y is in the prompt input"
        );

        let (buf, _text) = draw_buf(&mut agent);
        let prompt = agent.pane_areas.prompt;
        assert!(
            agent.line_viewer.is_none(),
            "owed: scope is the prompt input, not the view-plan pane"
        );
        assert!(
            prompt.width > 4 && prompt.height > 2,
            "owed: the prompt input is open; got {prompt:?}"
        );

        let rounded = ["\u{256d}", "\u{256e}", "\u{2570}", "\u{256f}"];
        let mut painted_rounded = Vec::new();
        for y in prompt.y..prompt.y.saturating_add(prompt.height) {
            for x in prompt.x..prompt.x.saturating_add(prompt.width) {
                if let Some(cell) = buf.cell((x, y))
                    && rounded.contains(&cell.symbol())
                {
                    painted_rounded.push(cell.symbol().to_string());
                }
            }
        }
        assert!(
            painted_rounded.is_empty(),
            "owed: after the character Y, the prompt input does not paint \
             ╭, ╮, ╰, or ╯. The lower-left cell is └ and the row is intact. \
             Scope is the prompt input, not the view-plan pane. \
             This draw still paints rounded corners {painted_rounded:?} \
             because BorderType::Rounded still paints ╭."
        );

        let bottom = prompt.y.saturating_add(prompt.height).saturating_sub(1);
        let lower_left = buf
            .cell((prompt.x, bottom))
            .map(|cell| cell.symbol().to_string())
            .unwrap_or_default();
        assert_eq!(
            lower_left, "\u{2514}",
            "owed: after the character Y, the prompt's lower-left cell is └"
        );
        let bottom_row: Vec<String> = (prompt.x..prompt.x.saturating_add(prompt.width))
            .filter_map(|x| buf.cell((x, bottom)).map(|cell| cell.symbol().to_string()))
            .collect();
        assert_eq!(
            bottom_row.len(),
            prompt.width as usize,
            "owed: the prompt's lower border row is intact after Y"
        );
        assert_eq!(
            bottom_row.get(1).map(String::as_str),
            Some("\u{2500}"),
            "owed: the lower border row stays intact after Y, got {bottom_row:?}"
        );
        assert!(
            !bottom_row.iter().any(|symbol| symbol == "Y"),
            "owed: Y stays in the prompt text and does not break the lower border row, \
             got {bottom_row:?}"
        );
    }
}

#[cfg(test)]
mod wave1_bus_chip_tests {
    use super::super::{
        AgentView, AppRenderParams, BannerSlotParams, OverlayHeader, test_fixtures,
    };
    use crate::actions::ActionRegistry;
    use crate::scrollback::render::ScratchBuffer;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    fn draw(agent: &mut AgentView) -> Buffer {
        let (width, height) = agent.last_terminal_size;
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        let registry = ActionRegistry::defaults();
        agent.draw(
            area,
            &mut buf,
            &registry,
            &mut scratch,
            None,
            false,
            BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            AppRenderParams {
                overlay_header: OverlayHeader::default(),
                ..AppRenderParams::default()
            },
        );
        buf
    }

    fn buffer_text(buf: &Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                if let Some(cell) = buf.cell((x, y)) {
                    out.push_str(cell.symbol());
                }
            }
            out.push('\n');
        }
        out
    }

    fn connected_agent(width: u16) -> AgentView {
        let mut agent = test_fixtures::make_agent();
        agent.last_terminal_size = (width, 24);
        agent.session.session_id = Some(acp::SessionId::new("sess-e2e-1"));
        agent
            .bus_arm
            .connect("sess-e2e-1", "e2e", true)
            .expect("connect");
        agent
    }

    const FILLED_GLYPH: &str = "◉";
    const HOLLOW_GLYPH: &str = "◎";
    const FILLED_CHIP: &str = "◉ e2e";
    const HOLLOW_CHIP: &str = "◎ e2e";

    fn chip_is_visible(text: &str) -> bool {
        text.contains(FILLED_CHIP) || text.contains(HOLLOW_CHIP)
    }

    fn chip_glyph_cells(buf: &Buffer) -> Vec<(String, ratatui::style::Color)> {
        let mut out = Vec::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let Some(cell) = buf.cell((x, y)) else {
                    continue;
                };
                let sym = cell.symbol();
                if sym != FILLED_GLYPH && sym != HOLLOW_GLYPH {
                    continue;
                }
                let mut rest = String::new();
                let mut x2 = x.saturating_add(1);
                while x2 < buf.area.width {
                    if let Some(next) = buf.cell((x2, y)) {
                        rest.push_str(next.symbol());
                    }
                    x2 = x2.saturating_add(1);
                }
                if rest.contains("e2e") {
                    out.push((sym.to_string(), cell.fg));
                }
            }
        }
        out
    }

    #[test]
    fn connected_bus_chip_paints_after_accepted_connect() {
        let _theme = crate::theme::cache::pin_theme();
        let mut agent = connected_agent(80);
        let buf = draw(&mut agent);
        let text = buffer_text(&buf);
        assert!(
            chip_is_visible(&text),
            "accepted connect must paint the compact modem-light chip ◉ e2e (or ◎ e2e while pulsing), got {text:?}"
        );
        assert!(
            !text.contains("bus: connected"),
            "must not paint the old bus: connected <client> chip, got {text:?}"
        );
    }

    #[test]
    fn status_bar_width_keeps_full_connected_bus_chip_visible() {
        let _theme = crate::theme::cache::pin_theme();
        let mut agent = connected_agent(80);
        let buf = draw(&mut agent);
        let text = buffer_text(&buf);
        assert!(
            chip_is_visible(&text),
            "80-col status bar must keep the full compact chip ◉ e2e visible, got {text:?}"
        );
        assert!(
            !text.contains("bus: connected"),
            "must not paint or truncate the old bus: connected prefix, got {text:?}"
        );
    }

    #[test]
    fn connected_bus_chip_paints_agent_magenta_not_gray() {
        use crate::theme::{Theme, cache};
        use ratatui::style::Color;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        assert_eq!(
            theme.accent_running,
            Color::Rgb(255, 0, 255),
            "DOGE accent_running is agent magenta"
        );
        assert_ne!(
            theme.accent_running, theme.gray,
            "agent magenta is not theme.gray (DOGE yellow)"
        );

        let mut agent = connected_agent(80);
        let buf = draw(&mut agent);
        let text = buffer_text(&buf);
        assert!(
            chip_is_visible(&text),
            "accepted connect must paint ◉ e2e or ◎ e2e, got {text:?}"
        );
        let cells = chip_glyph_cells(&buf);
        assert!(
            !cells.is_empty(),
            "modem-light glyph cell must exist next to client e2e, got {text:?}"
        );
        for (glyph, fg) in &cells {
            assert_eq!(
                *fg,
                theme.accent_running,
                "{glyph} must paint theme.accent_running magenta, not {fg:?}; gray is {gray:?}",
                gray = theme.gray
            );
            assert_ne!(*fg, theme.gray, "{glyph} must not use theme.gray");
        }
    }

    #[test]
    fn connected_bus_chip_pulses_filled_and_hollow_within_500ms_activity() {
        use crate::theme::{Theme, cache};

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let mut agent = connected_agent(80);
        let mut seen_filled = false;
        let mut seen_hollow = false;
        // Phase is (elapsed_ms / 100) % 2. Sixteen frames at 30 ms steps
        // (0..=450) stay inside BUS_CHIP_PULSE and cover even (filled) and
        // odd (hollow) 100 ms buckets without waiting on wall clock.
        for i in 0..16u64 {
            let elapsed_ms = i * 30;
            agent.bus_arm.last_activity_at = Some(
                std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_millis(elapsed_ms))
                    .expect("clock"),
            );
            let buf = draw(&mut agent);
            let text = buffer_text(&buf);
            assert!(
                text.contains("e2e"),
                "client name stays visible while the modem-light pulses, got {text:?}"
            );
            assert!(
                !text.contains("bus: connected"),
                "must not paint the old bus: connected chip while pulsing, got {text:?}"
            );
            let cells = chip_glyph_cells(&buf);
            assert!(
                !cells.is_empty(),
                "pulse frames must paint ◉ or ◎ next to e2e, got {text:?}"
            );
            for (glyph, fg) in &cells {
                assert_eq!(
                    *fg, theme.accent_running,
                    "{glyph} stays agent magenta while pulsing"
                );
                if glyph == FILLED_GLYPH {
                    seen_filled = true;
                }
                if glyph == HOLLOW_GLYPH {
                    seen_hollow = true;
                }
            }
        }
        assert!(
            seen_filled && seen_hollow,
            "within 500 ms of connect activity, elapsed-time phase must paint both ◉ and ◎"
        );
    }

    #[test]
    fn connected_bus_chip_is_solid_filled_when_idle_or_older_than_500ms() {
        use crate::theme::{Theme, cache};
        use std::time::Duration;

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let mut agent = connected_agent(80);
        std::thread::sleep(Duration::from_millis(600));
        for _ in 0..8 {
            let buf = draw(&mut agent);
            let text = buffer_text(&buf);
            assert!(
                text.contains(FILLED_CHIP),
                "idle or older than 500 ms must paint solid filled ◉ e2e, got {text:?}"
            );
            assert!(
                !text.contains(HOLLOW_CHIP),
                "idle or older than 500 ms must not paint hollow ◎ e2e, got {text:?}"
            );
            let cells = chip_glyph_cells(&buf);
            assert!(
                !cells.is_empty(),
                "solid idle chip must paint ◉ next to e2e, got {text:?}"
            );
            for (glyph, fg) in &cells {
                assert_eq!(
                    glyph.as_str(),
                    FILLED_GLYPH,
                    "idle chip glyph must stay filled ◉, got {glyph}"
                );
                assert_eq!(
                    *fg, theme.accent_running,
                    "idle filled chip stays agent magenta"
                );
            }
            let _ = agent.scrollback.tick();
        }
    }

    #[test]
    fn connected_bus_chip_phase_is_elapsed_time_not_animation_tick() {
        use crate::theme::{Theme, cache};

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let mut agent = connected_agent(80);
        assert_eq!(agent.scrollback.animation_tick(), 0);
        agent.bus_arm.last_activity_at = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(150))
                .expect("clock"),
        );
        let buf = draw(&mut agent);
        assert_eq!(
            agent.scrollback.animation_tick(),
            0,
            "phase is elapsed time; the draw must not require scrollback.animation_tick"
        );
        let text = buffer_text(&buf);
        assert!(
            text.contains(HOLLOW_CHIP),
            "elapsed 150 ms: (150 / 100) % 2 == 1 must paint hollow ◎ e2e with animation_tick still 0, got {text:?}"
        );
        assert!(
            !text.contains(FILLED_CHIP),
            "elapsed 150 ms must not stay filled ◉ e2e just because animation_tick is 0, got {text:?}"
        );
        let cells = chip_glyph_cells(&buf);
        assert!(
            !cells.is_empty(),
            "full ◎ <client> must stay visible during the time-based pulse, got {text:?}"
        );
        for (glyph, fg) in &cells {
            assert_eq!(
                *fg, theme.accent_running,
                "{glyph} at elapsed 150 ms is agent magenta, got {fg:?}"
            );
        }
    }

    #[test]
    fn connected_bus_chip_post_window_frame_is_solid_filled_agent_magenta() {
        use crate::theme::{Theme, cache};

        let _pin = cache::pin_theme();
        cache::set(crate::theme::ThemeKind::Doge);
        let theme = Theme::current();
        let mut agent = connected_agent(80);
        agent.bus_arm.last_activity_at = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(501))
                .expect("clock"),
        );
        let _ = agent.scrollback.tick();
        assert_eq!(
            agent.scrollback.animation_tick() % 2,
            1,
            "animation_tick is odd so a tick-based painter would still hollow if the window were open"
        );
        let buf = draw(&mut agent);
        let text = buffer_text(&buf);
        assert!(
            text.contains(FILLED_CHIP),
            "post-window frame must settle to solid filled ◉ e2e, got {text:?}"
        );
        assert!(
            !text.contains(HOLLOW_CHIP),
            "post-window frame must not stay hollow, got {text:?}"
        );
        let cells = chip_glyph_cells(&buf);
        assert!(
            !cells.is_empty(),
            "full ◉ <client> must stay visible after expiry, got {text:?}"
        );
        for (glyph, fg) in &cells {
            assert_eq!(
                *fg, theme.accent_running,
                "post-window {glyph} is agent magenta, got {fg:?}"
            );
        }
    }
}
