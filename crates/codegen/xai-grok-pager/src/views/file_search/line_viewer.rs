//! Line viewer popup for selecting line ranges from a file.
//!
//! A centered modal overlay showing syntax-highlighted file content with line numbers.
//! Backed by [`ListPaneState`] for navigation, visual selection, and search.
//! Used to build `@foo/bar.rs:10-12` line references.
//!
//! ## Lifecycle
//!
//! 1. Opened via `:` in dropdown, `Ctrl-L` on element, or `<left>:` after element.
//! 2. User navigates with j/k, searches with `/`, selects range with `v`.
//! 3. **Enter** confirms: the element is updated with the line range and the undo group is closed.
//! 4. **Esc** cancels: the undo group is cancelled, reverting to the pre-viewer state.

use std::ops::Range;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{StatefulWidget, Widget};
use syntect::easy::HighlightLines;

use crate::render::scrollbar::{SCROLLBAR_TOTAL_COLS, render_scrollbar_styled};
use crate::render::wrapping::word_wrap_line;
use crate::scrollback::blocks::markdown_content::MarkdownContent;
use crate::scrollback::blocks::mermaid_content::{MermaidDisplay, mermaid_display};
use crate::scrollback::render::DiagramAffordancePlacement;
use crate::syntax::get_syntect;
use crate::theme::Theme;
use crate::views::list_pane::{
    ListItem, ListPane, ListPaneConfig, ListPaneState, ListPaneStyle, WrapMode,
};

use xai_ratatui_textarea::ElementId;

/// Stable ids for mermaid affordance rows (above source lines and comments).
const MERMAID_AFFORDANCE_ID_BASE: u64 = 2_000_000;

/// A single source line for the line viewer.
#[derive(Clone)]
pub struct SourceLine {
    /// 1-based line number (for display and `@file:N-M` references).
    line_number: usize,
    /// Unique item ID for ListPane selection tracking.
    /// In normal mode this equals `line_number`; in markdown mode, source lines can repeat (table borders) so we use a monotonic counter instead.
    item_id: u64,
    /// Styled content (syntax highlighted). Used in normal mode.
    content: Line<'static>,
    /// Prefix: right-aligned line number (dim, the default).
    prefix: Line<'static>,
    /// Prefix for visual selection range (medium brightness).
    prefix_in_selection: Line<'static>,
    /// Prefix for the cursor line (brightest).
    prefix_cursor: Line<'static>,
    /// Blank prefix for continuation lines in multi-line items.
    prefix_blank: Line<'static>,
    /// Plain text for search matching.
    plain_text: String,
    /// Rendered markdown lines (empty in normal mode).
    rendered_lines: Vec<Line<'static>>,
    /// Per-rendered-line background color (for code blocks).
    rendered_bgs: Vec<Option<Color>>,
    /// Whether this source line has a comment attached (for highlight).
    pub commented: bool,
}

impl SourceLine {
    fn new(
        line_number: usize,
        content: Line<'static>,
        plain_text: String,
        max_digits: usize,
    ) -> Self {
        let (prefix, prefix_in_selection, prefix_cursor, prefix_blank) =
            build_prefixes(line_number, max_digits);
        Self {
            line_number,
            item_id: line_number as u64,
            content,
            prefix,
            prefix_in_selection,
            prefix_cursor,
            prefix_blank,
            plain_text,
            rendered_lines: Vec::new(),
            rendered_bgs: Vec::new(),
            commented: false,
        }
    }

    fn new_markdown(
        item_id: u64,
        line_number: usize,
        rendered_lines: Vec<Line<'static>>,
        rendered_bgs: Vec<Option<Color>>,
        plain_text: String,
        max_digits: usize,
    ) -> Self {
        let (prefix, prefix_in_selection, prefix_cursor, prefix_blank) =
            build_prefixes(line_number, max_digits);
        Self {
            line_number,
            item_id,
            content: Line::default(),
            prefix,
            prefix_in_selection,
            prefix_cursor,
            prefix_blank,
            plain_text,
            rendered_lines,
            rendered_bgs,
            commented: false,
        }
    }

    fn is_markdown(&self) -> bool {
        !self.rendered_lines.is_empty()
    }
}

fn build_prefixes(
    line_number: usize,
    max_digits: usize,
) -> (Line<'static>, Line<'static>, Line<'static>, Line<'static>) {
    let theme = Theme::current();
    let num_str = format!("{:>width$} ", line_number, width = max_digits);
    let blank_str = " ".repeat(num_str.len());
    let prefix = Line::from(Span::styled(
        num_str.clone(),
        Style::default().fg(theme.gray_dim),
    ));
    let prefix_in_selection = Line::from(Span::styled(
        num_str.clone(),
        Style::default().fg(theme.gray),
    ));
    let prefix_cursor = Line::from(Span::styled(
        num_str,
        Style::default().fg(theme.text_secondary),
    ));
    let prefix_blank = Line::from(Span::styled(blank_str, Style::default().fg(theme.gray_dim)));
    (prefix, prefix_in_selection, prefix_cursor, prefix_blank)
}

impl ListItem for SourceLine {
    fn content(&self) -> &Line<'_> {
        if self.is_markdown() {
            // Empty content triggers custom render().
            static EMPTY: std::sync::LazyLock<Line<'static>> =
                std::sync::LazyLock::new(Line::default);
            &EMPTY
        } else {
            &self.content
        }
    }

    fn prefix(&self) -> Option<Line<'_>> {
        if self.commented {
            Some(self.prefix_in_selection.clone())
        } else {
            Some(self.prefix.clone())
        }
    }

    fn prefix_in_selection(&self) -> Option<Line<'_>> {
        Some(self.prefix_in_selection.clone())
    }

    fn prefix_cursor(&self) -> Option<Line<'_>> {
        Some(self.prefix_cursor.clone())
    }

    fn stable_id(&self) -> u64 {
        self.item_id
    }

    fn search_text(&self) -> &str {
        &self.plain_text
    }

    fn copy_text(&self) -> String {
        if self.is_markdown() {
            self.plain_text.clone()
        } else {
            self.content
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        }
    }

    fn desired_height(&self, width: u16) -> u16 {
        if !self.is_markdown() || width == 0 {
            return 1;
        }
        let prefix_w = self
            .prefix()
            .map(|p| crate::views::list_pane::line_display_width(&p))
            .unwrap_or(0);
        let text_w = (width as usize).saturating_sub(prefix_w).max(1);
        let mut total: u16 = 0;
        for line in &self.rendered_lines {
            let wrapped = word_wrap_line(line, text_w);
            total += (wrapped.len() as u16).max(1);
        }
        // Height follows the source sentence, including when the rendered row was clipped.
        let plain = visible_plan_line(&self.plain_text);
        if !plain.is_empty() {
            let plain_rows = word_wrap_line(&Line::from(plain), text_w).len() as u16;
            total = total.max(plain_rows);
        }
        total.max(1)
    }

    fn goto_line_number(&self) -> Option<usize> {
        Some(self.line_number)
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _selected: bool, _focused: bool) {
        if !self.is_markdown() || area.height == 0 || area.width == 0 {
            return;
        }
        let theme = Theme::current();
        let prefix_w = self
            .prefix()
            .map(|p| crate::views::list_pane::line_display_width(&p))
            .unwrap_or(0) as u16;
        let text_x = area.x + prefix_w;
        let text_w = area.width.saturating_sub(prefix_w);

        // Apply commented background tint to the full item area.
        if self.commented {
            buf.set_style(area, Style::default().bg(theme.bg_visual));
        }

        // Render prefix on the first visual line (brighter when commented).
        let pfx = if self.commented {
            &self.prefix_in_selection
        } else {
            &self.prefix
        };
        buf.set_line(area.x, area.y, pfx, prefix_w);

        let mut y = area.y;
        let mut is_first_visual = true;
        // Paint the source sentence when the rendered row dropped its tail,
        // or when that sentence wraps onto more rows than the rendered lines.
        let plain_sentence = visible_plan_line(&self.plain_text);
        let plain_rows = if plain_sentence.is_empty() || text_w == 0 {
            0
        } else {
            word_wrap_line(&Line::from(plain_sentence.as_str()), text_w as usize).len()
        };
        let rendered_rows: usize = if text_w == 0 {
            0
        } else {
            self.rendered_lines
                .iter()
                .map(|line| word_wrap_line(line, text_w as usize).len())
                .sum()
        };
        let plain_paint = markdown_plain_needs_full_paint(&self.rendered_lines, &self.plain_text)
            || plain_rows > rendered_rows;
        let plain_line = if plain_paint {
            let style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
            Some(Line::from(Span::styled(plain_sentence, style)))
        } else {
            None
        };
        let paint_lines: &[Line<'_>] = if let Some(line) = plain_line.as_ref() {
            std::slice::from_ref(line)
        } else {
            self.rendered_lines.as_slice()
        };
        for (i, line) in paint_lines.iter().enumerate() {
            let bg = if plain_paint {
                None
            } else {
                self.rendered_bgs.get(i).copied().flatten()
            };
            let wrapped = word_wrap_line(line, text_w as usize);
            let visual_lines = if wrapped.is_empty() {
                vec![Line::default()]
            } else {
                wrapped
            };
            let wrap_count = visual_lines.len() as u16;
            let row_limit = if wrap_count > 1 {
                area.height.max(wrap_count)
            } else {
                area.height
            };
            for wline in &visual_lines {
                if y >= area.y + row_limit {
                    break;
                }
                if let Some(bg) = bg {
                    let bg_rect = Rect {
                        x: text_x,
                        y,
                        width: text_w,
                        height: 1,
                    };
                    buf.set_style(bg_rect, Style::default().bg(bg));
                }
                if !is_first_visual {
                    buf.set_line(area.x, y, &self.prefix_blank, prefix_w);
                }
                buf.set_line(text_x, y, wline, text_w);
                y += 1;
                is_first_visual = false;
            }
        }
    }
}

/// An inline review comment displayed between source lines.
pub struct CommentLine {
    pub comment_id: u64,
    item_id: u64,
    line_label: String,
    text: String,
    prefix: Line<'static>,
}

impl CommentLine {
    pub fn new(
        comment_id: u64,
        item_id: u64,
        line_range: &std::ops::Range<usize>,
        text: String,
        max_digits: usize,
    ) -> Self {
        let theme = Theme::current();
        let pad = " ".repeat(max_digits);
        let prefix = Line::from(Span::styled(
            format!("{pad} "),
            Style::default().fg(theme.accent_plan),
        ));
        let line_label = if line_range.len() == 1 {
            format!("L{}", line_range.start)
        } else {
            format!("L{}-{}", line_range.start, line_range.end - 1)
        };
        Self {
            comment_id,
            item_id,
            line_label,
            text,
            prefix,
        }
    }
}

impl ListItem for CommentLine {
    fn content(&self) -> &Line<'_> {
        static EMPTY: std::sync::LazyLock<Line<'static>> = std::sync::LazyLock::new(Line::default);
        &EMPTY
    }

    fn prefix(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn prefix_in_selection(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn prefix_cursor(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn stable_id(&self) -> u64 {
        self.item_id
    }

    fn search_text(&self) -> &str {
        &self.text
    }

    fn copy_text(&self) -> String {
        self.text.clone()
    }

    fn desired_height(&self, width: u16) -> u16 {
        if width == 0 {
            return 1;
        }
        let prefix_w =
            crate::views::list_pane::line_display_width(&self.prefix().unwrap_or_default());
        let text_w = (width as usize).saturating_sub(prefix_w).max(1);
        self.text
            .split('\n')
            .enumerate()
            .map(|(i, text_line)| {
                let display = if i == 0 {
                    format!(
                        "{} {} {}",
                        crate::glyphs::filled_dot(),
                        self.line_label,
                        text_line
                    )
                } else {
                    format!("  {text_line}")
                };
                word_wrap_line(&Line::from(display), text_w).len() as u16
            })
            .sum::<u16>()
            .max(1)
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _selected: bool, _focused: bool) {
        if area.height == 0 || area.width == 0 {
            return;
        }
        let theme = Theme::current();
        let prefix_w =
            crate::views::list_pane::line_display_width(&self.prefix().unwrap_or_default()) as u16;
        let text_x = area.x + prefix_w;
        let text_w = area.width.saturating_sub(prefix_w);

        buf.set_line(area.x, area.y, &self.prefix, prefix_w);

        let mut y = area.y;
        for (i, text_line) in self.text.split('\n').enumerate() {
            if y >= area.y + area.height {
                break;
            }
            let line = if i == 0 {
                let bullet = Span::styled(
                    format!("{} ", crate::glyphs::filled_dot()),
                    Style::default().fg(theme.accent_plan),
                );
                let label = Span::styled(
                    format!("{} ", self.line_label),
                    Style::default().fg(theme.gray),
                );
                let body = Span::styled(
                    text_line.to_owned(),
                    Style::default().fg(theme.text_primary),
                );
                Line::from(vec![bullet, label, body])
            } else {
                let indent = Span::styled("  ", Style::default().fg(theme.accent_plan));
                let body = Span::styled(
                    text_line.to_owned(),
                    Style::default().fg(theme.text_primary),
                );
                Line::from(vec![indent, body])
            };
            let wrapped = word_wrap_line(&line, text_w as usize);
            for wline in &wrapped {
                if y >= area.y + area.height {
                    break;
                }
                buf.set_line(text_x, y, wline, text_w);
                y += 1;
            }
        }
    }
}

/// Blank reserved row under a Mermaid diagram; buttons are painted by the
/// draw loop (same pattern as scrollback).
pub struct MermaidAffordanceLine {
    item_id: u64,
    /// Fence body: data for Open / Copy path / Copy source.
    pub source: String,
    prefix: Line<'static>,
}

impl MermaidAffordanceLine {
    fn new(item_id: u64, source: String, max_digits: usize) -> Self {
        let prefix = Line::from(Span::styled(
            " ".repeat(max_digits + 1),
            Style::default().fg(Theme::current().gray_dim),
        ));
        Self {
            item_id,
            source,
            prefix,
        }
    }

    fn prefix_width(&self) -> u16 {
        crate::views::list_pane::line_display_width(&self.prefix) as u16
    }
}

impl ListItem for MermaidAffordanceLine {
    fn content(&self) -> &Line<'_> {
        static EMPTY: std::sync::LazyLock<Line<'static>> = std::sync::LazyLock::new(Line::default);
        &EMPTY
    }

    fn prefix(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn prefix_in_selection(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn prefix_cursor(&self) -> Option<Line<'_>> {
        Some(self.prefix.clone())
    }

    fn stable_id(&self) -> u64 {
        self.item_id
    }

    fn is_selectable(&self) -> bool {
        false
    }

    fn search_text(&self) -> &str {
        ""
    }

    fn copy_text(&self) -> String {
        String::new()
    }

    fn desired_height(&self, _width: u16) -> u16 {
        1
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _selected: bool, _focused: bool) {
        if area.height == 0 || area.width == 0 {
            return;
        }
        // Blank prefix only; write via cell_mut so out-of-bounds coords cannot panic (Buffer::set_line indexes and panics on OOB)
        let prefix_w = self.prefix_width().min(area.width);
        let style = self
            .prefix
            .spans
            .first()
            .map(|s| s.style)
            .unwrap_or_default();
        for dx in 0..prefix_w {
            let Some(cell) = buf.cell_mut((area.x.saturating_add(dx), area.y)) else {
                break;
            };
            cell.set_char(' ');
            cell.set_style(style);
        }
    }
}

/// Source line, review comment, or Mermaid affordance row.
pub enum PlanViewerItem {
    Source(Box<SourceLine>),
    Comment(CommentLine),
    MermaidAffordance(MermaidAffordanceLine),
}

impl PlanViewerItem {
    /// The 1-based source line number, if this is a source line.
    pub fn line_number(&self) -> Option<usize> {
        match self {
            Self::Source(s) => Some(s.line_number),
            Self::Comment(_) | Self::MermaidAffordance(_) => None,
        }
    }

    /// The comment ID, if this is a comment item.
    pub fn comment_id(&self) -> Option<u64> {
        match self {
            Self::Source(_) | Self::MermaidAffordance(_) => None,
            Self::Comment(c) => Some(c.comment_id),
        }
    }
}

impl ListItem for PlanViewerItem {
    fn content(&self) -> &Line<'_> {
        match self {
            Self::Source(s) => s.content(),
            Self::Comment(c) => c.content(),
            Self::MermaidAffordance(m) => m.content(),
        }
    }

    fn prefix(&self) -> Option<Line<'_>> {
        match self {
            Self::Source(s) => s.prefix(),
            Self::Comment(c) => c.prefix(),
            Self::MermaidAffordance(m) => m.prefix(),
        }
    }

    fn prefix_in_selection(&self) -> Option<Line<'_>> {
        match self {
            Self::Source(s) => s.prefix_in_selection(),
            Self::Comment(c) => c.prefix_in_selection(),
            Self::MermaidAffordance(m) => m.prefix_in_selection(),
        }
    }

    fn prefix_cursor(&self) -> Option<Line<'_>> {
        match self {
            Self::Source(s) => s.prefix_cursor(),
            Self::Comment(c) => c.prefix_cursor(),
            Self::MermaidAffordance(m) => m.prefix_cursor(),
        }
    }

    fn stable_id(&self) -> u64 {
        match self {
            Self::Source(s) => s.stable_id(),
            Self::Comment(c) => c.stable_id(),
            Self::MermaidAffordance(m) => m.stable_id(),
        }
    }

    fn is_selectable(&self) -> bool {
        match self {
            Self::Source(_) | Self::Comment(_) => true,
            Self::MermaidAffordance(m) => m.is_selectable(),
        }
    }

    fn search_text(&self) -> &str {
        match self {
            Self::Source(s) => s.search_text(),
            Self::Comment(c) => c.search_text(),
            Self::MermaidAffordance(m) => m.search_text(),
        }
    }

    fn copy_text(&self) -> String {
        match self {
            Self::Source(s) => s.copy_text(),
            Self::Comment(c) => c.copy_text(),
            Self::MermaidAffordance(m) => m.copy_text(),
        }
    }

    fn desired_height(&self, width: u16) -> u16 {
        match self {
            Self::Source(s) => s.desired_height(width),
            Self::Comment(c) => c.desired_height(width),
            Self::MermaidAffordance(m) => m.desired_height(width),
        }
    }

    fn render(&self, area: Rect, buf: &mut Buffer, selected: bool, focused: bool) {
        match self {
            Self::Source(s) => s.render(area, buf, selected, focused),
            Self::Comment(c) => c.render(area, buf, selected, focused),
            Self::MermaidAffordance(m) => m.render(area, buf, selected, focused),
        }
    }

    fn goto_line_number(&self) -> Option<usize> {
        match self {
            Self::Source(s) => Some(s.line_number),
            Self::Comment(_) | Self::MermaidAffordance(_) => None,
        }
    }
}

/// What kind of content the line viewer is showing. Replaces string-based type sniffing
/// (`title_override == Some("plan.md")`) with a typed enum. Plan-specific behavior (commenting,
/// approval, double-click, shortcuts) dispatches via `match` rather than string comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineViewerKind {
    /// Normal file preview opened from an `@file` reference.
    #[default]
    FilePreview,
    /// Plan document preview (plan.md): supports commenting, approval buttons, send-feedback, and double-click-to-comment.
    PlanPreview,
}

/// Explicit idle CTA recorded in grok_oss.db. None means no recorded row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedPlanChoice {
    Approve,
    Comment,
    Revise,
    Exit,
}

/// CTA marked for Enter-submit. This is live selection, not a leftover
/// grok-oss.db recorded-choice glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectedPlanCta {
    Approve,
    Comment,
    Clarify,
    Revise,
    Exit,
}

fn selected_cta_marks_index(
    selected: Option<SelectedPlanCta>,
    index: usize,
    comment_flow: bool,
) -> bool {
    match (selected, index) {
        (Some(SelectedPlanCta::Approve), 0) => true,
        (Some(SelectedPlanCta::Comment), 1) if !comment_flow => true,
        (Some(SelectedPlanCta::Clarify), 1) if comment_flow => true,
        (Some(SelectedPlanCta::Revise), 2) => true,
        (Some(SelectedPlanCta::Exit), 3) => true,
        _ => false,
    }
}

/// One pad cell on each side of an idle plan action word.
///
/// Operator: "plan search works very well, but the buttons are mushed too
/// close together. Make them a little bigger and spaced out better."
pub(crate) const PLAN_APPROVAL_ACTION_PAD: &str = " ";
/// Two spaces between padded actions. With the pad cells, that is four
/// spaces between words. No pipe.
pub(crate) const PLAN_APPROVAL_ACTION_BETWEEN: &str = "  ";

/// Wide idle row. Approve, Comment, Revise, Exit:
/// ` Approve    Comment    Revise    Exit `
pub(crate) fn plan_approval_spaced_action_row(labels: [&str; 4]) -> String {
    let padded: Vec<String> = labels
        .iter()
        .map(|word| format!("{PLAN_APPROVAL_ACTION_PAD}{word}{PLAN_APPROVAL_ACTION_PAD}"))
        .collect();
    padded.join(PLAN_APPROVAL_ACTION_BETWEEN)
}

#[derive(Default)]
pub struct PlanViewerExtras {
    pub send_button_area: Option<Rect>,
    pub send_hovered: bool,
    pub questions_button_area: Option<Rect>,
    pub questions_hovered: bool,
    pub show_action_buttons: bool,
    pub feedback_active: bool,
    /// Latest explicit Approve / Comment / Revise / Exit for this plan.
    pub recorded_choice: Option<RecordedPlanChoice>,
    /// Live marked CTA. Enter submits this. A grok-oss.db recorded row
    /// does not paint this mark.
    pub selected_cta: Option<SelectedPlanCta>,
    pub approve_button_area: Option<Rect>,
    pub approve_hovered: bool,
    /// Unused Notes hit target (CTA removed; kept so hover/mouse stay typed).
    pub approve_notes_button_area: Option<Rect>,
    pub approve_notes_hovered: bool,
    pub comment_button_area: Option<Rect>,
    pub comment_hovered: bool,
    /// Comment-flow footer paints Clarify. Idle present (Preview or a
    /// focused Revise/Approve box) stays Comment, not Clarify.
    pub comment_flow_active: bool,
    pub abandon_button_area: Option<Rect>,
    pub abandon_hovered: bool,
    pub copy_button_area: Option<Rect>,
    pub copy_hovered: bool,
    /// Magnifying-glass hit target immediately left of copy.
    pub search_button_area: Option<Rect>,
    pub search_hovered: bool,
    pub last_click_at: Option<std::time::Instant>,
    pub gutter_drag_start: Option<usize>,
    pub gutter_drag_end: Option<usize>,
    pub gutter_hovered_line: Option<usize>,
    pub active_commenting_range: Option<std::ops::Range<usize>>,
    pub comment_close_areas: Vec<(u64, Rect)>,
    pub hovered_comment_id: Option<u64>,
    pub close_button_hovered: bool,
    /// Draft shown in the comment note box above the approval footer.
    /// Empty paints the placeholder. Revise does not use this box.
    pub revision_prompt_text: String,
    /// Hit target for the Comment note box. None after Revise: planning
    /// click, type, and paste use `AgentView.prompt`.
    pub revision_prompt_area: Option<Rect>,
    /// Comment (the selected footer button) paints the in-panel note box.
    /// Revise leaves this true in older latches but must not paint a second
    /// boxed field. Idle Preview with the four CTAs leaves this false.
    pub show_revision_prompt: bool,
}

/// Double-click detection threshold in milliseconds.
pub const DOUBLE_CLICK_MS: u128 = 400;

/// State for the line viewer popup.
pub struct LineViewerState {
    /// What kind of content is being viewed (file vs plan).
    pub kind: LineViewerKind,
    /// The file being viewed.
    pub path: PathBuf,
    /// Viewer items (source lines interleaved with comment annotations).
    pub lines: Vec<PlanViewerItem>,
    /// Raw source lines kept for rebuilding items when comments change.
    source_lines: Vec<SourceLine>,
    /// ListPane state for navigation + visual selection.
    pub list_state: ListPaneState,
    /// The element ID being modified (if editing an existing element).
    pub element_id: Option<ElementId>,
    /// Whether we're inside an undo group (to close/cancel on exit).
    pub in_undo_group: bool,
    /// Cached inner popup area from last render (for mouse hit-testing).
    /// Excludes the divider and footer rows in plan modes, so it matches the area the ListPane was rendered into.
    /// Used for routing list events to `ListPaneState::handle_mouse_event`.
    pub last_popup_area: Option<Rect>,
    /// Cached full modal area (inside the border, including the footer) from the last render.
    /// Used by the click-outside-modal check so clicks landing on the divider or empty space between footer buttons do not close the modal.
    pub last_modal_area: Option<Rect>,
    /// Cached close button rect from last render (for mouse hit-testing).
    pub close_button_area: Option<Rect>,
    /// Whether the close button is hovered (for highlight).
    pub close_hovered: bool,
    /// Cached fullscreen toggle button rect from last render.
    pub fullscreen_button_area: Option<Rect>,
    /// Whether the fullscreen button is hovered.
    pub fullscreen_hovered: bool,
    /// Plan-specific state. `Some` only when `kind == PlanPreview`.
    /// Keeps plan-only fields (buttons, approval, double-click) out of the generic viewer.
    pub plan: Option<PlanViewerExtras>,
    /// Initial scroll range (0-based indices), consumed on the first prepare_layout to center the range in the viewport.
    initial_scroll_range: Option<Range<usize>>,
    /// Optional title override, shown in the title bar instead of the (potentially long) file path. Used for plan previews.
    pub title_override: Option<String>,
    /// Raw markdown content for rebuilding when the display width changes.
    /// `None` for non-markdown viewers.
    markdown_content: Option<String>,
    /// The last `max_table_width` used to build markdown lines.
    /// Compared against the current content width in `prepare_layout` to trigger a rebuild when the viewer is resized.
    last_table_width: Option<usize>,
    /// Last popup width passed to `rebuild_markdown_for_width`.
    /// Same-width paints must not walk the plan body again.
    last_rebuild_width: Option<u16>,
    /// How many times a new width was offered to the markdown rebuild.
    markdown_width_probes: u32,
    /// How many times the markdown body was actually re-parsed.
    markdown_rebuilds: u32,
    /// True while `Event::Resize` is still arriving (event-loop debounce not yet fired).
    /// Overlay body rebuild (markdown parse) is skipped until [`Self::settle_live_resize`].
    live_resize: bool,
    /// Copy of comments last applied via `rebuild_with_comments`, so that a width-triggered rebuild can re-interleave them automatically.
    last_comments: Vec<crate::views::plan_approval_view::PlanComment>,
    /// `(source_lines index to follow, diagram source)` for affordance rows.
    mermaid_after: Vec<(usize, String)>,
    /// When `true`, the viewer uses the full overlay area instead of the 75% centered popup.
    /// Toggled by Ctrl+F.
    pub fullscreen: bool,
}

impl LineViewerState {
    /// Open a file and create the viewer state.
    ///
    /// Returns `None` if the file can't be read.
    pub fn open(path: &Path, element_id: Option<ElementId>) -> Option<Self> {
        let content = std::fs::read_to_string(path).ok()?;
        let source_lines = build_source_lines(path, &content);
        let lines = source_lines
            .iter()
            .cloned()
            .map(|s| PlanViewerItem::Source(Box::new(s)))
            .collect();

        let config = ListPaneConfig {
            follow_enabled: false,
            wrap_toggle_enabled: false,
            search_enabled: true,
            copy_enabled: true,
            show_selection_when_unfocused: true,
            visual_select_enabled: true,
            filter_enabled: false,
            goto_line_enabled: true,
        };
        let list_state = ListPaneState::new_with_config(WrapMode::Wrap, false, config);

        Some(Self {
            kind: LineViewerKind::FilePreview,
            path: path.to_path_buf(),
            lines,
            source_lines,
            list_state,
            element_id,
            in_undo_group: false,
            last_popup_area: None,
            last_modal_area: None,
            close_button_area: None,
            close_hovered: false,
            fullscreen_button_area: None,
            fullscreen_hovered: false,
            plan: None,
            initial_scroll_range: None,
            title_override: None,
            markdown_content: None,
            last_table_width: None,
            last_rebuild_width: None,
            markdown_width_probes: 0,
            markdown_rebuilds: 0,
            live_resize: false,
            last_comments: Vec::new(),
            mermaid_after: Vec::new(),
            fullscreen: false,
        })
    }

    /// Open a file and create the viewer with markdown rendering. Same as `open()` but renders the
    /// content as rich markdown instead of raw syntax-highlighted text. Source-line-based navigation is
    /// preserved.
    pub fn open_markdown(path: &Path, element_id: Option<ElementId>) -> Option<Self> {
        let content = std::fs::read_to_string(path).ok()?;
        Self::open_markdown_content(path.to_path_buf(), content, element_id)
    }

    pub fn open_markdown_content(
        path: impl Into<PathBuf>,
        content: String,
        element_id: Option<ElementId>,
    ) -> Option<Self> {
        if content.trim().is_empty() {
            return None;
        }
        let path = path.into();

        // Defer the actual markdown render to the first `prepare_layout` call, which knows the display width
        // `rebuild_markdown_for_width` will build source_lines with the correct `max_table_width`
        let source_lines = Vec::new();
        let lines = Vec::new();

        let config = ListPaneConfig {
            follow_enabled: false,
            wrap_toggle_enabled: false,
            search_enabled: true,
            copy_enabled: true,
            show_selection_when_unfocused: true,
            visual_select_enabled: true,
            filter_enabled: false,
            goto_line_enabled: true,
        };
        let list_state = ListPaneState::new_with_config(WrapMode::Wrap, false, config);

        Some(Self {
            kind: LineViewerKind::FilePreview,
            path,
            lines,
            source_lines,
            list_state,
            element_id,
            in_undo_group: false,
            last_popup_area: None,
            last_modal_area: None,
            close_button_area: None,
            close_hovered: false,
            fullscreen_button_area: None,
            fullscreen_hovered: false,
            plan: None,
            initial_scroll_range: None,
            title_override: None,
            markdown_content: Some(content),
            last_table_width: None,
            last_rebuild_width: None,
            markdown_width_probes: 0,
            markdown_rebuilds: 0,
            live_resize: false,
            last_comments: Vec::new(),
            mermaid_after: Vec::new(),
            fullscreen: false,
        })
    }

    /// Set initial selection and scroll to a line range (1-based).
    ///
    /// Enters visual mode with the range pre-selected and scrolls so the range is visible (centered if possible).
    pub fn set_initial_selection(&mut self, range: Range<usize>) {
        // Convert 1-based line numbers to 0-based ListPane indices.
        let start_idx = range.start.saturating_sub(1);
        let end_idx = range.end.saturating_sub(1).min(self.lines.len());

        if start_idx < self.lines.len() {
            // Select the start line.
            let Some(start_id) = self.lines.get(start_idx).map(|line| line.stable_id()) else {
                return;
            };
            self.list_state.select_by_id(start_id);

            // Enter visual mode and extend to end line.
            if end_idx > start_idx + 1 {
                self.list_state.enter_visual_mode(&self.lines);
                // Move selection to the end of the range.
                let end_line_idx = (end_idx - 1).min(self.lines.len() - 1);
                if let Some(end_id) = self.lines.get(end_line_idx).map(|line| line.stable_id()) {
                    self.list_state.select_by_id(end_id);
                }
            }

            // Store the range for scroll centering on first render.
            self.initial_scroll_range = Some(start_idx..end_idx);
        }
    }

    /// SIGWINCH path: skip overlay markdown rebuild until the size settles.
    /// A dragged window fires a stream of widths; re-parsing the plan body on each one hitches.
    pub fn note_live_resize(&mut self) {
        self.live_resize = true;
    }

    /// Debounce fired, or a non-resize input arrived. The next [`Self::prepare_layout`] rebuilds
    /// at the pending width (one wrap, not one per SIGWINCH).
    pub fn settle_live_resize(&mut self) {
        self.live_resize = false;
    }

    #[cfg(test)]
    pub(crate) fn live_resize_for_test(&self) -> bool {
        self.live_resize
    }

    /// Rebuild markdown items when the available content width changes. Recomputes `max_table_width`
    /// from the ListPane's content width (total width minus line-number prefix). Markdown then
    /// re-renders with constrained tables so box-drawing borders aren't word-wrapped.
    fn rebuild_markdown_for_width(&mut self, width: u16) {
        let Some(ref content) = self.markdown_content else {
            return;
        };
        // Same-width paints (every keystroke) must not walk the plan body.
        if self.last_rebuild_width == Some(width) {
            return;
        }

        // Live resize: keep the last wrapped body. Chrome still follows the new popup size.
        if self.live_resize && self.last_rebuild_width.is_some() {
            return;
        }

        self.markdown_width_probes = self.markdown_width_probes.saturating_add(1);

        let prefix_width = digit_count(source_line_count(content).max(1)) + 1;
        let scrollbar_width = SCROLLBAR_TOTAL_COLS as usize; // gap and track
        let content_width = (width as usize)
            .saturating_sub(prefix_width)
            .saturating_sub(scrollbar_width);

        if self.last_table_width == Some(content_width) {
            self.last_rebuild_width = Some(width);
            return;
        }
        self.last_table_width = Some(content_width);
        self.last_rebuild_width = Some(width);
        self.markdown_rebuilds = self.markdown_rebuilds.saturating_add(1);

        let built = build_markdown_lines(content, Some(content_width));
        self.source_lines = built.source_lines;
        self.mermaid_after = built.mermaid_after;

        if self.last_comments.is_empty() && self.mermaid_after.is_empty() {
            self.lines = self
                .source_lines
                .iter()
                .cloned()
                .map(|s| PlanViewerItem::Source(Box::new(s)))
                .collect();
        } else {
            let comments = self.last_comments.clone();
            self.interleave_comments(&comments);
        }
    }

    /// Screen rects for visible Mermaid affordance rows (for paint + hit-testing).
    pub fn diagram_affordance_placements(
        &self,
        content_area: Rect,
    ) -> Vec<DiagramAffordancePlacement> {
        if content_area.width == 0 || content_area.height == 0 {
            return Vec::new();
        }

        let scroll = self.list_state.scroll_offset();
        let layout = self.list_state.layout();
        let visible = self.list_state.visible_range();
        if visible.is_empty() {
            return Vec::new();
        }
        let first_vi = visible.start;
        let skip_first = self.list_state.first_item_skip_rows();
        let mut placements = Vec::new();

        for vi in visible {
            let pi = self.list_state.to_physical(vi);
            let Some(PlanViewerItem::MermaidAffordance(m)) = self.lines.get(pi) else {
                continue;
            };
            let item_h = layout.item_height(vi);
            let skip = if vi == first_vi { skip_first } else { 0 };
            if skip >= item_h {
                continue;
            }
            // Align with list-pane layout: first visible item may be top-clipped.
            let screen_y_offset = layout
                .virtual_y(vi)
                .saturating_sub(scroll)
                .saturating_add(skip as usize);
            if screen_y_offset >= content_area.height as usize {
                continue;
            }
            let prefix_w = m.prefix_width();
            let text_w = content_area
                .width
                .saturating_sub(prefix_w)
                .saturating_sub(SCROLLBAR_TOTAL_COLS);
            if text_w == 0 {
                continue;
            }
            placements.push(DiagramAffordancePlacement {
                screen_rect: Rect {
                    x: content_area.x.saturating_add(prefix_w),
                    y: content_area.y.saturating_add(screen_y_offset as u16),
                    width: text_w,
                    height: 1,
                },
                source: m.source.clone(),
            });
        }
        placements
    }

    #[cfg(test)]
    pub(crate) fn markdown_content_for_test(&self) -> Option<&str> {
        self.markdown_content.as_deref()
    }

    /// Returns the raw markdown content for feedback formatting.
    pub fn markdown_content_for_feedback(&self) -> Option<String> {
        self.markdown_content.clone()
    }

    /// Mutable access to plan-specific extras, initializing if needed.
    pub fn plan_mut(&mut self) -> &mut PlanViewerExtras {
        self.plan.get_or_insert_with(PlanViewerExtras::default)
    }

    /// Read-only access to plan-specific extras.
    pub fn plan_ref(&self) -> Option<&PlanViewerExtras> {
        self.plan.as_ref()
    }

    pub fn feedback_active(&self) -> bool {
        self.plan.as_ref().is_some_and(|p| p.feedback_active)
    }

    /// Hit-test for the painted pane including the top border where copy,
    /// fullscreen, and close live. `last_modal_area` is the inner content.
    pub fn frame_contains_point(&self, col: u16, row: u16) -> bool {
        let Some(inner) = self.last_modal_area else {
            return false;
        };
        let frame = Rect {
            x: inner.x.saturating_sub(1),
            y: inner.y.saturating_sub(1),
            width: inner.width.saturating_add(2),
            height: inner.height.saturating_add(2),
        };
        frame.contains((col, row).into())
    }

    /// Soft plan review: right-side pane, not the 75% centered overlay.
    pub fn is_soft_plan_side_pane(&self) -> bool {
        self.kind == LineViewerKind::PlanPreview && !self.fullscreen
    }

    /// Width of the right-side soft plan pane.
    ///
    /// Below 200 columns the pane is the full draw, including 100, 120,
    /// and 160. At 200 columns and above the pane is about half (200
    /// returns 100), at least 24 columns, leaving 16 columns on the left.
    pub fn soft_plan_pane_width(full_width: u16) -> u16 {
        if full_width < 200 {
            return full_width;
        }
        let half = full_width / 2;
        let min = 24.min(full_width);
        let leave_left = 16.min(full_width.saturating_sub(min));
        half.max(min).min(full_width.saturating_sub(leave_left))
    }

    /// Column pad between the soft-plan frame and the text.
    ///
    /// Padding only. It must not slice the heading or the body.
    /// `Proposed plan.` stays `Proposed plan.`; the first five characters stay.
    const SOFT_PLAN_TEXT_INSET: u16 = 5;

    /// Whether the plan modal should render the action-button footer.
    /// True for plan-approval and casual plan preview (not plain file preview).
    pub fn show_footer(&self) -> bool {
        self.plan
            .as_ref()
            .is_some_and(|p| p.feedback_active || p.show_action_buttons)
    }

    pub fn source_line_at_screen_row(&self, row: u16, content_area: Rect) -> Option<usize> {
        self.item_at_screen_row(row, content_area)?.line_number()
    }

    pub fn comment_id_at_screen_row(&self, row: u16, content_area: Rect) -> Option<u64> {
        self.item_at_screen_row(row, content_area)?.comment_id()
    }

    fn item_at_screen_row(&self, row: u16, content_area: Rect) -> Option<&PlanViewerItem> {
        if row < content_area.y || row >= content_area.y + content_area.height {
            return None;
        }
        let ry = (row - content_area.y) as usize;
        let vy = self.list_state.scroll_offset() + ry;
        let vi = self.list_state.layout().item_at_y(vy)?;
        let pi = self.list_state.to_physical(vi);
        self.lines.get(pi)
    }

    pub fn selected_comment_id(&self) -> Option<u64> {
        let vi = self.list_state.selected_index()?;
        let pi = self.list_state.to_physical(vi);
        self.lines.get(pi)?.comment_id()
    }

    /// The comment whose `[✗]` button, as drawn in the last render, contains the given screen position.
    pub fn comment_close_button_at(&self, col: u16, row: u16) -> Option<u64> {
        self.plan_ref()?
            .comment_close_areas
            .iter()
            .find(|(_, area)| area.contains((col, row).into()))
            .map(|&(id, _)| id)
    }

    /// Prepare the layout for rendering (must be called each frame).
    pub fn prepare_layout(&mut self, width: u16, height: u16) {
        self.rebuild_markdown_for_width(width);
        self.list_state.prepare_layout(&self.lines, width, height);

        // On the first render with an initial range, center the range in the viewport
        // Consumed once so subsequent navigation is normal
        if let Some(range) = self.initial_scroll_range.take() {
            let vp = height as usize;
            let total = self.lines.len();
            let pad = 3usize; // inner padding (lines of context above/below)

            if total <= vp {
                // Entire file fits, so no scrolling is needed
            } else {
                let range_len = range.end.saturating_sub(range.start);
                let offset = if range_len + pad * 2 <= vp {
                    // Range fits with padding: center it
                    let center = range.start + range_len / 2;
                    center.saturating_sub(vp / 2)
                } else {
                    // Range larger than viewport: put the start near the top with padding
                    range.start.saturating_sub(pad)
                };
                // Clamp to valid range.
                let max_offset = total.saturating_sub(vp);
                self.list_state.set_scroll_offset(offset.min(max_offset));
            }
        }
    }

    /// Rebuild `self.lines` from source lines and comments. Comments are inserted after the last source
    /// line in their range. Item IDs for comments use a high base offset to avoid colliding with source
    /// line IDs.
    pub fn rebuild_with_comments(
        &mut self,
        comments: &[crate::views::plan_approval_view::PlanComment],
    ) {
        self.last_comments = comments.to_vec();
        self.interleave_comments(comments);
        // Item count/content changed: force the list pane to recompute wrapping heights on the next render frame
        self.list_state.invalidate_layout();
    }

    /// Interleave source lines with Mermaid affordance rows and comments without updating `last_comments`.
    ///
    /// `mermaid_after` is document-ordered; affordances sit under the diagram art, before any comments on the same source line.
    fn interleave_comments(&mut self, comments: &[crate::views::plan_approval_view::PlanComment]) {
        let max_digits = digit_count(
            self.source_lines
                .last()
                .map(|s| s.line_number)
                .unwrap_or(1)
                .max(1),
        );

        let mut sorted: Vec<_> = comments.iter().collect();
        sorted.sort_by_key(|c| c.line_range.end);

        let mut commented_lines = std::collections::HashSet::new();
        for c in comments {
            for ln in c.line_range.clone() {
                commented_lines.insert(ln);
            }
        }

        let mut items: Vec<PlanViewerItem> = Vec::new();
        let mut comment_idx = 0;
        let comment_id_base: u64 = 1_000_000;
        let mut mermaid_i = 0usize;

        for (src_idx, src) in self.source_lines.iter().enumerate() {
            let ln = src.line_number;
            let mut src = src.clone();
            src.commented = commented_lines.contains(&ln);
            items.push(PlanViewerItem::Source(Box::new(src)));

            while mermaid_i < self.mermaid_after.len()
                && self
                    .mermaid_after
                    .get(mermaid_i)
                    .is_some_and(|m| m.0 == src_idx)
            {
                let Some(diagram) = self.mermaid_after.get(mermaid_i).map(|m| m.1.clone()) else {
                    break;
                };
                items.push(PlanViewerItem::MermaidAffordance(
                    MermaidAffordanceLine::new(
                        MERMAID_AFFORDANCE_ID_BASE + mermaid_i as u64,
                        diagram,
                        max_digits,
                    ),
                ));
                mermaid_i += 1;
            }

            while comment_idx < sorted.len()
                && sorted
                    .get(comment_idx)
                    .is_some_and(|c| c.line_range.end == ln + 1)
            {
                let Some(c) = sorted.get(comment_idx).copied() else {
                    break;
                };
                let item_id = comment_id_base + c.id;
                items.push(PlanViewerItem::Comment(CommentLine::new(
                    c.id,
                    item_id,
                    &c.line_range,
                    c.text.clone(),
                    max_digits,
                )));
                comment_idx += 1;
            }
        }

        for c in sorted.get(comment_idx..).unwrap_or(&[]) {
            let item_id = comment_id_base + c.id;
            items.push(PlanViewerItem::Comment(CommentLine::new(
                c.id,
                item_id,
                &c.line_range,
                c.text.clone(),
                max_digits,
            )));
        }

        self.lines = items;
    }

    /// Get the selected line range (1-based, inclusive).
    ///
    /// Returns a single line if no visual selection, or the visual range.
    pub fn selected_line_range(&self) -> Option<Range<usize>> {
        if let Some(range) = self.list_state.multi_range() {
            // Scan forward from start to find first source line.
            let start = (range.start..range.end).find_map(|i| self.lines.get(i)?.line_number())?;
            // Scan backward from end to find last source line.
            let end = (range.start..range.end)
                .rev()
                .find_map(|i| self.lines.get(i)?.line_number())?;
            Some(start..end + 1)
        } else {
            let idx = self.list_state.selected_index()?;
            let ln = self.lines.get(idx)?.line_number()?;
            Some(ln..ln + 1)
        }
    }

    /// Format the line range as a suffix string (e.g., `:10` or `:10-12`).
    pub fn line_range_suffix(&self) -> Option<String> {
        let range = self.selected_line_range()?;
        if range.len() == 1 {
            Some(format!(":{}", range.start))
        } else {
            Some(format!(":{}-{}", range.start, range.end - 1))
        }
    }

    /// ListPane style matching the pager's visual language.
    pub fn list_pane_style() -> ListPaneStyle {
        let theme = Theme::current();
        ListPaneStyle {
            input_bar_bg: theme.bg_dark,
            input_bar_prompt_fg: theme.command,
            scrollbar_bg: theme.bg_dark,
            scrollbar_fg: theme.gray_dim,
            uniform_visual_bg: true,
            ..ListPaneStyle::default()
        }
    }
}

/// Build syntax-highlighted source lines from file content.
fn build_source_lines(path: &Path, content: &str) -> Vec<SourceLine> {
    let syntect = get_syntect();
    let mut highlighter = syntect.highlight_lines_by_file_path(path);

    // Split preserving all lines including trailing empty ones.
    // `split('\n')` keeps trailing empty strings unlike `.lines()`.
    let raw_lines: Vec<&str> = content.split('\n').collect();
    // If the file ends with a newline, remove the trailing empty split artifact.
    let line_count = if content.ends_with('\n') && raw_lines.last() == Some(&"") {
        raw_lines.len() - 1
    } else {
        raw_lines.len()
    };
    let max_digits = digit_count(line_count.max(1));

    raw_lines
        .iter()
        .take(line_count)
        .enumerate()
        .map(|(i, text)| {
            let line_number = i + 1;
            // Feed every line, blank ones included, through the highlighter so its parse state stays in sync
            // Skipping blanks corrupts constructs that span multiple lines (block comments, multi-line strings)
            let styled_line = match highlighter.as_mut() {
                Some(hl) => highlight_to_ratatui_line(hl, text, &syntect.syntax_set),
                None if text.is_empty() => Line::from(" ".to_owned()),
                None => Line::from((*text).to_owned()),
            };
            SourceLine::new(line_number, styled_line, (*text).to_owned(), max_digits)
        })
        .collect()
}

/// Count source lines the way `str::split('\n')` does, not counting a final trailing newline.
fn source_line_count(content: &str) -> usize {
    let count = content.split('\n').count();
    if content.ends_with('\n') {
        count - 1
    } else {
        count
    }
}

struct BuiltMarkdownLines {
    source_lines: Vec<SourceLine>,
    /// Document-ordered `(source_lines index to follow, diagram source)`.
    mermaid_after: Vec<(usize, String)>,
}

/// Build markdown-rendered source lines from file content.
fn build_markdown_lines(content: &str, max_table_width: Option<usize>) -> BuiltMarkdownLines {
    let md = MarkdownContent::new_source_faithful(content, max_table_width);
    let pre_wrap = md.pre_wrap_lines();
    let source_map = md.line_source_map();
    let mermaid = md.mermaid_content();
    let mermaid_ranges = md.mermaid_block_ranges();

    // Background colors come from each line's style (set by the renderer for code blocks etc.)
    // pre_wrap_lines() returns owned Lines that carry their style including bg
    let line_bgs: Vec<Option<Color>> = pre_wrap.iter().map(|line| line.style.bg).collect();

    // Split source text into raw lines for plain_text / search.
    let raw_lines: Vec<&str> = content.split('\n').collect();
    let slc = source_line_count(content);
    let max_digits = digit_count(slc.max(1));

    // Group by source line; track which group each pre-wrap line lands in.
    let mut groups: Vec<(usize, Vec<Line<'static>>, Vec<Option<Color>>)> = Vec::new();
    let mut prewrap_to_group: Vec<usize> = Vec::with_capacity(pre_wrap.len());
    for (rendered_idx, rendered_line) in pre_wrap.into_iter().enumerate() {
        let src_line = source_map.get(rendered_idx).copied().unwrap_or(0);
        let bg = line_bgs.get(rendered_idx).copied().flatten();
        if let Some(last) = groups.last_mut()
            && last.0 == src_line
        {
            last.1.push(rendered_line);
            last.2.push(bg);
            prewrap_to_group.push(groups.len() - 1);
            continue;
        }
        groups.push((src_line, vec![rendered_line], vec![bg]));
        prewrap_to_group.push(groups.len() - 1);
    }

    // Maps group index to source_lines index after blank-line injection
    let mut group_to_source_idx: Vec<usize> = Vec::with_capacity(groups.len());
    let mut source_lines = Vec::new();
    let mut next_item_id = 0u64;
    let mut next_blank_src = 0usize;

    for (src_line_0based, rendered_lines, rendered_bgs) in groups {
        for blank_src in next_blank_src..src_line_0based.min(slc) {
            if raw_lines
                .get(blank_src)
                .is_some_and(|line| line.trim().is_empty())
            {
                source_lines.push(SourceLine::new_markdown(
                    next_item_id,
                    blank_src + 1,
                    vec![Line::default()],
                    vec![None],
                    raw_lines.get(blank_src).unwrap_or(&"").to_string(),
                    max_digits,
                ));
                next_item_id += 1;
            }
        }

        group_to_source_idx.push(source_lines.len());
        source_lines.push(SourceLine::new_markdown(
            next_item_id,
            src_line_0based + 1,
            rendered_lines,
            rendered_bgs,
            raw_lines.get(src_line_0based).unwrap_or(&"").to_string(),
            max_digits,
        ));
        next_item_id += 1;
        next_blank_src = next_blank_src.max(src_line_0based.saturating_add(1));
    }

    for blank_src in next_blank_src..slc {
        if raw_lines
            .get(blank_src)
            .is_some_and(|line| line.trim().is_empty())
        {
            source_lines.push(SourceLine::new_markdown(
                next_item_id,
                blank_src + 1,
                vec![Line::default()],
                vec![None],
                raw_lines.get(blank_src).unwrap_or(&"").to_string(),
                max_digits,
            ));
            next_item_id += 1;
        }
    }

    let show_affordances = mermaid_display(crate::appearance::cache::load_render_mermaid())
        == MermaidDisplay::Affordances;
    let mut mermaid_after = Vec::new();
    if show_affordances {
        for (i, range) in mermaid_ranges.iter().enumerate() {
            if range.is_empty() {
                continue;
            }
            let Some(&group_idx) = prewrap_to_group.get(range.end - 1) else {
                continue;
            };
            let Some(&src_idx) = group_to_source_idx.get(group_idx) else {
                continue;
            };
            let Some(source) = mermaid.source(i) else {
                continue;
            };
            mermaid_after.push((src_idx, source.to_owned()));
        }
    }

    BuiltMarkdownLines {
        source_lines,
        mermaid_after,
    }
}

/// Convert syntect highlighting output to a ratatui Line.
fn highlight_to_ratatui_line(
    hl: &mut HighlightLines<'_>,
    text: &str,
    syntax_set: &syntect::parsing::SyntaxSet,
) -> Line<'static> {
    // syntect needs the trailing newline to recognize line-spanning constructs.
    // Feed it, then strip the newline back out of the rendered spans.
    let with_newline = format!("{text}\n");
    let highlighted = match hl.highlight_line(&with_newline, syntax_set) {
        Ok(h) => h,
        Err(_) if text.is_empty() => return Line::from(" ".to_owned()),
        Err(_) => return Line::from(text.to_owned()),
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    for (style, segment) in highlighted {
        let mut piece = segment.to_owned();
        while piece.ends_with('\n') || piece.ends_with('\r') {
            piece.pop();
        }
        if piece.is_empty() {
            continue;
        }
        // Shared path: polarity-safe under the terminal-native lock, else normal theme quantize (see xai_grok_pager_render::syntax)
        let fg = crate::syntax::syntect_rgb_to_fg(
            style.foreground.r,
            style.foreground.g,
            style.foreground.b,
        );
        spans.push(Span::styled(piece, Style::default().fg(fg)));
    }

    if spans.is_empty() {
        return Line::from(" ".to_owned());
    }
    Line::from(spans)
}

/// Count digits in a number (for line number padding).
fn digit_count(n: usize) -> usize {
    if n == 0 {
        1
    } else {
        ((n as f64).log10().floor() as usize) + 1
    }
}

/// Band for the active commenting / gutter-drag line range: a subtle 15% `accent_plan` tint over the canvas on RGB themes.
/// Profile palettes (terminal theme, Reset canvas) cannot express a dim yellow tint, so the band is the solid named `accent_plan` with forced Black text — readable on both polarities.
fn commenting_band(theme: &Theme) -> (Color, Option<Color>) {
    match crate::render::color::blend_color(theme.bg_base, theme.accent_plan, 0.15) {
        Some(tint) => (tint, None),
        None => (theme.accent_plan, Some(Color::Black)),
    }
}

/// Build a single review-footer shortcut button styled to match the shortcut hints in `modal_window::render_modal_shortcuts`.
/// The style is a bold key in the primary text color and a dim label, with a hover-highlighted background.
#[cfg(test)]
fn build_shortcut_button<'a>(
    key: char,
    rest: &str,
    hovered: bool,
    theme: &crate::theme::Theme,
) -> Vec<Span<'a>> {
    let bg = if hovered {
        theme.bg_highlight
    } else {
        theme.bg_base
    };
    let mut key_style = Style::default()
        .fg(theme.text_primary)
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let mut label_style = Style::default().fg(theme.gray).bg(bg);
    // Terminal theme (Reset band slots): the bg_highlight hover underlay is
    // invisible — reverse video carries the cue, as in render_modal_shortcuts.
    if hovered && theme.is_bandless() {
        key_style = key_style.add_modifier(Modifier::REVERSED);
        label_style = label_style.add_modifier(Modifier::REVERSED);
    }
    vec![
        Span::styled(key.to_string(), key_style),
        Span::styled(format!(" {rest}"), label_style),
    ]
}

/// One empty cell between plan-header bracket controls.
const PLAN_HEADER_CONTROL_GAP: u16 = 1;

/// View-plan side-pane frame: `prompt_border_active` (white on DOGE).
///
/// Not the black canvas (`bg_base`) and not neon `gray_dim`. The modal
/// plan frame stays `gray_dim` on the non-side-pane path.
pub(crate) fn soft_plan_frame_fg(theme: &Theme) -> Color {
    theme.prompt_border_active
}

fn is_soft_plan_frame_glyph(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => ('\u{2500}'..='\u{257F}').contains(&ch) || ch == '-' || ch == '|',
        _ => false,
    }
}

fn force_soft_plan_frame(buf: &mut Buffer, area: Rect, fg: Color, bg: Color) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let style = Style::default().fg(fg).bg(bg);
    let right = area.x + area.width - 1;
    let bottom = area.y + area.height - 1;
    let mut paint = |x: u16, y: u16| {
        let glyph = buf
            .cell((x, y))
            .is_some_and(|cell| is_soft_plan_frame_glyph(cell.symbol()));
        if glyph && let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_style(style);
        }
    };
    for x in area.x..area.x + area.width {
        paint(x, area.y);
        if bottom != area.y {
            paint(x, bottom);
        }
    }
    for y in area.y..area.y + area.height {
        paint(area.x, y);
        if right != area.x {
            paint(right, y);
        }
    }
}

fn plan_header_control_style(theme: &Theme, hovered: bool) -> Style {
    if hovered {
        Style::default()
            .fg(theme.text_primary)
            .bg(theme.bg_base)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.gray).bg(theme.bg_base)
    }
}

/// Plan title bar, right to left: `[✗]` `[↗]` `[⧉]` `[⌕]`.
///
/// Each label is 3 columns. One cell sits between them. Close stays on
/// file-backed approval, including when `feedback_active()` is true and
/// the footer is `Approve  Comment  Revise  Exit`.
fn paint_plan_header_controls(
    buf: &mut Buffer,
    popup_area: Rect,
    viewer: &mut LineViewerState,
    theme: &Theme,
) {
    viewer.close_button_area = None;
    viewer.fullscreen_button_area = None;
    if let Some(plan) = viewer.plan.as_mut() {
        plan.copy_button_area = None;
        plan.search_button_area = None;
    }

    let mut end = popup_area
        .x
        .saturating_add(popup_area.width)
        .saturating_sub(2);
    let left_limit = popup_area.x.saturating_add(1);
    let y = popup_area.y;

    let mut place = |label: &'static str, hovered: bool| -> Option<Rect> {
        const W: u16 = 3;
        if end < left_limit.saturating_add(W - 1) {
            return None;
        }
        let x = end.saturating_sub(W - 1);
        if x < left_limit {
            return None;
        }
        buf.set_span(
            x,
            y,
            &Span::styled(label, plan_header_control_style(theme, hovered)),
            W,
        );
        // The cell between bracket controls was a leftover top-rule `─`, so
        // copy read as flat text mushed into search, enlarge, and close.
        if PLAN_HEADER_CONTROL_GAP > 0 {
            let gap_x = x.saturating_sub(PLAN_HEADER_CONTROL_GAP);
            if gap_x >= left_limit && gap_x < x {
                for col in gap_x..x {
                    if let Some(cell) = buf.cell_mut((col, y)) {
                        cell.set_char(' ');
                        cell.set_style(Style::default().bg(theme.bg_base).fg(theme.bg_base));
                    }
                }
            }
        }
        end = x.saturating_sub(1).saturating_sub(PLAN_HEADER_CONTROL_GAP);
        Some(Rect::new(x, y, W, 1))
    };

    let hovered = viewer.close_hovered;
    viewer.close_button_area = place(crate::glyphs::ballot_x_button(), hovered);
    let fs_hovered = viewer.fullscreen_hovered;
    viewer.fullscreen_button_area = place(crate::glyphs::enlarge_button(), fs_hovered);
    let copy_hovered = viewer.plan_ref().is_some_and(|p| p.copy_hovered);
    let search_hovered = viewer.plan_ref().is_some_and(|p| p.search_hovered);
    let copy_area = place(crate::glyphs::copy_button(), copy_hovered);
    let search_area = place(crate::glyphs::search_button(), search_hovered);
    if let Some(plan) = viewer.plan.as_mut() {
        plan.copy_button_area = copy_area;
        plan.search_button_area = search_area;
    }
}

fn visible_plan_line(plain: &str) -> String {
    let trimmed = plain.trim();
    if let Some(rest) = trimmed.strip_prefix('#') {
        rest.trim_start().to_string()
    } else {
        trimmed.to_string()
    }
}

fn squash_plan_text(text: &str) -> String {
    text.split_whitespace().collect()
}

/// True when joined markdown spans dropped part of the source line.
/// Wrapped rows still count. A missing tail does not.
fn markdown_plain_needs_full_paint(lines: &[Line<'_>], plain_text: &str) -> bool {
    let expected = squash_plan_text(&visible_plan_line(plain_text));
    if expected.is_empty() {
        return false;
    }
    let mut rendered = String::new();
    for line in lines {
        for span in &line.spans {
            rendered.push_str(span.content.as_ref());
        }
        rendered.push(' ');
    }
    !squash_plan_text(&rendered).contains(&expected)
}

fn clear_soft_plan_text_row(buf: &mut Buffer, x: u16, y: u16, width: u16, bg: Color) {
    for col in 0..width {
        if let Some(cell) = buf.cell_mut((x.saturating_add(col), y)) {
            cell.set_char(' ');
            cell.set_style(Style::default().bg(bg));
        }
    }
}

fn row_symbols(buf: &Buffer, x: u16, y: u16, width: u16) -> String {
    let mut out = String::new();
    for col in 0..width {
        if let Some(cell) = buf.cell((x.saturating_add(col), y)) {
            out.push_str(cell.symbol());
        }
    }
    out
}

/// True when `painted` shows the tail of `expected` and not its start.
/// `Proposed plan.` covered on the left reads `sed plan.`
fn dropped_left_edge(painted: &str, expected: &str, clip: usize) -> bool {
    if expected.is_empty() || painted.contains(expected) {
        return false;
    }
    let head: String = expected.chars().take(clip).collect();
    if head.is_empty() || painted.contains(&head) {
        return false;
    }
    let tail: String = expected.chars().skip(clip).take(12).collect();
    !tail.is_empty() && painted.contains(&tail)
}

/// Wrapped rows of the item at `screen_y` that sit above the viewport.
///
/// Zero when that row is the item's first wrapped row. A scroll of one row
/// into a wrapped sentence returns 1.
fn wrapped_rows_above_viewport(
    viewer: &LineViewerState,
    content_area: Rect,
    screen_y: u16,
) -> usize {
    if screen_y < content_area.y || screen_y >= content_area.y.saturating_add(content_area.height) {
        return 0;
    }
    let ry = (screen_y - content_area.y) as usize;
    let vy = viewer.list_state.scroll_offset().saturating_add(ry);
    let Some(vi) = viewer.list_state.layout().item_at_y(vy) else {
        return 0;
    };
    vy.saturating_sub(viewer.list_state.layout().virtual_y(vi))
}

/// Text width used when the layout measured this item, capped so the
/// rewrite still stops before the scrollbar.
fn scrolled_wrap_width(viewer: &LineViewerState, prefix_w: u16, text_w: u16) -> u16 {
    viewer
        .list_state
        .layout()
        .cached_width()
        .map(|width| width.saturating_sub(prefix_w).max(1))
        .unwrap_or(text_w)
        .min(text_w)
}

/// Repaint a soft-plan source item whose left edge or tail was sliced.
///
/// The replacement is the full source line, word-wrapped into the text
/// column after the line-number gutter. Every wrapped row is painted, so
/// `tokens.` stays inside the content area. Rows already above the viewport
/// stay there: the rewrite continues at the wrapped row on screen and does
/// not paint the head back onto the first visible row.
fn repair_soft_plan_dropped_left_edge(
    buf: &mut Buffer,
    content_area: Rect,
    viewer: &LineViewerState,
    theme: &Theme,
) {
    if content_area.width == 0 || content_area.height == 0 {
        return;
    }
    let clip = LineViewerState::SOFT_PLAN_TEXT_INSET as usize;
    let mut row = 0u16;
    while row < content_area.height {
        let y = content_area.y.saturating_add(row);
        let Some(PlanViewerItem::Source(source)) = viewer.item_at_screen_row(y, content_area)
        else {
            row = row.saturating_add(1);
            continue;
        };
        let id = source.stable_id();
        let mut rows = 1u16;
        let mut next = row.saturating_add(1);
        while next < content_area.height {
            let ny = content_area.y.saturating_add(next);
            match viewer.item_at_screen_row(ny, content_area) {
                Some(PlanViewerItem::Source(other)) if other.stable_id() == id => {
                    rows = rows.saturating_add(1);
                    next = next.saturating_add(1);
                }
                _ => break,
            }
        }
        let expected = visible_plan_line(&source.plain_text);
        if expected.chars().count() > clip {
            let mut painted = String::new();
            for i in 0..rows {
                let py = content_area.y.saturating_add(row.saturating_add(i));
                painted.push_str(&row_symbols(buf, content_area.x, py, content_area.width));
            }
            let missing_tail = !squash_plan_text(&painted).contains(&squash_plan_text(&expected));
            if dropped_left_edge(&painted, &expected, clip) || missing_tail {
                let prefix_w = source
                    .prefix()
                    .map(|p| crate::views::list_pane::line_display_width(&p))
                    .unwrap_or(0) as u16;
                let text_x = content_area.x.saturating_add(prefix_w);
                // `content_area` is the unsplit list area. When a scrollbar is
                // showing, its gap and track are the last two columns. Stop
                // this rewrite before them. `room` still paints the continuation,
                // so `tokens.` stays in the text columns.
                let bar_cols = if viewer.list_state.scrollbar_area().is_some() {
                    SCROLLBAR_TOTAL_COLS
                } else {
                    0
                };
                let text_w = content_area
                    .width
                    .saturating_sub(prefix_w)
                    .saturating_sub(bar_cols)
                    .max(1);
                // A scroll into this line leaves the head above the viewport.
                // Wrapping at the layout width keeps that same row boundary.
                // Painting from wrap 0 would put the head back on the first
                // visible row, on the right-hand side of the pane.
                let skip = wrapped_rows_above_viewport(viewer, content_area, y);
                let paint_w = if skip == 0 {
                    text_w
                } else {
                    scrolled_wrap_width(viewer, prefix_w, text_w)
                };
                let style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
                let line = Line::from(Span::styled(expected, style));
                let wrapped = word_wrap_line(&line, paint_w as usize);
                let count = if wrapped.is_empty() { 1 } else { wrapped.len() };
                if skip == 0 {
                    // `rows` already includes later rows that still resolve to this
                    // source line. A one-row clip must not drop the continuation.
                    let room = (rows as usize).max(count).min(content_area.height as usize);
                    for i in 0..count.min(room) {
                        let py = content_area.y.saturating_add(row.saturating_add(i as u16));
                        if py >= content_area.y.saturating_add(content_area.height) {
                            break;
                        }
                        clear_soft_plan_text_row(buf, text_x, py, text_w, theme.bg_base);
                        if wrapped.is_empty() {
                            buf.set_line(text_x, py, &line, text_w);
                        } else if let Some(wline) = wrapped.get(i) {
                            buf.set_line(text_x, py, wline, text_w);
                        }
                    }
                } else if skip < count {
                    // Only the rows that still belong to this source line.
                    // `skip` is the wrapped row already on screen.
                    for i in 0..rows as usize {
                        let py = content_area.y.saturating_add(row.saturating_add(i as u16));
                        if py >= content_area.y.saturating_add(content_area.height) {
                            break;
                        }
                        clear_soft_plan_text_row(buf, text_x, py, text_w, theme.bg_base);
                        if let Some(wline) = wrapped.get(skip.saturating_add(i)) {
                            buf.set_line(text_x, py, wline, text_w);
                        }
                    }
                }
            }
        }
        row = row.saturating_add(rows);
    }
}

/// Paint the soft-plan scrollbar again after repair and the footer rule.
///
/// The list paints one track, then a repaired row can clear through that
/// column. This restores one space-or-block column. The footer divider is
/// the row after `content_area`, and this does not cover it.
fn repaint_soft_plan_scrollbar(buf: &mut Buffer, viewer: &LineViewerState, content_area: Rect) {
    let Some(mut track) = viewer.list_state.scrollbar_area() else {
        return;
    };
    let stop = content_area.y.saturating_add(content_area.height);
    if track.y >= stop {
        return;
    }
    track.height = track.height.min(stop.saturating_sub(track.y));
    if track.width == 0 || track.height == 0 {
        return;
    }
    let pane_style = LineViewerState::list_pane_style();
    let total_height = viewer.list_state.total_height();
    let scale = if total_height > u16::MAX as usize {
        (total_height / u16::MAX as usize) + 1
    } else {
        1
    };
    let scaled_total = (total_height / scale) as u16;
    let scaled_offset = (viewer.list_state.scroll_offset() / scale) as u16;
    let track_style = Style::default().bg(pane_style.scrollbar_bg);
    let thumb_style = Style::default()
        .fg(pane_style.scrollbar_fg)
        .bg(pane_style.scrollbar_bg);
    render_scrollbar_styled(
        buf,
        Some(track),
        scaled_total,
        content_area.height,
        scaled_offset,
        track_style,
        thumb_style,
    );
}

/// Text rows inside the note box, not counting the border. A short note
/// stays one line. A longer note grows up to this many lines. Past the cap
/// the tail stays, including the caret and the end of the note.
const PLAN_NOTE_TEXT_ROW_CAP: usize = 4;

fn plan_note_body_width(box_width: u16) -> usize {
    box_width.saturating_sub(2 + crate::glyphs::PROMPT_ARROW_WIDTH) as usize
}

fn plan_note_text_rows(draft: &str, body_width: usize) -> usize {
    let trimmed = draft.trim();
    if trimmed.is_empty() || body_width == 0 {
        return 1;
    }
    trimmed
        .chars()
        .count()
        .div_ceil(body_width.max(1))
        .clamp(1, PLAN_NOTE_TEXT_ROW_CAP)
}

/// Character wrap. Each row is full except the last. Past the cap, keep
/// the tail so the end of the note stays on screen.
fn plan_note_window(note: &str, body_width: usize, text_rows: usize) -> Vec<String> {
    let width = body_width.max(1);
    let chars: Vec<char> = note.chars().collect();
    let mut lines: Vec<String> = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let end = (index + width).min(chars.len());
        let Some(window) = chars.get(index..end) else {
            break;
        };
        lines.push(window.iter().collect());
        index = end;
    }
    if lines.is_empty() {
        return Vec::new();
    }
    if text_rows > 0 && lines.len() > text_rows {
        lines = lines.split_off(lines.len() - text_rows);
    }
    lines
}

/// Prompt input above the approval footer. The footer word `revise` is not
/// this box. An empty draft paints the placeholder on one line. A longer
/// draft grows extra lines up to `PLAN_NOTE_TEXT_ROW_CAP`.
fn paint_plan_revision_prompt(buf: &mut Buffer, area: Rect, draft: &str, theme: &Theme) {
    if area.width < 6 || area.height < 3 {
        return;
    }
    let border = Style::default()
        .fg(theme.prompt_border_active)
        .bg(theme.bg_base);
    let text_style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
    let placeholder_style = Style::default().fg(theme.gray).bg(theme.bg_base);
    let caret_style = Style::default().fg(theme.bg_base).bg(theme.text_primary);
    let left = area.x;
    let right = area.x + area.width - 1;
    let top = area.y;
    let bottom = area.y + area.height - 1;
    let put = |buf: &mut Buffer, x: u16, y: u16, symbol: &str, style: Style| {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol(symbol);
            cell.set_style(style);
        }
    };
    for y in top..=bottom {
        let edge = y == top || y == bottom;
        for x in left..=right {
            let symbol = if edge {
                if x == left {
                    if y == top { "\u{250c}" } else { "\u{2514}" }
                } else if x == right {
                    if y == top { "\u{2510}" } else { "\u{2518}" }
                } else {
                    "\u{2500}"
                }
            } else if x == left || x == right {
                "\u{2502}"
            } else {
                " "
            };
            let style = if edge || x == left || x == right {
                border
            } else {
                text_style
            };
            put(buf, x, y, symbol, style);
        }
    }
    let arrow = crate::glyphs::prompt_arrow();
    let arrow_w = crate::glyphs::PROMPT_ARROW_WIDTH;
    let text_x = left.saturating_add(1);
    let body_x = text_x.saturating_add(arrow_w);
    let body_w = plan_note_body_width(area.width);
    let text_rows = area.height.saturating_sub(2) as usize;
    let trimmed = draft.trim();
    let placeholder = trimmed.is_empty();
    let lines = if placeholder {
        vec!["Type a revision...".to_string()]
    } else {
        plan_note_window(trimmed, body_w, text_rows)
    };
    let first_y = top.saturating_add(1);
    if text_x.saturating_add(arrow_w) < right {
        buf.set_span(text_x, first_y, &Span::styled(arrow, text_style), arrow_w);
    }
    for (index, line) in lines.iter().enumerate() {
        let y = first_y.saturating_add(index as u16);
        if y >= bottom || line.is_empty() || body_w == 0 {
            continue;
        }
        let shown: String = line.chars().take(body_w).collect();
        let style = if placeholder {
            placeholder_style
        } else {
            text_style
        };
        buf.set_string(body_x, y, &shown, style);
    }
    let caret_line = lines.last();
    let caret_index = lines.len().saturating_sub(1);
    let caret_y = first_y.saturating_add(caret_index as u16);
    if caret_y < bottom && body_w > 0 {
        let count = caret_line.map(|line| line.chars().count()).unwrap_or(0);
        let caret_x = if count == 0 {
            body_x
        } else {
            body_x.saturating_add((count.min(body_w) - 1) as u16)
        };
        if caret_x < right
            && let Some(cell) = buf.cell_mut((caret_x, caret_y))
        {
            if count == 0 {
                cell.set_symbol(" ");
            }
            cell.set_style(caret_style);
        }
    }
}

const COMMENT_KEPT_NOTE: &str = "This note is kept. Approve starts the work with it. Revise rewrites the plan from it. Clarify only answers. Comment alone does not start the work.";

/// Comment leaves this sentence on its own rows inside the panel. Those
/// rows hold the sentence and spaces, so the whole sentence stays visible.
fn paint_comment_kept_sentence(buf: &mut Buffer, popup: Rect, content: Rect, theme: &Theme) {
    if content.height < 2 || popup.width < 8 {
        return;
    }
    let style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
    let chars: Vec<char> = COMMENT_KEPT_NOTE.chars().collect();
    let width = popup.width as usize;
    let mut index = 0;
    let mut row_i = 0u16;
    while index < chars.len() && row_i < content.height {
        let y = content.y.saturating_add(row_i);
        let end = (index + width).min(chars.len());
        let Some(window) = chars.get(index..end) else {
            break;
        };
        let line: String = window.iter().collect();
        for x in popup.x..popup.x.saturating_add(popup.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
        buf.set_string(popup.x, y, &line, style);
        index = end;
        row_i = row_i.saturating_add(1);
    }
}

/// Render the line viewer popup. In normal mode, draws a 75% centered panel with dimmed background
/// (modifiers reset). In fullscreen mode (`viewer.fullscreen`), fills the entire overlay area
/// without dimming. Renders the ListPane inside the panel with syntax-highlighted lines.
pub fn render_line_viewer(
    buf: &mut Buffer,
    full_area: Rect,
    viewer: &mut LineViewerState,
    cwd: &Path,
    theme: &Theme,
    comment_count: usize,
) {
    // Compute the popup area. In enlarge (fullscreen) mode it nearly fills the overlay, leaving 1 row
    // of top and 2 cols of side padding so it doesn't crowd the edges. The caller already excludes the
    // prompt and turn_status from `full_area`. In normal mode it sits in a 75% centered popup.
    let (popup_area, should_dim) = if viewer.fullscreen {
        const TOP_PAD: u16 = 1;
        const SIDE_PAD: u16 = 2;
        let pad_w = SIDE_PAD.saturating_mul(2);
        let popup_x = full_area.x + SIDE_PAD.min(full_area.width);
        let popup_y = full_area.y + TOP_PAD.min(full_area.height);
        let popup_w = full_area.width.saturating_sub(pad_w);
        let popup_h = full_area.height.saturating_sub(TOP_PAD);
        (Rect::new(popup_x, popup_y, popup_w, popup_h), false)
    } else if viewer.is_soft_plan_side_pane() {
        let pane_w = LineViewerState::soft_plan_pane_width(full_area.width);
        let popup_x = full_area.x + full_area.width.saturating_sub(pane_w);
        (
            Rect::new(popup_x, full_area.y, pane_w, full_area.height),
            false,
        )
    } else {
        let popup_width = (full_area.width as f32 * 0.75) as u16;
        let popup_height = (full_area.height as f32 * 0.75) as u16;
        let popup_x = full_area.x + (full_area.width.saturating_sub(popup_width)) / 2;
        let popup_y = full_area.y + (full_area.height.saturating_sub(popup_height)) / 2;
        (Rect::new(popup_x, popup_y, popup_width, popup_height), true)
    };

    // Plan modes (both review and casual) reserve 2 extra rows inside the frame for the divider and action-button footer
    // They therefore need a slightly taller minimum than ordinary file previews
    let min_height: u16 = if viewer.show_footer() { 7 } else { 5 };
    if popup_area.width < 10 || popup_area.height < min_height {
        if let Some(plan) = viewer.plan.as_mut() {
            plan.revision_prompt_area = None;
        }
        viewer.last_popup_area = None;
        viewer.last_modal_area = None;
        return;
    }

    // 1. Dim the entire screen behind the popup (skip when fullscreen).
    if should_dim {
        dim_area(buf, full_area, theme.bg_base, 0.5);
    }

    // 2. Clear the popup area.
    ratatui::widgets::Clear.render(popup_area, buf);
    buf.set_style(
        popup_area,
        Style::default().fg(theme.text_primary).bg(theme.bg_base),
    );

    // 3. Draw border. The view-plan side pane uses `prompt_border_active`
    // (white on DOGE). Modal and other viewers stay `gray_dim`.
    let frame_fg = if viewer.is_soft_plan_side_pane() {
        soft_plan_frame_fg(theme)
    } else {
        theme.gray_dim
    };
    let border = ratatui::widgets::Block::default()
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(frame_fg))
        .style(Style::default().bg(theme.bg_base));
    let inner = border.inner(popup_area);
    border.render(popup_area, buf);
    if viewer.is_soft_plan_side_pane() {
        // Block style merge can leave another fg on the stroke. Force the
        // side-pane frame color onto the glyphs. The cell background stays
        // the canvas.
        force_soft_plan_frame(buf, popup_area, frame_fg, theme.bg_base);
    }

    // Plan modes reserve 2 rows at the bottom of `inner` for the divider and action-button row
    // (rendered in step 8 below). Comment paints a note box above that
    // footer. Revise does not: planning uses the L1 composer. Idle Preview
    // (four CTAs) does not reserve this box. A short note is three rows.
    // A longer note grows up to four text lines so the footer stays.
    let show_revision_prompt = viewer.kind == LineViewerKind::PlanPreview
        && viewer.show_footer()
        && inner.height >= 9
        && viewer.plan_ref().is_some_and(|plan| {
            plan.show_revision_prompt && plan.selected_cta == Some(SelectedPlanCta::Comment)
        });
    let revision_prompt_rows: u16 = if show_revision_prompt {
        let prompt_width = if viewer.is_soft_plan_side_pane() {
            inner.width.saturating_sub(SCROLLBAR_TOTAL_COLS)
        } else {
            inner.width
        };
        let body_width = plan_note_body_width(prompt_width);
        let draft = viewer
            .plan_ref()
            .map(|plan| plan.revision_prompt_text.as_str())
            .unwrap_or("");
        let text_rows = plan_note_text_rows(draft, body_width);
        let wanted = (text_rows as u16).saturating_add(2);
        let max_box = inner
            .height
            .saturating_sub(3)
            .min(2 + PLAN_NOTE_TEXT_ROW_CAP as u16);
        wanted.min(max_box).max(3)
    } else {
        0
    };
    let footer_rows: u16 = if viewer.show_footer() {
        2 + revision_prompt_rows
    } else {
        0
    };
    let mut content_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height.saturating_sub(footer_rows),
    };
    // Soft plan text sits inside the frame so the left border cannot cover
    // the first characters, and the body wraps in the width that remains.
    if viewer.is_soft_plan_side_pane() {
        let inset = LineViewerState::SOFT_PLAN_TEXT_INSET.min(content_area.width.saturating_sub(8));
        content_area.x = content_area.x.saturating_add(inset);
        content_area.width = content_area.width.saturating_sub(inset);
    }

    // 4. Prepare layout (resolves selection index for title + rendering).
    // Subtract the scrollbar before measuring so a long plan line wraps and
    // scrolls instead of being clipped on one row.
    let layout_width = content_area
        .width
        .saturating_sub(SCROLLBAR_TOTAL_COLS)
        .max(1);
    viewer.prepare_layout(layout_width, content_area.height);

    // 5. Title bar: styled file path and line range.
    //    Only show the line range when visual selection is active
    //    When title_override is set (e.g. plan preview), use that instead of the full file path to avoid overflow.
    if inner.width > 4 {
        let rel_path = viewer.path.strip_prefix(cwd).unwrap_or(&viewer.path);
        let rel_path_str = viewer
            .title_override
            .as_deref()
            .unwrap_or_else(|| rel_path.to_str().unwrap_or(""))
            .to_string();
        let line_range = if viewer.list_state.visual_mode {
            viewer.line_range_suffix().map(|s| {
                // Strip the leading ':'; styled_file_ref adds its own
                s.strip_prefix(':').unwrap_or(&s).to_owned()
            })
        } else {
            None
        };

        let mut title = super::styled_file_ref(
            &rel_path_str,
            line_range.as_deref(),
            theme,
            false, // no @ prefix in viewer title
        );
        // Add bg to all spans (title sits on the border).
        for span in &mut title.spans {
            span.style = span.style.bg(theme.bg_base);
        }

        // Wrap with `─ ... ─` decorations to match other modals (see modal_window.rs:341-346) and left-align flush with the top-left corner.
        // Soft plan uses the same frame color so the top rule is not a cyan stroke.
        let deco = Style::default().fg(frame_fg).bg(theme.bg_base);
        title.spans.insert(0, Span::styled("\u{2500} ", deco));
        title.spans.push(Span::styled(" \u{2500}", deco));

        let title_width = title.width() as u16;
        let title_inset = if viewer.is_soft_plan_side_pane() {
            LineViewerState::SOFT_PLAN_TEXT_INSET
        } else {
            0
        };
        // Stop the top rule before search. Otherwise it runs through the
        // gap cells and the bracket controls read as one flat string.
        let header_reserve = if viewer.kind == LineViewerKind::PlanPreview {
            // Search, copy, enlarge, and close. Close stays while feedback
            // is active, so the title must stop before all four.
            let controls: u16 = 4;
            let gaps = controls.saturating_sub(1);
            controls
                .saturating_mul(3)
                .saturating_add(gaps)
                .saturating_add(2)
        } else {
            0
        };
        let title_x = popup_area.x.saturating_add(1).saturating_add(title_inset);
        let max_title_width = popup_area
            .width
            .saturating_sub(2)
            .saturating_sub(title_inset)
            .saturating_sub(header_reserve);
        buf.set_line(
            title_x,
            popup_area.y,
            &title,
            title_width.min(max_title_width),
        );
    }

    // Action buttons on the top border, right-aligned. Plan preview uses
    // four equal bracket controls with a one-cell gap, including while
    // file-backed approval shows `Approve  Comment  Revise  Exit`.
    // Other viewers keep the close and enlarge pair and omit close while
    // feedback is active.
    if viewer.kind == LineViewerKind::PlanPreview {
        paint_plan_header_controls(buf, popup_area, viewer, theme);
    } else {
        if let Some(plan) = viewer.plan.as_mut() {
            plan.copy_button_area = None;
            plan.search_button_area = None;
        }
        let mut right_edge = popup_area.x + popup_area.width - 1;

        if !viewer.feedback_active() {
            let close_text = crate::glyphs::ballot_x(); // ✗ (ASCII on legacy ConHost)
            // Label is `[✗] ` (trailing space, no leading space)
            // The fullscreen button's label has no trailing space when the close is visible, so the two buttons abut flush as `[↗][✗]`
            // They tuck under the top-right corner with one space inside the frame on each side: ` [↗][✗] `
            let close_w: u16 = 4; // "[✗] "
            if popup_area.width > close_w + 2 {
                let close_x = right_edge - close_w;
                let close_style = if viewer.close_hovered {
                    Style::default()
                        .fg(theme.text_primary)
                        .bg(theme.bg_base)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.gray).bg(theme.bg_base)
                };
                let close_span = Span::styled(format!("[{close_text}] "), close_style);
                buf.set_span(close_x, popup_area.y, &close_span, close_w);
                viewer.close_button_area = Some(Rect::new(close_x, popup_area.y, close_w, 1));
                right_edge = close_x;
            } else {
                viewer.close_button_area = None;
            }
        } else {
            viewer.close_button_area = None;
        }

        // Fullscreen toggle button. The icon stays constant regardless of current state: the button is a
        // toggle, not a status indicator. When the close is hidden (plan-review mode) the fullscreen keeps
        // its trailing space so it doesn't crowd the corner `╮`.
        let fs_icon = crate::glyphs::enlarge(); // ↗ (ASCII on legacy ConHost)
        let close_visible = viewer.close_button_area.is_some();
        let (fs_label, fs_w): (String, u16) = if close_visible {
            (format!(" [{fs_icon}]"), 4)
        } else {
            (format!(" [{fs_icon}] "), 5)
        };
        if right_edge > popup_area.x + fs_w + 2 {
            let fs_x = right_edge - fs_w;
            let fs_style = if viewer.fullscreen_hovered {
                Style::default()
                    .fg(theme.text_primary)
                    .bg(theme.bg_base)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.gray).bg(theme.bg_base)
            };
            let fs_span = Span::styled(fs_label, fs_style);
            buf.set_span(fs_x, popup_area.y, &fs_span, fs_w);
            viewer.fullscreen_button_area = Some(Rect::new(fs_x, popup_area.y, fs_w, 1));
        } else {
            viewer.fullscreen_button_area = None;
        }
    }

    // The legacy top-border "send" button is gone; both plan-approval and casual modes now render the send action in the modal footer
    // Clear stale hit-rects so mouse handlers don't act on positions from a previous render
    if let Some(plan) = viewer.plan.as_mut() {
        plan.send_button_area = None;
        plan.questions_button_area = None;
        plan.approve_button_area = None;
        plan.approve_notes_button_area = None;
        plan.comment_button_area = None;
        plan.abandon_button_area = None;
    }

    // Render ListPane.
    let style = LineViewerState::list_pane_style();

    let pane = ListPane::new(&viewer.lines).focused(true).style(style);
    StatefulWidget::render(pane, content_area, buf, &mut viewer.list_state);

    // Cache the list-rendered area (for ListPane mouse dispatch)
    // Also cache the full modal area inside the border, for the click-outside check that decides whether to close the modal
    viewer.last_popup_area = Some(content_area);
    viewer.last_modal_area = Some(inner);

    // 7a. Per-comment `[✗]` delete buttons.
    render_comment_close_buttons(buf, content_area, viewer, theme);

    // 7b. Line range highlight: active drag or commenting range.
    if let Some(plan) = viewer.plan_ref() {
        let highlight_range =
            if let (Some(start), Some(end)) = (plan.gutter_drag_start, plan.gutter_drag_end) {
                if start != end {
                    Some((start.min(end), start.max(end)))
                } else {
                    None
                }
            } else {
                plan.active_commenting_range
                    .as_ref()
                    .map(|r| (r.start, r.end.saturating_sub(1)))
            };
        if let Some((lo, hi)) = highlight_range {
            let (blend_bg, fg_override) = commenting_band(theme);
            // Stop the highlight one column before the scrollbar
            // The gap and track stay readable instead of being tinted by the comment-range overlay
            let highlight_width = content_area.width.saturating_sub(SCROLLBAR_TOTAL_COLS);
            for row in content_area.y..content_area.y + content_area.height {
                if let Some(ln) = viewer.source_line_at_screen_row(row, content_area)
                    && ln >= lo
                    && ln <= hi
                {
                    let row_rect = Rect::new(content_area.x, row, highlight_width, 1);
                    buf.set_style(row_rect, Style::default().bg(blend_bg));
                    if let Some(fg) = fg_override {
                        crate::render::color::force_area_fg(buf, row_rect, fg);
                    }
                }
            }
        }
    }

    if viewer.is_soft_plan_side_pane() {
        // Repaint a source line whose tail was width-clipped (`tokens.`).
        // Wrapped rows stay inside the content area.
        repair_soft_plan_dropped_left_edge(buf, content_area, viewer, theme);
    }

    // Action buttons inside the modal footer (centered), for both plan-approval and casual
    // plan-preview modes.
    if viewer.show_footer() && inner.height >= 2 {
        let div_y = inner.y + inner.height - 2;
        // Outer box glyphs stay `prompt_border_active` (white on DOGE).
        // This interior footer rule is the muted canvas hairline
        // (`bg_base`, black on DOGE). Other viewers keep `gray_dim`.
        let div_fg = if viewer.is_soft_plan_side_pane() {
            theme.bg_base
        } else {
            theme.gray_dim
        };
        let div_style = Style::default().fg(div_fg).bg(theme.bg_base);
        let line: String = std::iter::repeat_n('\u{2500}', inner.width as usize).collect();
        buf.set_string(inner.x, div_y, &line, div_style);

        let bottom_y = inner.y + inner.height - 1;

        let is_plan_preview = viewer.kind == LineViewerKind::PlanPreview;
        if is_plan_preview {
            // Clickable CTAs. Letter keys type, so labels have no a/c/s/q
            // prefixes. Narrow docks drop separators, then drop the badge.
            // Idle: Comment. After Comment, Clarify. Copy stays on the title bar.
            use unicode_width::UnicodeWidthStr;
            let comment_flow = viewer.plan_ref().is_some_and(|p| p.comment_flow_active);
            let labels: [&str; 4] = if comment_flow {
                ["Approve", "Clarify", "Revise", "Exit"]
            } else {
                ["Approve", "Comment", "Revise", "Exit"]
            };
            let hovers = [
                viewer.plan_ref().is_some_and(|p| p.approve_hovered),
                if comment_flow {
                    viewer.plan_ref().is_some_and(|p| p.questions_hovered)
                } else {
                    viewer.plan_ref().is_some_and(|p| p.comment_hovered)
                },
                viewer.plan_ref().is_some_and(|p| p.send_hovered),
                viewer.plan_ref().is_some_and(|p| p.abandon_hovered),
            ];
            let selected = viewer.plan_ref().and_then(|p| p.selected_cta);
            // The soft side pane footer is `Approve  Comment  Revise  Exit`.
            // Fullscreen review keeps the wider pad. That wider row is
            // ` Approve    Comment    Revise    Exit `.
            let pad = if viewer.is_soft_plan_side_pane() {
                ""
            } else {
                PLAN_APPROVAL_ACTION_PAD
            };
            let mut between = PLAN_APPROVAL_ACTION_BETWEEN;
            let pad_w = pad.width() as u16;
            let mut between_w = between.width() as u16;
            let word_widths = [
                labels[0].width() as u16,
                labels[1].width() as u16,
                labels[2].width() as u16,
                labels[3].width() as u16,
            ];
            let marked = [
                selected_cta_marks_index(selected, 0, comment_flow),
                selected_cta_marks_index(selected, 1, comment_flow),
                selected_cta_marks_index(selected, 2, comment_flow),
                selected_cta_marks_index(selected, 3, comment_flow),
            ];
            let choice_dot = format!(" {}", crate::glyphs::filled_dot());
            let choice_dot_w = choice_dot.width() as u16;
            let mut badge_text = if comment_count > 0 {
                format!(" {comment_count} {}", crate::glyphs::filled_dot())
            } else {
                String::new()
            };
            let mut badge_w = badge_text.width() as u16;
            let row_width = |between_w: u16, badge_w: u16| -> u16 {
                let mut w = 0u16;
                for i in 0..4 {
                    w = w
                        .saturating_add(pad_w)
                        .saturating_add(word_widths.get(i).copied().expect("index out of bounds"))
                        .saturating_add(pad_w);
                    if marked.get(i).copied().expect("index out of bounds") {
                        w = w.saturating_add(choice_dot_w);
                    }
                    if i == 1 {
                        w = w.saturating_add(badge_w);
                    }
                    if i < 3 {
                        w = w.saturating_add(between_w);
                    }
                }
                w
            };
            if row_width(between_w, badge_w) > inner.width {
                between = "";
                between_w = 0;
            }
            if row_width(between_w, badge_w) > inner.width {
                badge_text.clear();
                badge_w = 0;
            }
            let total_w = row_width(between_w, badge_w);
            let mut x = inner.x + inner.width.saturating_sub(total_w) / 2;
            let sep_style = Style::default().fg(theme.gray_dim).bg(theme.bg_base);
            let badge_style = Style::default().fg(theme.accent_plan).bg(theme.bg_base);
            let choice_dot_style = Style::default().fg(theme.text_primary).bg(theme.bg_base);
            let mut areas: [Option<Rect>; 4] = [None; 4];
            for i in 0..4 {
                let start = x;
                let style = if hovers.get(i).copied().expect("index out of bounds")
                    || marked.get(i).copied().expect("index out of bounds")
                {
                    Style::default()
                        .fg(theme.text_primary)
                        .bg(theme.bg_base)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_primary).bg(theme.bg_base)
                };
                if pad_w > 0 {
                    buf.set_string(x, bottom_y, pad, style);
                    x = x.saturating_add(pad_w);
                }
                buf.set_string(
                    x,
                    bottom_y,
                    labels.get(i).copied().expect("index out of bounds"),
                    style,
                );
                x = x.saturating_add(word_widths.get(i).copied().expect("index out of bounds"));
                if marked.get(i).copied().expect("index out of bounds") {
                    buf.set_string(x, bottom_y, &choice_dot, choice_dot_style);
                    x = x.saturating_add(choice_dot_w);
                }
                if i == 1 && badge_w > 0 {
                    buf.set_string(x, bottom_y, &badge_text, badge_style);
                    x = x.saturating_add(badge_w);
                }
                if pad_w > 0 {
                    buf.set_string(x, bottom_y, pad, style);
                    x = x.saturating_add(pad_w);
                }
                *areas.get_mut(i).expect("index out of bounds") =
                    Some(Rect::new(start, bottom_y, x.saturating_sub(start), 1));
                if i < 3 && between_w > 0 {
                    buf.set_string(x, bottom_y, between, sep_style);
                    x = x.saturating_add(between_w);
                }
            }
            let plan = viewer.plan_mut();
            plan.approve_button_area = areas[0];
            if comment_flow {
                plan.questions_button_area = areas[1];
                plan.comment_button_area = None;
            } else {
                plan.comment_button_area = areas[1];
                plan.questions_button_area = None;
            }
            plan.send_button_area = areas[2];
            plan.abandon_button_area = areas[3];
            plan.approve_notes_button_area = None;
        } else if let Some(plan) = viewer.plan.as_mut() {
            plan.approve_button_area = None;
            plan.comment_button_area = None;
            plan.questions_button_area = None;
            plan.send_button_area = None;
            plan.abandon_button_area = None;
            plan.approve_notes_button_area = None;
        }
    }

    if let Some(plan) = viewer.plan.as_mut() {
        plan.revision_prompt_area = None;
    }
    if revision_prompt_rows >= 3 && inner.height >= 2 {
        let div_y = inner.y + inner.height - 2;
        // The side pane's track is the last inner column, and the gap is
        // the column before it. A full-width prompt box paints ┐ on that
        // track. Stop the box before both columns.
        let prompt_width = if viewer.is_soft_plan_side_pane() {
            inner.width.saturating_sub(SCROLLBAR_TOTAL_COLS)
        } else {
            inner.width
        };
        let prompt_area = Rect {
            x: inner.x,
            y: div_y.saturating_sub(revision_prompt_rows),
            width: prompt_width,
            height: revision_prompt_rows,
        };
        let draft = viewer
            .plan_ref()
            .map(|plan| plan.revision_prompt_text.clone())
            .unwrap_or_default();
        paint_plan_revision_prompt(buf, prompt_area, &draft, theme);
        if let Some(plan) = viewer.plan.as_mut() {
            plan.revision_prompt_area = Some(prompt_area);
        }
    }

    if viewer.is_soft_plan_side_pane() {
        // Content paint can replace the perimeter. Restore the side-pane
        // frame, then the bracket controls. Brackets stay `theme.gray`.
        // Copy stays a bordered control with a one-cell gap. Search,
        // enlarge, and close stay.
        force_soft_plan_frame(buf, popup_area, frame_fg, theme.bg_base);
        paint_plan_header_controls(buf, popup_area, viewer, theme);
        repaint_soft_plan_scrollbar(buf, viewer, content_area);
    }
    if viewer.plan_ref().is_some_and(|plan| {
        plan.show_revision_prompt && plan.selected_cta == Some(SelectedPlanCta::Comment)
    }) {
        paint_comment_kept_sentence(buf, popup_area, content_area, theme);
    }
}

/// Draws the `[✗]` delete button on the hovered or selected comment row.
/// The button rects are saved in `comment_close_areas` for mouse hit-testing.
fn render_comment_close_buttons(
    buf: &mut Buffer,
    content_area: Rect,
    viewer: &mut LineViewerState,
    theme: &Theme,
) {
    if viewer.kind != LineViewerKind::PlanPreview {
        return;
    }

    let hovered = viewer.plan_ref().and_then(|p| p.hovered_comment_id);
    let close_hovered = viewer.plan_ref().is_some_and(|p| p.close_button_hovered);
    let selected = viewer.selected_comment_id();

    let label = crate::glyphs::ballot_x_button();
    let label_w = label.chars().count() as u16;
    let x_right = content_area.x + content_area.width.saturating_sub(SCROLLBAR_TOTAL_COLS);
    let fits = x_right > content_area.x + label_w + 1;

    let mut close_areas: Vec<(u64, Rect)> = Vec::new();
    if fits && (hovered.is_some() || selected.is_some()) {
        let x = x_right - label_w - 1;

        // Only the first screen row of a wrapped comment gets the button
        let mut prev_row_id: Option<u64> = None;

        for row in content_area.y..content_area.y + content_area.height {
            let Some(cid) = viewer.comment_id_at_screen_row(row, content_area) else {
                prev_row_id = None;
                continue;
            };

            let first_row = prev_row_id != Some(cid);
            prev_row_id = Some(cid);

            if !first_row || (Some(cid) != hovered && Some(cid) != selected) {
                continue;
            }

            let style = if close_hovered && hovered == Some(cid) {
                Style::default().fg(theme.accent_error)
            } else {
                Style::default().fg(theme.gray)
            };

            buf.set_span(x, row, &Span::styled(label, style), label_w);
            close_areas.push((cid, Rect::new(x, row, label_w, 1)));
        }
    }

    viewer.plan_mut().comment_close_areas = close_areas;
}

pub use crate::render::color::dim_area;

#[cfg(test)]
mod tests {
    use super::*;

    /// RGB themes tint the commenting band (subtle blend, text keeps its fgs); the terminal theme
    /// cannot blend against the Reset canvas, so the band is the solid plan accent with forced Black
    /// text instead of an unreadable accent-behind-default-fg fallback.
    #[test]
    fn commenting_band_stays_readable_on_terminal_theme() {
        let theme = Theme::terminal();
        let (band, fg) = commenting_band(&theme);
        assert_eq!(band, theme.accent_plan);
        assert_eq!(fg, Some(Color::Black), "forced readable fg on the band");

        let theme = Theme::groknight();
        let (band, fg) = commenting_band(&theme);
        assert_ne!(band, theme.accent_plan, "subtle tint, not the raw accent");
        assert_eq!(fg, None, "RGB rows keep their own fgs");
    }

    /// The terminal theme's `bg_highlight` is Reset, so a hovered review-footer
    /// button must carry reverse video (like `render_modal_shortcuts`); RGB
    /// themes keep the plain `bg_highlight` underlay.
    #[test]
    fn hovered_shortcut_button_is_reversed_on_terminal_theme() {
        let theme = Theme::terminal();
        for (hovered, expect_reversed) in [(true, true), (false, false)] {
            let spans = build_shortcut_button('a', "approve", hovered, &theme);
            for span in &spans {
                assert_eq!(
                    span.style.add_modifier.contains(Modifier::REVERSED),
                    expect_reversed,
                    "hovered={hovered}"
                );
            }
        }

        let theme = Theme::groknight();
        let spans = build_shortcut_button('a', "approve", true, &theme);
        for span in &spans {
            assert!(!span.style.add_modifier.contains(Modifier::REVERSED));
            assert_eq!(span.style.bg, Some(theme.bg_highlight));
        }
    }

    #[test]
    fn open_markdown_content_uses_in_memory_content() {
        let viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\n- Do the thing".to_owned(),
            None,
        )
        .expect("markdown content should open");

        assert_eq!(viewer.path, PathBuf::from("plan.md"));
        assert_eq!(
            viewer.markdown_content.as_deref(),
            Some("# Plan\n\n- Do the thing")
        );
    }

    #[test]
    fn markdown_content_for_test_returns_in_memory_content() {
        let viewer =
            LineViewerState::open_markdown_content("plan.md", "# Latest Plan".to_owned(), None)
                .expect("markdown content should open");

        assert_eq!(viewer.markdown_content_for_test(), Some("# Latest Plan"));
    }

    #[test]
    fn open_markdown_content_rejects_blank_content() {
        assert!(
            LineViewerState::open_markdown_content("plan.md", "  \n".to_owned(), None).is_none()
        );
    }

    #[test]
    fn plan_preview_exposes_full_raw_markdown_for_copy() {
        let body = "# Plan\n\n- Do the thing\n- Then ship";
        let mut viewer = LineViewerState::open_markdown_content("plan.md", body.to_owned(), None)
            .expect("markdown content should open");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.prepare_layout(80, 20);

        assert_eq!(
            viewer.markdown_content_for_feedback().as_deref(),
            Some(body)
        );
    }

    /// Operator contract: typing/paint stay responsive. A 240k plan must
    /// not be scanned or re-parsed on every same-width keystroke paint.
    #[test]
    fn plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown() {
        let mut body = String::from("# Plan\n\n");
        body.push_str(&"step\n".repeat(48_000));
        assert!(
            body.len() >= 240_000,
            "fixture must be a large plan body, got {}",
            body.len()
        );
        let mut viewer = LineViewerState::open_markdown_content("plan.md", body, None)
            .expect("markdown content should open");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.prepare_layout(80, 24);
        let probes = viewer.markdown_width_probes;
        let rebuilds = viewer.markdown_rebuilds;
        assert!(
            probes >= 1 && rebuilds >= 1,
            "first layout must probe and rebuild, probes={probes} rebuilds={rebuilds}"
        );
        for _ in 0..20 {
            viewer.prepare_layout(80, 24);
        }
        assert_eq!(
            viewer.markdown_width_probes, probes,
            "same-width paints must not walk the 240k plan body every key"
        );
        assert_eq!(
            viewer.markdown_rebuilds, rebuilds,
            "same-width paints must not re-parse the 240k plan every key"
        );
        viewer.prepare_layout(120, 24);
        assert!(
            viewer.markdown_width_probes > probes,
            "a real width change must still rebuild"
        );
    }

    /// Operator contract (GitHub #235): a live window drag must not re-parse the overlay
    /// body on every SIGWINCH. No multi-second hitch, no spin that blocks typing.
    /// Earlier pager-resize work was quit/crash. This is performance while the window stays up.
    #[test]
    fn plan_overlay_live_resize_drag_does_not_rebuild_markdown_until_settle() {
        let mut body = String::from("# Plan\n\n");
        body.push_str(&"step\n".repeat(48_000));
        assert!(
            body.len() >= 240_000,
            "fixture must be a large plan body, got {}",
            body.len()
        );
        let mut viewer = LineViewerState::open_markdown_content("plan.md", body, None)
            .expect("markdown content should open");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.prepare_layout(80, 24);
        let rebuilds = viewer.markdown_rebuilds;
        let probes = viewer.markdown_width_probes;
        assert!(
            rebuilds >= 1 && probes >= 1,
            "first layout must probe and rebuild, probes={probes} rebuilds={rebuilds}"
        );

        viewer.note_live_resize();
        for width in [79u16, 78, 77, 76, 75, 90, 110, 120] {
            viewer.prepare_layout(width, 24);
        }
        assert_eq!(
            viewer.markdown_rebuilds, rebuilds,
            "live resize must not re-parse the overlay body on every width step"
        );
        assert_eq!(
            viewer.markdown_width_probes, probes,
            "live resize must not walk the 240k plan body mid-drag"
        );

        viewer.settle_live_resize();
        viewer.prepare_layout(120, 24);
        assert_eq!(
            viewer.markdown_rebuilds,
            rebuilds + 1,
            "exactly one overlay wrap after the drag settles, not one per SIGWINCH"
        );
        assert!(
            viewer.markdown_width_probes > probes,
            "settle must still rebuild at the final width"
        );
    }

    /// Repeated prepare_layout at changing widths without settle must not accumulate
    /// rebuilds (the spin: CPU pegged on markdown parse while the window stays up).
    #[test]
    fn plan_overlay_live_resize_does_not_spin_on_repeated_width_steps() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            format!("# Plan\n\n{}", "paragraph text that wraps. ".repeat(400)),
            None,
        )
        .expect("markdown content should open");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.prepare_layout(80, 20);
        let rebuilds = viewer.markdown_rebuilds;
        viewer.note_live_resize();
        for step in 0..40u16 {
            viewer.prepare_layout(80 - (step % 20), 20);
        }
        assert_eq!(
            viewer.markdown_rebuilds, rebuilds,
            "40 mid-drag width steps must not spin overlay markdown parse"
        );
        viewer.settle_live_resize();
        viewer.prepare_layout(70, 20);
        assert_eq!(
            viewer.markdown_rebuilds,
            rebuilds + 1,
            "typing/settle after the drag still gets one wrap at the new width"
        );
    }

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn source_line(item: &PlanViewerItem) -> &SourceLine {
        match item {
            PlanViewerItem::Source(source) => source,
            _ => panic!("expected source line"),
        }
    }

    fn row_text(buf: &Buffer, y: u16) -> String {
        let area = *buf.area();
        let mut row = String::new();
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell((x, y)) {
                row.push_str(cell.symbol());
            }
        }
        row
    }

    /// Copy is a 3-column `[⧉]` one cell left of `[↗]`, not a footer CTA.
    fn assert_title_bar_copy_left_of_enlarge(buf: &Buffer, plan: &PlanViewerExtras, footer_y: u16) {
        let area = plan
            .copy_button_area
            .expect("copy must be a clickable hit target");
        assert_ne!(
            area.y, footer_y,
            "copy glyph must not sit on the Approve CTA row"
        );
        assert_eq!(area.width, 3, "copy is the same 3 columns as [↗] and [✗]");
        assert_eq!(area.height, 1, "copy stays one row on the title bar");
        let icon = crate::glyphs::copy_icon();
        assert_eq!(
            buf[(area.x, area.y)].symbol(),
            "[",
            "copy control opens with a square bracket"
        );
        assert_eq!(
            buf[(area.x.saturating_add(1), area.y)].symbol(),
            icon,
            "copy_button_area must cover the title-bar copy glyph"
        );
        assert_eq!(
            buf[(area.x.saturating_add(2), area.y)].symbol(),
            "]",
            "copy control closes with a square bracket"
        );
        let gap_x = area.x.saturating_add(area.width);
        let gap = buf[(gap_x, area.y)].symbol();
        assert_ne!(
            gap, "[",
            "one-cell gap between copy and [↗]; they must not glue together"
        );
        assert_ne!(
            gap, "]",
            "one-cell gap between copy and [↗]; they must not glue together"
        );
        let bracket_x = gap_x.saturating_add(1);
        assert_eq!(
            buf[(bracket_x, area.y)].symbol(),
            "[",
            "copy sits one cell left of [↗]"
        );
        assert_eq!(
            buf[(bracket_x.saturating_add(1), area.y)].symbol(),
            crate::glyphs::enlarge(),
            "copy sits one cell left of [↗]"
        );
    }

    /// Glass is a 3-column `[⌕]` one cell left of the bordered copy control.
    fn assert_title_bar_search_left_of_copy(buf: &Buffer, plan: &PlanViewerExtras) {
        let search = plan
            .search_button_area
            .expect("magnifying glass must be a clickable hit target");
        let copy = plan
            .copy_button_area
            .expect("copy must stay next to enlarge");
        assert_eq!(search.width, 3, "search is the same 3 columns as copy");
        assert_eq!(copy.width, 3, "copy is the same 3 columns as search");
        assert_eq!(
            search.width, copy.width,
            "search and copy are the same size"
        );
        assert_eq!(
            search.x + search.width + 1,
            copy.x,
            "one-cell gap between the bracketed glass and the bracketed copy"
        );
        assert_eq!(search.y, copy.y, "glass shares the title-bar row with copy");
        assert_eq!(
            buf[(search.x, search.y)].symbol(),
            "[",
            "search control opens with a square bracket"
        );
        assert_eq!(
            buf[(search.x.saturating_add(1), search.y)].symbol(),
            crate::glyphs::search_icon(),
            "search_button_area must cover the title-bar glass glyph"
        );
        assert_eq!(
            buf[(search.x.saturating_add(2), search.y)].symbol(),
            "]",
            "search control closes with a square bracket"
        );
    }

    #[test]
    fn build_markdown_lines_preserves_blank_source_lines() {
        let built = build_markdown_lines("# Plan\n\n- First\n\n- Second", Some(80));
        let numbered_rows: Vec<(usize, Vec<String>)> = built
            .source_lines
            .iter()
            .map(|line| {
                (
                    line.line_number,
                    line.rendered_lines.iter().map(line_text).collect(),
                )
            })
            .collect();

        assert_eq!(
            numbered_rows,
            vec![
                (1, vec!["Plan".to_owned()]),
                (2, vec![String::new()]),
                (3, vec!["• First".to_owned()]),
                (4, vec![String::new()]),
                (5, vec!["• Second".to_owned()]),
            ]
        );
    }

    #[test]
    fn markdown_source_blank_line_renders_as_numbered_empty_row() {
        let built = build_markdown_lines("# Plan\n\n- First", Some(80));
        let Some(blank) = built.source_lines.get(1) else {
            panic!("expected a blank source line");
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));

        blank.render(Rect::new(0, 0, 20, 1), &mut buf, false, true);

        assert_eq!(blank.line_number, 2);
        assert_eq!(row_text(&buf, 0), "2                   ");
    }

    #[test]
    fn mermaid_affordance_respects_render_setting() {
        use crate::appearance::{RenderMermaid, cache};

        const MD: &str = "# Plan\n\n```mermaid\nflowchart TD\n  A --> B\n```\n\nDone.\n";

        cache::set_render_mermaid(RenderMermaid::On);
        let built = build_markdown_lines(MD, Some(80));
        assert_eq!(built.mermaid_after.len(), 1);
        let Some(first) = built.mermaid_after.first() else {
            panic!("expected a mermaid affordance: {:?}", built.mermaid_after);
        };
        assert!(first.1.contains("A --> B"));
        assert!(first.0 < built.source_lines.len());

        let mut viewer =
            LineViewerState::open_markdown_content("plan.md", MD.to_owned(), None).unwrap();
        viewer.prepare_layout(100, 40);
        assert_eq!(
            viewer
                .lines
                .iter()
                .filter(|i| matches!(i, PlanViewerItem::MermaidAffordance(_)))
                .count(),
            1
        );
        let placements = viewer.diagram_affordance_placements(Rect::new(0, 0, 100, 40));
        assert_eq!(placements.len(), 1);
        let Some(placement) = placements.first() else {
            panic!("expected a placement: {placements:?}");
        };
        assert_eq!(placement.screen_rect.height, 1);
        assert!(placement.screen_rect.width > 0);

        cache::set_render_mermaid(RenderMermaid::Off);
        assert!(build_markdown_lines(MD, Some(80)).mermaid_after.is_empty());
        cache::set_render_mermaid(RenderMermaid::Auto);
    }

    #[test]
    fn markdown_viewer_selection_uses_source_line_numbers_with_blank_rows() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\n- First\n\n- Second".to_owned(),
            None,
        )
        .expect("markdown content should open");
        viewer.prepare_layout(80, 20);

        let ids_by_line: Vec<(usize, u64)> = viewer
            .lines
            .iter()
            .map(|item| {
                let source = source_line(item);
                (source.line_number, source.item_id)
            })
            .collect();
        assert_eq!(
            ids_by_line
                .iter()
                .map(|(line, _)| *line)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );

        let line_4_id = ids_by_line
            .iter()
            .find_map(|(line, id)| (*line == 4).then_some(*id))
            .expect("blank source line should have its own row");
        viewer.list_state.select_by_id(line_4_id);
        viewer.prepare_layout(80, 20);

        assert_eq!(viewer.selected_line_range(), Some(4..5));
        assert_eq!(viewer.line_range_suffix(), Some(":4".to_owned()));
        let Some(line) = viewer.lines.get(3) else {
            panic!("expected line 4");
        };
        assert_eq!(source_line(line).plain_text, "");
    }

    #[test]
    fn markdown_viewer_preserves_soft_break_collapsed_lines() {
        // Repro: consecutive non-blank lines (a poem) form one CommonMark paragraph
        // Source-faithful rendering must keep each line on its own numbered row instead of collapsing to one paragraph
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "Line one,\nLine two,\nLine three.".to_owned(),
            None,
        )
        .expect("markdown content should open");
        viewer.prepare_layout(80, 20);

        let rows: Vec<(usize, String)> = viewer
            .lines
            .iter()
            .map(|item| {
                let s = source_line(item);
                (
                    s.line_number,
                    s.rendered_lines.first().map(line_text).unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (1, "Line one,".to_owned()),
                (2, "Line two,".to_owned()),
                (3, "Line three.".to_owned()),
            ]
        );
    }

    /// Soft park is a right-docked pane, not the 75% centered dimmed overlay.
    #[test]
    fn soft_park_plan_pane_covers_transcript_not_centered_overlay() {
        // Commenting round-trip: selecting all rows of a soft-break paragraph must map back to the full file line range
        // The agent then inspects the correct lines; this used to collapse to a single line number
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nDo the thing\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().show_action_buttons = false;

        // 200 columns is the first width that stays about half, so a left
        // strip still sits beside the pane. Below 200 the pane is full width.
        let full = Rect::new(0, 0, 200, 24);
        let mut buf = Buffer::empty(full);
        // `Z` is transcript text. The pane must paint over the columns
        // behind it. `X` stays on the left, beside the pane.
        for x in 0..full.width {
            buf[(x, 12)].set_char('Z');
        }
        buf[(2, 12)].set_char('X');
        let left_bg_before = buf[(2, 12)].bg;
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let pane_w = LineViewerState::soft_plan_pane_width(full.width);
        let pane_x = full.x.saturating_add(full.width.saturating_sub(pane_w));
        assert!(
            pane_w > 0 && pane_x > 2 && pane_x < full.width,
            "soft park pane must overlap the transcript, not replace the whole frame; pane_x={pane_x} pane_w={pane_w}"
        );
        for x in pane_x..pane_x.saturating_add(pane_w) {
            let symbol = buf[(x, 12)].symbol().to_string();
            assert!(
                symbol != "Z",
                "plan pane must cover the transcript text behind it; column {x} still shows {symbol:?}. A narrowed transcript that leaves this text visible beside the pane is too weak."
            );
        }
        for x in 0..pane_x {
            let expected = if x == 2 { "X" } else { "Z" };
            assert_eq!(
                buf[(x, 12)].symbol(),
                expected,
                "text beside the pane stays put; the cover is the region behind the pane"
            );
        }

        let modal = viewer
            .last_modal_area
            .expect("soft park must paint a plan pane");
        assert!(
            modal.x >= pane_x && modal.x < pane_x.saturating_add(pane_w),
            "painted plan modal must sit on the transcript region the pane covers; modal={modal:?} pane_x={pane_x}"
        );
        assert!(
            viewer
                .plan_ref()
                .and_then(|plan| plan.search_button_area)
                .is_some(),
            "plan search must stay a hit target on the side panel"
        );
        let centered_75_x =
            full.x + (full.width.saturating_sub((full.width as f32 * 0.75) as u16)) / 2;
        assert!(
            modal.x >= full.width / 2,
            "soft park must sit on the right half, not a centered overlay; modal={modal:?}"
        );
        assert!(
            modal.x > centered_75_x + 8,
            "soft park must not be the 75% centered popup (that starts near x={centered_75_x}); modal={modal:?}"
        );
        assert!(
            modal.y <= full.y + 1,
            "soft park must not be vertically centered; modal={modal:?}"
        );
        assert_eq!(
            buf[(2, 12)].symbol(),
            "X",
            "left transcript columns must stay visible"
        );
        assert_eq!(
            buf[(2, 12)].bg,
            left_bg_before,
            "left transcript must not be dim_area-blended"
        );

        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                footer.to_ascii_lowercase().contains(needle),
                "right pane must keep the four idle CTAs; missing {needle} in {footer:?}"
            );
        }
        let lower = footer.to_ascii_lowercase();
        assert!(
            !lower.contains("notes") && !lower.contains("quit"),
            "right pane must not paint Notes or Quit; got {footer:?}"
        );
    }

    /// Named contract: idle plan-approval footer is four clickable CTAs
    /// (Approve / Comment / Revise / Exit), not the 1.0.3
    /// `request changes` + `c comment` placeholder row, and not Notes / Quit.
    #[test]
    fn plan_approval_footer_paints_five_cta_vocabulary() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            !footer.contains("request changes"),
            "approval footer must not use the 1.0.3 request-changes placeholder; got {footer:?}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                footer.to_ascii_lowercase().contains(needle),
                "approval footer must name {needle}; got {footer:?}"
            );
        }
        let lower = footer.to_ascii_lowercase();
        assert!(
            !lower.contains("notes"),
            "approval footer must not paint Notes; got {footer:?}"
        );
        assert!(
            !lower.contains("quit"),
            "approval footer must not paint Quit; got {footer:?}"
        );
        assert!(
            !lower.contains("clarify"),
            "idle approval footer must not paint standalone Clarify; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.approve_button_area.is_some(),
            "Approve must be a clickable hit target"
        );
        assert!(
            plan.approve_notes_button_area.is_none(),
            "Notes must not be a clickable hit target"
        );
        assert!(
            plan.comment_button_area.is_some(),
            "Comment must be a clickable idle hit target"
        );
        assert!(
            plan.questions_button_area.is_none(),
            "Clarify is comment-flow only, not idle"
        );
        assert!(
            plan.send_button_area.is_some(),
            "Revise must be a clickable hit target"
        );
        assert!(
            plan.abandon_button_area.is_some(),
            "Exit must be a clickable hit target"
        );
    }

    /// Named contract (G1): footer last button is Exit, not Quit.
    #[test]
    fn plan_footer_exit_not_quit() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let lower = footer.to_ascii_lowercase();
        assert!(
            lower.contains("exit"),
            "approval footer must name Exit; got {footer:?}"
        );
        assert!(
            !lower.contains("quit"),
            "approval footer must not name Quit; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.abandon_button_area.is_some(),
            "Exit must be a clickable hit target"
        );
    }

    /// Named contract (G1): Notes (`A`) is removed from the footer.
    #[test]
    fn plan_footer_has_no_notes_button() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let lower = footer.to_ascii_lowercase();
        assert!(
            !lower.contains("notes"),
            "approval footer must not paint Notes; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.approve_notes_button_area.is_none(),
            "Notes must not be a clickable hit target"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "approval footer must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("clarify"),
            "idle footer must not paint standalone Clarify; got {footer:?}"
        );
    }

    /// Idle present footer is Approve / Comment / Revise / Exit.
    /// Standalone Clarify is not an idle decision CTA.
    #[test]
    fn plan_approval_idle_footer_paints_comment_not_clarify() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "idle footer must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("clarify"),
            "idle footer must not paint standalone Clarify; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.comment_button_area.is_some(),
            "Comment must be a clickable idle hit target"
        );
        assert!(
            plan.questions_button_area.is_none(),
            "Clarify must not be an idle hit target"
        );
        assert!(plan.approve_button_area.is_some());
        assert!(plan.send_button_area.is_some());
        assert!(plan.abandon_button_area.is_some());
    }

    /// After Comment (or focusing the plan prompt), footer is
    /// Approve / Clarify / Revise / Exit so the typed comment can ride
    /// with implement, read-only questions, or rewrite.
    #[test]
    fn plan_approval_comment_flow_footer_paints_clarify() {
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
        viewer.plan_mut().comment_flow_active = true;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "clarify", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "comment-flow footer must name {needle}; got {footer:?}"
            );
        }
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.questions_button_area.is_some(),
            "Clarify must be a clickable comment-flow hit target"
        );
        assert!(
            plan.comment_button_area.is_none(),
            "Comment is the entry; comment-flow replaces it with Clarify"
        );
    }

    /// GitHub #270: idle Plan CTAs are capitalized buttons without pipes.
    /// The padded fullscreen helper is ` Approve    Comment    Revise    Exit `.
    #[test]
    fn plan_panel_idle_ctas_are_capitalized_buttons_without_pipes() {
        let helper = plan_approval_spaced_action_row(["Approve", "Comment", "Revise", "Exit"]);
        assert_eq!(
            helper, " Approve    Comment    Revise    Exit ",
            "padded fullscreen helper is four spaces between capitalized words, pad at each end, no pipe"
        );
        assert!(
            !helper.contains('|'),
            "idle helper must not paint a pipe; got {helper:?}"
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
        viewer.plan_mut().comment_flow_active = false;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            footer.contains(" Approve    Comment    Revise    Exit "),
            "fullscreen idle footer must paint the capitalized padded row; got {footer:?}"
        );
        assert!(
            !footer.contains('|'),
            "idle footer must not paint a pipe; got {footer:?}"
        );

        let mut pane = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nDo the thing\n".to_owned(),
            None,
        )
        .expect("open plan");
        pane.kind = LineViewerKind::PlanPreview;
        pane.fullscreen = false;
        pane.plan_mut().feedback_active = true;
        pane.plan_mut().show_action_buttons = true;
        pane.plan_mut().comment_flow_active = false;

        let pane_full = Rect::new(0, 0, 100, 30);
        let mut pane_buf = Buffer::empty(pane_full);
        render_line_viewer(
            &mut pane_buf,
            pane_full,
            &mut pane,
            Path::new("/tmp"),
            &theme,
            0,
        );
        let pane_modal = pane.last_modal_area.expect("soft pane footer");
        let pane_footer = row_text(
            &pane_buf,
            pane_modal.y + pane_modal.height.saturating_sub(1),
        );
        assert!(
            pane_footer.contains("Approve  Comment  Revise  Exit"),
            "soft side pane idle footer is two spaces between capitalized words; got {pane_footer:?}"
        );
        assert!(
            !pane_footer.contains('|'),
            "soft pane idle footer must not paint a pipe; got {pane_footer:?}"
        );
    }

    /// GitHub #270: idle Plan CTAs do not include Clarify. After Comment,
    /// Clarify replaces Comment.
    #[test]
    fn plan_panel_idle_ctas_do_not_include_clarify() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let idle = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            idle.contains(" Approve    Comment    Revise    Exit "),
            "idle row is the capitalized padded helper; got {idle:?}"
        );
        assert!(
            !idle.contains("Clarify"),
            "idle row must not contain Clarify; got {idle:?}"
        );

        viewer.plan_mut().comment_flow_active = true;
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);
        let modal = viewer
            .last_modal_area
            .expect("comment-flow footer needs a painted modal");
        let after_comment = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            after_comment.contains("Clarify"),
            "after Comment the row contains Clarify; got {after_comment:?}"
        );
        assert!(
            !after_comment.contains("Comment"),
            "after Comment the row does not contain Comment; got {after_comment:?}"
        );
        assert!(
            after_comment.contains(" Approve    Clarify    Revise    Exit "),
            "comment-flow padded row replaces Comment with Clarify; got {after_comment:?}"
        );
    }

    /// `/view-plan` after Approve/Exit still paints the four idle present
    /// actions. Casual `c comment | y copy plan` is not the view-plan footer.
    #[test]
    fn view_plan_after_resolved_footer_paints_four_idle_ctas() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nAlready decided\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer
            .last_modal_area
            .expect("view-plan footer needs a painted modal");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "/view-plan after resolved must name {needle}; got {footer:?}"
            );
        }
        assert!(
            !lower.contains("c comment") && !lower.contains("y copy plan"),
            "/view-plan after resolved must not stay casual comment+copy; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert!(
            plan.approve_button_area.is_some(),
            "Approve must stay a clickable hit target on view-plan"
        );
        assert!(plan.comment_button_area.is_some());
        assert!(plan.send_button_area.is_some());
        assert!(plan.abandon_button_area.is_some());
        assert_title_bar_copy_left_of_enlarge(&buf, plan, modal.y + modal.height.saturating_sub(1));
    }

    /// No selected CTA and no leftover recorded glyph means no choice dot.
    #[test]
    fn view_plan_no_recorded_choice_paints_no_choice_dot() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nNo choice yet\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().show_action_buttons = false;
        viewer.plan_mut().recorded_choice = None;
        viewer.plan_mut().selected_cta = None;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer.last_modal_area.expect("footer");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        let dot = crate::glyphs::filled_dot();
        assert!(
            !footer.contains(dot),
            "no selected CTA must not paint a choice dot; got {footer:?}"
        );
    }

    /// Operator: buttons marked when selected. A grok-oss.db recorded
    /// Approve row is not the live mark.
    #[test]
    fn recorded_plan_choice_is_not_the_live_selection_mark() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nApproved\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().recorded_choice = Some(RecordedPlanChoice::Approve);
        viewer.plan_mut().selected_cta = None;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer.last_modal_area.expect("footer");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            !label_has_choice_dot(&footer, "approve"),
            "a leftover recorded Approve must not mark the live CTA; got {footer:?}"
        );
    }

    /// Operator: selected idle CTA is visually marked.
    #[test]
    fn selected_idle_cta_is_visually_marked() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nSelect Revise\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Revise);

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer.last_modal_area.expect("footer");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            label_has_choice_dot(&footer, "revise"),
            "the selected idle CTA must be marked; got {footer:?}"
        );
        for other in ["approve", "comment", "exit"] {
            assert!(
                !label_has_choice_dot(&footer, other),
                "only the selected CTA is marked; {other} was; got {footer:?}"
            );
        }
    }

    /// Operator: plan approval pane has a clickable copy control.
    /// Copy is the title-bar glyph left of `[↗]`, not a fifth idle CTA.
    #[test]
    fn plan_approval_pane_has_a_clickable_copy_control() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nCopy me\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().show_action_buttons = false;
        viewer.plan_mut().comment_flow_active = true;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let modal = viewer.last_modal_area.expect("footer");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let footer = row_text(&buf, footer_y);
        let lower = footer.to_ascii_lowercase();
        assert!(
            !lower.contains("copy"),
            "comment overlay must not paint copy on the CTA row; got {footer:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        assert_title_bar_copy_left_of_enlarge(&buf, plan, footer_y);
        for needle in ["approve", "clarify", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "comment-flow CTAs must stay; missing {needle}; got {footer:?}"
            );
        }
    }

    /// Operator: the Approve / Comment / Revise / Exit row must not paint copy.
    #[test]
    fn plan_approval_cta_row_does_not_paint_copy() {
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

        let modal = viewer
            .last_modal_area
            .expect("approval footer needs a painted modal");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let footer = row_text(&buf, footer_y);
        let lower = footer.to_ascii_lowercase();
        assert!(
            !lower.contains("copy"),
            "CTA row must not paint copy; got {footer:?}"
        );
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "idle footer must name {needle}; got {footer:?}"
            );
        }
        let plan = viewer.plan_ref().expect("plan extras");
        assert_title_bar_copy_left_of_enlarge(&buf, plan, footer_y);
    }

    /// Comment-count badge (number + dot) is not the recorded-choice marker.
    #[test]
    fn view_plan_comment_count_badge_is_not_recorded_choice_dot() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nComments\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = true;
        viewer.plan_mut().feedback_active = true;
        viewer.plan_mut().recorded_choice = None;

        let full = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 2);

        let modal = viewer.last_modal_area.expect("footer");
        let footer = row_text(&buf, modal.y + modal.height.saturating_sub(1));
        assert!(
            footer.contains('2'),
            "comment-count badge must still show the count; got {footer:?}"
        );
        assert!(
            !label_has_choice_dot(&footer, "approve"),
            "comment-count badge must not look like a recorded Approve; got {footer:?}"
        );
        assert!(
            !label_has_choice_dot(&footer, "revise"),
            "comment-count badge must not look like a recorded Revise; got {footer:?}"
        );
        assert!(
            !label_has_choice_dot(&footer, "exit"),
            "comment-count badge must not look like a recorded Exit; got {footer:?}"
        );
    }

    fn label_has_choice_dot(footer: &str, label: &str) -> bool {
        let lower = footer.to_ascii_lowercase();
        let Some(idx) = lower.find(label) else {
            return false;
        };
        let after = &footer[idx + label.len()..];
        let trimmed = after.trim_start();
        let dot = crate::glyphs::filled_dot();
        trimmed.starts_with(dot)
            && !after
                .chars()
                .take_while(|c| c.is_whitespace() || c.is_ascii_digit())
                .any(|c| c.is_ascii_digit())
    }

    #[test]
    fn markdown_viewer_comment_range_maps_full_soft_break_paragraph() {
        // Commenting round-trip: selecting all rows of a soft-break paragraph
        // must map back to the full file line range so the agent inspects the
        // correct lines. Pre-fix this collapsed to a single line number.
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "Line one,\nLine two,\nLine three.".to_owned(),
            None,
        )
        .expect("markdown content should open");
        viewer.prepare_layout(80, 20);
        viewer.set_initial_selection(1..4);
        viewer.prepare_layout(80, 20);

        assert_eq!(viewer.selected_line_range(), Some(1..4));
        assert_eq!(viewer.line_range_suffix(), Some(":1-3".to_owned()));
    }

    /// Glass is a bracketed control one cell left of copy. Copy stays one
    /// cell left of `[↗]`. Do not steal `assert_title_bar_copy_left_of_enlarge`.
    #[test]
    fn plan_preview_title_bar_search_glass_immediately_left_of_copy() {
        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nThen PLAN is next\n".to_owned(),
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

        let modal = viewer.last_modal_area.expect("title bar needs a modal");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let plan = viewer.plan_ref().expect("plan extras");
        assert_title_bar_copy_left_of_enlarge(&buf, plan, footer_y);
        assert_title_bar_search_left_of_copy(&buf, plan);
    }

    /// The plan side panel keeps its frame glyphs. This test does not
    /// require the black canvas and does not forbid `Rgb(255, 255, 255)`.
    /// Copy is a bordered control. Search and copy use the same bracket
    /// size and the same one-cell gap as enlarge and close.
    #[test]
    fn soft_plan_side_panel_uses_muted_frame_and_bracketed_header_controls() {
        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();

        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Proposed plan.\n\nKeep the inset and the wrapping body.\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let pane_w = LineViewerState::soft_plan_pane_width(full.width);
        let pane_x = full.width.saturating_sub(pane_w);
        let edge = &buf[(pane_x, 4)];
        let fg = edge.style().fg;
        assert!(
            edge.symbol() == "│" || edge.symbol() == "┃",
            "the side panel keeps a frame glyph; got {:?}",
            edge.symbol()
        );
        assert_ne!(
            fg,
            Some(theme.gray_dim),
            "plan frame is not the neon cyan gray_dim stroke"
        );

        let right = &buf[(pane_x + pane_w - 1, 4)];
        assert!(
            right.symbol() == "│" || right.symbol() == "┃",
            "the right edge keeps a frame glyph; got {:?}",
            right.symbol()
        );

        let plan = viewer.plan_ref().expect("plan extras");
        let search = plan
            .search_button_area
            .expect("search stays a clickable header control");
        let copy = plan
            .copy_button_area
            .expect("copy stays a clickable header control");
        let enlarge = viewer
            .fullscreen_button_area
            .expect("enlarge stays on the title bar");
        let close = viewer
            .close_button_area
            .expect("close stays on the title bar");
        for area in [search, copy, enlarge, close] {
            assert_eq!(area.width, 3, "each header control is 3 columns");
            assert_eq!(area.height, 1, "each header control is one row");
            assert_eq!(
                buf[(area.x, area.y)].symbol(),
                "[",
                "header control opens with a square bracket"
            );
            assert_eq!(
                buf[(area.x + 2, area.y)].symbol(),
                "]",
                "header control closes with a square bracket"
            );
        }
        assert_eq!(
            buf[(copy.x + 1, copy.y)].symbol(),
            crate::glyphs::copy_icon(),
            "copy control has a border around the glyph"
        );
        assert_ne!(
            crate::glyphs::copy_button(),
            crate::glyphs::copy_icon(),
            "the bordered copy control is not the bare glyph"
        );
        assert!(
            crate::glyphs::copy_button().starts_with('[')
                && crate::glyphs::copy_button().ends_with(']'),
            "tool-card and plan-header copy is a bordered control, not flat text"
        );
        assert_eq!(
            buf[(search.x + 1, search.y)].symbol(),
            crate::glyphs::search_icon()
        );
        assert_eq!(
            buf[(enlarge.x + 1, enlarge.y)].symbol(),
            crate::glyphs::enlarge()
        );
        assert_eq!(
            buf[(close.x + 1, close.y)].symbol(),
            crate::glyphs::ballot_x()
        );
        assert_eq!(
            search.x + search.width + 1,
            copy.x,
            "one-cell gap between search and copy"
        );
        assert_eq!(
            copy.x + copy.width + 1,
            enlarge.x,
            "one-cell gap between copy and enlarge"
        );
        assert_eq!(
            enlarge.x + enlarge.width + 1,
            close.x,
            "one-cell gap between enlarge and close"
        );
        assert!(search.x + search.width < copy.x);
        assert!(copy.x + copy.width < enlarge.x);
        assert!(enlarge.x + enlarge.width < close.x);

        let modal = viewer.last_modal_area.expect("soft plan pane");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let footer = row_text(&buf, footer_y);
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "footer CTAs stay; missing {needle} in {footer:?}"
            );
        }
        assert_ne!(
            copy.y, footer_y,
            "copy stays on the title bar, not the CTA row"
        );
        assert_eq!(
            LineViewerState::SOFT_PLAN_TEXT_INSET,
            5,
            "plan text stays inset from the left frame"
        );
    }

    /// `/view-plan` draws the right-side plan pane (`PlanPreview`, fullscreen
    /// off) through `render_line_viewer`. Every side of that rounded frame
    /// is white `Rgb(255, 255, 255)`: top, bottom, left, and right box
    /// glyphs. Header brackets stay out of this color check. They are
    /// `theme.gray` on DOGE (yellow), and this test does not recolor them.
    /// This is not the plan-mode prompt and not the plan-approval prompt.
    #[test]
    fn view_plan_screen_outline_is_white_on_every_side() {
        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();
        let white = Color::Rgb(255, 255, 255);
        assert_eq!(
            theme.bg_base,
            Color::Rgb(0, 0, 0),
            "DOGE canvas is black, so a frame painted with theme.bg_base is not white"
        );
        assert_ne!(theme.bg_base, white);

        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Proposed plan.\n\nKeep the inset and the wrapping body.\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let pane_w = LineViewerState::soft_plan_pane_width(full.width);
        let pane_x = full.width.saturating_sub(pane_w);
        let right_x = pane_x + pane_w - 1;
        let top_y = full.y;
        let bottom_y = full.y + full.height - 1;
        assert!(
            pane_w > 4 && full.height > 4,
            "view-plan side pane must have a rounded frame"
        );
        assert_eq!(
            buf[(pane_x, top_y)].symbol(),
            "\u{256d}",
            "top-left of the view-plan frame is ╭"
        );
        assert_eq!(
            buf[(right_x, top_y)].symbol(),
            "\u{256e}",
            "top-right of the view-plan frame is ╮"
        );
        assert_eq!(
            buf[(pane_x, bottom_y)].symbol(),
            "\u{2570}",
            "bottom-left of the view-plan frame is ╰"
        );
        assert_eq!(
            buf[(right_x, bottom_y)].symbol(),
            "\u{256f}",
            "bottom-right of the view-plan frame is ╯"
        );

        fn is_box_glyph(symbol: &str) -> bool {
            let mut chars = symbol.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some(ch), None) if ('\u{2500}'..='\u{257F}').contains(&ch)
            )
        }

        // `[` and `]` on the title bar are not box glyphs. This loop does
        // not read their color.
        fn assert_side_white(buf: &Buffer, cells: &[(u16, u16)], straight: &str, side: &str) {
            let white = Color::Rgb(255, 255, 255);
            let mut box_glyphs = 0u32;
            let mut straights = 0u32;
            for &(x, y) in cells {
                let cell = &buf[(x, y)];
                let symbol = cell.symbol();
                if !is_box_glyph(symbol) {
                    continue;
                }
                box_glyphs += 1;
                if symbol == straight {
                    straights += 1;
                }
                let fg = cell.style().fg;
                assert_eq!(
                    fg,
                    Some(white),
                    "{side} box glyph {symbol:?} at ({x},{y}) must be white Rgb(255, 255, 255); got {fg:?}"
                );
            }
            assert!(
                box_glyphs > 0 && straights > 0,
                "{side} side of the view-plan rounded frame must paint {straight:?}; box glyphs {box_glyphs}, straights {straights}"
            );
        }

        let top: Vec<(u16, u16)> = (pane_x..=right_x).map(|x| (x, top_y)).collect();
        let bottom: Vec<(u16, u16)> = (pane_x..=right_x).map(|x| (x, bottom_y)).collect();
        let left: Vec<(u16, u16)> = (top_y..=bottom_y).map(|y| (pane_x, y)).collect();
        let right: Vec<(u16, u16)> = (top_y..=bottom_y).map(|y| (right_x, y)).collect();
        assert_side_white(&buf, &top, "\u{2500}", "top");
        assert_side_white(&buf, &bottom, "\u{2500}", "bottom");
        assert_side_white(&buf, &left, "\u{2502}", "left");
        assert_side_white(&buf, &right, "\u{2502}", "right");
    }

    /// The view-plan side pane (`PlanPreview`, fullscreen off) paints one
    /// scrollbar column in the cell just inside the white frame. That column
    /// is only spaces and one `█` run. A wrapped row must not clear a hole
    /// through the thumb, and the gap must not grow a second bar. The frame
    /// stays white on every side the outline test already checks. The footer
    /// divider stays the muted canvas hairline.
    #[test]
    fn view_plan_scrollbar_is_one_continuous_column_inside_the_white_frame() {
        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();
        let white = Color::Rgb(255, 255, 255);
        let owed = "The user wants the status row to show two tokens.";
        let mut body = format!("# Proposed plan.\n\nalpha\n{owed}\nbeta\n");
        body.push_str("| Job | Estimate wall | Estimate nested tokens | Note |\n");
        body.push_str("| --- | --- | --- | --- |\n");
        body.push_str("| view-plan scrollbar | 25 minutes | 100.0k | one continuous column inside the white frame |\n");
        body.push_str("gamma\n");
        for n in 1..=28 {
            body.push_str(&format!("line {n:02}\n"));
        }

        let mut viewer =
            LineViewerState::open_markdown_content("plan.md", body, None).expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let pane_w = LineViewerState::soft_plan_pane_width(full.width);
        let pane_x = full.width.saturating_sub(pane_w);
        let right_x = pane_x + pane_w - 1;
        let top_y = full.y;
        let bottom_y = full.y + full.height - 1;
        let track_x = right_x.saturating_sub(1);
        let gap_x = track_x.saturating_sub(1);
        let modal = viewer.last_modal_area.expect("soft plan pane");
        let div_y = modal.y + modal.height.saturating_sub(2);
        let track = viewer
            .list_state
            .scrollbar_area()
            .expect("enough lines to paint a scrollbar");
        assert_eq!(
            track.x, track_x,
            "the track is the column just inside the white frame"
        );
        assert_eq!(track.width, 1);
        assert!(
            track.y + track.height <= div_y,
            "the track stops before the footer divider"
        );

        fn is_box_glyph(symbol: &str) -> bool {
            let mut chars = symbol.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some(ch), None) if ('\u{2500}'..='\u{257F}').contains(&ch)
            )
        }
        fn assert_side_white(buf: &Buffer, cells: &[(u16, u16)], straight: &str, side: &str) {
            let white = Color::Rgb(255, 255, 255);
            let mut box_glyphs = 0u32;
            let mut straights = 0u32;
            for &(x, y) in cells {
                let cell = &buf[(x, y)];
                let symbol = cell.symbol();
                if !is_box_glyph(symbol) {
                    continue;
                }
                box_glyphs += 1;
                if symbol == straight {
                    straights += 1;
                }
                assert_eq!(
                    cell.style().fg,
                    Some(white),
                    "{side} box glyph {symbol:?} at ({x},{y}) must stay white"
                );
            }
            assert!(
                box_glyphs > 0 && straights > 0,
                "{side} side stays a white frame"
            );
        }
        let top: Vec<(u16, u16)> = (pane_x..=right_x).map(|x| (x, top_y)).collect();
        let bottom: Vec<(u16, u16)> = (pane_x..=right_x).map(|x| (x, bottom_y)).collect();
        let left: Vec<(u16, u16)> = (top_y..=bottom_y).map(|y| (pane_x, y)).collect();
        let right: Vec<(u16, u16)> = (top_y..=bottom_y).map(|y| (right_x, y)).collect();
        assert_side_white(&buf, &top, "\u{2500}", "top");
        assert_side_white(&buf, &bottom, "\u{2500}", "bottom");
        assert_side_white(&buf, &left, "\u{2502}", "left");
        assert_side_white(&buf, &right, "\u{2502}", "right");

        let mut runs = 0u32;
        let mut in_run = false;
        let mut thumb_cells = 0u32;
        for y in modal.y..div_y {
            let symbol = buf[(track_x, y)].symbol().to_string();
            assert!(
                symbol == " " || symbol == "\u{2588}",
                "track cell at ({track_x},{y}) is {symbol:?}; a frame stroke or a text cell punched the scrollbar"
            );
            let frame = buf[(right_x, y)].symbol().to_string();
            let frame_fg = buf[(right_x, y)].style().fg;
            assert_eq!(
                frame, "\u{2502}",
                "right frame at ({right_x},{y}) stays │ beside the track"
            );
            assert_eq!(frame_fg, Some(white));
            let gap = buf[(gap_x, y)].symbol().to_string();
            assert!(
                gap != "\u{2502}" && gap != "|" && gap != "\u{2588}",
                "gap cell at ({gap_x},{y}) is {gap:?}; that is a second bar beside the track"
            );
            if symbol == "\u{2588}" {
                thumb_cells += 1;
                if !in_run {
                    runs += 1;
                    in_run = true;
                }
            } else {
                in_run = false;
            }
        }
        assert!(thumb_cells > 0, "the scrollbar thumb is painted");
        assert_eq!(
            runs, 1,
            "the thumb is one continuous run; separated segments mean a row cleared a track cell"
        );

        let divider = &buf[(track_x, div_y)];
        assert_eq!(
            divider.symbol(),
            "\u{2500}",
            "the footer divider still crosses the track column"
        );
        assert_eq!(
            divider.style().fg,
            Some(theme.bg_base),
            "the footer divider stays the muted canvas hairline"
        );
        assert_ne!(divider.symbol(), "\u{2588}");

        let copy = viewer
            .plan_ref()
            .expect("plan extras")
            .copy_button_area
            .expect("copy stays a header control");
        assert_eq!(buf[(copy.x, copy.y)].symbol(), "[");
        assert_eq!(
            buf[(copy.x, copy.y)].style().fg,
            Some(theme.gray),
            "header brackets stay theme.gray"
        );

        let mut squashed = String::new();
        for y in 0..full.height {
            for x in 0..full.width {
                let Some(cell) = buf.cell((x, y)) else {
                    continue;
                };
                for ch in cell.symbol().chars() {
                    if ch.is_whitespace()
                        || ('\u{2500}'..='\u{257F}').contains(&ch)
                        || ('\u{2580}'..='\u{259F}').contains(&ch)
                    {
                        continue;
                    }
                    squashed.push(ch);
                }
            }
        }
        assert!(
            squashed.contains("Theuserwantsthestatusrowtoshowtwotokens."),
            "the owed sentence stays in the text columns"
        );
    }

    /// Owed outcome: "A source line longer than the pane wraps. After a
    /// scroll, the right-hand cells of that sentence are still that
    /// sentence, in order, and they are not the scrollbar glyph."
    #[test]
    fn plan_pane_scroll_keeps_each_wrapped_sentence_in_order() {
        use crate::views::list_pane::{ListItem, line_display_width};

        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();
        // One source line, longer than the plan pane, so it wraps. The
        // first word sits on the first wrapped row. The last word sits on
        // a later wrapped row.
        let owed_words = [
            "AlphaOne",
            "BravoTwo",
            "CharlieThree",
            "DeltaFour",
            "EchoFive",
            "FoxtrotSix",
            "GolfSeven",
            "HotelEight",
            "IndiaNine",
            "JulietTen",
            "KiloEleven",
            "LimaTwelve",
            "MikeThirteen",
            "NovemberFourteen",
            "OscarFifteen",
            "PapaSixteen",
            "QuebecSeventeen",
            "RomeoEighteen",
            "SierraNineteen",
            "TangoTwenty",
        ];
        let sentence = format!("{}.", owed_words.join(" "));
        let mut body = format!("# Proposed plan.\n\n{sentence}\n");
        for n in 1..=40 {
            body.push_str(&format!("line {n:02}\n"));
        }

        let mut viewer =
            LineViewerState::open_markdown_content("plan.md", body, None).expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let sentence_idx = viewer
            .lines
            .iter()
            .position(|item| {
                matches!(
                    item,
                    PlanViewerItem::Source(source) if source.plain_text.contains("AlphaOne")
                )
            })
            .expect("the long sentence is one source line");
        let sentence_y = viewer.list_state.layout().virtual_y(sentence_idx);
        let sentence_h = viewer.list_state.layout().item_height(sentence_idx);
        assert!(
            sentence_h >= 2,
            "the source line is longer than the pane and must wrap; height was {sentence_h}"
        );
        viewer
            .list_state
            .set_scroll_offset(sentence_y.saturating_add(1));

        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        assert_eq!(
            viewer.list_state.scroll_offset(),
            sentence_y + 1,
            "the scroll stays one row into the wrapped sentence"
        );
        assert_eq!(
            viewer.list_state.first_item_skip_rows(),
            1,
            "the first visible row is the continuation of the wrapped sentence"
        );

        let content = viewer.last_popup_area.expect("plan text area");
        let track = viewer
            .list_state
            .scrollbar_area()
            .expect("scrolled plan paints a scrollbar");
        let prefix_w = viewer
            .lines
            .get(sentence_idx)
            .and_then(|item| item.prefix())
            .map(|prefix| line_display_width(&prefix) as u16)
            .unwrap_or(0);
        let text_x = content.x.saturating_add(prefix_w);
        assert!(
            track.x > text_x,
            "the sentence text sits left of the scrollbar"
        );

        // Owed outcome: a source line longer than the pane wraps. After a
        // scroll, the right-hand cells of that sentence are still that
        // sentence, in order, and they are not the scrollbar glyph.
        let mut visible = String::new();
        let mut sentence_rows = 0u16;
        for y in content.y..content.y.saturating_add(content.height) {
            let Some(PlanViewerItem::Source(source)) = viewer.item_at_screen_row(y, content) else {
                continue;
            };
            if !source.plain_text.contains("AlphaOne") {
                continue;
            }
            sentence_rows = sentence_rows.saturating_add(1);
            for x in text_x..track.x {
                let symbol = buf[(x, y)].symbol();
                assert_ne!(
                    symbol, "\u{2588}",
                    "right-hand cell at ({x},{y}) is the scrollbar glyph, not the sentence"
                );
                visible.push_str(symbol);
            }
        }
        assert!(
            sentence_rows > 0,
            "the wrapped sentence stays on screen after the scroll"
        );
        let sentence_flat: String = sentence.chars().filter(|ch| !ch.is_whitespace()).collect();
        let flat: String = visible.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(
            !flat.contains("AlphaOne"),
            "after the scroll the head is painted on the visible rows, so the right-hand cells are not that sentence in order; visible={flat:?}"
        );
        assert!(
            flat.contains("TangoTwenty"),
            "the tail of the wrapped sentence is missing after the scroll; visible={flat:?}"
        );
        assert!(
            sentence_flat.contains(&flat),
            "the right-hand cells are not that sentence in order; visible={flat:?}"
        );
    }

    /// A sentence longer than the approval pane wraps onto a second row of
    /// the same sentence. The first row ends on a word boundary. The next
    /// row is not a different fragment.
    #[test]
    fn plan_approval_second_row_continues_the_same_sentence() {
        use crate::views::list_pane::{ListItem, line_display_width};

        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();
        let words = [
            "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel", "India",
            "Juliet", "Kilo", "Lima", "Mike", "November", "Oscar", "Papa", "Quebec", "Romeo",
            "Sierra", "Tango", "Uniform", "Victor", "Whiskey", "Xray", "Yankee", "Zulu",
        ];
        let mut sentence_words = Vec::new();
        for _ in 0..12 {
            sentence_words.extend_from_slice(&words);
        }
        let sentence = format!("{}.", sentence_words.join(" "));
        let body = format!("# Proposed plan.\n\n{sentence}\nNEXTFRAGMENT\n");

        for fullscreen in [false, true] {
            let mut viewer = LineViewerState::open_markdown_content("plan.md", body.clone(), None)
                .expect("open plan");
            viewer.kind = LineViewerKind::PlanPreview;
            viewer.fullscreen = fullscreen;
            viewer.plan_mut().feedback_active = false;
            viewer.plan_mut().show_action_buttons = true;

            let full = Rect::new(0, 0, 100, 30);
            let mut buf = Buffer::empty(full);
            render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

            let sentence_idx = viewer
                .lines
                .iter()
                .position(|item| {
                    matches!(
                        item,
                        PlanViewerItem::Source(source) if source.plain_text.contains("Alpha Bravo")
                    )
                })
                .expect("the long sentence is one source line");
            let sentence_h = viewer.list_state.layout().item_height(sentence_idx);
            assert!(
                sentence_h >= 2,
                "fullscreen={fullscreen} item height was {sentence_h}, want at least 2"
            );

            let content = viewer.last_popup_area.expect("plan text area");
            let prefix_w = viewer
                .lines
                .get(sentence_idx)
                .and_then(|item| item.prefix())
                .map(|prefix| line_display_width(&prefix) as u16)
                .unwrap_or(0);
            let text_x = content.x.saturating_add(prefix_w);
            let text_end = viewer
                .list_state
                .scrollbar_area()
                .map(|track| track.x)
                .unwrap_or(content.x.saturating_add(content.width));
            assert!(text_end > text_x, "fullscreen={fullscreen} content column");

            let row_string = |buffer: &Buffer, y: u16| -> String {
                let mut out = String::new();
                for x in text_x..text_end {
                    if let Some(cell) = buffer.cell((x, y)) {
                        out.push_str(cell.symbol());
                    }
                }
                out.trim().to_string()
            };

            let sentence_y = viewer.list_state.layout().virtual_y(sentence_idx);
            let scroll = viewer.list_state.scroll_offset();
            let y0 = content
                .y
                .saturating_add(sentence_y.saturating_sub(scroll) as u16);
            let y1 = y0.saturating_add(1);
            let row0 = row_string(&buf, y0);
            let row1 = row_string(&buf, y1);

            assert!(
                !row0.contains("NEXTFRAGMENT"),
                "fullscreen={fullscreen} row 0 is a different fragment: {row0:?}"
            );
            assert!(
                !row1.contains("NEXTFRAGMENT"),
                "fullscreen={fullscreen} row 1 is a different fragment: {row1:?}"
            );
            let sentence_words_owned: Vec<&str> = sentence.split_whitespace().collect();
            let row0_words: Vec<&str> = row0.split_whitespace().collect();
            let row1_words: Vec<&str> = row1.split_whitespace().collect();
            assert!(
                !row0_words.is_empty() && !row1_words.is_empty(),
                "fullscreen={fullscreen} blank wrap row row0={row0:?} row1={row1:?}"
            );
            assert!(
                sentence_words_owned.starts_with(row0_words.as_slice()),
                "fullscreen={fullscreen} first row is not a word-boundary prefix: {row0:?}"
            );
            let rest = &sentence_words_owned[row0_words.len()..];
            assert!(
                rest.starts_with(row1_words.as_slice()),
                "fullscreen={fullscreen} second row does not continue the same sentence: {row1:?}"
            );
        }
    }

    /// Full-width plan pane below 200 columns (`PlanPreview`, fullscreen
    /// off). A 100-column draw is the whole terminal. The title and the
    /// body phrase still wrap inside the visible content column. The
    /// line-number gutter, `SOFT_PLAN_TEXT_INSET` (5), and the scrollbar
    /// stay inside the frame and leave every letter of those strings in
    /// that column.
    #[test]
    fn half_width_plan_pane_wraps_the_title_and_the_bottom_right_phrase_inside_the_content_column()
    {
        use crate::views::list_pane::{ListItem, line_display_width};

        let _pin = crate::theme::cache::pin_theme();
        crate::theme::cache::set(crate::theme::ThemeKind::Doge);
        let theme = crate::theme::Theme::doge();
        let white = Color::Rgb(255, 255, 255);
        let title = "Move the copy control, fix the wide status row, and choose one of the four cells before the scrollbar clips a letter";
        let phrase = "from that bottom-right corner";
        let sentence = format!(
            "The copy control moves away from that {phrase} and every letter stays inside this content column."
        );
        let mut body = format!("# {title}\n\nProposed plan.\n\n{sentence}\n");
        for n in 1..=40 {
            body.push_str(&format!("line {n:02}\n"));
        }

        let mut viewer =
            LineViewerState::open_markdown_content("plan.md", body, None).expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.fullscreen = false;
        viewer.plan_mut().feedback_active = false;
        viewer.plan_mut().show_action_buttons = true;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let pane_w = LineViewerState::soft_plan_pane_width(full.width);
        let pane_x = full.width.saturating_sub(pane_w);
        let right_x = pane_x + pane_w - 1;
        let top_y = full.y;
        let bottom_y = full.y + full.height - 1;
        assert_eq!(
            pane_w, 100,
            "a 100-column draw keeps a full-width plan pane"
        );
        assert_eq!(LineViewerState::SOFT_PLAN_TEXT_INSET, 5);

        for (x, y, glyph) in [
            (pane_x, top_y, "\u{256d}"),
            (right_x, top_y, "\u{256e}"),
            (pane_x, bottom_y, "\u{2570}"),
            (right_x, bottom_y, "\u{256f}"),
        ] {
            let cell = &buf[(x, y)];
            assert_eq!(cell.symbol(), glyph, "view-plan frame corner at ({x},{y})");
            assert_eq!(
                cell.style().fg,
                Some(white),
                "view-plan frame corner at ({x},{y}) stays white"
            );
        }

        let header = row_text(&buf, top_y);
        assert!(
            header.contains("plan.md"),
            "the header stays plan.md; row={header:?}"
        );
        let plan = viewer.plan_ref().expect("plan extras");
        for area in [
            plan.search_button_area
                .expect("search stays a header control"),
            plan.copy_button_area.expect("copy stays a header control"),
            viewer
                .fullscreen_button_area
                .expect("enlarge stays a header control"),
            viewer
                .close_button_area
                .expect("close stays a header control"),
        ] {
            assert_eq!(buf[(area.x, area.y)].symbol(), "[");
            assert_eq!(buf[(area.x + 2, area.y)].symbol(), "]");
        }

        let modal = viewer.last_modal_area.expect("soft plan pane");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let footer = row_text(&buf, footer_y).to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                footer.contains(needle),
                "footer stays Approve  Comment  Revise  Exit; missing {needle} in {footer:?}"
            );
        }

        let content = viewer.last_popup_area.expect("plan text area");
        assert_eq!(
            content.x,
            pane_x + 1 + LineViewerState::SOFT_PLAN_TEXT_INSET,
            "the 5-column inset sits inside the frame"
        );
        let track = viewer
            .list_state
            .scrollbar_area()
            .expect("enough lines to paint a scrollbar");
        assert_eq!(track.width, 1, "the scrollbar is one column");
        assert!(
            track.x + track.width <= right_x,
            "the scrollbar stays inside the white frame"
        );
        let text_end = track.x.saturating_sub(SCROLLBAR_TOTAL_COLS - track.width);
        assert!(
            text_end < track.x,
            "the gap column sits between the words and the scrollbar"
        );

        let title_idx = viewer
            .lines
            .iter()
            .position(|item| {
                matches!(
                    item,
                    PlanViewerItem::Source(source) if source.plain_text.contains(title)
                )
            })
            .expect("the title is one source line");
        let prefix_w = viewer
            .lines
            .get(title_idx)
            .and_then(|item| item.prefix())
            .map(|prefix| line_display_width(&prefix) as u16)
            .unwrap_or(0);
        assert!(prefix_w >= 2, "the line-number gutter is inside the frame");
        let text_x = content.x.saturating_add(prefix_w);
        assert!(text_x > content.x, "the gutter sits left of the words");
        assert!(
            text_end > text_x,
            "the gutter, the inset, and the scrollbar leave a content column"
        );
        let column_w = text_end - text_x;
        assert!(
            (column_w as usize) < title.chars().count(),
            "the title is longer than the {column_w}-column content width, so it wraps"
        );
        assert!(
            (column_w as usize) < sentence.chars().count(),
            "the body line is longer than the {column_w}-column content width, so it wraps"
        );
        assert!(
            viewer.list_state.layout().item_height(title_idx) >= 2,
            "the title wraps onto a second row inside the content column"
        );
        let sentence_idx = viewer
            .lines
            .iter()
            .position(|item| {
                matches!(
                    item,
                    PlanViewerItem::Source(source) if source.plain_text.contains(phrase)
                )
            })
            .expect("the body phrase is one source line");
        assert!(
            viewer.list_state.layout().item_height(sentence_idx) >= 2,
            "the body line wraps onto a second row inside the content column"
        );

        let squash_source = |needle: &str| -> String {
            let mut visible = String::new();
            for y in content.y..content.y.saturating_add(content.height) {
                let Some(PlanViewerItem::Source(source)) = viewer.item_at_screen_row(y, content)
                else {
                    continue;
                };
                if !source.plain_text.contains(needle) {
                    continue;
                }
                for x in text_x..text_end {
                    visible.push_str(buf[(x, y)].symbol());
                }
            }
            visible.chars().filter(|ch| !ch.is_whitespace()).collect()
        };
        let title_flat = squash_source(title);
        let title_owed: String = title.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(
            title_flat.contains(&title_owed),
            "the content column must contain the whole title, with every letter left of the scrollbar; visible={title_flat:?}"
        );
        let phrase_flat = squash_source(phrase);
        let phrase_owed: String = phrase.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(
            phrase_flat.contains(&phrase_owed),
            "the content column must contain the whole phrase `from that bottom-right corner`, with every letter left of the scrollbar; visible={phrase_flat:?}"
        );
        let proposed_flat = squash_source("Proposed plan.");
        assert!(
            proposed_flat.contains("Proposedplan."),
            "SOFT_PLAN_TEXT_INSET stays padding and keeps Proposed plan.; visible={proposed_flat:?}"
        );

        for y in content.y..content.y.saturating_add(content.height) {
            for x in text_end..track.x.saturating_add(track.width) {
                let symbol = buf[(x, y)].symbol();
                let covers_a_letter = symbol.chars().any(|ch| ch.is_alphanumeric() || ch == '-');
                assert!(
                    !covers_a_letter,
                    "column {x} at row {y} holds {symbol:?}; the scrollbar and its gap must leave that letter in the content column"
                );
            }
        }
    }

    /// A tall narrow terminal, including 100, 120, and 160 columns, is the
    /// full-width class. 200 is the first width that is clearly wider than
    /// that screenshot class, so the pane is about half there. Footer
    /// buttons and the comment field stay inside the pane.
    #[test]
    fn narrow_terminal_plan_view_is_full_width_and_wide_terminal_is_about_half() {
        let message = "full width below 200 columns, about half at 200 and above";
        assert_eq!(LineViewerState::soft_plan_pane_width(160), 160, "{message}");
        assert_eq!(LineViewerState::soft_plan_pane_width(100), 100, "{message}");
        assert_eq!(LineViewerState::soft_plan_pane_width(200), 100, "{message}");

        for width in [100u16, 200] {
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
            viewer.plan_mut().show_revision_prompt = true;
            viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Comment);
            viewer.plan_mut().revision_prompt_text.clear();

            let full = Rect::new(0, 0, width, 30);
            let mut buf = Buffer::empty(full);
            let theme = crate::theme::Theme::current();
            render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

            let pane_w = LineViewerState::soft_plan_pane_width(width);
            let pane_x = full.width.saturating_sub(pane_w);
            let pane_right = pane_x.saturating_add(pane_w);
            let plan = viewer.plan_ref().expect("plan extras");
            let prompt = plan
                .revision_prompt_area
                .expect("the comment field stays on screen");
            assert!(
                prompt.x >= pane_x && prompt.x.saturating_add(prompt.width) <= pane_right,
                "comment field cells must not start left of the pane or run past the right edge; width={width} prompt={prompt:?} pane_x={pane_x} pane_right={pane_right}"
            );
            for (name, area) in [
                ("approve", plan.approve_button_area),
                ("comment", plan.comment_button_area),
                ("revise", plan.send_button_area),
                ("exit", plan.abandon_button_area),
            ] {
                let Some(area) = area else {
                    panic!("{name} missing from the plan view at width {width}");
                };
                assert!(
                    area.x >= pane_x && area.x.saturating_add(area.width) <= pane_right,
                    "{name} cells must not start left of the pane or run past the right edge; width={width} area={area:?} pane_x={pane_x} pane_right={pane_right}"
                );
                let row = row_text(&buf, area.y);
                assert!(
                    row.to_ascii_lowercase().contains(name),
                    "the {name} button stays on screen inside the plan view; row={row:?}"
                );
            }
            let prompt_row = row_text(&buf, prompt.y.saturating_add(1));
            assert!(
                prompt_row.contains("Type a revision") || prompt_row.contains("Type your comment"),
                "the comment field stays on screen inside the plan view; row={prompt_row:?}"
            );
        }
    }

    /// File-backed plan approval sets `feedback_active()` true on the side
    /// panel whose footer is `Approve  Comment  Revise  Exit`. That footer
    /// is not the feedback composer. The header must still include `[✗]`.
    /// Search, copy, and enlarge stay. This test does not remove `[build]`
    /// or `[plan]`.
    #[test]
    fn plan_approval_header_shows_the_close_control() {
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
        assert!(
            viewer.feedback_active(),
            "file-backed plan approval sets feedback_active() true on this side panel"
        );

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        assert!(
            viewer.feedback_active(),
            "drawing the approval screen must leave feedback_active() true"
        );
        let modal = viewer.last_modal_area.expect("approval side panel");
        let footer_y = modal.y + modal.height.saturating_sub(1);
        let footer = row_text(&buf, footer_y);
        let lower = footer.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "approval footer must name {needle}; got {footer:?}"
            );
        }
        assert!(
            footer.contains("Approve  Comment  Revise  Exit"),
            "approval footer is Approve  Comment  Revise  Exit; got {footer:?}"
        );
        assert!(
            !footer.contains('|'),
            "approval footer must not paint a pipe; got {footer:?}"
        );
        assert!(
            !lower.contains("clarify"),
            "this approval footer is not the feedback composer; got {footer:?}"
        );

        let plan = viewer.plan_ref().expect("plan extras");
        assert_title_bar_copy_left_of_enlarge(&buf, plan, footer_y);
        assert_title_bar_search_left_of_copy(&buf, plan);
        let search = plan
            .search_button_area
            .expect("search stays on the approval header");
        let copy = plan
            .copy_button_area
            .expect("copy stays on the approval header");
        let enlarge = viewer
            .fullscreen_button_area
            .expect("enlarge stays on the approval header");
        for area in [search, copy, enlarge] {
            assert_eq!(area.width, 3, "search, copy, and enlarge stay 3 columns");
            assert_eq!(area.height, 1, "search, copy, and enlarge stay one row");
        }
        assert_eq!(
            buf[(enlarge.x + 1, enlarge.y)].symbol(),
            crate::glyphs::enlarge(),
            "enlarge stays"
        );

        let header = row_text(&buf, search.y);
        let close_label = crate::glyphs::ballot_x_button();
        assert!(
            header.contains(close_label),
            "close is omitted on this screen; the header must include the three-column close control {close_label}; got {header:?}"
        );
        let close = viewer.close_button_area.expect(
            "close is omitted on this screen; the hit target must cover the three-column close control",
        );
        assert_eq!(close.width, 3, "the close control is three columns");
        assert_eq!(close.height, 1, "the close control is one row");
        assert_eq!(close.y, search.y, "close stays on the header row");
        assert_eq!(
            buf[(close.x, close.y)].symbol(),
            "[",
            "close control opens with a square bracket"
        );
        assert_eq!(
            buf[(close.x + 1, close.y)].symbol(),
            crate::glyphs::ballot_x(),
            "close control is [✗]"
        );
        assert_eq!(
            buf[(close.x + 2, close.y)].symbol(),
            "]",
            "close control closes with a square bracket"
        );
        for dx in 0..3u16 {
            let col = close.x.saturating_add(dx);
            assert!(
                close.contains((col, close.y).into()),
                "the hit target must cover [✗]; close is omitted on this screen when the rect misses column {col}"
            );
        }
        assert_eq!(
            enlarge.x + enlarge.width + 1,
            close.x,
            "one-cell gap between enlarge and close"
        );
        assert!(search.x + search.width < copy.x);
        assert!(copy.x + copy.width < enlarge.x);
        assert!(enlarge.x + enlarge.width < close.x);
    }

    /// Approval screen: plan text is visible and the idle footer is
    /// `Approve  Comment  Revise  Exit`. Idle Preview does not paint
    /// `Type a revision...`. After Revise, planning uses the L1 composer
    /// and the pane still has no second boxed field. This is not the
    /// drafting screen, and it is not the pane after Approve has started
    /// implement.
    #[test]
    fn plan_approval_screen_shows_a_prompt_input_while_the_revise_footer_is_up() {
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
        viewer.plan_mut().show_revision_prompt = false;
        assert!(
            viewer.feedback_active(),
            "this is the approval screen, not the drafting screen"
        );

        let full = Rect::new(0, 0, 100, 30);
        let theme = crate::theme::Theme::current();
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let screen = (0..full.height)
            .map(|y| row_text(&buf, y))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            screen.contains("File-backed approval"),
            "the approval screen shows the plan text:\n{screen}"
        );
        let footer_y = (0..full.height).find(|&y| {
            let lower = row_text(&buf, y).to_ascii_lowercase();
            ["approve", "comment", "revise", "exit"]
                .iter()
                .all(|word| lower.contains(word))
        });
        let footer_y = footer_y.unwrap_or_else(|| {
            panic!("approval footer Approve  Comment  Revise  Exit is missing:\n{screen}")
        });
        let footer = row_text(&buf, footer_y);
        assert!(
            footer.contains("Approve  Comment  Revise  Exit"),
            "approval footer is Approve  Comment  Revise  Exit; got {footer:?}"
        );
        assert!(
            !footer.contains('|'),
            "approval footer must not paint a pipe; got {footer:?}"
        );
        assert!(
            !screen.contains("Type a revision"),
            "idle Preview with the four CTAs must not paint Type a revision...:\n{screen}"
        );
        assert!(
            viewer
                .plan_ref()
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "idle Preview has no in-panel revision prompt hit target"
        );

        viewer.plan_mut().show_revision_prompt = true;
        viewer.plan_mut().selected_cta = Some(SelectedPlanCta::Revise);
        let mut buf = Buffer::empty(full);
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);
        let revise_screen = (0..full.height)
            .map(|y| row_text(&buf, y))
            .collect::<Vec<_>>()
            .join("\n");
        let revise_footer_y = (0..full.height).find(|&y| {
            let lower = row_text(&buf, y).to_ascii_lowercase();
            ["approve", "comment", "revise", "exit"]
                .iter()
                .all(|word| lower.contains(word))
        });
        let _revise_footer_y = revise_footer_y.unwrap_or_else(|| {
            panic!(
                "Revise-clicked footer Approve  Comment  Revise  Exit is missing:\n{revise_screen}"
            )
        });
        assert!(
            !revise_screen.contains("Type a revision"),
            "after Revise the plan pane must not paint Type a revision...; planning uses the L1 composer:\n{revise_screen}"
        );
        assert!(
            viewer
                .plan_ref()
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "after Revise a second in-panel boxed field is the bug"
        );
    }

    /// Idle Preview footer is the four CTAs. `Type a revision...` is only
    /// after Revise. Today's paint still puts the placeholder on idle.
    #[test]
    fn plan_approval_idle_does_not_show_type_a_revision_while_approve_comment_revise_exit_are_idle()
    {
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
        viewer.plan_mut().show_revision_prompt = false;

        let full = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(full);
        let theme = crate::theme::Theme::current();
        render_line_viewer(&mut buf, full, &mut viewer, Path::new("/tmp"), &theme, 0);

        let screen = (0..full.height)
            .map(|y| row_text(&buf, y))
            .collect::<Vec<_>>()
            .join("\n");
        let lower = screen.to_ascii_lowercase();
        for needle in ["approve", "comment", "revise", "exit"] {
            assert!(
                lower.contains(needle),
                "idle footer must name {needle}:\n{screen}"
            );
        }
        assert!(
            !screen.contains("Type a revision"),
            "idle Preview must not paint Type a revision... while Approve  Comment  Revise  Exit are idle:\n{screen}"
        );
        assert!(
            viewer
                .plan_ref()
                .is_some_and(|plan| plan.revision_prompt_area.is_none()),
            "idle Preview must not reserve an in-panel revision prompt"
        );
    }

    /// Query `plan` matches `Plan` and `PLAN`. Reuse LineViewerState search.
    /// n/N jump after Enter accepts the search.
    #[test]
    fn isolated_preview_search_query_plan_matches_plan_and_plan() {
        use crate::views::list_pane::InputBarMode;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut viewer = LineViewerState::open_markdown_content(
            "plan.md",
            "# Plan\n\nThen PLAN is next\n".to_owned(),
            None,
        )
        .expect("open plan");
        viewer.kind = LineViewerKind::PlanPreview;
        viewer.prepare_layout(80, 24);
        viewer.list_state.open_search(&viewer.lines);
        assert_eq!(
            viewer.list_state.input_mode(),
            Some(InputBarMode::Search),
            "open_search must reuse :search, not a second engine"
        );
        for ch in ['p', 'l', 'a', 'n'] {
            viewer.list_state.handle_key_event(
                &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &viewer.lines,
            );
        }
        assert_eq!(viewer.list_state.input_textarea().text(), "plan");
        viewer.list_state.handle_key_event(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &viewer.lines,
        );
        assert!(
            viewer.list_state.input_mode().is_none(),
            "Enter accepts search and closes the input bar"
        );
        assert!(
            viewer.list_state.match_count() >= 2,
            "query plan must match Plan and PLAN; got {}",
            viewer.list_state.match_count()
        );
        let first = viewer.list_state.matcher().and_then(|m| m.current_match);
        viewer.list_state.handle_key_event(
            &KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
            &viewer.lines,
        );
        let second = viewer.list_state.matcher().and_then(|m| m.current_match);
        assert_ne!(first, second, "n jumps to the next hit");
        viewer.list_state.handle_key_event(
            &KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT),
            &viewer.lines,
        );
        let back = viewer.list_state.matcher().and_then(|m| m.current_match);
        assert_eq!(back, first, "N jumps to the previous hit");
    }
}
