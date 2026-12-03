//! Unified overlay panel showing both background tasks and subagents in a single interleaved list.
//!
//! It replaces the separate `BgTaskPane` and `SubagentPane`.
//! Items are sorted running-first, then by start time (newest first).
//! Each entry dispatches to the correct action type (kill task vs kill agent, view output vs view session) based on its variant.
use super::list_pane::{
    ListItem, ListPane, ListPaneConfig, ListPaneState, ListPaneStyle, WrapMode,
};
use super::overlay::OverlayState;
use crate::app::agent::{BgTaskState, BgTaskStatus, ScheduledTaskInfo};
use crate::app::agent_view::l2_token_tracking::{
    LiveJobRowInput, STANDING_WRAP_ESTIMATE_TOKENS, STANDING_WRAP_ESTIMATE_WALL,
    display_live_job_row, format_subagents_row_figure, shown_nested_count,
    spawned_with_no_sample_yet, subagent_overlay_status_cell, sum_shown_counts_once,
};
use crate::app::subagent::{
    SubagentInfo, format_context_badge, format_live_l3_count, format_subagent_label,
    is_l2_list_row, l3_rows_for_l2, live_l3_count, subagent_list_row_usage,
};
use crate::appearance::LayoutConfig;
use crate::scrollback::layout::HorizontalLayout;
use crate::syntax::get_syntect;
use crate::theme::{Theme, ThemeKind};
use crate::util::format_duration;
use crate::views::subagents_list_host_tasks::{
    HostTask, SubagentsListRow, running_host_tasks, session_context_agents_running_sentence,
    subagents_list_rows,
};
use crossterm::event::{KeyEvent, MouseEventKind};
use jiff::Timestamp;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::StatefulWidget;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::{Instant, SystemTime};
use unicode_width::UnicodeWidthStr;
const SPINNER_DIVISOR: u64 = 4;

/// Running-row frames. DOGE uses the striped downward marquee. Other themes use the dot spinner.
fn activity_spinner_frames() -> &'static [&'static str] {
    if Theme::current_kind() == ThemeKind::Doge {
        crate::glyphs::doge_striped_down_frames()
    } else {
        crate::glyphs::dot_spinner_frames()
    }
}
/// Highlight a shell command string into styled spans. Uses syntect with the best available grammar
/// for the platform: tries "powershell" first on Windows, falls back to "bash". Returns plain
/// `theme.command` color if no grammar matches. Results should be cached.
pub fn highlight_bash_command(command: &str) -> Vec<Span<'static>> {
    let syntect = get_syntect();
    let grammar = if cfg!(windows) { "powershell" } else { "bash" };
    let Some(mut hl) = syntect
        .highlight_lines_for_token(grammar)
        .or_else(|| syntect.highlight_lines_for_token("bash"))
    else {
        let theme = Theme::current();
        return vec![Span::styled(
            command.to_string(),
            Style::default().fg(theme.command),
        )];
    };
    let line = format!("{command}\n");
    match hl.highlight_line(&line, &syntect.syntax_set) {
        Ok(ranges) => {
            let mut spans = Vec::new();
            for (style, segment) in ranges {
                let mut text = segment.to_owned();
                while text.ends_with('\n') || text.ends_with('\r') {
                    text.pop();
                }
                if text.is_empty() {
                    continue;
                }
                spans.push(Span::styled(
                    text,
                    crate::syntax::syntect_to_ratatui_fg(style),
                ));
            }
            if spans.is_empty() {
                let theme = Theme::current();
                vec![Span::styled(
                    command.to_string(),
                    Style::default().fg(theme.command),
                )]
            } else {
                spans
            }
        }
        Err(_) => {
            let theme = Theme::current();
            vec![Span::styled(
                command.to_string(),
                Style::default().fg(theme.command),
            )]
        }
    }
}
/// Dim highlighted spans by blending each color toward background.
fn dim_spans(spans: &[Span<'static>], blend_factor: f32) -> Vec<Span<'static>> {
    let theme = Theme::current();
    spans
        .iter()
        .map(|span| {
            let fg = span
                .style
                .fg
                .and_then(|fg| crate::render::color::blend_color(theme.bg_base, fg, blend_factor))
                .or(span.style.fg);
            let style = Style::default().fg(fg.unwrap_or(theme.gray));
            Span::styled(span.content.clone(), style)
        })
        .collect()
}
/// Format an stdout line count as a compact `(N)` badge with SI scaling. Truncation (not rounding)
/// is used throughout so the badge never overstates the count. When `truncated` is `true`, a `+` is
/// inserted before the closing paren (`(2.0k+)`) to signal "at least this many".
fn format_line_count_badge(count: usize, truncated: bool) -> String {
    if count == 0 {
        return String::new();
    }
    let suffix = if truncated { "+" } else { "" };
    if count < 1_000 {
        return format!("({count}{suffix})");
    }
    if count < 10_000 {
        let tenths = count / 100;
        return format!("({}.{}k{suffix})", tenths / 10, tenths % 10);
    }
    if count < 1_000_000 {
        return format!("({}k{suffix})", count / 1_000);
    }
    if count < 10_000_000 {
        let tenths = count / 100_000;
        return format!("({}.{}M{suffix})", tenths / 10, tenths % 10);
    }
    format!("({}M{suffix})", count / 1_000_000)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEntryId {
    BgTask(String),
    Agent(String),
    Scheduled(String),
    Workflow(String),
}
/// Logical group a [`TaskEntry`] belongs to.
/// Drives both the sort order (so each kind is contiguous) and the collapsible group headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupKind {
    Workflows,
    Subagents,
    Tasks,
    /// Recurring background processes: `monitor` tasks and `/loop` scheduled tasks share one section.
    /// They stay contiguous (monitors first, then loops) via [`TaskEntry::type_order`].
    Watchers,
}
const GROUP_KIND_COUNT: usize = 4;
impl GroupKind {
    /// Display label shown in the group header.
    fn label(self) -> &'static str {
        match self {
            GroupKind::Workflows => "Workflows",
            GroupKind::Subagents => "Subagents",
            GroupKind::Tasks => "Tasks",
            GroupKind::Watchers => "Watchers",
        }
    }
    fn order(self) -> u8 {
        match self {
            GroupKind::Workflows => 0,
            GroupKind::Subagents => 1,
            GroupKind::Tasks => 2,
            GroupKind::Watchers => 3,
        }
    }
}
#[derive(Debug, Clone)]
pub enum TaskEntry {
    BgTask {
        id: u64,
        task_id: String,
        label: String,
        styled: Line<'static>,
        running: bool,
        start_time: SystemTime,
        /// True for `monitor` tool tasks, which sort into their own contiguous group (separate from one-shot bg commands).
        is_monitor: bool,
    },
    Agent {
        id: u64,
        subagent_id: String,
        child_session_id: String,
        label: String,
        styled: Line<'static>,
        running: bool,
        started_at: Instant,
        /// Capitalized persona / role / tag label (e.g. `Reviewer`, `Subagent`).
        /// Used to order subagents by display label within their group.
        type_label: String,
    },
    Scheduled {
        id: u64,
        task_id: String,
        label: String,
        styled: Line<'static>,
        started_at: Instant,
        linked_subagent: Option<String>,
    },
    Workflow {
        id: u64,
        name: String,
        label: String,
        styled: Line<'static>,
        running: bool,
        stoppable: bool,
        started_at: Instant,
    },
    /// Collapsible group header row (e.g. `▾ Subagents 2`).
    /// Not a task: selecting it and pressing Enter (or clicking it) toggles the group's collapse state.
    Header {
        group: GroupKind,
        styled: Line<'static>,
    },
}
/// Host figure for one Subagents row.
///
/// An L2 row is that L2's own context plus each L3 it spawned, once.
/// An L3 row is that L3 only. Absent counts are left out.
/// Depth and parent live on the attempt. The tip has no separate list-row flag.
fn host_tokens_for_painted_row(info: &SubagentInfo, all: &[&SubagentInfo]) -> Option<u64> {
    let child_ids: std::collections::HashSet<&str> = all
        .iter()
        .map(|row| row.child_session_id.as_ref())
        .collect();
    let own = shown_nested_count(
        info.child_session_id.as_ref(),
        info.attempt.tokens_used,
        info.attempt.tokens_past,
    );
    let is_l2 = !info.attempt.depth.is_some_and(|d| d >= 2)
        && !matches!(
            info.attempt.parent_session_id.as_deref(),
            Some(parent) if child_ids.contains(parent)
        );
    if !is_l2 {
        return own;
    }
    let mut seen = std::collections::HashSet::<&str>::new();
    let mut l3_counts = Vec::new();
    for row in all {
        if row.attempt.workflow_run_id.is_some() {
            continue;
        }
        if row.attempt.parent_session_id.as_deref() != Some(info.child_session_id.as_ref()) {
            continue;
        }
        let id = row.child_session_id.as_ref();
        if id == info.child_session_id.as_ref() || !seen.insert(id) {
            continue;
        }
        l3_counts.push(shown_nested_count(
            id,
            row.attempt.tokens_used,
            row.attempt.tokens_past,
        ));
    }
    sum_shown_counts_once(own, &l3_counts)
}

/// Drop a trailing ` (106.8k)` when that compact count is painted on its own.
/// A running figure `106.8k+` also strips the tail written without the plus.
/// Unrelated parentheses, such as `(review notes)`, stay.
fn strip_duplicate_compact_tail(description: &str, compact: Option<&str>) -> String {
    let Some(compact) = compact.filter(|text| !text.is_empty()) else {
        return description.to_string();
    };
    let exact = format!(" ({compact})");
    if let Some(stripped) = description.strip_suffix(&exact) {
        return stripped.to_string();
    }
    let Some(without_plus) = compact.strip_suffix('+') else {
        return description.to_string();
    };
    let without_plus_suffix = format!(" ({without_plus})");
    description
        .strip_suffix(&without_plus_suffix)
        .unwrap_or(description)
        .to_string()
}

/// Running rows that share a non-empty description and the same type label
/// collapse to the earliest start. A reviewer and a nameless subagent stay
/// distinct even when the description text matches.
fn duplicate_running_description_ids<'a>(
    listed: &[&'a SubagentInfo],
) -> std::collections::HashSet<&'a str> {
    let mut best: HashMap<String, (Instant, &str)> = HashMap::new();
    for info in listed {
        if !info.is_running() {
            continue;
        }
        let desc = info.description.trim();
        if desc.is_empty() {
            continue;
        }
        let (label, _) = format_subagent_label(info);
        let key = format!("{label}\n{desc}");
        let id = info.child_session_id.as_ref();
        match best.get(&key) {
            Some((started, _)) if *started <= info.attempt.started_at => {}
            _ => {
                best.insert(key, (info.attempt.started_at, id));
            }
        }
    }
    let mut skip = std::collections::HashSet::new();
    for info in listed {
        if !info.is_running() {
            continue;
        }
        let desc = info.description.trim();
        if desc.is_empty() {
            continue;
        }
        let (label, _) = format_subagent_label(info);
        let key = format!("{label}\n{desc}");
        let id = info.child_session_id.as_ref();
        if best.get(&key).is_some_and(|(_, winner)| *winner != id) {
            skip.insert(id);
        }
    }
    skip
}

impl TaskEntry {
    fn from_bg_task(
        task: &BgTaskState,
        highlight_cache: &mut HashMap<String, Vec<Span<'static>>>,
    ) -> Self {
        let description = task
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let running = task.status == BgTaskStatus::Running;
        let (label, styled) = if task.is_monitor {
            let theme = Theme::current();
            let text = description
                .map(|d| d.replace('\n', " "))
                .unwrap_or_else(|| task.command.trim().replace('\n', " "));
            let tag = task.display_kind();
            let desc_style = if running {
                Style::default().fg(theme.text_secondary)
            } else {
                Style::default().fg(theme.gray_bright)
            };
            let label = format!("{tag} {text}");
            let styled = Line::from(vec![
                Span::styled(format!("{tag} "), Style::default().fg(theme.accent_system)),
                Span::styled(text, desc_style),
            ]);
            (label, styled)
        } else if let Some(desc) = description {
            let one_line = desc.replace('\n', " ");
            let theme = Theme::current();
            const PREFIX: &str = "Task ";
            let desc_style = if running {
                Style::default().fg(theme.text_primary)
            } else {
                Style::default().fg(theme.gray_bright)
            };
            let label = format!("{PREFIX}{one_line}");
            let styled = Line::from(vec![
                Span::styled(PREFIX, Style::default().fg(theme.text_secondary)),
                Span::styled(one_line, desc_style),
            ]);
            (label, styled)
        } else {
            let trimmed = task.command.trim();
            let label = if let Some(nl) = trimmed.find('\n') {
                match trimmed.get(..nl) {
                    Some(first_line) => format!("{}\u{2026}", first_line.trim_end()),
                    None => trimmed.to_string(),
                }
            } else {
                trimmed.to_string()
            };
            let base_spans = highlight_cache
                .entry(label.clone())
                .or_insert_with(|| highlight_bash_command(&label))
                .clone();
            let spans = if running {
                base_spans
            } else {
                dim_spans(&base_spans, 0.45)
            };
            (label, Line::from(spans))
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        task.task_id.hash(&mut hasher);
        let id = hasher.finish();
        TaskEntry::BgTask {
            id,
            task_id: task.task_id.clone(),
            label,
            styled,
            running,
            start_time: task.start_time,
            is_monitor: task.is_monitor,
        }
    }
    fn from_subagent(info: &SubagentInfo) -> Self {
        Self::from_subagent_with_l3_count(info, 0, &[])
    }

    fn from_subagent_with_l3_count(
        info: &SubagentInfo,
        live_l3: usize,
        all: &[&SubagentInfo],
    ) -> Self {
        let theme = Theme::current();
        let (type_label, description) = format_subagent_label(info);
        let model_suffix = info
            .attempt
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let raw_type_color = if info.attempt.pending_kill {
            theme.accent_error
        } else if info.is_running() {
            theme.accent_running
        } else if info.attempt.status.as_deref() == Some("completed") {
            theme.accent_success
        } else {
            theme.accent_error
        };
        let type_color = if info.is_running() || info.attempt.pending_kill {
            raw_type_color
        } else {
            crate::render::color::blend_color(theme.bg_base, raw_type_color, 0.45)
                .unwrap_or(raw_type_color)
        };
        let type_style = Style::default().fg(type_color);
        let desc_style = if info.is_running() {
            Style::default().fg(theme.text_primary)
        } else {
            Style::default().fg(theme.gray_bright)
        };
        const ACTIVITY_DESC_MAX_WIDTH: usize = 40;
        let raw_activity = info
            .is_running()
            .then_some(info.attempt.activity_label.as_deref())
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // A stale Preparing label is not the live tool. Use the last tool
        // once. With no tool, omit the suffix.
        let activity: Option<&str> = raw_activity.and_then(|label| {
            if label.to_ascii_lowercase().contains("preparing") {
                info.attempt
                    .tools_used
                    .last()
                    .map(|tool| tool.as_ref())
                    .filter(|tool| !tool.is_empty())
            } else {
                Some(label)
            }
        });
        let host_figure =
            host_tokens_for_painted_row(info, all).or_else(|| subagent_list_row_usage(info, all));
        let compact = format_subagents_row_figure(host_figure, info.is_running())
            .filter(|text| !text.is_empty());
        let display_description = strip_duplicate_compact_tail(&description, compact.as_deref());
        let shown_desc = match activity {
            Some(_) => crate::render::line_utils::truncate_str(
                &display_description,
                ACTIVITY_DESC_MAX_WIDTH,
            ),
            None => display_description.clone(),
        };
        let type_sep = if display_description.is_empty() {
            ""
        } else {
            " "
        };
        let mut spans = vec![
            Span::styled(format!("{type_label}{type_sep}"), type_style),
            Span::styled(shown_desc, desc_style),
        ];
        if let Some(ref compact) = compact {
            spans.push(Span::styled(format!(" ({compact})"), desc_style));
        }
        // A host figure replaces the standing estimate. No host figure keeps
        // the labeled estimate on a row that was never spawned. A spawned row
        // with no sample yet omits the figure. This span must not say tokens.
        // Do not add the figure to the L1 total.
        let spawned_without_sample = spawned_with_no_sample_yet(info.child_session_id.as_ref());
        if info.is_running() && compact.is_none() && !spawned_without_sample {
            let elapsed_text = format_duration(info.display_elapsed());
            let shown = display_live_job_row(LiveJobRowInput {
                job: display_description.as_str(),
                estimate_wall: STANDING_WRAP_ESTIMATE_WALL,
                estimate_tokens: STANDING_WRAP_ESTIMATE_TOKENS,
                elapsed: &elapsed_text,
                host_tokens: host_figure,
            });
            debug_assert_eq!(shown.l1_tokens_added, 0);
            debug_assert!(!shown.wrote_grok_oss_sqlite);
            // Empty host text omits the token clause. The labeled estimate stays.
            let actual_clause = if shown.actual_tokens.is_empty() {
                ""
            } else {
                " · "
            };
            let live_text = format!(
                " {} · {}{actual_clause}{} · {}",
                shown.estimate_wall, shown.estimate_tokens, shown.actual_tokens, shown.elapsed
            );
            spans.push(Span::styled(live_text, desc_style));
        }
        if let Some(count) = format_live_l3_count(live_l3) {
            spans.push(Span::styled(
                format!(" · {count}"),
                Style::default().fg(theme.gray),
            ));
        }
        if let Some(activity) = activity {
            spans.push(Span::styled(
                format!(" \u{00b7} {activity}"),
                Style::default().fg(theme.gray),
            ));
        }
        let l3_suffix = format_live_l3_count(live_l3)
            .map(|c| format!(" · {c}"))
            .unwrap_or_default();
        let compact_suffix = compact
            .as_ref()
            .map(|count| format!(" ({count})"))
            .unwrap_or_default();
        let label = match (display_description.is_empty(), model_suffix.is_empty()) {
            (true, true) => format!("{type_label}{compact_suffix}{l3_suffix}"),
            (true, false) => format!("{type_label} {model_suffix}{compact_suffix}{l3_suffix}"),
            (false, true) => {
                format!("{type_label} {display_description}{compact_suffix}{l3_suffix}")
            }
            (false, false) => format!(
                "{type_label} {display_description} {model_suffix}{compact_suffix}{l3_suffix}"
            ),
        };
        let styled = Line::from(spans);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "agent:".hash(&mut hasher);
        info.child_session_id.hash(&mut hasher);
        let id = hasher.finish();
        TaskEntry::Agent {
            id,
            subagent_id: info.subagent_id.to_string(),
            child_session_id: info.child_session_id.to_string(),
            label,
            styled,
            running: info.is_running(),
            started_at: info.attempt.started_at,
            type_label,
        }
    }
    fn from_listed_host_task(row: &SubagentsListRow) -> Self {
        let theme = Theme::current();
        let style = Style::default().fg(theme.text_primary);
        let styled = Line::from(Span::styled(row.label.clone(), style));
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "host-task:".hash(&mut hasher);
        row.id.hash(&mut hasher);
        let id = hasher.finish();
        let started_at = Instant::now()
            .checked_sub(row.elapsed)
            .unwrap_or_else(Instant::now);
        TaskEntry::Agent {
            id,
            subagent_id: row.id.clone(),
            child_session_id: row.id.clone(),
            label: row.label.clone(),
            styled,
            running: true,
            started_at,
            type_label: "Subagent".to_string(),
        }
    }
    fn from_workflow_run(run: &crate::views::workflows::WorkflowRunSnapshot) -> Self {
        let theme = Theme::current();
        let running = run.is_active();
        let raw_tag_color = if running {
            theme.accent_running
        } else if run.status == "complete" {
            theme.accent_success
        } else if run.is_terminal() {
            theme.accent_error
        } else {
            theme.warning
        };
        let tag_color = if running {
            raw_tag_color
        } else {
            crate::render::color::blend_color(theme.bg_base, raw_tag_color, 0.45)
                .unwrap_or(raw_tag_color)
        };
        let name_style = if running {
            Style::default().fg(theme.text_primary)
        } else {
            Style::default().fg(theme.gray_bright)
        };
        let suffix = run.activity_label();
        let mut spans = vec![
            Span::styled("Workflow ".to_string(), Style::default().fg(tag_color)),
            Span::styled(run.name.clone(), name_style),
        ];
        if !suffix.is_empty() {
            spans.push(Span::styled(
                format!(" \u{00b7} {suffix}"),
                Style::default().fg(theme.gray),
            ));
        }
        let label = format!("Workflow {} {suffix}", run.name);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "workflow:".hash(&mut hasher);
        run.run_id.hash(&mut hasher);
        let id = hasher.finish();
        TaskEntry::Workflow {
            id,
            name: run.name.clone(),
            label,
            styled: Line::from(spans),
            running,
            stoppable: run.can_stop(),
            started_at: Instant::now()
                .checked_sub(std::time::Duration::from_millis(run.live_elapsed_ms()))
                .unwrap_or_else(Instant::now),
        }
    }
    fn from_scheduled(
        info: &ScheduledTaskInfo,
        linked: Option<(String, bool)>,
        now: Timestamp,
    ) -> Self {
        let linked_running = linked.as_ref().is_some_and(|(_, running)| *running);
        let theme = Theme::current();
        let prompt_preview = if info.prompt.chars().count() > 60 {
            info.prompt.chars().take(57).collect::<String>() + "..."
        } else {
            info.prompt.clone()
        };
        let is_provisional = info.task_id.starts_with("provisional-");
        let suffix = if linked_running {
            " (running)".to_owned()
        } else if is_provisional {
            " (starting)".to_owned()
        } else {
            super::scheduled_next::next_suffix(info, now)
        };
        let tag_display = {
            let mut chars = info.tag.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        };
        let label = format!(
            "{} {} \u{b7} {}{}",
            tag_display, info.human_schedule, prompt_preview, suffix
        );
        let schedule_style = format!("{} \u{b7} ", info.human_schedule);
        let neutral = Style::default().fg(theme.text_secondary);
        let styled = Line::from(vec![
            Span::styled(
                format!("{} ", tag_display),
                Style::default().fg(theme.accent_system),
            ),
            Span::styled(schedule_style, neutral),
            Span::styled(prompt_preview, neutral),
            if !suffix.is_empty() {
                Span::styled(suffix, neutral)
            } else {
                Span::raw("")
            },
        ]);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "sched:".hash(&mut hasher);
        info.task_id.hash(&mut hasher);
        let id = hasher.finish();
        TaskEntry::Scheduled {
            id,
            task_id: info.task_id.clone(),
            label,
            styled,
            started_at: info.created_at,
            linked_subagent: linked.map(|(sid, _)| sid),
        }
    }
    /// Build a collapsible group header row, e.g. `▾ Subagents 2` (expanded) or `▸ Subagents 2` (collapsed).
    /// The chevron and count are baked into the styled line.
    /// The label aligns with item labels (chevron plus space is the same width as an item's 2-space indent).
    fn header(group: GroupKind, count: usize, collapsed: bool) -> Self {
        let theme = Theme::current();
        let chevron = if collapsed { "\u{25B8} " } else { "\u{25BE} " };
        let styled = Line::from(vec![
            Span::styled(chevron, Style::default().fg(theme.gray)),
            Span::styled(
                group.label(),
                Style::default()
                    .fg(theme.gray_bright)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {count}"), Style::default().fg(theme.gray)),
        ]);
        TaskEntry::Header { group, styled }
    }
    /// Which collapsible group this entry belongs to.
    fn group_kind(&self) -> GroupKind {
        match self {
            TaskEntry::Agent { .. } => GroupKind::Subagents,
            TaskEntry::BgTask {
                is_monitor: false, ..
            } => GroupKind::Tasks,
            TaskEntry::BgTask {
                is_monitor: true, ..
            } => GroupKind::Watchers,
            TaskEntry::Scheduled { .. } => GroupKind::Watchers,
            TaskEntry::Workflow { .. } => GroupKind::Workflows,
            TaskEntry::Header { group, .. } => *group,
        }
    }
    fn is_running(&self) -> bool {
        match self {
            TaskEntry::BgTask { running, .. }
            | TaskEntry::Agent { running, .. }
            | TaskEntry::Workflow { running, .. } => *running,
            TaskEntry::Scheduled { .. } => true,
            TaskEntry::Header { .. } => false,
        }
    }
    /// Fine-grained sort rank, distinct per task kind so each renders as a contiguous block.
    /// The order is subagents (0), one-shot bg tasks (1), monitors (2), scheduled/loops (3).
    /// Monitors and loops share the `Watchers` group/header but keep distinct ranks so monitors always sort before loops within that section.
    fn type_order(&self) -> u8 {
        match self {
            TaskEntry::Workflow { .. } => 0,
            TaskEntry::Agent { .. } => 1,
            TaskEntry::BgTask {
                is_monitor: false, ..
            } => 2,
            TaskEntry::BgTask {
                is_monitor: true, ..
            } => 3,
            TaskEntry::Scheduled { .. } => 4,
            TaskEntry::Header { group, .. } => group.order(),
        }
    }
}
impl ListItem for TaskEntry {
    fn content(&self) -> &Line<'_> {
        match self {
            TaskEntry::BgTask { styled, .. }
            | TaskEntry::Agent { styled, .. }
            | TaskEntry::Scheduled { styled, .. }
            | TaskEntry::Workflow { styled, .. }
            | TaskEntry::Header { styled, .. } => styled,
        }
    }
    fn prefix(&self) -> Option<Line<'_>> {
        match self {
            TaskEntry::Header { .. } => None,
            _ => Some(Line::from(Span::raw("  "))),
        }
    }
    fn stable_id(&self) -> u64 {
        match self {
            TaskEntry::BgTask { id, .. }
            | TaskEntry::Agent { id, .. }
            | TaskEntry::Scheduled { id, .. }
            | TaskEntry::Workflow { id, .. } => *id,
            TaskEntry::Header { group, .. } => {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                "header:".hash(&mut hasher);
                group.order().hash(&mut hasher);
                hasher.finish()
            }
        }
    }
    fn is_selectable(&self) -> bool {
        true
    }
    fn search_text(&self) -> &str {
        match self {
            TaskEntry::BgTask { label, .. }
            | TaskEntry::Agent { label, .. }
            | TaskEntry::Scheduled { label, .. }
            | TaskEntry::Workflow { label, .. } => label,
            TaskEntry::Header { group, .. } => group.label(),
        }
    }
}
/// Temporary data for the overlay pass (avoids borrowing entries during mutation).
enum OverlayEntryData {
    BgTask(String),
    Agent(String, String),
    Scheduled(String, Option<String>),
    Workflow(String),
}
const MAX_TASKS_HEIGHT: u16 = 8;
const MAX_TASKS_FRACTION: f32 = 0.15;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TaskStatusCounts {
    pub(crate) running: usize,
    pub(crate) paused_workflows: usize,
}
pub struct TasksPane {
    /// Display list: sorted `items` with group headers inserted and collapsed groups' items removed.
    /// This is what the `ListPane` renders.
    entries: Vec<TaskEntry>,
    /// Sorted task items only (no headers).
    /// `entries` is derived from this by [`Self::rebuild_entries`].
    /// It is kept so collapse toggles can rebuild the display list without re-reading the live task data.
    items: Vec<TaskEntry>,
    /// Groups the user has collapsed (header shown, items hidden).
    collapsed_groups: std::collections::HashSet<GroupKind>,
    pub list_state: ListPaneState,
    list_style: ListPaneStyle,
    show_done: bool,
    pub overlay: OverlayState,
    tick: u64,
    pub kill_button_rects: Vec<(TaskEntryId, Rect)>,
    pub view_button_rects: Vec<(TaskEntryId, Rect)>,
    /// Full row hit targets for a single left click that opens the task.
    /// Kill and view buttons are smaller rects checked first.
    pub row_hit_rects: Vec<(TaskEntryId, Rect)>,
    /// Child sessions hidden from this list by dock `[clear]`. A live attempt
    /// with no terminal host status shows again; a stale `is_running()` leftover
    /// stays hidden.
    cleared_completed_ids: HashSet<String>,
    /// Hit target for `[clear]` on the Subagents header.
    pub clear_button_rect: Option<Rect>,
    pub clear_hovered: bool,
    pub hovered_kill: Option<TaskEntryId>,
    pub hovered_view: Option<TaskEntryId>,
    prev_running_count: usize,
    opened_by_auto: bool,
    highlight_cache: HashMap<String, Vec<Span<'static>>>,
    last_theme: ThemeKind,
    workflow_runs: Vec<crate::views::workflows::WorkflowRunSnapshot>,
    /// When this pane is an L2 overlay, list only that L2's specialists.
    /// `None` is the L1 list.
    overlay_l2_session_id: Option<String>,
    /// Live host tasks for this session. On L1, `sync` paints each running
    /// host task in addition to any L2 Agent row. A completed task is not
    /// a running row. An L2 overlay does not paint this set.
    host_tasks: Vec<HostTask>,
    /// Running set last painted. The session-context sentence uses this.
    painted_running_host_tasks: Vec<HostTask>,
}
impl Default for TasksPane {
    fn default() -> Self {
        Self::new()
    }
}
/// L1 must not paint an L3 context figure. An L2 overlay may paint the
/// specialist it opened. Depth 2 or deeper is an L3. A missing figure
/// stays off the row. It is not printed as 0.
fn paints_row_context_cell(overlay_l2: Option<&str>, info: &SubagentInfo) -> bool {
    overlay_l2.is_some() || !info.attempt.depth.is_some_and(|depth| depth >= 2)
}

/// Columns the agent overlay paints on the right of one row.
/// Same sum as `render_agent_overlay`: kill, view, elapsed, model,
/// forked badge, and one gap. `paint_context` is false for an L3 row
/// on the L1 list.
fn agent_overlay_right_text(info: &SubagentInfo, elapsed: &str, paint_context: bool) -> String {
    if paint_context && let Some(cell) = subagent_overlay_status_cell(info) {
        return format!("{cell} {elapsed} ");
    }
    format!("{elapsed} ")
}

fn agent_overlay_columns(info: &SubagentInfo, paint_context: bool) -> u16 {
    let right_text = if info.attempt.pending_kill {
        "killing\u{2026} ".to_string()
    } else {
        agent_overlay_right_text(
            info,
            &format_duration(info.display_elapsed()),
            paint_context,
        )
    };
    let badge = format_context_badge(info);
    let model_text = info
        .attempt
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let right_text_w = right_text.width() as u16;
    let kill_w: u16 = if info.is_running() { 3 } else { 0 };
    let badge_w: u16 = if badge.is_empty() {
        0
    } else {
        badge.width() as u16 + 1
    };
    let model_w: u16 = if model_text.is_empty() {
        0
    } else {
        model_text.width() as u16 + 1
    };
    kill_w + 3 + right_text_w + model_w + badge_w + 1
}

/// Widest right-hand chip strip among the rows the list is about to paint.
fn agent_chip_reserve(
    entries: &[TaskEntry],
    scroll_offset: usize,
    list_height: u16,
    subagents: &HashMap<String, SubagentInfo>,
    overlay_l2: Option<&str>,
) -> u16 {
    let mut reserve = 0u16;
    for entry in entries
        .iter()
        .skip(scroll_offset)
        .take(list_height as usize)
    {
        let TaskEntry::Agent {
            child_session_id, ..
        } = entry
        else {
            continue;
        };
        let Some(info) = subagents.get(child_session_id) else {
            continue;
        };
        reserve = reserve.max(agent_overlay_columns(
            info,
            paints_row_context_cell(overlay_l2, info),
        ));
    }
    reserve
}

/// Fill overlay cells with spaces so label text doesn't bleed through.
///
/// When the label extends into the area we're about to clear, place an
/// ellipsis `…` at the cell immediately to the left of the clear boundary so
/// the user sees that the row was truncated rather than just clipped silently.
/// The ellipsis inherits the style of the cell it lands on so it blends with
/// the surrounding label text.
fn clear_overlay_area(buf: &mut Buffer, area: Rect, y: u16, overlay_w: u16) {
    let clamped = overlay_w.min(area.width);
    if clamped == 0 {
        return;
    }
    let clear_x = area.x + area.width - clamped;
    let needs_ellipsis = clear_x > area.x
        && buf
            .cell((clear_x, y))
            .map(|c| !c.symbol().trim().is_empty())
            .unwrap_or(false);
    let ellipsis_style = if needs_ellipsis {
        buf.cell((clear_x - 1, y))
            .map(|c| c.style())
            .unwrap_or_default()
    } else {
        Style::default()
    };
    let blanks = " ".repeat(clamped as usize);
    buf.set_span(clear_x, y, &Span::raw(blanks), clamped);
    if needs_ellipsis {
        buf.set_span(clear_x - 1, y, &Span::styled("\u{2026}", ellipsis_style), 1);
    }
}
/// Draw a single scroll indicator glyph centered on row `y`, blanking the rest of the row so it reads as a dedicated indicator row.
/// The glyphs are the same ▲/▼ as the corner indicators, just centered for visibility.
fn draw_centered_arrow(buf: &mut Buffer, area: Rect, y: u16, arrow: &str, color: Color) {
    if area.width == 0 {
        return;
    }
    let blanks = " ".repeat(area.width as usize);
    buf.set_span(area.x, y, &Span::raw(blanks), area.width);
    let cx = area.x + area.width / 2;
    buf.set_span(
        cx,
        y,
        &Span::styled(arrow.to_string(), Style::default().fg(color)),
        1,
    );
}
impl TasksPane {
    pub fn new() -> Self {
        let config = ListPaneConfig {
            follow_enabled: false,
            wrap_toggle_enabled: false,
            search_enabled: true,
            copy_enabled: true,
            show_selection_when_unfocused: false,
            visual_select_enabled: false,
            filter_enabled: true,
            goto_line_enabled: false,
        };
        let mut list_state = ListPaneState::new_with_config(WrapMode::NoWrap, false, config);
        list_state.set_clipboard_provider(Box::new(crate::clipboard::SystemClipboard));
        let list_style = ListPaneStyle {
            show_corner_indicators: false,
            ..ListPaneStyle::default()
        };
        Self {
            entries: Vec::new(),
            items: Vec::new(),
            collapsed_groups: std::collections::HashSet::new(),
            list_state,
            list_style,
            show_done: false,
            overlay: OverlayState::hidden(),
            tick: 0,
            kill_button_rects: Vec::new(),
            view_button_rects: Vec::new(),
            row_hit_rects: Vec::new(),
            cleared_completed_ids: HashSet::new(),
            clear_button_rect: None,
            clear_hovered: false,
            hovered_kill: None,
            hovered_view: None,
            prev_running_count: 0,
            opened_by_auto: false,
            highlight_cache: HashMap::new(),
            last_theme: Theme::current_kind(),
            workflow_runs: Vec::new(),
            overlay_l2_session_id: None,
            host_tasks: Vec::new(),
            painted_running_host_tasks: Vec::new(),
        }
    }

    /// L2 overlay lists that coordinator's specialists. L1 leaves this unset.
    pub(crate) fn set_overlay_l2_session_id(&mut self, l2_session_id: Option<&str>) {
        self.overlay_l2_session_id = l2_session_id.map(str::to_owned);
    }

    /// Session id of the open L2 overlay, if this pane is that overlay.
    /// `None` is L1. Wait chrome still names L2 rows only. Running host
    /// tasks are painted in addition to those rows.
    pub(crate) fn overlay_l2_session_id(&self) -> Option<&str> {
        self.overlay_l2_session_id.as_deref()
    }

    /// Store this session's live host tasks. On L1, `sync` paints one
    /// Subagents row per running task in addition to any L2 Agent row.
    /// A running coordinator does not drop those rows. A completed task
    /// is not a running row. This does not start or resume a host job.
    pub(crate) fn set_host_tasks(&mut self, tasks: Vec<HostTask>) {
        self.host_tasks = tasks;
    }

    /// True when `id` is a running host task. A completed id is absent,
    /// even when `running` is still set.
    pub(crate) fn is_running_host_task(&self, id: &str) -> bool {
        running_host_tasks(&self.host_tasks)
            .iter()
            .any(|task| task.id == id)
    }

    /// Session-context sentence for the running host tasks painted on the
    /// last `sync`. Empty when that set is empty. A completed id is not named.
    pub(crate) fn session_context_agents_running(&self) -> String {
        session_context_agents_running_sentence(&self.painted_running_host_tasks)
    }

    pub fn sync(
        &mut self,
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        subagents: &HashMap<String, SubagentInfo>,
        scheduled: &HashMap<String, ScheduledTaskInfo>,
        workflow_runs: &[crate::views::workflows::WorkflowRunSnapshot],
    ) {
        let current_theme = Theme::current_kind();
        if current_theme != self.last_theme {
            self.last_theme = current_theme;
            self.list_style = ListPaneStyle {
                show_corner_indicators: false,
                ..ListPaneStyle::default()
            };
            self.highlight_cache.clear();
        }
        self.items.clear();
        for task in bg_tasks.values() {
            if self.show_done || task.status == BgTaskStatus::Running {
                self.items
                    .push(TaskEntry::from_bg_task(task, &mut self.highlight_cache));
            }
        }
        let listed: Vec<&SubagentInfo> = subagents.values().collect();
        let child_ids: std::collections::HashSet<&str> = listed
            .iter()
            .map(|info| info.child_session_id.as_ref())
            .collect();
        // L1 (`overlay_l2_session_id` none): L2 Agent rows only in this
        // loop. A depth-2 implementer is not an L2 row. Running host tasks
        // paint that id later. An L2 overlay lists only `l3_rows_for_l2`
        // for this view's session id.
        let list_rows: Vec<&SubagentInfo> =
            if let Some(l2_sid) = self.overlay_l2_session_id.as_deref() {
                l3_rows_for_l2(listed.iter().copied(), l2_sid)
            } else {
                listed
                    .iter()
                    .copied()
                    .filter(|info| is_l2_list_row(info, &child_ids))
                    .collect()
            };
        let skip_duplicate_running = duplicate_running_description_ids(&list_rows);
        for info in &list_rows {
            if info.attempt.workflow_run_id.is_some() {
                continue;
            }
            if skip_duplicate_running.contains(info.child_session_id.as_ref()) {
                continue;
            }
            if self
                .cleared_completed_ids
                .contains(info.child_session_id.as_ref())
                && info.should_hide_on_dock_clear()
            {
                continue;
            }
            if self.show_done || info.is_running() {
                let specialists = if info.is_running() {
                    live_l3_count(listed.iter().copied(), info.child_session_id.as_ref())
                } else {
                    0
                };
                self.items.push(TaskEntry::from_subagent_with_l3_count(
                    info,
                    specialists,
                    &listed,
                ));
            }
        }
        // A header is not a row. Paint each running host task in addition
        // to any L2 Agent row. A depth-1 coordinator must not clear the
        // depth-2 implementer. Skip an id that is already an Agent row so
        // the coordinator is not listed twice. A completed id stays off
        // this list. An L2 overlay does not take this path.
        if self.overlay_l2_session_id.is_none() {
            let rows = subagents_list_rows(&self.host_tasks);
            let hidden_leftover = |id: &str| {
                self.cleared_completed_ids.contains(id)
                    && subagents
                        .get(id)
                        .is_some_and(|info| info.should_hide_on_dock_clear())
            };
            // Session `/clear` and dock `[clear]` hide occupancy-dead
            // stale-running rows. They stay in the registry. Do not paint
            // them again as running host tasks.
            self.painted_running_host_tasks = running_host_tasks(&self.host_tasks)
                .into_iter()
                .filter(|task| !hidden_leftover(&task.id))
                .cloned()
                .collect();
            for row in &rows {
                if hidden_leftover(&row.id) {
                    continue;
                }
                let already_listed = self.items.iter().any(|entry| {
                    matches!(
                        entry,
                        TaskEntry::Agent {
                            child_session_id, ..
                        } if child_session_id == &row.id
                    )
                });
                if already_listed {
                    continue;
                }
                self.items.push(TaskEntry::from_listed_host_task(row));
            }
        } else {
            self.painted_running_host_tasks.clear();
        }
        let now = Timestamp::now();
        for info in scheduled.values() {
            let linked = info.last_subagent_id.as_deref().and_then(|sid| {
                subagents
                    .values()
                    .find(|s| s.subagent_id.as_ref() == sid)
                    .map(|s| (sid.to_string(), s.is_running()))
            });
            self.items
                .push(TaskEntry::from_scheduled(info, linked, now));
        }
        self.workflow_runs = workflow_runs.to_vec();
        for run in workflow_runs {
            if self.show_done || !run.is_terminal() {
                self.items.push(TaskEntry::from_workflow_run(run));
            }
        }
        self.items.sort_by(|a, b| {
            a.type_order()
                .cmp(&b.type_order())
                .then_with(|| b.is_running().cmp(&a.is_running()))
                .then_with(|| match (a, b) {
                    (
                        TaskEntry::Agent {
                            type_label: ta,
                            started_at: sa,
                            ..
                        },
                        TaskEntry::Agent {
                            type_label: tb,
                            started_at: sb,
                            ..
                        },
                    ) => ta.cmp(tb).then_with(|| sa.cmp(sb)),
                    (
                        TaskEntry::Scheduled { started_at: a, .. },
                        TaskEntry::Scheduled { started_at: b, .. },
                    ) => b.cmp(a),
                    (
                        TaskEntry::BgTask { start_time: a, .. },
                        TaskEntry::BgTask { start_time: b, .. },
                    ) => b.cmp(a),
                    (
                        TaskEntry::Workflow { started_at: a, .. },
                        TaskEntry::Workflow { started_at: b, .. },
                    ) => b.cmp(a),
                    _ => std::cmp::Ordering::Equal,
                })
                .then_with(|| a.stable_id().cmp(&b.stable_id()))
        });
        if !self.collapsed_groups.is_empty() {
            let mut present = [false; GROUP_KIND_COUNT];
            for it in &self.items {
                if let Some(slot) = present.get_mut(it.group_kind().order() as usize) {
                    *slot = true;
                }
            }
            self.collapsed_groups
                .retain(|g| present.get(g.order() as usize).copied().unwrap_or(false));
        }
        self.rebuild_entries();
        let counts = Self::status_counts_from(bg_tasks, subagents, scheduled, workflow_runs);
        let running_count = counts.running.saturating_sub(
            bg_tasks
                .values()
                .filter(|task| task.status == BgTaskStatus::Running && task.restored_from_replay)
                .count(),
        );
        if running_count > 0 && self.prev_running_count == 0 {
            self.overlay.show();
            self.opened_by_auto = true;
        }
        if running_count == 0
            && counts.paused_workflows == 0
            && self.overlay.visible
            && !self.overlay.focused
            && self.opened_by_auto
            && !self.show_done
        {
            self.overlay.visible = false;
            self.opened_by_auto = false;
        }
        self.prev_running_count = running_count;
    }
    /// Rebuild the display `entries` from the sorted `items`.
    /// Insert a header at each group boundary (with the group's item count), and include a group's items only when the group is not collapsed.
    /// Relies on `items` already being sorted so each group is contiguous.
    fn rebuild_entries(&mut self) {
        self.entries.clear();
        let mut counts: [usize; GROUP_KIND_COUNT] = [0; GROUP_KIND_COUNT];
        for it in &self.items {
            if let Some(count) = counts.get_mut(it.group_kind().order() as usize) {
                *count += 1;
            }
        }
        let mut last: Option<GroupKind> = None;
        for it in &self.items {
            let group = it.group_kind();
            if last != Some(group) {
                let collapsed = self.collapsed_groups.contains(&group);
                self.entries.push(TaskEntry::header(
                    group,
                    counts.get(group.order() as usize).copied().unwrap_or(0),
                    collapsed,
                ));
                last = Some(group);
            }
            if !self.collapsed_groups.contains(&group) {
                self.entries.push(it.clone());
            }
        }
    }
    /// Toggle a group's collapse state (used by Enter / Ctrl-F / click).
    pub fn toggle_group(&mut self, group: GroupKind) {
        let collapsed = self.collapsed_groups.contains(&group);
        self.set_group_collapsed(group, !collapsed);
    }
    /// Explicitly set a group's collapse state (used by Left / Right, which collapse and expand respectively rather than toggle).
    /// When the state changes, rebuild the display list and keep the group's header selected so the cursor doesn't jump.
    /// Returns `true` if the state actually changed.
    pub fn set_group_collapsed(&mut self, group: GroupKind, collapsed: bool) -> bool {
        let changed = if collapsed {
            self.collapsed_groups.insert(group)
        } else {
            self.collapsed_groups.remove(&group)
        };
        if changed {
            self.rebuild_entries();
            if let Some(header) = self
                .entries
                .iter()
                .find(|e| matches!(e, TaskEntry::Header { group: g, .. } if *g == group))
            {
                let id = header.stable_id();
                self.list_state.select_by_id(id);
            }
        }
        changed
    }
    /// If the selected entry is a group header, return its group.
    pub fn selected_header_group(&self) -> Option<GroupKind> {
        match self.selected_entry()? {
            TaskEntry::Header { group, .. } => Some(*group),
            _ => None,
        }
    }
    pub(crate) fn status_counts(
        &self,
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        subagents: &HashMap<String, SubagentInfo>,
        scheduled: &HashMap<String, ScheduledTaskInfo>,
        workflow_runs: &[crate::views::workflows::WorkflowRunSnapshot],
    ) -> TaskStatusCounts {
        Self::status_counts_from(bg_tasks, subagents, scheduled, workflow_runs)
    }
    fn status_counts_from(
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        subagents: &HashMap<String, SubagentInfo>,
        scheduled: &HashMap<String, ScheduledTaskInfo>,
        workflow_runs: &[crate::views::workflows::WorkflowRunSnapshot],
    ) -> TaskStatusCounts {
        TaskStatusCounts {
            running: bg_tasks
                .values()
                .filter(|task| task.status == BgTaskStatus::Running)
                .count()
                + subagents
                    .values()
                    .filter(|subagent| {
                        subagent.is_running() && subagent.attempt.workflow_run_id.is_none()
                    })
                    .count()
                + scheduled.len()
                + workflow_runs.iter().filter(|run| run.is_active()).count(),
            paused_workflows: workflow_runs
                .iter()
                .filter(|run| !run.is_active() && !run.is_terminal())
                .count(),
        }
    }
    /// Running and total Subagents rows the dock list currently paints.
    pub(crate) fn listed_subagent_counts(&self) -> (usize, usize) {
        let mut total = 0usize;
        let mut running = 0usize;
        for item in &self.items {
            if let TaskEntry::Agent {
                running: is_run, ..
            } = item
            {
                total += 1;
                if *is_run {
                    running += 1;
                }
            }
        }
        (running, total)
    }

    /// Header `tasks N/M` when the dock is off. Depth-2 implementer rows
    /// stay on the list and do not increment N or M.
    pub(crate) fn listed_l2_subagent_counts(
        &self,
        sessions: &HashMap<String, SubagentInfo>,
    ) -> (usize, usize) {
        let child_ids: std::collections::HashSet<&str> = sessions
            .values()
            .map(|info| info.child_session_id.as_ref())
            .collect();
        let mut total = 0usize;
        let mut running = 0usize;
        for item in &self.items {
            let TaskEntry::Agent {
                running: is_run,
                child_session_id,
                ..
            } = item
            else {
                continue;
            };
            let is_l2 = sessions
                .get(child_session_id)
                .is_some_and(|info| is_l2_list_row(info, &child_ids));
            if !is_l2 {
                continue;
            }
            total += 1;
            if *is_run {
                running += 1;
            }
        }
        (running, total)
    }

    /// Child session ids currently listed as Subagents rows.
    #[cfg(test)]
    pub(crate) fn listed_agent_session_ids(&self) -> Vec<String> {
        self.items
            .iter()
            .filter_map(|entry| match entry {
                TaskEntry::Agent {
                    child_session_id, ..
                } => Some(child_session_id.clone()),
                _ => None,
            })
            .collect()
    }
    pub fn hide_completed_subagent(&mut self, child_session_id: &str) {
        self.cleared_completed_ids
            .insert(child_session_id.to_string());
    }

    pub fn completed_subagent_is_hidden(&self, child_session_id: &str) -> bool {
        self.cleared_completed_ids.contains(child_session_id)
    }

    pub fn show_done(&self) -> bool {
        self.show_done
    }
    pub fn toggle_show_done(&mut self) {
        self.show_done = !self.show_done;
    }
    pub fn is_visible(&self) -> bool {
        self.overlay.visible
    }
    pub fn on_state_change(&mut self) {
        if !self.overlay.visible {
            self.list_state.close_input_bar();
        }
        self.opened_by_auto = false;
    }
    pub fn desired_height(&self, view_height: u16) -> u16 {
        if !self.overlay.visible {
            return 0;
        }
        if view_height < 12 {
            return 0;
        }
        let count = self.entries.len();
        if count == 0 {
            return 1;
        }
        let fraction_cap = (view_height as f32 * MAX_TASKS_FRACTION).floor() as u16;
        let max = MAX_TASKS_HEIGHT.min(fraction_cap).max(1);
        let bar = u16::from(
            self.list_state.input_mode().is_some() || self.list_state.matcher().is_some(),
        );
        (count as u16).min(max).max(1) + bar
    }
    pub fn tick(&mut self) -> bool {
        self.tick += 1;
        self.needs_tick()
    }
    pub fn tick_count(&self) -> u64 {
        self.tick
    }
    pub fn needs_tick(&self) -> bool {
        self.items.iter().any(|e| e.is_running()) || self.entries.iter().any(|e| e.is_running())
    }
    pub fn handle_key(&mut self, key: &KeyEvent) -> bool {
        if crate::key!('h').matches(key) && self.list_state.input_mode().is_none() {
            self.show_done = !self.show_done;
            return true;
        }
        if self.entries.is_empty() {
            return false;
        }
        self.list_state.handle_key_event(key, &self.entries)
    }
    pub fn handle_paste(&mut self, text: &str) -> bool {
        self.list_state.handle_paste(text, &self.entries)
    }
    pub fn handle_scroll(&mut self, lines: i32, col: u16, row: u16) {
        let max = match self.list_state.viewport_height() {
            0..=5 => 1,
            6..=10 => 2,
            _ => lines.unsigned_abs() as i32,
        };
        let capped = lines.signum() * lines.abs().min(max);
        self.list_state
            .handle_scroll_event(capped, col, row, &self.entries);
    }
    pub fn handle_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16, area: Rect) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.list_state
            .handle_mouse_event(kind, col, row, area, &self.entries)
    }
    pub fn selected_entry(&self) -> Option<&TaskEntry> {
        let sel = self.list_state.selected_index()?;
        self.entries.get(sel)
    }
    /// Get the task_id if the selected entry is a BgTask.
    pub fn selected_task_id(&self) -> Option<&str> {
        match self.selected_entry()? {
            TaskEntry::BgTask { task_id, .. } => Some(task_id),
            _ => None,
        }
    }
    /// Get the subagent_id if the selected entry is an Agent.
    pub fn selected_subagent_id(&self) -> Option<&str> {
        match self.selected_entry()? {
            TaskEntry::Agent { subagent_id, .. } => Some(subagent_id),
            _ => None,
        }
    }
    /// Get the child_session_id if the selected entry is an Agent.
    pub fn selected_child_session_id(&self) -> Option<&str> {
        match self.selected_entry()? {
            TaskEntry::Agent {
                child_session_id, ..
            } => Some(child_session_id),
            _ => None,
        }
    }
    fn content_area(area: Rect, layout_cfg: &LayoutConfig) -> Rect {
        let pad_left = HorizontalLayout::ACCENT + layout_cfg.block_pad_left;
        let pad_right = layout_cfg.block_pad_right;
        Rect {
            x: area.x + pad_left,
            y: area.y,
            width: area.width.saturating_sub(pad_left + pad_right),
            height: area.height,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        focused: bool,
        layout_cfg: &LayoutConfig,
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        subagents: &HashMap<String, SubagentInfo>,
        scheduled: &HashMap<String, ScheduledTaskInfo>,
    ) {
        self.clear_button_rect = None;
        self.row_hit_rects.clear();
        let inner = Self::content_area(area, layout_cfg);
        if self.entries.is_empty() {
            if inner.height > 0 && inner.width > 0 {
                let theme = Theme::current();
                if self.show_done {
                    let span = Span::styled(
                        "No tasks or agents.",
                        Style::default().fg(theme.gray_bright),
                    );
                    buf.set_span(inner.x, inner.y, &span, inner.width);
                } else {
                    let muted = Style::default().fg(theme.gray_bright);
                    let key_style = Style::default()
                        .fg(theme.text_primary)
                        .add_modifier(Modifier::BOLD);
                    let line = Line::from(vec![
                        Span::styled("No running tasks. Press ", muted),
                        Span::styled("h", key_style),
                        Span::styled(" to show all.", muted),
                    ]);
                    buf.set_line(inner.x, inner.y, &line, inner.width);
                }
            }
            return;
        }
        let total = self.entries.len();
        // Subagent rows taller than this panel get their own track. The Tasks
        // group keeps the centered arrows. The track sits in the last column
        // so the chip strip cannot cover it.
        let subagent_list_overflows = inner.width > 2
            && total > inner.height as usize
            && self
                .entries
                .iter()
                .any(|entry| matches!(entry, TaskEntry::Agent { .. }));
        let scrollbar_track = subagent_list_overflows.then(|| Rect {
            x: inner.x + inner.width - 1,
            y: inner.y,
            width: 1,
            height: inner.height,
        });
        let inner = if scrollbar_track.is_some() {
            Rect {
                width: inner.width - 1,
                ..inner
            }
        } else {
            inner
        };
        let scrollable = total > inner.height as usize && inner.height >= 3;
        let scroll = self.list_state.scroll_offset();
        let reserve_top = scrollable && scroll > 0;
        let top = u16::from(reserve_top);
        let rows_without_bottom = inner.height.saturating_sub(top) as usize;
        let reserve_bottom = scrollable && scroll + rows_without_bottom < total;
        let bottom = u16::from(reserve_bottom);
        let list_area = Rect {
            x: inner.x,
            y: inner.y + top,
            width: inner.width,
            height: inner.height - top - bottom,
        };
        // Model name, forked badge, elapsed, view, and kill sit in this
        // right strip. The list must not paint the row there.
        let chip_reserve = agent_chip_reserve(
            &self.entries,
            self.list_state.scroll_offset(),
            list_area.height,
            subagents,
            self.overlay_l2_session_id.as_deref(),
        );
        let text_width = list_area.width.saturating_sub(chip_reserve);
        let text_area = Rect {
            width: text_width,
            ..list_area
        };
        self.list_state
            .prepare_layout(&self.entries, text_width, list_area.height);

        // ListPane draws its scrollbar in the last column of the area it's
        // given. The overlay (right-aligned kill/view buttons) paints over
        // that same column, covering the scrollbar. Hand the list an area
        // extended one column into the right padding so the scrollbar lands
        // just past the overlay's right edge.
        //
        // Only widen when the list will *actually* draw a scrollbar there
        // (content overflows the viewport) and no chip strip is reserved.
        // When a strip is reserved, widening would paint row text onto the
        // model and forked columns. When it won't scroll and nothing is
        // reserved, ListPane gives the full area to content — so the extra
        // column would be filled with label text that bleeds one cell past
        // the overlay's `[✗]` button (the overlay only clears within
        // `list_area`). Keeping `lp_area == list_area` in that case lets the
        // overlay truncate the label cleanly before the button, with nothing
        // rendered to its right.
        let needs_scrollbar = total > list_area.height as usize;
        let lp_area = if chip_reserve > 0 {
            text_area
        } else if needs_scrollbar && list_area.right() < area.right() {
            Rect {
                width: list_area.width + 1,
                ..list_area
            }
        } else {
            list_area
        };
        ListPane::new(&self.entries)
            .focused(focused)
            .style(self.list_style)
            .render(lp_area, buf, &mut self.list_state);
        self.record_row_hit_rects(area, list_area);
        if chip_reserve > 0 && list_area.width > 0 {
            let clear_w = chip_reserve.min(list_area.width);
            let clear_x = list_area.x + list_area.width - clear_w;
            let blanks = " ".repeat(clear_w as usize);
            for y in list_area.y..list_area.y.saturating_add(list_area.height) {
                buf.set_span(clear_x, y, &Span::raw(&blanks), clear_w);
            }
        }

        // The right-corner indicators (▲/▼) are suppressed for this pane;
        // instead we draw the same glyphs, in the same color, centered on the
        // reserved row(s) so they're easier to see.
        let arrow_color = self.list_style.indicator_fg;
        if reserve_top {
            draw_centered_arrow(buf, inner, inner.y, "\u{25B2}", arrow_color);
        }
        if reserve_bottom {
            draw_centered_arrow(
                buf,
                inner,
                inner.y + inner.height - 1,
                "\u{25BC}",
                arrow_color,
            );
        }
        let bar_height = self.list_state.bottom_bar_height(list_area.height);
        let overlay_area = Rect {
            height: list_area.height.saturating_sub(bar_height),
            ..list_area
        };
        self.render_overlay(overlay_area, buf, bg_tasks, subagents, scheduled);
        if let Some(track) = scrollbar_track {
            self.paint_subagent_list_scrollbar(
                buf,
                track,
                total,
                list_area.height,
                self.list_state.scroll_offset(),
            );
            self.list_state.set_scrollbar_area(Some(track));
        }
    }

    /// Quiet track for the Subagents list.
    fn paint_subagent_list_scrollbar(
        &self,
        buf: &mut Buffer,
        track: Rect,
        total: usize,
        viewport: u16,
        offset: usize,
    ) {
        let theme = Theme::current();
        let track_style = Style::default().bg(theme.scrollbar_bg);
        let thumb_style = Style::default()
            .fg(theme.scrollbar_fg)
            .bg(theme.scrollbar_bg);
        crate::render::scrollbar::render_scrollbar_styled(
            buf,
            Some(track),
            u16::try_from(total).unwrap_or(u16::MAX),
            viewport.max(1),
            u16::try_from(offset).unwrap_or(u16::MAX),
            track_style,
            thumb_style,
        );
    }
    /// Store one hit rect per visible painted row from ListPane layout.
    /// Width is the full pane so the accent column still opens the task.
    /// Agent rows use `child_session_id`, the same key Enter uses.
    fn record_row_hit_rects(&mut self, pane: Rect, inner: Rect) {
        self.row_hit_rects.clear();
        if pane.width == 0 || inner.height == 0 {
            return;
        }
        let scroll = self.list_state.scroll_offset();
        let layout = self.list_state.layout();
        let view_h = inner.height as usize;
        for (idx, entry) in self.entries.iter().enumerate() {
            let id = match entry {
                TaskEntry::BgTask { task_id, .. } => TaskEntryId::BgTask(task_id.clone()),
                TaskEntry::Agent {
                    child_session_id, ..
                } => TaskEntryId::Agent(child_session_id.clone()),
                TaskEntry::Scheduled { task_id, .. } => TaskEntryId::Scheduled(task_id.clone()),
                TaskEntry::Workflow { name, .. } => TaskEntryId::Workflow(name.clone()),
                TaskEntry::Header { .. } => continue,
            };
            let item_y = layout.virtual_y(idx);
            let item_h = layout.item_height(idx) as usize;
            let item_bottom = item_y.saturating_add(item_h);
            if item_bottom <= scroll {
                continue;
            }
            if item_y >= scroll.saturating_add(view_h) {
                continue;
            }
            let vis_start = item_y.saturating_sub(scroll);
            let vis_end = item_bottom.saturating_sub(scroll).min(view_h);
            let height = (vis_end.saturating_sub(vis_start) as u16).max(1);
            let y = inner.y.saturating_add(vis_start as u16);
            self.row_hit_rects
                .push((id, Rect::new(pane.x, y, pane.width, height)));
        }
    }
    fn render_overlay(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        subagents: &HashMap<String, SubagentInfo>,
        _scheduled: &HashMap<String, ScheduledTaskInfo>,
    ) {
        let theme = Theme::current();
        let scroll_offset = self.list_state.scroll_offset();
        self.kill_button_rects.clear();
        self.view_button_rects.clear();
        let visible: Vec<(u16, OverlayEntryData)> = self
            .entries
            .iter()
            .skip(scroll_offset)
            .enumerate()
            .take_while(|(vis_row, _)| area.y + (*vis_row as u16) < area.y + area.height)
            .filter_map(|(vis_row, entry)| {
                let y = area.y + vis_row as u16;
                let data = match entry {
                    TaskEntry::BgTask { task_id, .. } => OverlayEntryData::BgTask(task_id.clone()),
                    TaskEntry::Agent {
                        subagent_id,
                        child_session_id,
                        ..
                    } => OverlayEntryData::Agent(subagent_id.clone(), child_session_id.clone()),
                    TaskEntry::Scheduled {
                        task_id,
                        linked_subagent,
                        ..
                    } => OverlayEntryData::Scheduled(task_id.clone(), linked_subagent.clone()),
                    TaskEntry::Workflow { name, .. } => OverlayEntryData::Workflow(name.clone()),
                    TaskEntry::Header { .. } => return None,
                };
                Some((y, data))
            })
            .collect();
        for (y, data) in visible {
            match data {
                OverlayEntryData::BgTask(ref task_id) => {
                    let Some(task) = bg_tasks.get(task_id) else {
                        continue;
                    };
                    self.render_bg_task_overlay(area, buf, y, task_id, task, &theme);
                }
                OverlayEntryData::Agent(ref subagent_id, ref child_session_id) => {
                    // Row hits were recorded from ListPane layout. Chip
                    // paint still looks up the registry by either id.
                    let info = subagents.get(child_session_id).or_else(|| {
                        subagents.get(subagent_id).or_else(|| {
                            subagents.values().find(|info| {
                                info.child_session_id.as_ref() == child_session_id.as_str()
                                    || info.subagent_id.as_ref() == subagent_id.as_str()
                            })
                        })
                    });
                    if let Some(info) = info {
                        self.render_agent_overlay(area, buf, y, subagent_id, info, &theme);
                    }
                }
                OverlayEntryData::Scheduled(ref task_id, ref linked_subagent) => {
                    self.render_scheduled_overlay(
                        area,
                        buf,
                        y,
                        task_id,
                        linked_subagent.as_deref(),
                        &theme,
                    );
                }
                OverlayEntryData::Workflow(ref name) => {
                    let Some(run) = self.workflow_runs.iter().find(|r| r.name == *name).cloned()
                    else {
                        continue;
                    };
                    self.render_workflow_overlay(area, buf, y, &run, &theme);
                }
            }
        }
        self.paint_subagent_clear(area, buf, subagents, &theme);
    }

    fn listed_completed_subagent(&self, subagents: &HashMap<String, SubagentInfo>) -> bool {
        self.items.iter().any(|entry| match entry {
            TaskEntry::Agent {
                child_session_id, ..
            } => subagents
                .get(child_session_id)
                .is_some_and(SubagentInfo::should_hide_on_dock_clear),
            _ => false,
        })
    }

    fn paint_subagent_clear(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        subagents: &HashMap<String, SubagentInfo>,
        theme: &Theme,
    ) {
        if area.width == 0 || area.height == 0 || !self.listed_completed_subagent(subagents) {
            return;
        }
        let scroll_offset = self.list_state.scroll_offset();
        let Some(vis_row) = self
            .entries
            .iter()
            .skip(scroll_offset)
            .enumerate()
            .take_while(|(vis_row, _)| area.y + (*vis_row as u16) < area.y + area.height)
            .find_map(|(vis_row, entry)| {
                matches!(
                    entry,
                    TaskEntry::Header {
                        group: GroupKind::Subagents,
                        ..
                    }
                )
                .then_some(vis_row)
            })
        else {
            return;
        };
        let label = crate::views::dock::CLEAR_LABEL;
        let width = label.width() as u16;
        if area.width < width {
            return;
        }
        let y = area.y + vis_row as u16;
        let x = area.x + area.width - width;
        let fg = if self.clear_hovered {
            theme.text_primary
        } else {
            theme.gray
        };
        buf.set_span(x, y, &Span::styled(label, Style::default().fg(fg)), width);
        self.clear_button_rect = Some(Rect::new(x, y, width, 1));
    }
    fn render_workflow_overlay(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        y: u16,
        run: &crate::views::workflows::WorkflowRunSnapshot,
        theme: &Theme,
    ) {
        let running = run.is_active();
        let elapsed = format_duration(std::time::Duration::from_millis(run.live_elapsed_ms()));
        let (icon, icon_style) = if running {
            let frames = crate::glyphs::dot_spinner_frames();
            let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
            (
                frames.get(frame_idx).copied().unwrap_or(""),
                Style::default().fg(theme.accent_running),
            )
        } else if run.status == "complete" {
            (
                crate::glyphs::check_mark(),
                Style::default().fg(theme.accent_success),
            )
        } else if run.is_terminal() {
            (
                crate::glyphs::ballot_x(),
                Style::default().fg(theme.accent_error),
            )
        } else {
            ("⏸", Style::default().fg(theme.warning))
        };
        let right_text = format!("{elapsed} ");
        buf.set_span(area.x, y, &Span::styled(icon, icon_style), 2);
        let right_text_w = right_text.width() as u16;
        let kill_w: u16 = if running { 3 } else { 0 };
        let overlay_w = kill_w + right_text_w + 1;
        clear_overlay_area(buf, area, y, overlay_w);
        let mut rx = area.x + area.width;
        if running {
            rx = rx.saturating_sub(3);
            let is_hovered = matches!(
                &self.hovered_kill,
                Some(TaskEntryId::Workflow(n)) if n == &run.name
            );
            let kill_style = if is_hovered {
                Style::default().fg(theme.accent_error)
            } else {
                Style::default().fg(theme.gray)
            };
            buf.set_span(
                rx,
                y,
                &Span::styled(crate::glyphs::ballot_x_button(), kill_style),
                3,
            );
            self.kill_button_rects.push((
                TaskEntryId::Workflow(run.name.clone()),
                Rect::new(rx, y, 3, 1),
            ));
        }
        rx = rx.saturating_sub(right_text_w);
        buf.set_span(
            rx,
            y,
            &Span::styled(right_text, Style::default().fg(theme.gray)),
            right_text_w,
        );
    }
    fn render_bg_task_overlay(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        y: u16,
        task_id: &str,
        task: &BgTaskState,
        theme: &Theme,
    ) {
        let (icon, icon_style, right_text, right_style) = if task.pending_kill {
            let frames = crate::glyphs::dot_spinner_frames();
            let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
            (
                frames.get(frame_idx).copied().unwrap_or(""),
                Style::default().fg(theme.accent_error),
                "killing\u{2026} ".to_string(),
                Style::default().fg(theme.accent_error),
            )
        } else {
            match task.status {
                BgTaskStatus::Running => {
                    let frames = crate::glyphs::dot_spinner_frames();
                    let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
                    let elapsed = format_duration(task.elapsed());
                    (
                        frames.get(frame_idx).copied().unwrap_or(""),
                        Style::default().fg(theme.accent_running),
                        format!("{elapsed} "),
                        Style::default().fg(theme.gray),
                    )
                }
                BgTaskStatus::Done => {
                    let elapsed = format_duration(task.elapsed());
                    (
                        crate::glyphs::check_mark(),
                        Style::default().fg(theme.accent_success),
                        format!("{elapsed} "),
                        Style::default().fg(theme.gray),
                    )
                }
                BgTaskStatus::Failed => {
                    let elapsed = format_duration(task.elapsed());
                    (
                        crate::glyphs::ballot_x(),
                        Style::default().fg(theme.accent_error),
                        format!("{elapsed} "),
                        Style::default().fg(theme.gray),
                    )
                }
            }
        };
        buf.set_span(area.x, y, &Span::styled(icon, icon_style), 2);
        let badge = format_line_count_badge(task.stdout_line_count, task.truncated);
        let lines_text = if badge.is_empty() {
            String::new()
        } else {
            format!("{badge} ")
        };
        let lines_w = lines_text.width() as u16;
        let right_text_w = right_text.width() as u16;
        let bg_kill_w: u16 = if task.status == BgTaskStatus::Running {
            3
        } else {
            0
        };
        let bg_overlay_w = bg_kill_w + 3 + right_text_w + lines_w + 1;
        clear_overlay_area(buf, area, y, bg_overlay_w);
        let mut rx = area.x + area.width;
        if task.status == BgTaskStatus::Running {
            rx = rx.saturating_sub(3);
            let is_hovered = matches!(
                &self.hovered_kill,
                Some(TaskEntryId::BgTask(tid)) if tid == task_id
            );
            let kill_style = if is_hovered {
                Style::default().fg(theme.accent_error)
            } else {
                Style::default().fg(theme.gray)
            };
            buf.set_span(
                rx,
                y,
                &Span::styled(crate::glyphs::ballot_x_button(), kill_style),
                3,
            );
            self.kill_button_rects.push((
                TaskEntryId::BgTask(task_id.to_string()),
                Rect::new(rx, y, 3, 1),
            ));
        }
        rx = rx.saturating_sub(3);
        let is_view_hovered = matches!(
            &self.hovered_view,
            Some(TaskEntryId::BgTask(tid)) if tid == task_id
        );
        let view_style = if is_view_hovered {
            Style::default().fg(theme.text_primary)
        } else {
            Style::default().fg(theme.gray)
        };
        buf.set_span(
            rx,
            y,
            &Span::styled(crate::glyphs::enlarge_button(), view_style),
            3,
        );
        self.view_button_rects.push((
            TaskEntryId::BgTask(task_id.to_string()),
            Rect::new(rx, y, 3, 1),
        ));
        let right_width = right_text.width() as u16;
        rx = rx.saturating_sub(right_width);
        buf.set_span(rx, y, &Span::styled(right_text, right_style), right_width);
        if lines_w > 0 {
            rx = rx.saturating_sub(lines_w);
            buf.set_span(
                rx,
                y,
                &Span::styled(lines_text, Style::default().fg(theme.gray)),
                lines_w,
            );
        }
        if rx > area.x {
            buf.set_span(rx - 1, y, &Span::raw(" "), 1);
        }
    }
    fn render_agent_overlay(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        y: u16,
        subagent_id: &str,
        info: &SubagentInfo,
        theme: &Theme,
    ) {
        let paint_context = paints_row_context_cell(self.overlay_l2_session_id.as_deref(), info);
        let (icon, icon_style, right_text, right_style) = if info.attempt.pending_kill {
            let frames = crate::glyphs::dot_spinner_frames();
            let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
            (
                frames.get(frame_idx).copied().unwrap_or(""),
                Style::default().fg(theme.accent_error),
                "killing\u{2026} ".to_string(),
                Style::default().fg(theme.accent_error),
            )
        } else if info.is_running() {
            let frames = activity_spinner_frames();
            let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
            let elapsed = format_duration(info.display_elapsed());
            (
                frames.get(frame_idx).copied().unwrap_or(""),
                Style::default().fg(theme.accent_running),
                agent_overlay_right_text(info, &elapsed, paint_context),
                Style::default().fg(theme.gray),
            )
        } else if info.attempt.status.as_deref() == Some("completed") {
            let elapsed = format_duration(info.display_elapsed());
            (
                crate::glyphs::check_mark(),
                Style::default().fg(theme.accent_success),
                agent_overlay_right_text(info, &elapsed, paint_context),
                Style::default().fg(theme.gray),
            )
        } else {
            let elapsed = format_duration(info.display_elapsed());
            (
                crate::glyphs::ballot_x(),
                Style::default().fg(theme.accent_error),
                agent_overlay_right_text(info, &elapsed, paint_context),
                Style::default().fg(theme.gray),
            )
        };
        buf.set_span(area.x, y, &Span::styled(icon, icon_style), 2);
        let badge = format_context_badge(info);
        let model_text = info
            .attempt
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let right_text_w = right_text.width() as u16;
        let kill_w: u16 = if info.is_running() { 3 } else { 0 };
        let badge_w: u16 = if badge.is_empty() {
            0
        } else {
            badge.width() as u16 + 1
        };
        let model_w: u16 = if model_text.is_empty() {
            0
        } else {
            model_text.width() as u16 + 1
        };
        let overlay_w = kill_w + 3 + right_text_w + model_w + badge_w + 1;
        clear_overlay_area(buf, area, y, overlay_w);
        let mut rx = area.x + area.width;
        if info.is_running() {
            rx = rx.saturating_sub(3);
            let is_hovered = matches!(
                &self.hovered_kill,
                Some(TaskEntryId::Agent(sid)) if sid == subagent_id
            );
            let kill_style = if is_hovered {
                Style::default().fg(theme.accent_error)
            } else {
                Style::default().fg(theme.gray)
            };
            buf.set_span(
                rx,
                y,
                &Span::styled(crate::glyphs::ballot_x_button(), kill_style),
                3,
            );
            self.kill_button_rects.push((
                TaskEntryId::Agent(subagent_id.to_string()),
                Rect::new(rx, y, 3, 1),
            ));
        }
        rx = rx.saturating_sub(3);
        let is_view_hovered = matches!(
            &self.hovered_view,
            Some(TaskEntryId::Agent(sid)) if sid == subagent_id
        );
        let view_style = if is_view_hovered {
            Style::default().fg(theme.text_primary)
        } else {
            Style::default().fg(theme.gray)
        };
        buf.set_span(
            rx,
            y,
            &Span::styled(crate::glyphs::enlarge_button(), view_style),
            3,
        );
        self.view_button_rects.push((
            TaskEntryId::Agent(subagent_id.to_string()),
            Rect::new(rx, y, 3, 1),
        ));
        let right_width = right_text.width() as u16;
        rx = rx.saturating_sub(right_width);
        buf.set_span(rx, y, &Span::styled(right_text, right_style), right_width);
        if !model_text.is_empty() {
            rx = rx.saturating_sub(model_w);
            let mstyle = Style::default().fg(theme.gray);
            buf.set_span(
                rx,
                y,
                &Span::styled(format!("{model_text} "), mstyle),
                model_w,
            );
        }
        if !badge.is_empty() {
            rx = rx.saturating_sub(badge_w);
            let bstyle = Style::default().fg(theme.gray).add_modifier(Modifier::DIM);
            buf.set_span(rx, y, &Span::styled(format!("{badge} "), bstyle), badge_w);
        }
        if rx > area.x {
            buf.set_span(rx - 1, y, &Span::raw(" "), 1);
        }
    }
    fn render_scheduled_overlay(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        y: u16,
        task_id: &str,
        linked_subagent: Option<&str>,
        theme: &Theme,
    ) {
        let frames = crate::glyphs::dot_spinner_frames();
        let frame_idx = (self.tick / SPINNER_DIVISOR) as usize % frames.len();
        buf.set_span(
            area.x,
            y,
            &Span::styled(
                frames.get(frame_idx).copied().unwrap_or(""),
                Style::default().fg(theme.accent_running),
            ),
            2,
        );
        let overlay_cols = if linked_subagent.is_some() { 7 } else { 4 };
        clear_overlay_area(buf, area, y, overlay_cols);
        let mut rx = area.x + area.width;
        rx = rx.saturating_sub(3);
        let is_hovered = matches!(
            &self.hovered_kill,
            Some(TaskEntryId::Scheduled(tid)) if tid == task_id
        );
        let kill_style = if is_hovered {
            Style::default().fg(theme.accent_error)
        } else {
            Style::default().fg(theme.gray)
        };
        buf.set_span(
            rx,
            y,
            &Span::styled(crate::glyphs::ballot_x_button(), kill_style),
            3,
        );
        self.kill_button_rects.push((
            TaskEntryId::Scheduled(task_id.to_string()),
            Rect::new(rx, y, 3, 1),
        ));
        if linked_subagent.is_some() {
            rx = rx.saturating_sub(3);
            let is_view_hovered = matches!(
                &self.hovered_view,
                Some(TaskEntryId::Scheduled(tid)) if tid == task_id
            );
            let view_style = if is_view_hovered {
                Style::default().fg(theme.text_primary)
            } else {
                Style::default().fg(theme.gray)
            };
            buf.set_span(
                rx,
                y,
                &Span::styled(crate::glyphs::enlarge_button(), view_style),
                3,
            );
            self.view_button_rects.push((
                TaskEntryId::Scheduled(task_id.to_string()),
                Rect::new(rx, y, 3, 1),
            ));
        }
        if rx > area.x {
            buf.set_span(rx - 1, y, &Span::raw(" "), 1);
        }
    }
}
#[cfg(test)]
#[path = "tasks_pane_status_tests.rs"]
mod status_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;
    use std::time::Instant;
    fn pane_item(pane: &TasksPane, i: usize) -> &TaskEntry {
        let Some(item) = pane.items.get(i) else {
            panic!("items[{i}] missing, have {}", pane.items.len());
        };
        item
    }
    fn pane_entry(pane: &TasksPane, i: usize) -> &TaskEntry {
        let Some(entry) = pane.entries.get(i) else {
            panic!("entries[{i}] missing, have {}", pane.entries.len());
        };
        entry
    }
    fn make_info() -> SubagentInfo {
        let now = Instant::now();
        SubagentInfo {
            subagent_id: Arc::from("sa-1"),
            child_session_id: Arc::from("cs-1"),
            description: Arc::from("Find API endpoints"),
            subagent_type: Arc::from("explore"),
            finished: false,
            status: None,
            from_occupancy_restore: false,
            attempt: crate::app::subagent::SubagentAttemptInfo {
                lifecycle: crate::app::subagent::SubagentLifecycleState::running_legacy_for_test(),
                persona: None,
                role: None,
                model: None,
                context_source: None,
                resumed_from: None,
                capability_mode: None,
                workflow_run_id: None,
                context_normalized: false,
                parent_prompt_id: None,
                parent_session_id: None,
                depth: None,
                tokens_past: 0,
                started_at: now,
                last_progress_at: now,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: None,
                is_background: false,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id: None,
            },
            completed_attempt_tokens: 0,
            sealed_attempt_tokens: Default::default(),
            prompt: None,
            child_cwd: None,
            worktree_path: None,
            transcript: Default::default(),
        }
    }
    fn make_info_with(child: &str, desc: &str, terminal: Option<&str>) -> SubagentInfo {
        let mut info = make_info();
        info.subagent_id = Arc::from(format!("sa-{child}"));
        info.child_session_id = Arc::from(child);
        info.description = Arc::from(desc);
        if let Some(status) = terminal {
            let status: Arc<str> = Arc::from(status);
            info.status = Some(status.clone());
            info.attempt.status = Some(status);
        }
        info
    }
    fn listed_agent_count(pane: &TasksPane) -> usize {
        pane.items
            .iter()
            .filter(|entry| matches!(entry, TaskEntry::Agent { .. }))
            .count()
    }
    fn make_bg_task(task_id: &str, command: &str, status: BgTaskStatus) -> BgTaskState {
        BgTaskState {
            task_id: task_id.into(),
            tool_call_id: String::new(),
            command: command.into(),
            description: None,
            cwd: String::new(),
            output_file: String::new(),
            status,
            start_time: SystemTime::now(),
            end_time: None,
            exit_code: None,
            signal: None,
            stdout: String::new(),
            stdout_line_count: 0,
            truncated: false,
            pending_kill: false,
            kill_requested_at: None,
            scrollback_entry_id: None,
            is_monitor: false,
            restored_from_replay: false,
        }
    }
    #[test]
    fn line_badge_empty_for_zero() {
        assert_eq!(format_line_count_badge(0, false), "");
        assert_eq!(format_line_count_badge(0, true), "");
    }
    #[test]
    fn line_badge_raw_under_thousand() {
        assert_eq!(format_line_count_badge(1, false), "(1)");
        assert_eq!(format_line_count_badge(42, false), "(42)");
        assert_eq!(format_line_count_badge(999, false), "(999)");
    }
    #[test]
    fn line_badge_decimal_thousands() {
        assert_eq!(format_line_count_badge(1_000, false), "(1.0k)");
        assert_eq!(format_line_count_badge(1_234, false), "(1.2k)");
        assert_eq!(format_line_count_badge(1_999, false), "(1.9k)");
        assert_eq!(format_line_count_badge(9_999, false), "(9.9k)");
    }
    #[test]
    fn line_badge_whole_thousands() {
        assert_eq!(format_line_count_badge(10_000, false), "(10k)");
        assert_eq!(format_line_count_badge(99_999, false), "(99k)");
        assert_eq!(format_line_count_badge(123_456, false), "(123k)");
        assert_eq!(format_line_count_badge(999_999, false), "(999k)");
    }
    #[test]
    fn line_badge_decimal_millions() {
        assert_eq!(format_line_count_badge(1_000_000, false), "(1.0M)");
        assert_eq!(format_line_count_badge(1_234_567, false), "(1.2M)");
        assert_eq!(format_line_count_badge(9_999_999, false), "(9.9M)");
    }
    #[test]
    fn line_badge_whole_millions() {
        assert_eq!(format_line_count_badge(10_000_000, false), "(10M)");
        assert_eq!(format_line_count_badge(123_456_789, false), "(123M)");
        assert_eq!(format_line_count_badge(999_999_999, false), "(999M)");
    }
    #[test]
    fn line_badge_truncated_appends_plus_suffix() {
        assert_eq!(format_line_count_badge(42, true), "(42+)");
        assert_eq!(format_line_count_badge(1_234, true), "(1.2k+)");
        assert_eq!(format_line_count_badge(123_456, true), "(123k+)");
        assert_eq!(format_line_count_badge(1_234_567, true), "(1.2M+)");
        assert_eq!(format_line_count_badge(123_456_789, true), "(123M+)");
    }
    #[test]
    fn bg_task_label_single_line() {
        let task = make_bg_task("t1", "cargo test --release", BgTaskStatus::Running);
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let label = match &entry {
            TaskEntry::BgTask { label, .. } => label.as_str(),
            _ => panic!("expected BgTask variant"),
        };
        assert_eq!(label, "cargo test --release");
    }
    #[test]
    fn bg_task_label_multiline_truncated() {
        let task = make_bg_task("t2", "echo hello\necho world", BgTaskStatus::Done);
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let label = match &entry {
            TaskEntry::BgTask { label, .. } => label.as_str(),
            _ => panic!("expected BgTask variant"),
        };
        assert!(
            label.ends_with('\u{2026}'),
            "multiline command should be truncated with ellipsis: {label}",
        );
        assert!(
            !label.contains('\n'),
            "label should be single line: {label}",
        );
    }
    #[test]
    fn bg_task_label_prefers_description_over_command() {
        let mut task = make_bg_task("t3", "cargo test --release", BgTaskStatus::Running);
        task.description = Some("Run release tests".into());
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let label = match &entry {
            TaskEntry::BgTask { label, .. } => label.as_str(),
            _ => panic!("expected BgTask variant"),
        };
        assert_eq!(label, "Task Run release tests");
    }
    #[test]
    fn bg_task_styled_prefix_uses_secondary_color() {
        let mut task = make_bg_task("t3a", "cargo test --release", BgTaskStatus::Running);
        task.description = Some("Run release tests".into());
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let styled = match &entry {
            TaskEntry::BgTask { styled, .. } => styled,
            _ => panic!("expected BgTask variant"),
        };
        let theme = Theme::current();
        assert_eq!(styled.spans.len(), 2);
        let [prefix, desc] = styled.spans.as_slice() else {
            panic!("expected two spans: {:?}", styled.spans);
        };
        assert_eq!(prefix.content.as_ref(), "Task ");
        assert_eq!(prefix.style.fg, Some(theme.text_secondary));
        assert_eq!(desc.content.as_ref(), "Run release tests");
        assert_eq!(desc.style.fg, Some(theme.text_primary));
    }
    #[test]
    fn monitor_task_styled_with_monitor_tag() {
        let mut task = make_bg_task("mon1", "python -u counter.py", BgTaskStatus::Running);
        task.is_monitor = true;
        task.description = Some("incrementing event counter every 3s".into());
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let (label, styled) = match &entry {
            TaskEntry::BgTask { label, styled, .. } => (label.as_str(), styled),
            _ => panic!("expected BgTask variant"),
        };
        let theme = Theme::current();
        let tag = "Monitor";
        assert_eq!(label, format!("{tag} incrementing event counter every 3s"));
        assert_eq!(styled.spans.len(), 2);
        let [prefix, desc] = styled.spans.as_slice() else {
            panic!("expected two spans: {:?}", styled.spans);
        };
        assert_eq!(prefix.content.as_ref(), format!("{tag} "));
        assert_eq!(prefix.style.fg, Some(theme.accent_system));
        assert_eq!(desc.content.as_ref(), "incrementing event counter every 3s");
        assert_eq!(desc.style.fg, Some(theme.text_secondary));
    }
    #[test]
    fn bg_task_no_prefix_when_no_description() {
        let task = make_bg_task("t3b", "ls -la", BgTaskStatus::Running);
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let (label, styled) = match &entry {
            TaskEntry::BgTask { label, styled, .. } => (label.as_str(), styled),
            _ => panic!("expected BgTask variant"),
        };
        assert_eq!(label, "ls -la");
        let joined: String = styled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            !joined.starts_with("Task "),
            "no description ⇒ no prefix, got: {joined:?}"
        );
    }
    #[test]
    fn bg_task_label_falls_back_to_command_for_blank_description() {
        let mut task = make_bg_task("t4", "ls -la", BgTaskStatus::Running);
        task.description = Some("   ".into());
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let label = match &entry {
            TaskEntry::BgTask { label, .. } => label.as_str(),
            _ => panic!("expected BgTask variant"),
        };
        assert_eq!(label, "ls -la");
    }
    #[test]
    fn bg_task_label_collapses_description_newlines() {
        let mut task = make_bg_task("t5", "ls", BgTaskStatus::Running);
        task.description = Some("First line\nSecond line".into());
        let mut cache = HashMap::new();
        let entry = TaskEntry::from_bg_task(&task, &mut cache);
        let label = match &entry {
            TaskEntry::BgTask { label, .. } => label.as_str(),
            _ => panic!("expected BgTask variant"),
        };
        assert_eq!(label, "Task First line Second line");
        assert!(!label.contains('\n'));
    }
    #[test]
    fn bg_task_stable_id_deterministic() {
        let task = make_bg_task("t1", "ls", BgTaskStatus::Running);
        let mut cache = HashMap::new();
        let e1 = TaskEntry::from_bg_task(&task, &mut cache);
        let e2 = TaskEntry::from_bg_task(&task, &mut cache);
        assert_eq!(e1.stable_id(), e2.stable_id());
    }
    #[test]
    fn bg_task_and_agent_ids_differ() {
        let task = make_bg_task("shared-id", "ls", BgTaskStatus::Running);
        let mut cache = HashMap::new();
        let bg = TaskEntry::from_bg_task(&task, &mut cache);
        let mut info = make_info();
        info.child_session_id = "shared-id".into();
        let agent = TaskEntry::from_subagent(&info);
        assert_ne!(
            bg.stable_id(),
            agent.stable_id(),
            "bg task and agent with same string id should have different stable_ids",
        );
    }
    /// Render `pane` to a fresh buffer of the given size and return the concatenated character content for every row.
    /// Lets tests do a `joined.contains("(N)")`-style assertion without depending on cell styling details.
    fn render_pane_to_strings(
        pane: &mut TasksPane,
        bg_tasks: &std::collections::BTreeMap<String, BgTaskState>,
        width: u16,
        height: u16,
    ) -> Vec<String> {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let layout = crate::appearance::LayoutConfig::default();
        pane.render(
            area,
            &mut buf,
            false,
            &layout,
            bg_tasks,
            &HashMap::new(),
            &HashMap::new(),
        );
        (0..height)
            .map(|y| {
                (0..width)
                    .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
                    .collect::<String>()
            })
            .collect()
    }
    #[test]
    fn render_shows_line_count_badge_for_bg_task_with_stdout() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut task = make_bg_task("t1", "ls", BgTaskStatus::Running);
        task.set_stdout((0..42).map(|i| format!("line {i}\n")).collect::<String>());
        assert_eq!(task.stdout.lines().count(), 42);
        assert_eq!(task.stdout_line_count, 42);
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), task);
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 80, 16);
        let joined = lines.join("\n");
        assert!(
            joined.contains("(42)"),
            "expected `(42)` badge in rendered buffer, got:\n{joined}",
        );
    }
    /// Resume regression: bg tasks restored from a `session/load` replay are historical context and must not auto-open the overlay.
    /// On cold resumes they die again within the same load; the open/close flash looked like tasks "loading then failing".
    /// A genuinely new live task must still trigger the auto-show edge.
    #[test]
    fn restored_running_tasks_do_not_auto_show() {
        let mut pane = TasksPane::new();
        let mut restored = make_bg_task("t-restored", "tail -f deploy.log", BgTaskStatus::Running);
        restored.restored_from_replay = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t-restored".to_string(), restored);
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        assert!(
            !pane.is_visible(),
            "replay-restored running tasks must not auto-open the tasks pane"
        );
        bg_tasks.insert(
            "t-live".to_string(),
            make_bg_task("t-live", "cargo build", BgTaskStatus::Running),
        );
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        assert!(
            pane.is_visible(),
            "a new live running task must still auto-open the tasks pane"
        );
    }
    #[test]
    fn render_shows_plus_suffix_when_truncated() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut task = make_bg_task("t1", "ls", BgTaskStatus::Running);
        task.set_stdout((0..42).map(|i| format!("line {i}\n")).collect::<String>());
        task.truncated = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), task);
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 80, 16);
        let joined = lines.join("\n");
        assert!(
            joined.contains("(42+)"),
            "expected `(42+)` badge in rendered buffer, got:\n{joined}",
        );
    }
    #[test]
    fn render_hides_badge_when_stdout_empty() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let task = make_bg_task("t1", "ls", BgTaskStatus::Running);
        assert!(task.stdout.is_empty());
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), task);
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 80, 16);
        let joined = lines.join("\n");
        assert!(
            !joined.contains("()"),
            "should not render empty `()` badge, got:\n{joined}",
        );
    }
    #[test]
    fn search_bar_not_overwritten_by_task_overlay() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut bg_tasks = std::collections::BTreeMap::new();
        for i in 0..3 {
            bg_tasks.insert(
                format!("t{i}"),
                make_bg_task(
                    &format!("t{i}"),
                    &format!("sleep {i}"),
                    BgTaskStatus::Running,
                ),
            );
        }
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        assert!(pane.handle_key(&crate::key!('/').to_key_event()));
        assert!(
            pane.list_state.input_mode().is_some(),
            "`/` should open the search input bar",
        );
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 60, 4);
        let joined = lines.join("\n");
        assert!(
            joined.contains("search:"),
            "search bar prompt must render intact (not clobbered by the task \
             overlay spinner), got:\n{joined}",
        );
        let bar_row = lines
            .iter()
            .find(|l| l.contains("search:"))
            .expect("a rendered row containing the search bar");
        assert!(
            bar_row.trim_start().starts_with("search:"),
            "search bar row should begin with the prompt, not an overlay \
             glyph: {bar_row:?}",
        );
    }
    #[test]
    fn search_bar_adds_a_line_keeping_last_entry_visible() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut bg_tasks = std::collections::BTreeMap::new();
        for i in 0..3 {
            bg_tasks.insert(
                format!("t{i}"),
                make_bg_task(
                    &format!("t{i}"),
                    &format!("sleep {i}"),
                    BgTaskStatus::Running,
                ),
            );
        }
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let view_height = 40u16;
        let h_before = pane.desired_height(view_height);
        assert!(pane.handle_key(&crate::key!('/').to_key_event()));
        let h_after = pane.desired_height(view_height);
        assert_eq!(
            h_after,
            h_before + 1,
            "opening search should add exactly one row for the bar",
        );
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 60, h_after);
        let joined = lines.join("\n");
        assert!(joined.contains("sleep 0"), "first task visible:\n{joined}");
        assert!(joined.contains("sleep 1"), "second task visible:\n{joined}");
        assert!(
            joined.contains("sleep 2"),
            "last task must remain visible after opening search:\n{joined}",
        );
        assert!(joined.contains("search:"), "search bar visible:\n{joined}");
    }
    #[test]
    fn render_loop_row_truncates_before_kill_button() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut scheduled = HashMap::new();
        scheduled.insert(
            "l1".into(),
            make_scheduled_info(
                "l1",
                "every 1m",
                "do a very long thing that definitely overflows the row width several times",
                None,
            ),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let area = Rect::new(0, 0, 40, 10);
        let mut buf = Buffer::empty(area);
        let layout = crate::appearance::LayoutConfig::default();
        pane.render(
            area,
            &mut buf,
            false,
            &layout,
            &BTreeMap::new(),
            &HashMap::new(),
            &scheduled,
        );
        let mut found = false;
        for y in 0..area.height {
            let row: Vec<String> = (0..area.width)
                .map(|x| {
                    buf.cell((x, y))
                        .map(|c| c.symbol().to_string())
                        .unwrap_or_default()
                })
                .collect();
            if let Some(x) = row.iter().position(|s| s == "\u{2717}") {
                found = true;
                let Some(tail) = row.get(x + 2..) else {
                    panic!("cells after kill glyph missing: {row:?}");
                };
                for cell in tail {
                    assert!(
                        cell.trim().is_empty(),
                        "non-blank cell after `[✗]` on loop row: {row:?}",
                    );
                }
            }
        }
        assert!(found, "expected a `✗` kill button on the loop row");
    }
    #[test]
    fn render_shows_centered_down_arrow_when_overflowing() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut bg_tasks = std::collections::BTreeMap::new();
        for i in 0..20 {
            bg_tasks.insert(
                format!("t{i}"),
                make_bg_task(&format!("t{i}"), &format!("cmd {i}"), BgTaskStatus::Running),
            );
        }
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 40, 6);
        let joined = lines.join("\n");
        assert!(
            joined.contains('\u{25BC}'),
            "expected centered ▼ when the list overflows, got:\n{joined}"
        );
    }
    #[test]
    fn render_hides_down_arrow_at_bottom() {
        let mut pane = TasksPane::new();
        pane.overlay.show();
        let mut bg_tasks = std::collections::BTreeMap::new();
        for i in 0..20 {
            bg_tasks.insert(
                format!("t{i}"),
                make_bg_task(&format!("t{i}"), &format!("cmd {i}"), BgTaskStatus::Running),
            );
        }
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        let _ = render_pane_to_strings(&mut pane, &bg_tasks, 40, 6);
        pane.list_state.set_scroll_offset(1000);
        let lines = render_pane_to_strings(&mut pane, &bg_tasks, 40, 6);
        let joined = lines.join("\n");
        assert!(
            joined.contains('\u{25B2}'),
            "expected ▲ when scrolled down, got:\n{joined}"
        );
        assert!(
            !joined.contains('\u{25BC}'),
            "▼ must hide at the bottom of the list, got:\n{joined}"
        );
    }
    #[test]
    fn tasks_pane_sync_does_not_paint_two_live_same_description_rows() {
        let mut pane = TasksPane::new();
        let t0 = Instant::now();
        let mut a = make_info();
        a.subagent_id = Arc::from("sa-a");
        a.child_session_id = Arc::from("cs-a");
        a.description = Arc::from("[reviewer] Review implementation");
        a.subagent_type = Arc::from("general-purpose");
        a.finished = false;
        a.attempt.started_at = t0;
        let mut b = make_info();
        b.subagent_id = Arc::from("sa-b");
        b.child_session_id = Arc::from("cs-b");
        b.description = Arc::from("[reviewer] Review implementation");
        b.subagent_type = Arc::from("general-purpose");
        b.finished = false;
        b.attempt.started_at = t0 + std::time::Duration::from_millis(10);
        let mut other = make_info();
        other.subagent_id = Arc::from("sa-other");
        other.child_session_id = Arc::from("cs-other");
        other.description = Arc::from("[implementer] Land the slice");
        other.subagent_type = Arc::from("general-purpose");
        other.finished = false;
        other.attempt.started_at = t0 + std::time::Duration::from_millis(20);

        let mut subagents = HashMap::new();
        subagents.insert("cs-a".into(), a);
        subagents.insert("cs-b".into(), b);
        subagents.insert("cs-other".into(), other);

        pane.sync(&BTreeMap::new(), &subagents, &HashMap::new(), &[]);

        let same: Vec<_> = pane
            .items
            .iter()
            .filter(|entry| match entry {
                TaskEntry::Agent { label, .. } => label.contains("Review implementation"),
                _ => false,
            })
            .collect();
        assert_eq!(
            same.len(),
            1,
            "Tasks pane sync must not paint two live same-description rows, got {}",
            same.len()
        );
        let distinct = pane.items.iter().any(|entry| match entry {
            TaskEntry::Agent { label, .. } => label.contains("Land the slice"),
            _ => false,
        });
        assert!(
            distinct,
            "distinct live description must still appear after same-description collapse"
        );
    }

    #[test]
    fn sync_sorts_running_before_done() {
        let mut pane = TasksPane::new();
        pane.show_done = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert(
            "done".into(),
            make_bg_task("done", "echo done", BgTaskStatus::Done),
        );
        bg_tasks.insert(
            "running".into(),
            make_bg_task("running", "sleep 99", BgTaskStatus::Running),
        );
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        assert!(pane.items.len() >= 2);
        assert!(
            pane_item(&pane, 0).is_running(),
            "first entry should be running",
        );
        assert!(
            !pane_item(&pane, 1).is_running(),
            "second entry should be done",
        );
    }
    #[test]
    fn sync_groups_agents_before_bg_tasks() {
        let mut pane = TasksPane::new();
        pane.show_done = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), make_bg_task("t1", "ls", BgTaskStatus::Done));
        let mut subagents = HashMap::new();
        let mut info = make_info();
        info.set_finished_for_test(true);
        info.attempt.status = Some("completed".into());
        subagents.insert("cs-1".into(), info);
        pane.sync(&bg_tasks, &subagents, &HashMap::new(), &[]);
        assert_eq!(pane.items.len(), 2);
        assert!(
            matches!(pane_item(&pane, 0), TaskEntry::Agent { .. }),
            "agents should sort before bg tasks",
        );
        assert!(
            matches!(pane_item(&pane, 1), TaskEntry::BgTask { .. }),
            "bg tasks should sort after agents",
        );
    }
    #[test]
    fn sync_groups_monitors_as_their_own_block() {
        let mut pane = TasksPane::new();
        pane.show_done = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), make_bg_task("t1", "ls", BgTaskStatus::Running));
        let mut mon = make_bg_task("m1", "tail -f log", BgTaskStatus::Running);
        mon.is_monitor = true;
        bg_tasks.insert("m1".into(), mon);
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), make_info());
        pane.sync(&bg_tasks, &subagents, &HashMap::new(), &[]);
        assert_eq!(pane.items.len(), 3);
        assert!(
            matches!(pane_item(&pane, 0), TaskEntry::Agent { .. }),
            "subagent first",
        );
        assert!(
            matches!(
                pane_item(&pane, 1),
                TaskEntry::BgTask {
                    is_monitor: false,
                    ..
                }
            ),
            "one-shot task second",
        );
        assert!(
            matches!(
                pane_item(&pane, 2),
                TaskEntry::BgTask {
                    is_monitor: true,
                    ..
                }
            ),
            "monitor in its own group, after one-shot tasks",
        );
    }
    #[test]
    fn monitors_and_loops_share_one_watchers_section() {
        let mut pane = TasksPane::new();
        pane.show_done = true;
        let mut bg_tasks = std::collections::BTreeMap::new();
        let mut mon = make_bg_task("m1", "tail -f log", BgTaskStatus::Running);
        mon.is_monitor = true;
        bg_tasks.insert("m1".into(), mon);
        let mut scheduled = HashMap::new();
        scheduled.insert(
            "l1".into(),
            make_scheduled_info("l1", "every 1m", "do x", None),
        );
        pane.sync(&bg_tasks, &HashMap::new(), &scheduled, &[]);
        assert_eq!(pane.items.len(), 2);
        assert!(matches!(
            pane_item(&pane, 0),
            TaskEntry::BgTask {
                is_monitor: true,
                ..
            }
        ));
        assert!(matches!(pane_item(&pane, 1), TaskEntry::Scheduled { .. }));
        assert_eq!(pane.entries.len(), 3);
        let header_text: String = match pane_entry(&pane, 0) {
            TaskEntry::Header {
                group: GroupKind::Watchers,
                styled,
            } => styled.spans.iter().map(|s| s.content.as_ref()).collect(),
            _ => panic!("expected Watchers header first"),
        };
        assert!(header_text.contains("Watchers"), "got: {header_text}");
        assert!(header_text.contains('2'), "combined count: {header_text}");
        assert!(matches!(
            pane_entry(&pane, 1),
            TaskEntry::BgTask {
                is_monitor: true,
                ..
            }
        ));
        assert!(matches!(pane_entry(&pane, 2), TaskEntry::Scheduled { .. }));
    }
    #[test]
    fn sync_hides_done_by_default() {
        let mut pane = TasksPane::new();
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert(
            "done".into(),
            make_bg_task("done", "echo done", BgTaskStatus::Done),
        );
        bg_tasks.insert(
            "running".into(),
            make_bg_task("running", "sleep 99", BgTaskStatus::Running),
        );
        pane.sync(&bg_tasks, &HashMap::new(), &HashMap::new(), &[]);
        assert_eq!(pane.items.len(), 1, "only running tasks shown by default");
        assert!(pane_item(&pane, 0).is_running());
    }
    #[test]
    fn sync_inserts_group_headers_with_counts() {
        let mut pane = TasksPane::new();
        let mut bg_tasks = std::collections::BTreeMap::new();
        bg_tasks.insert("t1".into(), make_bg_task("t1", "ls", BgTaskStatus::Running));
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), make_info());
        pane.sync(&bg_tasks, &subagents, &HashMap::new(), &[]);
        assert_eq!(pane.entries.len(), 4);
        assert!(matches!(
            pane_entry(&pane, 0),
            TaskEntry::Header {
                group: GroupKind::Subagents,
                ..
            }
        ));
        assert!(matches!(pane_entry(&pane, 1), TaskEntry::Agent { .. }));
        assert!(matches!(
            pane_entry(&pane, 2),
            TaskEntry::Header {
                group: GroupKind::Tasks,
                ..
            }
        ));
        assert!(matches!(pane_entry(&pane, 3), TaskEntry::BgTask { .. }));
        let header_text: String = match pane_entry(&pane, 0) {
            TaskEntry::Header { styled, .. } => {
                styled.spans.iter().map(|s| s.content.as_ref()).collect()
            }
            _ => unreachable!(),
        };
        assert!(header_text.contains("Subagents"), "got: {header_text}");
        assert!(header_text.contains('1'), "count in header: {header_text}");
    }
    /// Operator contract: after dock `[clear]`, leftover finished/ghost
    /// subagent rows must not keep hundreds of Subagents when the live list is 1.
    /// Stale `is_running()` must not keep those leftover rows.
    #[test]
    fn dock_clear_drops_ghost_running_looking_leftover_rows_so_live_list_is_one() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        for i in 0..330 {
            let id = format!("ghost-{i}");
            subagents.insert(
                id.clone(),
                make_info_with(&id, &format!("ghost leftover {i}"), Some("completed")),
            );
        }
        subagents.insert(
            "live-1".into(),
            make_info_with("live-1", "live nested goal plan writer", None),
        );
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        assert_eq!(
            listed_agent_count(&pane),
            331,
            "setup: 330 ghost running-looking leftover rows plus 1 live row"
        );
        for i in 0..330 {
            pane.hide_completed_subagent(&format!("ghost-{i}"));
        }
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        assert_eq!(
            listed_agent_count(&pane),
            1,
            "dock [clear] must drop ghost running-looking leftover rows so the live Subagents list is 1, not hundreds"
        );
        let header_text: String = match pane_entry(&pane, 0) {
            TaskEntry::Header { styled, .. } => {
                styled.spans.iter().map(|s| s.content.as_ref()).collect()
            }
            _ => panic!("expected Subagents header"),
        };
        assert!(header_text.contains("Subagents"), "got: {header_text}");
        assert!(
            header_text.contains(" 1") || header_text.ends_with('1'),
            "dock Subagents count must be 1 after [clear], got: {header_text}"
        );
        assert!(
            !header_text.contains("330") && !header_text.contains("331"),
            "dock must not keep hundreds of leftover rows, got: {header_text}"
        );
    }
    #[test]
    fn toggle_group_hides_and_shows_items() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), make_info());
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        assert_eq!(pane.entries.len(), 2);
        assert!(matches!(pane_entry(&pane, 1), TaskEntry::Agent { .. }));
        pane.toggle_group(GroupKind::Subagents);
        assert_eq!(pane.entries.len(), 1);
        assert!(matches!(
            pane_entry(&pane, 0),
            TaskEntry::Header {
                group: GroupKind::Subagents,
                ..
            }
        ));
        pane.toggle_group(GroupKind::Subagents);
        assert_eq!(pane.entries.len(), 2);
        assert!(matches!(pane_entry(&pane, 1), TaskEntry::Agent { .. }));
    }
    #[test]
    fn arrow_keys_expand_and_collapse_group() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), make_info());
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        assert_eq!(pane.entries.len(), 2);
        assert!(pane.set_group_collapsed(GroupKind::Subagents, true));
        assert_eq!(pane.entries.len(), 1);
        assert!(!pane.set_group_collapsed(GroupKind::Subagents, true));
        assert_eq!(pane.entries.len(), 1);
        assert!(pane.set_group_collapsed(GroupKind::Subagents, false));
        assert_eq!(pane.entries.len(), 2);
        assert!(matches!(pane_entry(&pane, 1), TaskEntry::Agent { .. }));
        assert!(!pane.set_group_collapsed(GroupKind::Subagents, false));
        assert_eq!(pane.entries.len(), 2);
    }
    #[test]
    fn emptied_group_forgets_collapse_state() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), make_info());
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        pane.toggle_group(GroupKind::Subagents);
        assert!(pane.collapsed_groups.contains(&GroupKind::Subagents));
        pane.sync(
            &std::collections::BTreeMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &[],
        );
        assert!(!pane.collapsed_groups.contains(&GroupKind::Subagents));
        let mut next = make_info();
        next.child_session_id = "cs-2".into();
        next.subagent_id = "sa-2".into();
        let mut subagents2 = HashMap::new();
        subagents2.insert("cs-2".into(), next);
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents2,
            &HashMap::new(),
            &[],
        );
        assert_eq!(pane.entries.len(), 2);
        assert!(matches!(pane_entry(&pane, 1), TaskEntry::Agent { .. }));
    }
    #[test]
    fn nameless_explore_and_plan_type_labels_are_subagent() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        let mut plan = make_info();
        plan.child_session_id = "cs-plan".into();
        plan.subagent_type = "plan".into();
        plan.description = "Write the implementation plan".into();
        let mut explore = make_info();
        explore.child_session_id = "cs-explore".into();
        explore.subagent_type = "explore".into();
        explore.description = "Find API endpoints".into();
        // L3 under the plan L2 must not appear as its own list row.
        let mut specialist = make_info();
        specialist.child_session_id = "cs-l3".into();
        specialist.subagent_type = "general-purpose".into();
        specialist.description = "Read the tasks pane sort".into();
        specialist.attempt.parent_session_id = Some(Arc::from("cs-plan"));
        specialist.attempt.depth = Some(2);
        subagents.insert("cs-plan".into(), plan);
        subagents.insert("cs-explore".into(), explore);
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        let types: Vec<&str> = pane
            .items
            .iter()
            .map(|e| match e {
                TaskEntry::Agent { type_label, .. } => type_label.as_str(),
                _ => panic!("expected Agent"),
            })
            .collect();
        assert_eq!(types, vec!["Subagent", "Subagent"]);
    }
    #[test]
    fn display_label_sort_orders_reviewer_before_subagent() {
        let mut pane = TasksPane::new();
        let mut subagents = HashMap::new();
        let mut reviewer = make_info();
        reviewer.child_session_id = "cs-reviewer".into();
        reviewer.subagent_id = "sa-reviewer".into();
        reviewer.attempt.persona = Some("reviewer".into());
        let mut nameless = make_info();
        nameless.child_session_id = "cs-nameless".into();
        nameless.subagent_id = "sa-nameless".into();
        nameless.attempt.started_at += std::time::Duration::from_secs(1);
        subagents.insert("cs-nameless".into(), nameless);
        subagents.insert("cs-reviewer".into(), reviewer);
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &HashMap::new(),
            &[],
        );
        let types: Vec<&str> = pane
            .items
            .iter()
            .map(|e| match e {
                TaskEntry::Agent { type_label, .. } => type_label.as_str(),
                _ => panic!("expected Agent"),
            })
            .collect();
        assert_eq!(vec!["Reviewer", "Subagent"], types);
    }
    #[test]
    fn entry_label_includes_type_badge() {
        let info = make_info();
        let entry = TaskEntry::from_subagent(&info);
        let label = match &entry {
            TaskEntry::Agent { label, .. } => label.as_str(),
            _ => panic!("expected Agent variant"),
        };
        assert!(
            label.starts_with("Subagent "),
            "label should start with capitalized display label: {label}",
        );
    }
    #[test]
    fn entry_label_includes_meta() {
        let mut info = make_info();
        info.attempt.persona = Some("researcher".into());
        info.attempt.model = Some("grok-3".into());
        let entry = TaskEntry::from_subagent(&info);
        let label = match &entry {
            TaskEntry::Agent { label, .. } => label.as_str(),
            _ => panic!("expected Agent variant"),
        };
        assert!(
            label.contains("Researcher"),
            "label should contain capitalized persona: {label}",
        );
        assert!(
            label.contains("grok-3"),
            "label should contain model: {label}",
        );
    }
    #[test]
    fn entry_label_no_meta_when_empty() {
        let info = make_info();
        let entry = TaskEntry::from_subagent(&info);
        let label = match &entry {
            TaskEntry::Agent { label, .. } => label.as_str(),
            _ => panic!("expected Agent variant"),
        };
        assert_eq!(label, "Subagent Find API endpoints");
    }
    #[test]
    fn l2_row_shows_live_l3_count_not_specialist_names() {
        let info = make_info();
        let entry = TaskEntry::from_subagent_with_l3_count(&info, 2, std::slice::from_ref(&&info));
        let (label, styled) = match &entry {
            TaskEntry::Agent { label, styled, .. } => (label, styled),
            _ => panic!("expected Agent variant"),
        };
        assert!(
            label.contains(" · 2 specialists"),
            "L2 row must show a specialist count: {label}"
        );
        assert!(
            styled
                .spans
                .iter()
                .any(|s| s.content.contains("2 specialists")),
            "styled L2 row must show the count, not L3 names: {styled:?}"
        );
    }

    /// Subagents list omits the word tokens. Truncation of a long job name
    /// plus activity must not become `112.6k token...`. Compact count stays
    /// in its own span. L3 counted separately.
    #[test]
    fn subagents_list_truncation_does_not_split_compact_count() {
        let mut info = make_info();
        info.description = Arc::from(
            "Residual mill occupancy leftover primary plan rewrite that is longer than forty columns",
        );
        info.attempt.tokens_used = Some(112_600);
        info.attempt.activity_label = Some("read_file".into());
        let entry = TaskEntry::from_subagent_with_l3_count(&info, 1, std::slice::from_ref(&&info));
        let (label, styled) = match &entry {
            TaskEntry::Agent { label, styled, .. } => (label, styled),
            _ => panic!("expected Agent variant"),
        };
        let joined: String = styled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            styled.spans.iter().any(|s| s.content.contains("112.6k")),
            "compact count must survive truncation in its own span, got {styled:?}"
        );
        assert!(
            !joined.contains("tokens") && !joined.contains("token"),
            "Subagents list omits the word tokens; truncation must not become 112.6k token...; got {joined:?}"
        );
        assert!(
            label.contains("112.6k") && !label.contains("tokens"),
            "searchable label keeps 112.6k and omits tokens, got {label}"
        );
        assert!(
            joined.contains("1 specialist"),
            "L3 counted separately as specialist count, got {joined:?}"
        );
    }

    /// Operator contract: L2 Subagents list row is present plus past plus
    /// specialists, each unit once. Specialists still show separately.
    #[test]
    fn l2_row_paints_present_plus_past_atomic_total_including_specialists() {
        let mut l2 = make_info();
        l2.child_session_id = Arc::from("l2-residual");
        l2.description = Arc::from("Residual");
        l2.attempt.depth = Some(1);
        l2.attempt.tokens_used = Some(25_000);
        l2.attempt.tokens_past = 65_000;
        let mut l3 = make_info();
        l3.subagent_id = Arc::from("sa-l3");
        l3.child_session_id = Arc::from("l3-specialist");
        l3.attempt.parent_session_id = Some(Arc::from("l2-residual"));
        l3.attempt.depth = Some(2);
        l3.description = Arc::from("read Residual lockstep");
        l3.attempt.tokens_used = Some(50_000);
        let all = [&l2, &l3];
        let entry = TaskEntry::from_subagent_with_l3_count(&l2, 1, &all);
        let (label, styled) = match &entry {
            TaskEntry::Agent { label, styled, .. } => (label, styled),
            _ => panic!("expected Agent variant"),
        };
        let joined: String = styled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            joined.contains("140k"),
            "L2 row must paint present plus past plus specialist 140k, got {joined:?}"
        );
        assert!(
            !joined.contains("tokens") && !joined.contains("token"),
            "Subagents list omits the word tokens; got {joined:?}"
        );
        assert!(
            label.contains("140k") && !label.contains("tokens"),
            "searchable L2 label keeps 140k and omits tokens, got {label}"
        );
        let l3_entry = TaskEntry::from_subagent_with_l3_count(&l3, 0, &all);
        let l3_joined: String = match &l3_entry {
            TaskEntry::Agent { styled, .. } => {
                styled.spans.iter().map(|s| s.content.as_ref()).collect()
            }
            _ => panic!("expected Agent variant"),
        };
        assert!(
            l3_joined.contains("50k"),
            "specialists still show separately, got {l3_joined:?}"
        );
        assert!(
            !l3_joined.contains("140k"),
            "specialist row must not paint the L2 atomic total, got {l3_joined:?}"
        );
        assert!(
            joined.contains("140k+"),
            "a running L2 row paints 140k with a trailing plus, got {joined:?}"
        );
        assert!(
            l3_joined.contains("50k+"),
            "a running specialist row paints 50k with a trailing plus, got {l3_joined:?}"
        );
        assert!(
            !joined.contains("measured"),
            "the running L2 row must not say measured, got {joined:?}"
        );
        assert!(
            !l3_joined.contains("measured"),
            "the running specialist row must not say measured, got {l3_joined:?}"
        );

        l2.finished = true;
        let finished_l2 = {
            let rows = [&l2, &l3];
            styled_agent_line(&TaskEntry::from_subagent_with_l3_count(&l2, 1, &rows))
        };
        assert!(
            finished_l2.contains("140k"),
            "a finished L2 row still paints 140k, got {finished_l2:?}"
        );
        assert!(
            !finished_l2.contains("140k+") && !finished_l2.contains('+'),
            "a finished L2 row has no trailing plus, got {finished_l2:?}"
        );
        l3.finished = true;
        let finished_l3 = {
            let rows = [&l2, &l3];
            styled_agent_line(&TaskEntry::from_subagent_with_l3_count(&l3, 0, &rows))
        };
        assert!(
            finished_l3.contains("50k") && !finished_l3.contains("50k+"),
            "a finished specialist row paints 50k with no trailing plus, got {finished_l3:?}"
        );
    }

    /// Description tail `(106.8k)` and atomic figure `106.8k` paint once.
    /// The standing estimate is not on the line. Unrelated parentheses stay.
    #[test]
    fn l2_row_paints_atomic_figure_once_and_strips_duplicate_token_tail() {
        let mut info = make_info();
        info.description = Arc::from("Wrap the parser (106.8k)");
        info.attempt.tokens_used = Some(106_800);
        let joined = styled_agent_line(&TaskEntry::from_subagent(&info));
        assert_eq!(
            joined.matches("106.8k").count(),
            1,
            "atomic figure paints once, got {joined:?}"
        );
        assert!(
            !joined.contains("167.0k") && !joined.contains("19.4 minutes"),
            "row must not paint the standing estimate, got {joined:?}"
        );

        info.description = Arc::from("Wrap the parser (review notes) (106.8k)");
        let joined = styled_agent_line(&TaskEntry::from_subagent(&info));
        assert!(
            joined.contains("(review notes)"),
            "unrelated parentheses stay, got {joined:?}"
        );
        assert_eq!(
            joined.matches("106.8k").count(),
            1,
            "atomic figure still paints once, got {joined:?}"
        );
        assert!(
            !joined.contains("167.0k") && !joined.contains("19.4 minutes"),
            "row must not paint the standing estimate, got {joined:?}"
        );
    }

    /// L2 Subagents row is that L2's live context plus each L3 it spawned,
    /// once. Paint re-reads the atomic counters. A frozen snapshot must not
    /// stick. The L1 footer stays the L1 figure. No count omits the figure.
    #[test]
    fn l2_row_sums_own_context_plus_each_l3_once_and_repaints_when_either_changes() {
        const L2: &str = "l2-row-sum-repaint-2026-09-24";
        const L3A: &str = "l3a-row-sum-repaint-2026-09-24";
        const L3B: &str = "l3b-row-sum-repaint-2026-09-24";
        const L3_OTHER: &str = "l3-other-parent-row-sum-repaint-2026-09-24";
        const QUIET: &str = "l2-row-sum-repaint-empty-2026-09-24";

        xai_grok_shell::token_economy::reset_token_economy_live_to_defaults();
        struct ClearLiveTokenEconomy;
        impl Drop for ClearLiveTokenEconomy {
            fn drop(&mut self) {
                xai_grok_shell::token_economy::clear_token_economy_live();
            }
        }
        let _clear_live_token_economy = ClearLiveTokenEconomy;

        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L2, "Wrap the parser");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3A, "read one file");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3B, "read another file");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3_OTHER, "someone else");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 100_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 20_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3B, 30_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3_OTHER, 500_000);

        let mut l2 = make_info();
        l2.subagent_id = Arc::from("sa-l2-sum");
        l2.child_session_id = Arc::from(L2);
        l2.description = Arc::from("Wrap the parser");
        l2.attempt.depth = Some(1);
        l2.attempt.parent_session_id = Some(Arc::from("sess-l1"));
        l2.attempt.tokens_used = Some(1_000);
        l2.attempt.tokens_past = 0;
        let mut l3a = make_info();
        l3a.subagent_id = Arc::from("sa-l3a-sum");
        l3a.child_session_id = Arc::from(L3A);
        l3a.attempt.parent_session_id = Some(Arc::from(L2));
        l3a.attempt.depth = Some(2);
        l3a.description = Arc::from("read one file");
        l3a.attempt.tokens_used = Some(2_000);
        let mut l3b = make_info();
        l3b.subagent_id = Arc::from("sa-l3b-sum");
        l3b.child_session_id = Arc::from(L3B);
        l3b.attempt.parent_session_id = Some(Arc::from(L2));
        l3b.attempt.depth = Some(2);
        l3b.description = Arc::from("read another file");
        l3b.attempt.tokens_used = Some(3_000);
        let mut other = make_info();
        other.subagent_id = Arc::from("sa-l3-other-sum");
        other.child_session_id = Arc::from(L3_OTHER);
        other.attempt.parent_session_id = Some(Arc::from("some-other-l2"));
        other.attempt.depth = Some(2);
        other.description = Arc::from("someone else");
        other.attempt.tokens_used = Some(9_000);
        let all = [&l2, &l3a, &l3b, &other];

        let paint = |rows: &[&SubagentInfo]| -> String {
            let entry = TaskEntry::from_subagent_with_l3_count(&l2, 2, rows);
            styled_agent_line(&entry)
        };
        let assert_no_placeholder = |row: &str| {
            let lower = row.to_ascii_lowercase();
            assert!(
                !lower.contains("not_fetched")
                    && !lower.contains("not fetched")
                    && !lower.contains("not read"),
                "Subagents row must not say not_fetched, not fetched, or not read: {row:?}"
            );
        };

        let first = paint(&all);
        assert_no_placeholder(&first);
        assert!(
            first.contains("150k"),
            "L2 100k plus each L3 once (20k and 30k) is 150k, not a frozen 6k snapshot and not 650k with the other L3, got {first:?}"
        );
        assert_eq!(
            first.matches("150k").count(),
            1,
            "the sum paints once, got {first:?}"
        );
        assert!(
            !first.contains("(6k)")
                && !first.contains("(20k)")
                && !first.contains("(30k)")
                && !first.contains("(100k)")
                && !first.contains("500k")
                && !first.contains("650k")
                && !first.contains("200k"),
            "do not paint the frozen snapshot, each L3 again, or an L3 from outside this L2, got {first:?}"
        );

        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 110_000);
        let after_l2 = paint(&all);
        assert_no_placeholder(&after_l2);
        assert!(
            after_l2.contains("160k") && !after_l2.contains("150k"),
            "a new paint after the L2 atomic changes must show 160k, not the previous 150k, got {after_l2:?}"
        );

        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 25_000);
        let after_l3 = paint(&all);
        assert_no_placeholder(&after_l3);
        assert!(
            after_l3.contains("165k") && !after_l3.contains("160k") && !after_l3.contains("150k"),
            "a new paint after one L3 atomic changes must show 165k, not the previous figure, got {after_l3:?}"
        );
        assert!(
            !after_l3.contains("(25k)")
                && !after_l3.contains("(30k)")
                && !after_l3.contains("500k"),
            "that L3 stays inside the L2 sum and is not added again on the row, got {after_l3:?}"
        );

        let mut goal = crate::app::agent::GoalDisplayState::test_stub();
        goal.status = crate::app::agent::GoalDisplayStatus::Active;
        goal.tokens_used = 1_000;
        goal.token_baseline = 0;
        goal.finished_subagent_tokens = 50_000;
        let context = Some(270_000_u64);
        let nested_sum = 165_000_u64;
        let l3s_again = nested_sum.saturating_add(25_000).saturating_add(30_000);
        let l1 = goal.live_tokens_used(context, l3s_again);
        let l1_plain = goal.live_tokens_used(context, 0);
        assert_eq!(
            l1, l1_plain,
            "the L1 footer path must not add the L2 row sum or those L3s again"
        );
        assert_eq!(l1, 270_000);
        let footer = crate::views::context_bar::footer_l1_down_arrow_compact(l1);
        assert_eq!(footer, "↓270k");
        assert!(
            !footer.contains("165") && !footer.contains("150") && !footer.contains("220"),
            "footer_l1_down_arrow_compact stays the L1 figure only, got {footer:?}"
        );

        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(QUIET, "Quiet row");
        let mut quiet = make_info();
        quiet.subagent_id = Arc::from("sa-quiet-sum");
        quiet.child_session_id = Arc::from(QUIET);
        quiet.description = Arc::from("Quiet row");
        quiet.attempt.depth = Some(1);
        quiet.attempt.parent_session_id = Some(Arc::from("sess-l1"));
        quiet.attempt.tokens_used = None;
        quiet.attempt.tokens_past = 0;
        let quiet_row = styled_agent_line(&TaskEntry::from_subagent_with_l3_count(
            &quiet,
            0,
            std::slice::from_ref(&&quiet),
        ));
        assert_no_placeholder(&quiet_row);
        assert!(
            !quiet_row.contains('(')
                && !quiet_row.contains("167")
                && !quiet_row.contains('k')
                && !quiet_row.contains('M'),
            "when the host has no count, the row omits the token figure and does not invent digits, got {quiet_row:?}"
        );
    }

    /// L2 row shows that L2's own context plus each L3 it spawned, once.
    /// A later count changes the figure. The L1 footer stays the L1 figure.
    /// No count omits the figure. The text `not_fetched` is not a count.
    #[test]
    fn l2_row_shows_own_context_plus_each_l3_once_and_omits_when_missing() {
        const L2: &str = "l2-own-plus-each-l3-omit-2026-09-24";
        const L3A: &str = "l3a-own-plus-each-l3-omit-2026-09-24";
        const L3B: &str = "l3b-own-plus-each-l3-omit-2026-09-24";
        const L3_OTHER: &str = "l3-outside-own-plus-each-l3-omit-2026-09-24";
        const QUIET: &str = "l2-quiet-own-plus-each-l3-omit-2026-09-24";

        xai_grok_shell::token_economy::reset_token_economy_live_to_defaults();
        struct ClearLiveTokenEconomy;
        impl Drop for ClearLiveTokenEconomy {
            fn drop(&mut self) {
                xai_grok_shell::token_economy::clear_token_economy_live();
            }
        }
        let _clear_live_token_economy = ClearLiveTokenEconomy;

        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L2, "Wrap the parser");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3A, "read one file");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3B, "read another file");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3_OTHER, "someone else");
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 40_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 10_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3B, 7_000);
        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3_OTHER, 900_000);

        let mut l2 = make_info();
        l2.subagent_id = Arc::from("sa-l2-own-plus-l3");
        l2.child_session_id = Arc::from(L2);
        l2.description = Arc::from("Wrap the parser");
        l2.attempt.depth = Some(1);
        l2.attempt.parent_session_id = Some(Arc::from("sess-l1"));
        // Stale snapshot. The row must read the live counts above, not these.
        l2.attempt.tokens_used = Some(1_000);
        l2.attempt.tokens_past = 0;
        let mut l3a = make_info();
        l3a.subagent_id = Arc::from("sa-l3a-own-plus-l3");
        l3a.child_session_id = Arc::from(L3A);
        l3a.attempt.parent_session_id = Some(Arc::from(L2));
        l3a.attempt.depth = Some(2);
        l3a.description = Arc::from("read one file");
        l3a.attempt.tokens_used = Some(2_000);
        let mut l3b = make_info();
        l3b.subagent_id = Arc::from("sa-l3b-own-plus-l3");
        l3b.child_session_id = Arc::from(L3B);
        l3b.attempt.parent_session_id = Some(Arc::from(L2));
        l3b.attempt.depth = Some(2);
        l3b.description = Arc::from("read another file");
        l3b.attempt.tokens_used = Some(3_000);
        let mut other = make_info();
        other.subagent_id = Arc::from("sa-l3-outside-own-plus-l3");
        other.child_session_id = Arc::from(L3_OTHER);
        other.attempt.parent_session_id = Some(Arc::from("some-other-l2"));
        other.attempt.depth = Some(2);
        other.description = Arc::from("someone else");
        other.attempt.tokens_used = Some(9_000);
        let all = [&l2, &l3a, &l3b, &other];

        let paint = |rows: &[&SubagentInfo]| -> String {
            let entry = TaskEntry::from_subagent_with_l3_count(&l2, 2, rows);
            styled_agent_line(&entry)
        };
        let assert_no_placeholder = |row: &str| {
            let lower = row.to_ascii_lowercase();
            assert!(
                !lower.contains("not_fetched")
                    && !lower.contains("not fetched")
                    && !lower.contains("not read"),
                "the L2 row must not say not_fetched when a count exists or when it does not: {row:?}"
            );
        };

        let first = paint(&all);
        assert_no_placeholder(&first);
        assert!(
            first.contains("57k"),
            "L2 context 40k plus each L3 once (10k and 7k) is 57k, not the stale 6k snapshot and not 957k with the outside L3, got {first:?}"
        );
        assert_eq!(
            first.matches("57k").count(),
            1,
            "the sum paints once, got {first:?}"
        );
        assert!(
            !first.contains("(6k)")
                && !first.contains("(1k)")
                && !first.contains("(2k)")
                && !first.contains("(3k)")
                && !first.contains("(10k)")
                && !first.contains("(7k)")
                && !first.contains("(40k)")
                && !first.contains("900k")
                && !first.contains("957k"),
            "do not paint the stale snapshot, each L3 again, or an L3 from outside this L2, got {first:?}"
        );

        crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 50_000);
        let after = paint(&all);
        assert_no_placeholder(&after);
        assert!(
            after.contains("67k") && !after.contains("57k"),
            "when the L2 count changes, the same row paints 67k, not the previous 57k, got {after:?}"
        );

        let mut goal = crate::app::agent::GoalDisplayState::test_stub();
        goal.status = crate::app::agent::GoalDisplayStatus::Active;
        goal.tokens_used = 1_000;
        goal.token_baseline = 0;
        goal.finished_subagent_tokens = 50_000;
        let nested_sum = 67_000_u64;
        let l3s_again = nested_sum.saturating_add(10_000).saturating_add(7_000);
        let l1 = goal.live_tokens_used(Some(270_000), l3s_again);
        let l1_plain = goal.live_tokens_used(Some(270_000), 0);
        assert_eq!(
            l1, l1_plain,
            "the L2 sum is not added onto the L1 footer figure"
        );
        assert_eq!(l1, 270_000);
        let footer = crate::views::context_bar::footer_l1_down_arrow_compact(l1);
        assert_eq!(footer, "↓270k");
        assert!(
            !footer.contains("67") && !footer.contains("57") && !footer.contains("84"),
            "the footer down-arrow compact figure stays the L1 figure only, got {footer:?}"
        );

        crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(QUIET, "Quiet row");
        let mut quiet = make_info();
        quiet.subagent_id = Arc::from("sa-quiet-own-plus-l3");
        quiet.child_session_id = Arc::from(QUIET);
        quiet.description = Arc::from("Quiet row");
        quiet.attempt.depth = Some(1);
        quiet.attempt.parent_session_id = Some(Arc::from("sess-l1"));
        quiet.attempt.tokens_used = None;
        quiet.attempt.tokens_past = 0;
        let quiet_row = styled_agent_line(&TaskEntry::from_subagent_with_l3_count(
            &quiet,
            0,
            std::slice::from_ref(&&quiet),
        ));
        assert_no_placeholder(&quiet_row);
        assert!(
            !quiet_row.contains('(')
                && !quiet_row.contains("167")
                && !quiet_row.contains('k')
                && !quiet_row.contains('M')
                && !quiet_row.contains("not_fetched"),
            "when the host has no count, the row omits the figure and does not invent one, got {quiet_row:?}"
        );
    }

    fn styled_agent_line(entry: &TaskEntry) -> String {
        match entry {
            TaskEntry::Agent { styled, .. } => {
                styled.spans.iter().map(|s| s.content.as_ref()).collect()
            }
            _ => panic!("expected Agent variant"),
        }
    }

    #[cfg(any())]
    mod _duplicate_l2_row_tests {
        #[test]
        fn subagent_activity_suffix_renders_while_running_only_PLACEHOLDER() {
            let mut info = make_info();
            info.description = Arc::from("Wrap the parser (106.8k)");
            info.attempt.tokens_used = Some(106_800);
            let joined = styled_agent_line(&TaskEntry::from_subagent(&info));
            assert_eq!(
                joined.matches("106.8k").count(),
                1,
                "atomic figure paints once, got {joined:?}"
            );
            assert!(
                !joined.contains("167.0k") && !joined.contains("19.4 minutes"),
                "row must not paint the standing estimate, got {joined:?}"
            );

            info.description = Arc::from("Wrap the parser (review notes) (106.8k)");
            let joined = styled_agent_line(&TaskEntry::from_subagent(&info));
            assert!(
                joined.contains("(review notes)"),
                "unrelated parentheses stay, got {joined:?}"
            );
            assert_eq!(
                joined.matches("106.8k").count(),
                1,
                "atomic figure still paints once, got {joined:?}"
            );
            assert!(
                !joined.contains("167.0k") && !joined.contains("19.4 minutes"),
                "row must not paint the standing estimate, got {joined:?}"
            );
        }

        /// L2 Subagents row is that L2's live context plus each L3 it spawned,
        /// once. Paint re-reads the atomic counters. A frozen snapshot must not
        /// stick. The L1 footer stays the L1 figure. No count omits the figure.
        #[test]
        fn l2_row_sums_own_context_plus_each_l3_once_and_repaints_when_either_changes() {
            const L2: &str = "l2-row-sum-repaint-2026-09-24";
            const L3A: &str = "l3a-row-sum-repaint-2026-09-24";
            const L3B: &str = "l3b-row-sum-repaint-2026-09-24";
            const L3_OTHER: &str = "l3-other-parent-row-sum-repaint-2026-09-24";
            const QUIET: &str = "l2-row-sum-repaint-empty-2026-09-24";

            xai_grok_shell::token_economy::reset_token_economy_live_to_defaults();
            struct ClearLiveTokenEconomy;
            impl Drop for ClearLiveTokenEconomy {
                fn drop(&mut self) {
                    xai_grok_shell::token_economy::clear_token_economy_live();
                }
            }
            let _clear_live_token_economy = ClearLiveTokenEconomy;

            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L2, "Wrap the parser");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3A, "read one file");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3B, "read another file");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3_OTHER, "someone else");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 100_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 20_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3B, 30_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3_OTHER, 500_000);

            let mut l2 = make_info();
            l2.subagent_id = Arc::from("sa-l2-sum");
            l2.child_session_id = Arc::from(L2);
            l2.description = Arc::from("Wrap the parser");
            l2.attempt.depth = Some(1);
            l2.attempt.parent_session_id = Some(Arc::from("sess-l1"));
            l2.attempt.tokens_used = Some(1_000);
            l2.attempt.tokens_past = 0;
            let mut l3a = make_info();
            l3a.subagent_id = Arc::from("sa-l3a-sum");
            l3a.child_session_id = Arc::from(L3A);
            l3a.attempt.parent_session_id = Some(Arc::from(L2));
            l3a.attempt.depth = Some(2);
            l3a.description = Arc::from("read one file");
            l3a.attempt.tokens_used = Some(2_000);
            let mut l3b = make_info();
            l3b.subagent_id = Arc::from("sa-l3b-sum");
            l3b.child_session_id = Arc::from(L3B);
            l3b.attempt.parent_session_id = Some(Arc::from(L2));
            l3b.attempt.depth = Some(2);
            l3b.description = Arc::from("read another file");
            l3b.attempt.tokens_used = Some(3_000);
            let mut other = make_info();
            other.subagent_id = Arc::from("sa-l3-other-sum");
            other.child_session_id = Arc::from(L3_OTHER);
            other.attempt.parent_session_id = Some(Arc::from("some-other-l2"));
            other.attempt.depth = Some(2);
            other.description = Arc::from("someone else");
            other.attempt.tokens_used = Some(9_000);
            let all = [&l2, &l3a, &l3b, &other];

            let paint = |rows: &[&SubagentInfo]| -> String {
                let entry = TaskEntry::from_subagent_with_l3_count(&l2, 2, rows);
                styled_agent_line(&entry)
            };
            let assert_no_placeholder = |row: &str| {
                let lower = row.to_ascii_lowercase();
                assert!(
                    !lower.contains("not_fetched")
                        && !lower.contains("not fetched")
                        && !lower.contains("not read"),
                    "Subagents row must not say not_fetched, not fetched, or not read: {row:?}"
                );
            };

            let first = paint(&all);
            assert_no_placeholder(&first);
            assert!(
                first.contains("150k"),
                "L2 100k plus each L3 once (20k and 30k) is 150k, not a frozen 6k snapshot and not 650k with the other L3, got {first:?}"
            );
            assert_eq!(
                first.matches("150k").count(),
                1,
                "the sum paints once, got {first:?}"
            );
            assert!(
                !first.contains("(6k)")
                    && !first.contains("(20k)")
                    && !first.contains("(30k)")
                    && !first.contains("(100k)")
                    && !first.contains("500k")
                    && !first.contains("650k")
                    && !first.contains("200k"),
                "do not paint the frozen snapshot, each L3 again, or an L3 from outside this L2, got {first:?}"
            );

            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 110_000);
            let after_l2 = paint(&all);
            assert_no_placeholder(&after_l2);
            assert!(
                after_l2.contains("160k") && !after_l2.contains("150k"),
                "a new paint after the L2 atomic changes must show 160k, not the previous 150k, got {after_l2:?}"
            );

            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 25_000);
            let after_l3 = paint(&all);
            assert_no_placeholder(&after_l3);
            assert!(
                after_l3.contains("165k")
                    && !after_l3.contains("160k")
                    && !after_l3.contains("150k"),
                "a new paint after one L3 atomic changes must show 165k, not the previous figure, got {after_l3:?}"
            );
            assert!(
                !after_l3.contains("(25k)")
                    && !after_l3.contains("(30k)")
                    && !after_l3.contains("500k"),
                "that L3 stays inside the L2 sum and is not added again on the row, got {after_l3:?}"
            );

            let mut goal = crate::app::agent::GoalDisplayState::test_stub();
            goal.status = crate::app::agent::GoalDisplayStatus::Active;
            goal.tokens_used = 1_000;
            goal.token_baseline = 0;
            goal.finished_subagent_tokens = 50_000;
            let context = Some(270_000_u64);
            let nested_sum = 165_000_u64;
            let l3s_again = nested_sum.saturating_add(25_000).saturating_add(30_000);
            let l1 = goal.live_tokens_used(context, l3s_again);
            let l1_plain = goal.live_tokens_used(context, 0);
            assert_eq!(
                l1, l1_plain,
                "the L1 footer path must not add the L2 row sum or those L3s again"
            );
            assert_eq!(l1, 270_000);
            let footer = crate::views::context_bar::footer_l1_down_arrow_compact(l1);
            assert_eq!(footer, "↓270k");
            assert!(
                !footer.contains("165") && !footer.contains("150") && !footer.contains("220"),
                "footer_l1_down_arrow_compact stays the L1 figure only, got {footer:?}"
            );

            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(QUIET, "Quiet row");
            let mut quiet = make_info();
            quiet.subagent_id = Arc::from("sa-quiet-sum");
            quiet.child_session_id = Arc::from(QUIET);
            quiet.description = Arc::from("Quiet row");
            quiet.attempt.depth = Some(1);
            quiet.attempt.parent_session_id = Some(Arc::from("sess-l1"));
            quiet.attempt.tokens_used = None;
            quiet.attempt.tokens_past = 0;
            let quiet_row = styled_agent_line(&TaskEntry::from_subagent_with_l3_count(
                &quiet,
                0,
                std::slice::from_ref(&&quiet),
            ));
            assert_no_placeholder(&quiet_row);
            assert!(
                !quiet_row.contains('(')
                    && !quiet_row.contains("167")
                    && !quiet_row.contains('k')
                    && !quiet_row.contains('M'),
                "when the host has no count, the row omits the token figure and does not invent digits, got {quiet_row:?}"
            );
        }

        /// L2 row shows that L2's own context plus each L3 it spawned, once.
        /// A later count changes the figure. The L1 footer stays the L1 figure.
        /// No count omits the figure. The text `not_fetched` is not a count.
        #[test]
        fn l2_row_shows_own_context_plus_each_l3_once_and_omits_when_missing() {
            const L2: &str = "l2-own-plus-each-l3-omit-2026-09-24";
            const L3A: &str = "l3a-own-plus-each-l3-omit-2026-09-24";
            const L3B: &str = "l3b-own-plus-each-l3-omit-2026-09-24";
            const L3_OTHER: &str = "l3-outside-own-plus-each-l3-omit-2026-09-24";
            const QUIET: &str = "l2-quiet-own-plus-each-l3-omit-2026-09-24";

            xai_grok_shell::token_economy::reset_token_economy_live_to_defaults();
            struct ClearLiveTokenEconomy;
            impl Drop for ClearLiveTokenEconomy {
                fn drop(&mut self) {
                    xai_grok_shell::token_economy::clear_token_economy_live();
                }
            }
            let _clear_live_token_economy = ClearLiveTokenEconomy;

            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L2, "Wrap the parser");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3A, "read one file");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3B, "read another file");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(L3_OTHER, "someone else");
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 40_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3A, 10_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3B, 7_000);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L3_OTHER, 900_000);

            let mut l2 = make_info();
            l2.subagent_id = Arc::from("sa-l2-own-plus-l3");
            l2.child_session_id = Arc::from(L2);
            l2.description = Arc::from("Wrap the parser");
            l2.attempt.depth = Some(1);
            l2.attempt.parent_session_id = Some(Arc::from("sess-l1"));
            // Stale snapshot. The row must read the live counts above, not these.
            l2.attempt.tokens_used = Some(1_000);
            l2.attempt.tokens_past = 0;
            let mut l3a = make_info();
            l3a.subagent_id = Arc::from("sa-l3a-own-plus-l3");
            l3a.child_session_id = Arc::from(L3A);
            l3a.attempt.parent_session_id = Some(Arc::from(L2));
            l3a.attempt.depth = Some(2);
            l3a.description = Arc::from("read one file");
            l3a.attempt.tokens_used = Some(2_000);
            let mut l3b = make_info();
            l3b.subagent_id = Arc::from("sa-l3b-own-plus-l3");
            l3b.child_session_id = Arc::from(L3B);
            l3b.attempt.parent_session_id = Some(Arc::from(L2));
            l3b.attempt.depth = Some(2);
            l3b.description = Arc::from("read another file");
            l3b.attempt.tokens_used = Some(3_000);
            let mut other = make_info();
            other.subagent_id = Arc::from("sa-l3-outside-own-plus-l3");
            other.child_session_id = Arc::from(L3_OTHER);
            other.attempt.parent_session_id = Some(Arc::from("some-other-l2"));
            other.attempt.depth = Some(2);
            other.description = Arc::from("someone else");
            other.attempt.tokens_used = Some(9_000);
            let all = [&l2, &l3a, &l3b, &other];

            let paint = |rows: &[&SubagentInfo]| -> String {
                let entry = TaskEntry::from_subagent_with_l3_count(&l2, 2, rows);
                styled_agent_line(&entry)
            };
            let assert_no_placeholder = |row: &str| {
                let lower = row.to_ascii_lowercase();
                assert!(
                    !lower.contains("not_fetched")
                        && !lower.contains("not fetched")
                        && !lower.contains("not read"),
                    "the L2 row must not say not_fetched when a count exists or when it does not: {row:?}"
                );
            };

            let first = paint(&all);
            assert_no_placeholder(&first);
            assert!(
                first.contains("57k"),
                "L2 context 40k plus each L3 once (10k and 7k) is 57k, not the stale 6k snapshot and not 957k with the outside L3, got {first:?}"
            );
            assert_eq!(
                first.matches("57k").count(),
                1,
                "the sum paints once, got {first:?}"
            );
            assert!(
                !first.contains("(6k)")
                    && !first.contains("(1k)")
                    && !first.contains("(2k)")
                    && !first.contains("(3k)")
                    && !first.contains("(10k)")
                    && !first.contains("(7k)")
                    && !first.contains("(40k)")
                    && !first.contains("900k")
                    && !first.contains("957k"),
                "do not paint the stale snapshot, each L3 again, or an L3 from outside this L2, got {first:?}"
            );

            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(L2, 50_000);
            let after = paint(&all);
            assert_no_placeholder(&after);
            assert!(
                after.contains("67k") && !after.contains("57k"),
                "when the L2 count changes, the same row paints 67k, not the previous 57k, got {after:?}"
            );

            let mut goal = crate::app::agent::GoalDisplayState::test_stub();
            goal.status = crate::app::agent::GoalDisplayStatus::Active;
            goal.tokens_used = 1_000;
            goal.token_baseline = 0;
            goal.finished_subagent_tokens = 50_000;
            let nested_sum = 67_000_u64;
            let l3s_again = nested_sum.saturating_add(10_000).saturating_add(7_000);
            let l1 = goal.live_tokens_used(Some(270_000), l3s_again);
            let l1_plain = goal.live_tokens_used(Some(270_000), 0);
            assert_eq!(
                l1, l1_plain,
                "the L2 sum is not added onto the L1 footer figure"
            );
            assert_eq!(l1, 270_000);
            let footer = crate::views::context_bar::footer_l1_down_arrow_compact(l1);
            assert_eq!(footer, "↓270k");
            assert!(
                !footer.contains("67") && !footer.contains("57") && !footer.contains("84"),
                "the footer down-arrow compact figure stays the L1 figure only, got {footer:?}"
            );

            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(QUIET, "Quiet row");
            let mut quiet = make_info();
            quiet.subagent_id = Arc::from("sa-quiet-own-plus-l3");
            quiet.child_session_id = Arc::from(QUIET);
            quiet.description = Arc::from("Quiet row");
            quiet.attempt.depth = Some(1);
            quiet.attempt.parent_session_id = Some(Arc::from("sess-l1"));
            quiet.attempt.tokens_used = None;
            quiet.attempt.tokens_past = 0;
            let quiet_row = styled_agent_line(&TaskEntry::from_subagent_with_l3_count(
                &quiet,
                0,
                std::slice::from_ref(&&quiet),
            ));
            assert_no_placeholder(&quiet_row);
            assert!(
                !quiet_row.contains('(')
                    && !quiet_row.contains("167")
                    && !quiet_row.contains('k')
                    && !quiet_row.contains('M')
                    && !quiet_row.contains("not_fetched"),
                "when the host has no count, the row omits the figure and does not invent one, got {quiet_row:?}"
            );
        }

        fn styled_agent_line(entry: &TaskEntry) -> String {
            match entry {
                TaskEntry::Agent { styled, .. } => {
                    styled.spans.iter().map(|s| s.content.as_ref()).collect()
                }
                _ => panic!("expected Agent variant"),
            }
        }
    }

    #[test]
    fn subagent_activity_suffix_renders_while_running_only() {
        let mut info = make_info();
        info.attempt.activity_label = Some("Running: cargo build".into());
        let entry = TaskEntry::from_subagent(&info);
        let (label, styled) = match &entry {
            TaskEntry::Agent { label, styled, .. } => (label, styled),
            _ => panic!("expected Agent variant"),
        };
        let suffix = styled.spans.last().unwrap();
        assert_eq!(suffix.content.as_ref(), " \u{00b7} Running: cargo build");
        assert_eq!(suffix.style.fg, Some(Theme::current().gray));
        assert!(
            !label.contains("cargo build"),
            "activity must stay out of the searchable label: {label}"
        );
        info.set_finished_for_test(true);
        let entry = TaskEntry::from_subagent(&info);
        let styled = match &entry {
            TaskEntry::Agent { styled, .. } => styled,
            _ => panic!("expected Agent variant"),
        };
        assert!(
            styled
                .spans
                .iter()
                .all(|s| !s.content.contains("cargo build")),
            "no activity suffix on finished rows: {styled:?}"
        );
    }
    #[test]
    fn subagent_activity_suffix_skips_stale_preparing_and_uses_last_tool() {
        let mut info = make_info();
        info.attempt.activity_label = Some("Preparing search_replace…".into());
        info.attempt.tools_used = vec![Arc::from("read_file")];
        let entry = TaskEntry::from_subagent(&info);
        let styled = match &entry {
            TaskEntry::Agent { styled, .. } => styled,
            _ => panic!("expected Agent variant"),
        };
        let joined: String = styled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            joined.contains("read_file"),
            "list row must show the last live tool, got {joined:?}"
        );
        assert!(
            !joined.to_ascii_lowercase().contains("preparing"),
            "stale Preparing search_replace must not suffix the list row, got {joined:?}"
        );
    }

    #[test]
    fn subagent_activity_suffix_caps_description() {
        let long_desc = "d".repeat(60);
        let mut info = make_info();
        info.description = Arc::from(long_desc.as_str());
        info.attempt.activity_label = Some("Thinking".into());
        let entry = TaskEntry::from_subagent(&info);
        let (label, styled) = match &entry {
            TaskEntry::Agent { label, styled, .. } => (label, styled),
            _ => panic!("expected Agent variant"),
        };
        let Some(desc) = styled.spans.get(1).map(|s| s.content.as_ref()) else {
            panic!("expected description span: {:?}", styled.spans);
        };
        assert!(
            desc.ends_with('\u{2026}') && desc.chars().count() <= 40,
            "description must be capped when an activity suffix renders: {desc}"
        );
        assert!(
            label.contains(&long_desc),
            "the searchable label keeps the full description: {label}"
        );
        info.attempt.activity_label = None;
        let entry = TaskEntry::from_subagent(&info);
        let styled = match &entry {
            TaskEntry::Agent { styled, .. } => styled,
            _ => panic!("expected Agent variant"),
        };
        assert_eq!(
            styled.spans.get(1).map(|s| s.content.as_ref()),
            Some(long_desc.as_str())
        );
    }
    fn make_scheduled_info(
        id: &str,
        schedule: &str,
        prompt: &str,
        next: Option<&str>,
    ) -> ScheduledTaskInfo {
        ScheduledTaskInfo {
            task_id: id.to_string(),
            prompt: prompt.to_string(),
            human_schedule: schedule.to_string(),
            created_at: std::time::Instant::now(),
            next_fire_at: next.map(|s| s.to_string()),
            tag: "loop".into(),
            last_subagent_id: None,
        }
    }
    #[test]
    fn scheduled_label_shows_next_in_countdown() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        let next = (jiff::Timestamp::now() + jiff::SignedDuration::from_secs(125)).to_string();
        scheduled.insert(
            "t1".into(),
            make_scheduled_info("t1", "every 1m", "do x", Some(&next)),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let label = match pane_item(&pane, 0) {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(
            label.contains("next in 2m"),
            "expected countdown in label: {label}"
        );
    }
    /// A fire runs in a detached subagent, so the row reads (running) while that
    /// subagent is alive — there is no in-session cron turn to match against.
    #[test]
    fn scheduled_label_shows_running_while_its_subagent_runs() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        let mut info = make_scheduled_info("cron1", "every 5m", "loop", None);
        info.last_subagent_id = Some("sa-1".to_string());
        scheduled.insert("cron1".into(), info);
        let mut subagents = HashMap::new();
        subagents.insert("sa-1".to_string(), make_info());
        pane.sync(
            &std::collections::BTreeMap::new(),
            &subagents,
            &scheduled,
            &[],
        );
        let label = pane
            .items
            .iter()
            .find_map(|item| match item {
                TaskEntry::Scheduled { label, .. } => Some(label),
                _ => None,
            })
            .expect("scheduled row");
        assert!(
            label.contains("(running)"),
            "expected (running) while the fire's subagent runs: {label}"
        );
    }
    #[test]
    fn scheduled_provisional_shows_starting() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        scheduled.insert(
            "provisional-abc".into(),
            make_scheduled_info("provisional-abc", "every 10s", "soon", None),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let label = match pane_item(&pane, 0) {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(
            label.contains("(starting)"),
            "expected (starting) for provisional: {label}"
        );
    }
    #[test]
    fn scheduled_past_shows_due_now() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        let past = (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(10)).to_string();
        scheduled.insert(
            "due".into(),
            make_scheduled_info("due", "every 1h", "past", Some(&past)),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let label = match pane_item(&pane, 0) {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(
            label.contains("due now"),
            "expected due now for past: {label}"
        );
    }
    #[test]
    fn scheduled_unicode_prompt_safe_no_panic() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        let unicode_prompt = "测试emoji🚀".repeat(20);
        scheduled.insert(
            "uni".into(),
            make_scheduled_info("uni", "every 1s", &unicode_prompt, None),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let entry = pane_item(&pane, 0);
        let label = match entry {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(label.contains("Loop"), "tag rendered in label");
        assert!(
            label.contains("...") || label.len() > 10,
            "preview truncated or full"
        );
    }
    #[test]
    fn scheduled_bad_next_fire_at_falls_back_to_approx() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        scheduled.insert(
            "bad".into(),
            make_scheduled_info("bad", "every 30s", "fallback", Some("not-a-date")),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let label = match pane_item(&pane, 0) {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(
            label.contains("next in") || label.contains("due now"),
            "bad rfc should fallback to approx countdown: {label}"
        );
        assert!(
            !label.contains("~soon"),
            "should not ~soon on rfc parse fail fallback: {label}"
        );
    }
    #[test]
    fn scheduled_unknown_schedule_no_suffix() {
        let mut pane = TasksPane::new();
        let mut scheduled = HashMap::new();
        scheduled.insert(
            "unk".into(),
            make_scheduled_info("unk", "unknown schedule", "x", None),
        );
        pane.sync(&BTreeMap::new(), &HashMap::new(), &scheduled, &[]);
        let label = match pane_item(&pane, 0) {
            TaskEntry::Scheduled { label, .. } => label,
            _ => panic!("expected Scheduled"),
        };
        assert!(
            !label.contains("(next") && !label.contains("(running") && !label.contains("(queued"),
            "unknown schedule should have no status suffix: {label}"
        );
    }
    fn make_workflow_run(name: &str, status: &str) -> crate::views::workflows::WorkflowRunSnapshot {
        crate::views::workflows::WorkflowRunSnapshot {
            run_id: format!("wf_{name}"),
            name: name.to_string(),
            objective: "obj".to_string(),
            status: status.to_string(),
            management_available: true,
            builtin: false,
            phases: Vec::new(),
            current_phase: Some("Scan".to_string()),
            agents: Vec::new(),
            agent_budget: None,
            agents_used: 0,
            agents_reserved: 0,
            agents_remaining: None,
            agent_usage_incomplete: false,
            active_agents: 0,
            elapsed_ms: 5_000,
            received_at: Instant::now(),
            pause_message: None,
            result_summary: None,
        }
    }
    #[test]
    fn workflows_section_lists_runs() {
        let mut pane = TasksPane::new();
        let runs = vec![
            make_workflow_run("pii-purge", "active"),
            make_workflow_run("old-scan", "complete"),
        ];
        pane.sync(&BTreeMap::new(), &HashMap::new(), &HashMap::new(), &runs);
        let labels: Vec<&str> = pane.entries.iter().map(|e| e.search_text()).collect();
        assert!(
            labels.contains(&"Workflows"),
            "missing Workflows header: {labels:?}"
        );
        assert!(labels.iter().any(|l| l.contains("pii-purge")), "{labels:?}");
        assert!(
            !labels.iter().any(|l| l.contains("old-scan")),
            "settled run hidden while show_done is off: {labels:?}"
        );
        let row = labels
            .iter()
            .find(|l| l.contains("pii-purge"))
            .unwrap()
            .to_string();
        assert!(row.starts_with("Workflow "), "{row}");
        assert!(row.contains("Scan"), "live phase suffix missing: {row}");
    }
    #[test]
    fn workflow_children_are_excluded_and_run_counts_once() {
        let mut pane = TasksPane::new();
        let mut child = make_info();
        child.attempt.workflow_run_id = Some(Arc::from("wf_deep-research"));
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".to_string(), child);
        let runs = vec![make_workflow_run("deep-research", "active")];
        pane.sync(&BTreeMap::new(), &subagents, &HashMap::new(), &runs);
        assert!(
            pane.items
                .iter()
                .all(|e| !matches!(e, TaskEntry::Agent { .. }))
        );
        assert_eq!(
            pane.status_counts(&BTreeMap::new(), &subagents, &HashMap::new(), &runs),
            TaskStatusCounts {
                running: 1,
                paused_workflows: 0,
            }
        );
    }
    #[test]
    fn workflow_suffix_counts_only_running_roster_rows() {
        let mut run = make_workflow_run("deep-research", "active");
        run.agents = vec![
            crate::views::workflows::WorkflowAgentRowView {
                agent_id: "a1".into(),
                label: "one".into(),
                phase: None,
                model: None,
                state: "running".into(),
                tokens_used: 0,
                duration_ms: 0,
            },
            crate::views::workflows::WorkflowAgentRowView {
                agent_id: "a2".into(),
                label: "two".into(),
                phase: None,
                model: None,
                state: "done".into(),
                tokens_used: 0,
                duration_ms: 0,
            },
        ];
        let entry = TaskEntry::from_workflow_run(&run);
        assert!(entry.search_text().contains("1 agent"));
        assert!(!entry.search_text().contains("2 agents"));
    }
    #[test]
    fn workflow_row_stoppable_tracks_can_stop_not_is_active() {
        fn stoppable_of(run: &crate::views::workflows::WorkflowRunSnapshot) -> bool {
            match TaskEntry::from_workflow_run(run) {
                TaskEntry::Workflow { stoppable, .. } => stoppable,
                _ => panic!("expected a workflow entry"),
            }
        }
        for status in ["active", "paused", "budget_limited"] {
            let run = make_workflow_run("wf", status);
            assert!(run.can_stop(), "{status} run should be stoppable");
            assert!(stoppable_of(&run), "{status} row must be marked stoppable");
        }
        for status in ["complete", "failed", "cancelled", "interrupted"] {
            let run = make_workflow_run("wf", status);
            assert!(!run.can_stop(), "{status} run should not be stoppable");
            assert!(!stoppable_of(&run), "{status} row must not be stoppable");
        }
        match TaskEntry::from_workflow_run(&make_workflow_run("wf", "paused")) {
            TaskEntry::Workflow {
                running, stoppable, ..
            } => {
                assert!(!running, "paused is not is_active()");
                assert!(stoppable, "but paused IS can_stop()");
            }
            _ => panic!("expected a workflow entry"),
        }
    }

    #[test]
    fn operator_subagent_row_does_not_paint_on_forked_model_chip() {
        let mut info = make_info();
        info.attempt.model = Some("grok-4.7".into());
        info.attempt.context_source = Some("forked".into());
        let mut subagents = HashMap::new();
        subagents.insert("cs-1".into(), info);
        let mut pane = TasksPane::new();
        pane.overlay.show();
        pane.sync(&BTreeMap::new(), &subagents, &HashMap::new(), &[]);

        let width = 160u16;
        let height = 6u16;
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let layout = crate::appearance::LayoutConfig::default();
        pane.render(
            area,
            &mut buf,
            false,
            &layout,
            &BTreeMap::new(),
            &subagents,
            &HashMap::new(),
        );
        let rows: Vec<String> = (0..height)
            .map(|y| {
                (0..width)
                    .filter_map(|x| buf.cell((x, y)).map(|cell| cell.symbol().to_string()))
                    .collect()
            })
            .collect();
        let row = rows
            .iter()
            .find(|line| line.contains("grok-4.7"))
            .expect("forked model chip must be on the row");
        assert!(
            row.contains("forked"),
            "forked badge must stay on the row: {row}"
        );
        let model_at = row.find("grok-4.7").expect("model");
        let model_cols = &row[model_at..model_at + "grok-4.7".len()];
        assert_eq!(model_cols, "grok-4.7");
        assert!(
            !model_cols.contains("(estimate)"),
            "model columns must not contain the estimate: {row}"
        );
        let forked_at = row.find("forked").expect("forked");
        let chip_start = forked_at.min(model_at);
        let left = &row[..chip_start];
        assert!(
            left.contains("(estimate)"),
            "estimate stays on the row, left of the chips: {row}"
        );
        assert!(
            !row.contains("not fetched") && !row.contains("tokens not fetched"),
            "a missing host figure omits the token clause: {row}"
        );
        assert!(
            !row.contains("2.6k") && !row.contains("500k"),
            "the footer sampling window is not copied onto the row: {row}"
        );
        assert!(
            left.contains("167.0k (estimate)"),
            "167.0k stays an estimate, left of the chips: {row}"
        );
    }

    /// The tasks pane and the dock list L2 rows plus a specialist count, matching `live_subagent_list`.
    /// Listing an L3 name is a failure. `sync` still pushes every running row with a specialist count of 0, and the dock lists every running row.
    #[test]
    fn tasks_pane_and_dock_list_l2_rows_and_a_specialist_count() {
        const OWED: &str = "The tasks pane and the dock list L2 rows plus a specialist count, matching live_subagent_list.";
        const L2_NAME: &str = "Coordinate the gate";
        const L3_NAME: &str = "Prove the specialist name";
        let mut l2 = make_info();
        l2.subagent_id = Arc::from("sa-l2");
        l2.child_session_id = Arc::from("l2-coord");
        l2.description = Arc::from(L2_NAME);
        l2.attempt.depth = Some(1);
        let mut l3 = make_info();
        l3.subagent_id = Arc::from("sa-l3");
        l3.child_session_id = Arc::from("l3-spec");
        l3.description = Arc::from(L3_NAME);
        l3.attempt.depth = Some(2);
        l3.attempt.parent_session_id = Some(Arc::from("l2-coord"));
        let mut sessions = HashMap::new();
        sessions.insert("l2-coord".to_owned(), l2);
        sessions.insert("l3-spec".to_owned(), l3);
        let live_ids: Vec<String> = crate::app::subagent::live_subagent_list(sessions.values())
            .into_iter()
            .map(|info| info.child_session_id.to_string())
            .collect();
        assert_eq!(
            live_ids,
            vec!["l2-coord".to_owned()],
            "{OWED} The registry list for this fixture is the L2 row alone."
        );

        let mut pane = TasksPane::new();
        pane.sync(&BTreeMap::new(), &sessions, &HashMap::new(), &[]);
        let pane_rows: Vec<(String, String)> = pane
            .items
            .iter()
            .filter_map(|entry| match entry {
                TaskEntry::Agent {
                    child_session_id,
                    label,
                    ..
                } => Some((child_session_id.clone(), label.clone())),
                _ => None,
            })
            .collect();
        let pane_ids: Vec<String> = pane_rows
            .iter()
            .map(|(session_id, _)| session_id.clone())
            .collect();
        assert!(
            pane_rows.iter().all(|(_, label)| !label.contains(L3_NAME)),
            "{OWED} The tasks pane still lists the L3 name. Rows: {pane_rows:?}"
        );
        assert_eq!(pane_ids, live_ids, "{OWED} Tasks pane rows: {pane_rows:?}");
        assert!(
            pane_rows
                .iter()
                .any(|(_, label)| label.contains(L2_NAME) && label.contains("1 specialist")),
            "{OWED} The L2 row needs a specialist count. Rows: {pane_rows:?}"
        );

        let mut l1 = crate::app::agent_view::test_fixtures::make_agent();
        l1.subagent_sessions = sessions;
        let dock_rows = l1.dock_subagent_rows();
        let dock_text: Vec<String> = dock_rows
            .iter()
            .map(|(session_id, _, row)| {
                format!(
                    "{session_id} {} {} {} {}",
                    row.kind,
                    row.description,
                    row.activity.as_deref().unwrap_or(""),
                    row.meta
                )
            })
            .collect();
        let dock_ids: Vec<String> = dock_rows
            .iter()
            .map(|(session_id, _, _)| session_id.clone())
            .collect();
        assert!(
            dock_text.iter().all(|line| !line.contains(L3_NAME)),
            "{OWED} The dock still lists the L3 name. Rows: {dock_text:?}"
        );
        assert_eq!(dock_ids, live_ids, "{OWED} Dock rows: {dock_text:?}");
        assert!(
            dock_text.iter().any(|line| line.contains("1 specialist")),
            "{OWED} The dock L2 row needs a specialist count. Rows: {dock_text:?}"
        );
    }

    fn insert_named(
        sessions: &mut HashMap<String, SubagentInfo>,
        child: &str,
        description: &str,
        depth: Option<u32>,
        parent: &str,
    ) {
        let mut info = make_info();
        info.subagent_id = Arc::from(format!("sa-{child}"));
        info.child_session_id = Arc::from(child);
        info.description = Arc::from(description);
        info.attempt.depth = depth;
        info.attempt.parent_session_id = Some(Arc::from(parent));
        sessions.insert(child.to_owned(), info);
    }

    fn l1_two_l2_two_l3_sessions(l3_a_depth: Option<u32>) -> HashMap<String, SubagentInfo> {
        let mut sessions = HashMap::new();
        insert_named(&mut sessions, "l2-a", "Coordinate A", Some(1), "l1-session");
        insert_named(&mut sessions, "l2-b", "Coordinate B", Some(1), "l1-session");
        insert_named(&mut sessions, "l3-a", "Prove A", l3_a_depth, "l2-a");
        insert_named(&mut sessions, "l3-b", "Prove B", Some(2), "l2-b");
        sessions
    }

    fn assert_l1_subagents_view_is_l2_only(sessions: HashMap<String, SubagentInfo>, owed: &str) {
        let mut pane = TasksPane::new();
        pane.sync(&BTreeMap::new(), &sessions, &HashMap::new(), &[]);
        let mut pane_ids = pane.listed_agent_session_ids();
        pane_ids.sort();
        assert_eq!(
            pane_ids,
            vec!["l2-a".to_owned(), "l2-b".to_owned()],
            "{owed} tasks pane ids: {pane_ids:?}"
        );
        let pane_labels: Vec<String> = pane
            .items
            .iter()
            .filter_map(|entry| match entry {
                TaskEntry::Agent { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect();
        assert!(
            pane_labels
                .iter()
                .all(|label| !label.contains("Prove A") && !label.contains("Prove B")),
            "{owed} tasks pane still lists an L3 name. Rows: {pane_labels:?}"
        );
        for label in &pane_labels {
            if label.contains("Coordinate A") || label.contains("Coordinate B") {
                assert!(
                    label.contains("1 specialist"),
                    "{owed} L2 row needs 1 specialist: {label}"
                );
            }
        }

        let mut l1 = crate::app::agent_view::test_fixtures::make_agent();
        l1.subagent_sessions = sessions;
        l1.dock_shown = true;
        l1.dock_on = true;
        let dock_rows = l1.dock_subagent_rows();
        let mut dock_ids: Vec<String> = dock_rows
            .iter()
            .map(|(session_id, _, _)| session_id.clone())
            .collect();
        dock_ids.sort();
        assert_eq!(dock_ids, pane_ids, "{owed} pane ids must match the dock");
        for (_, _, row) in &dock_rows {
            assert!(
                !row.description.contains("Prove A") && !row.description.contains("Prove B"),
                "{owed} L3 description leaked into dock description: {row:?}"
            );
            assert!(
                !row.meta.contains("Prove A") && !row.meta.contains("Prove B"),
                "{owed} L3 description leaked into dock meta: {row:?}"
            );
        }
        for id in ["l2-a", "l2-b"] {
            let row = dock_rows
                .iter()
                .find(|(session_id, _, _)| session_id == id)
                .expect(id);
            assert!(
                row.2.meta.contains("1 specialist"),
                "{owed} L2 {id} meta needs 1 specialist, got {}",
                row.2.meta
            );
        }
        assert_eq!(
            l1.watchers().subagents,
            2,
            "{owed} watching counts must be the two L2s, not L3s. got {}",
            l1.watchers().subagents
        );
        let block = crate::app::status_blocks::tasks_block_text(&l1);
        assert!(
            block.contains("Coordinate A") && block.contains("Coordinate B"),
            "{owed} /tasks must name the L2s:\n{block}"
        );
        assert!(
            !block.contains("Prove A") && !block.contains("Prove B"),
            "{owed} /tasks must not name the L3s:\n{block}"
        );
    }

    /// L1 Subagents view does not include L3 rows.
    #[test]
    fn l1_subagents_view_does_not_include_l3_rows() {
        const OWED: &str = "L1 Subagents view does not include L3 rows.";
        assert_l1_subagents_view_is_l2_only(l1_two_l2_two_l3_sessions(Some(2)), OWED);
        assert_l1_subagents_view_is_l2_only(
            l1_two_l2_two_l3_sessions(None),
            "L1 Subagents view does not include L3 rows. A live spawn that left L3 depth None and parent l2-a still must not list that L3.",
        );
    }

    #[test]
    fn subagents_list_paints_one_row_per_live_host_task() {
        let tasks =
            crate::views::subagents_list_host_tasks::grub_fontforge_live_host_tasks_fixture();
        let mut pane = TasksPane::new();
        pane.set_host_tasks(tasks.clone());
        pane.sync(&BTreeMap::new(), &HashMap::new(), &HashMap::new(), &[]);
        let ids = pane.listed_agent_session_ids();
        assert_eq!(
            ids,
            vec![
                "01a2165b-8168-7629-88d8-2c9f585c0eb6".to_string(),
                "01a21664-fa98-750b-b5c5-03519147d2b7".to_string(),
            ],
            "a live host task produces no Subagents row: {ids:?}"
        );
        assert!(
            !ids.iter()
                .any(|id| id == "completed-grub-not-a-running-row"),
            "a completed id is not a running row: {ids:?}"
        );
        let labels: Vec<String> = pane
            .items
            .iter()
            .filter_map(|entry| match entry {
                TaskEntry::Agent {
                    label,
                    running: true,
                    ..
                } => Some(label.clone()),
                _ => None,
            })
            .collect();
        assert!(
            labels.iter().any(|label| {
                label.contains("01a2165b-8168-7629-88d8-2c9f585c0eb6")
                    && label.contains("fontforge")
                    && label.contains("14m51s")
            }),
            "coordinator row needs id, description, and elapsed: {labels:?}"
        );
        assert!(
            labels.iter().any(|label| {
                label.contains("01a21664-fa98-750b-b5c5-03519147d2b7")
                    && label.contains("grub hook")
                    && label.contains("4m41s")
            }),
            "implementer row needs id, description, and elapsed: {labels:?}"
        );
        assert!(
            pane.entries
                .iter()
                .any(|entry| matches!(entry, TaskEntry::Agent { .. })),
            "header is not a substitute for rows"
        );
        assert!(
            pane.entries
                .iter()
                .all(|entry| entry.search_text() != "Two newer IDs exist beyond the L2")
        );
        let sentence = pane.session_context_agents_running();
        assert_eq!(sentence, session_context_agents_running_sentence(&tasks));
        assert!(sentence.starts_with("2 agents are running:"));
        assert!(sentence.contains("01a2165b-8168-7629-88d8-2c9f585c0eb6"));
        assert!(sentence.contains("01a21664-fa98-750b-b5c5-03519147d2b7"));
        assert!(!sentence.contains("completed-grub-not-a-running-row"));
        assert_ne!(sentence, "Two newer IDs exist beyond the L2");
    }
}
