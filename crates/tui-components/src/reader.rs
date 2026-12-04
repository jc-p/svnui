//! 有界文本阅读器：搜索、导航锚点、阅读状态、视口和独立滚动轨道。
//!
//! 接收已准备的样式行，不读取文件、不生成内容，也不解释应用按键。
//! 搜索范围以行内前置 span 的数量显式标记，避免从文字或业务类型猜测。

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
    Frame,
};

pub const MAX_LAYOUT_LINES: usize = u16::MAX as usize;
pub const MAX_SEARCH_MATCHES: usize = 10_000;
pub const MAX_SEARCH_CHARS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReaderLimits {
    pub max_lines: usize,
    pub max_matches: usize,
    pub max_query_chars: usize,
}
impl Default for ReaderLimits {
    fn default() -> Self {
        Self {
            max_lines: MAX_LAYOUT_LINES,
            max_matches: MAX_SEARCH_MATCHES,
            max_query_chars: MAX_SEARCH_CHARS,
        }
    }
}

/// 输入行及不参与搜索的前置 span；样式与正文不会被改写。
pub struct ReaderLine {
    line: Line<'static>,
    prefix_spans: usize,
}
impl ReaderLine {
    pub fn new(line: Line<'static>) -> Self {
        Self {
            line,
            prefix_spans: 0,
        }
    }
    pub fn with_search_prefix(mut self, spans: usize) -> Self {
        self.prefix_spans = spans.min(self.line.spans.len());
        self
    }
}

/// 仅包含阅读状态，没有正文或样式行。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadingState {
    scroll: u16,
    h_scroll: u16,
    query: String,
    current: Option<(usize, usize)>,
    anchor: Option<u16>,
}
impl ReadingState {
    pub fn vertical_offset(&self) -> u16 {
        self.scroll
    }
    pub fn horizontal_offset(&self) -> u16 {
        self.h_scroll
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn current_position(&self) -> Option<(usize, usize)> {
        self.current
    }
    pub fn anchor(&self) -> Option<u16> {
        self.anchor
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub column: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct SearchStatus<'a> {
    pub query: &'a str,
    pub count: usize,
    pub current: Option<usize>,
    pub current_hit: Option<&'a SearchMatch>,
    pub editing: bool,
    pub truncated: bool,
}

#[derive(Default)]
struct Search {
    query: String,
    matches: Vec<SearchMatch>,
    current: Option<usize>,
    before_edit: Option<ReadingState>,
    truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderAction {
    BeginSearch,
    ConfirmSearch,
    CancelSearch,
    Backspace,
    ClearSearch,
    NextMatch,
    PreviousMatch,
    NextAnchor,
    PreviousAnchor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReaderLayout {
    pub content: Rect,
    pub vertical_track: Rect,
    pub horizontal_track: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReaderStyle {
    pub anchor: Style,
    pub current_match: Style,
    pub other_match: Style,
}
impl Default for ReaderStyle {
    fn default() -> Self {
        Self {
            anchor: Style::default()
                .bg(Color::Rgb(38, 50, 68))
                .remove_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
            // 当前命中覆盖来源文本的反色强调，同时保留其语义前景色。
            current_match: Style::default()
                .remove_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::UNDERLINED | Modifier::BOLD),
            other_match: Style::default().add_modifier(Modifier::UNDERLINED),
        }
    }
}

pub struct ReaderView<'a> {
    pub style: ReaderStyle,
    pub vertical_scrollbar: Scrollbar<'a>,
    pub horizontal_scrollbar: Scrollbar<'a>,
}
impl Default for ReaderView<'_> {
    fn default() -> Self {
        Self {
            style: ReaderStyle::default(),
            vertical_scrollbar: Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .thumb_symbol("┃")
                .track_symbol(Some("│"))
                .begin_symbol(None)
                .end_symbol(None),
            horizontal_scrollbar: Scrollbar::new(ScrollbarOrientation::HorizontalBottom)
                .thumb_symbol("━")
                .track_symbol(Some("─"))
                .begin_symbol(None)
                .end_symbol(None),
        }
    }
}

pub struct TextReader {
    lines: Vec<Line<'static>>,
    prefix_bytes: Vec<usize>,
    max_width: u16,
    scroll: u16,
    h_scroll: u16,
    layout: ReaderLayout,
    search: Search,
    anchors: Vec<u16>,
    current_anchor: Option<u16>,
    limits: ReaderLimits,
    content_truncated: bool,
}

impl TextReader {
    pub fn new(lines: Vec<Line<'static>>) -> Self {
        Self::with_rows(
            lines.into_iter().map(ReaderLine::new).collect(),
            ReaderLimits::default(),
        )
    }

    /// 几何偏移受终端 u16 坐标约束；输入上限会夹到 65535 行并报告截断。
    pub fn with_rows(mut rows: Vec<ReaderLine>, mut limits: ReaderLimits) -> Self {
        limits.max_lines = limits.max_lines.min(MAX_LAYOUT_LINES);
        let content_truncated = rows.len() > limits.max_lines;
        rows.truncate(limits.max_lines);
        let max_width = rows
            .iter()
            .map(|row| row.line.width())
            .max()
            .unwrap_or(0)
            .min(u16::MAX as usize) as u16;
        let prefix_bytes = rows
            .iter()
            .map(|row| {
                row.line
                    .spans
                    .iter()
                    .take(row.prefix_spans)
                    .map(|span| span.content.len())
                    .sum()
            })
            .collect();
        Self {
            lines: rows.into_iter().map(|row| row.line).collect(),
            prefix_bytes,
            max_width,
            scroll: 0,
            h_scroll: 0,
            layout: ReaderLayout::default(),
            search: Search::default(),
            anchors: Vec::new(),
            current_anchor: None,
            limits,
            content_truncated,
        }
    }

    /// 更新正文后重建索引并恢复阅读位置；锚点属于新内容，需由宿主重新提供。
    pub fn replace_rows(&mut self, rows: Vec<ReaderLine>) {
        let reading = self.reading_state();
        let before_edit = self.search.before_edit.take();
        let layout = self.layout;
        *self = Self::with_rows(rows, self.limits);
        self.layout = layout;
        self.restore_reading_state(&reading);
        self.search.before_edit = before_edit;
    }

    pub fn replace_lines(&mut self, lines: Vec<Line<'static>>) {
        self.replace_rows(lines.into_iter().map(ReaderLine::new).collect());
    }

    pub fn lines(&self) -> &[Line<'static>] {
        &self.lines
    }
    pub fn limits(&self) -> ReaderLimits {
        self.limits
    }
    pub fn content_truncated(&self) -> bool {
        self.content_truncated
    }
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
    pub fn layout_info(&self) -> ReaderLayout {
        self.layout
    }
    pub fn vertical_offset(&self) -> u16 {
        self.scroll
    }
    pub fn horizontal_offset(&self) -> u16 {
        self.h_scroll
    }
    pub fn current_anchor(&self) -> Option<u16> {
        self.current_anchor
    }

    pub fn set_anchors(&mut self, mut anchors: Vec<u16>) {
        anchors.retain(|line| usize::from(*line) < self.lines.len());
        anchors.sort_unstable();
        anchors.dedup();
        self.current_anchor = self.current_anchor.filter(|line| anchors.contains(line));
        self.anchors = anchors;
    }

    /// 设置请求位置，实际可见范围在布局时夹紧。
    pub fn scroll_to(&mut self, row: u16, column: u16) {
        self.current_anchor = None;
        self.scroll = row;
        self.h_scroll = column;
    }

    pub fn search_status(&self) -> SearchStatus<'_> {
        SearchStatus {
            query: &self.search.query,
            count: self.search.matches.len(),
            current: self.search.current,
            current_hit: self
                .search
                .current
                .and_then(|index| self.search.matches.get(index)),
            editing: self.is_searching(),
            truncated: self.search.truncated,
        }
    }

    pub fn handle_action(&mut self, action: ReaderAction) -> bool {
        let editing = self.is_searching();
        match action {
            ReaderAction::BeginSearch if !editing => {
                self.search.before_edit = Some(self.reading_state());
                self.search.query.clear();
                self.rebuild_matches();
            }
            ReaderAction::ConfirmSearch if editing => self.search.before_edit = None,
            ReaderAction::CancelSearch if editing => {
                if let Some(before) = self.search.before_edit.take() {
                    self.restore_reading_state(&before);
                }
            }
            ReaderAction::Backspace if editing => {
                self.search.query.pop();
                self.query_changed();
            }
            ReaderAction::ClearSearch if editing => {
                self.search.query.clear();
                self.query_changed();
            }
            ReaderAction::NextMatch if !editing => self.next_match(false),
            ReaderAction::PreviousMatch if !editing => self.next_match(true),
            ReaderAction::NextAnchor if !editing => self.jump_anchor(false),
            ReaderAction::PreviousAnchor if !editing => self.jump_anchor(true),
            _ => return false,
        }
        true
    }

    pub fn reading_state(&self) -> ReadingState {
        ReadingState {
            scroll: self.scroll,
            h_scroll: self.h_scroll,
            query: self.search.query.clone(),
            current: self
                .search
                .current
                .and_then(|index| self.search.matches.get(index))
                .map(|hit| (hit.line, hit.start)),
            anchor: self.current_anchor,
        }
    }

    pub fn restore_reading_state(&mut self, state: &ReadingState) {
        self.search.query.clone_from(&state.query);
        self.rebuild_matches();
        self.search.current = state.current.and_then(|position| {
            self.search
                .matches
                .iter()
                .position(|hit| (hit.line, hit.start) == position)
        });
        self.scroll = state.scroll.min(self.lines.len().saturating_sub(1) as u16);
        self.h_scroll = state.h_scroll.min(self.max_width);
        self.current_anchor = state.anchor.filter(|line| self.anchors.contains(line));
    }

    pub fn is_searching(&self) -> bool {
        self.search.before_edit.is_some()
    }

    pub fn append_search_text(&mut self, text: &str) -> bool {
        if !self.is_searching() {
            return false;
        }
        let remaining = self
            .limits
            .max_query_chars
            .saturating_sub(self.search.query.chars().count());
        self.search
            .query
            .extend(text.chars().filter(|ch| !ch.is_control()).take(remaining));
        self.query_changed();
        true
    }

    fn query_changed(&mut self) {
        self.rebuild_matches();
        let origin = self
            .search
            .before_edit
            .as_ref()
            .map_or(self.scroll, |state| state.scroll);
        self.search.current = self
            .search
            .matches
            .iter()
            .position(|hit| hit.line >= origin as usize)
            .or_else(|| (!self.search.matches.is_empty()).then_some(0));
        self.reveal_match();
    }

    fn rebuild_matches(&mut self) {
        self.search.matches.clear();
        self.search.current = None;
        self.search.truncated = false;
        if self.search.query.is_empty() {
            return;
        }
        for (line_index, line) in self.lines.iter().enumerate() {
            let text = line.to_string();
            let prefix = self.prefix_bytes[line_index];
            let mut previous_start = 0;
            let mut column = 0usize;
            for (offset, _) in text[prefix..].match_indices(&self.search.query) {
                if self.search.matches.len() == self.limits.max_matches {
                    self.search.truncated = true;
                    return;
                }
                let start = prefix + offset;
                column += Line::from(&text[previous_start..start]).width();
                previous_start = start;
                self.search.matches.push(SearchMatch {
                    line: line_index,
                    start,
                    end: start + self.search.query.len(),
                    column: column.min(u16::MAX as usize) as u16,
                });
            }
        }
    }

    fn next_match(&mut self, reverse: bool) {
        let count = self.search.matches.len();
        if count == 0 {
            return;
        }
        self.search.current = Some(match self.search.current {
            Some(index) if reverse => (index + count - 1) % count,
            Some(index) => (index + 1) % count,
            None if reverse => count - 1,
            None => 0,
        });
        self.reveal_match();
    }

    fn reveal_match(&mut self) {
        let Some(hit) = self
            .search
            .current
            .and_then(|index| self.search.matches.get(index))
        else {
            return;
        };
        self.scroll = hit.line as u16;
        self.current_anchor = None;
        // 按显示列定位，不能把 UTF-8 字节偏移直接作为横向滚动距离。
        self.h_scroll = hit.column.saturating_sub(self.layout.content.width / 3);
    }

    fn jump_anchor(&mut self, reverse: bool) {
        let position = self.current_anchor.unwrap_or(self.scroll);
        let target = if reverse {
            self.anchors.iter().rev().find(|&&line| line < position)
        } else {
            self.anchors.iter().find(|&&line| line > position)
        };
        if let Some(&line) = target {
            self.scroll = line;
            self.h_scroll = 0;
            self.current_anchor = Some(line);
        }
    }

    pub fn highlighted_line(&self, line_index: usize, style: ReaderStyle) -> Option<Line<'static>> {
        let source = self.lines.get(line_index)?;
        let mut line = source.clone();
        if self.current_anchor == Some(line_index as u16) {
            line.style = line.style.patch(style.anchor);
        }
        let start = self
            .search
            .matches
            .partition_point(|hit| hit.line < line_index);
        let end = self
            .search
            .matches
            .partition_point(|hit| hit.line <= line_index);
        if start == end {
            return Some(line);
        }
        line.spans.clear();
        let mut span_start = 0;
        for span in &source.spans {
            let span_end = span_start + span.content.len();
            let mut cursor = span_start;
            for (index, hit) in self.search.matches[start..end].iter().enumerate() {
                let left = hit.start.max(span_start);
                let right = hit.end.min(span_end);
                if left >= right {
                    continue;
                }
                if cursor < left {
                    line.spans.push(Span::styled(
                        span.content[cursor - span_start..left - span_start].to_string(),
                        span.style,
                    ));
                }
                let emphasis = if self.search.current == Some(start + index) {
                    style.current_match
                } else {
                    style.other_match
                };
                line.spans.push(Span::styled(
                    span.content[left - span_start..right - span_start].to_string(),
                    span.style.patch(emphasis),
                ));
                cursor = right;
            }
            if cursor < span_end {
                line.spans.push(Span::styled(
                    span.content[cursor - span_start..].to_string(),
                    span.style,
                ));
            }
            span_start = span_end;
        }
        Some(line)
    }

    pub fn scroll_down(&mut self, n: u16) {
        self.current_anchor = None;
        self.scroll = self.scroll.saturating_add(n);
    }

    pub fn scroll_up(&mut self, n: u16) {
        self.current_anchor = None;
        self.scroll = self.scroll.saturating_sub(n);
    }

    pub fn scroll_top(&mut self) {
        self.current_anchor = None;
        self.scroll = 0;
    }

    pub fn scroll_right(&mut self, n: u16) {
        self.h_scroll = self.h_scroll.saturating_add(n);
    }

    pub fn scroll_left(&mut self, n: u16) {
        self.h_scroll = self.h_scroll.saturating_sub(n);
    }

    pub fn scroll_home(&mut self) {
        self.h_scroll = 0;
    }

    pub fn page_step(&self) -> u16 {
        let w = self.layout.content.width.saturating_sub(2);
        (u32::from(w) * 3 / 4).max(8) as u16
    }

    pub fn vertical_page_step(&self) -> u16 {
        self.layout.content.height.saturating_sub(1).max(1)
    }

    fn max_line_width(&self) -> u16 {
        self.max_width
    }

    fn clamp_scroll(&mut self, visible_h: u16) {
        let max = self.lines.len().saturating_sub(visible_h as usize) as u16;
        if self.scroll > max {
            self.scroll = max;
        }
    }

    pub fn max_scroll_v(&self) -> u16 {
        self.lines
            .len()
            .saturating_sub(self.layout.content.height as usize) as u16
    }

    pub fn max_scroll_h(&self) -> u16 {
        self.max_line_width()
            .saturating_sub(self.layout.content.width)
    }

    pub fn hit_bar(&self, x: u16, y: u16) -> Option<BarHit> {
        let v = self.layout.vertical_track;
        if v.width > 0 && x == v.x && y >= v.y && y < v.bottom() {
            return Some(BarHit::Vertical);
        }
        let h = self.layout.horizontal_track;
        if h.height > 0 && y == h.y && x >= h.x && x < h.right() {
            return Some(BarHit::Horizontal);
        }
        None
    }

    pub fn drag_v(&mut self, y: u16) {
        self.current_anchor = None;
        let a = self.layout.vertical_track;
        let max = self.max_scroll_v();
        if a.height == 0 || max == 0 {
            return;
        }
        let span = (a.height - 1).max(1) as u64;
        let rel = y.saturating_sub(a.y) as u64;
        self.scroll = ((rel * max as u64) / span).min(max as u64) as u16;
    }

    pub fn drag_h(&mut self, x: u16) {
        let a = self.layout.horizontal_track;
        let max = self.max_scroll_h();
        if a.width == 0 || max == 0 {
            return;
        }
        let span = (a.width - 1).max(1) as u64;
        let rel = x.saturating_sub(a.x) as u64;
        self.h_scroll = ((rel * max as u64) / span).min(max as u64) as u16;
    }

    /// 独立布局可供宿主自绘内容使用；正文和两条轨道始终互不覆盖。
    pub fn layout(&mut self, body_area: Rect) -> ReaderLayout {
        let max_w = self.max_line_width();
        let mut visible_w = body_area.width;
        let mut visible_h = body_area.height;
        let (mut bar_v, mut bar_h) = (false, false);
        for _ in 0..2 {
            bar_v = body_area.width > 1 && self.lines.len() > visible_h as usize;
            bar_h = body_area.height > 1 && max_w > visible_w;
            visible_w = body_area.width.saturating_sub(u16::from(bar_v));
            visible_h = body_area.height.saturating_sub(u16::from(bar_h));
        }
        self.clamp_scroll(visible_h);
        self.h_scroll = self.h_scroll.min(max_w.saturating_sub(visible_w));
        let content = Rect::new(body_area.x, body_area.y, visible_w, visible_h);
        self.layout = ReaderLayout {
            content,
            vertical_track: if bar_v {
                Rect::new(content.right(), content.y, 1, visible_h)
            } else {
                Rect::default()
            },
            horizontal_track: if bar_h {
                Rect::new(content.x, content.bottom(), visible_w, 1)
            } else {
                Rect::default()
            },
        };
        self.layout
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, view: ReaderView<'_>) {
        let layout = self.layout(area);
        let visible: Vec<_> = (usize::from(self.scroll)..self.lines.len())
            .take(usize::from(layout.content.height))
            .filter_map(|index| self.highlighted_line(index, view.style))
            .collect();
        f.render_widget(
            Paragraph::new(Text::from(visible)).scroll((0, self.h_scroll)),
            layout.content,
        );
        if layout.vertical_track.width > 0 {
            let mut state = ScrollbarState::new(usize::from(self.max_scroll_v()) + 1)
                .viewport_content_length(usize::from(layout.content.height))
                .position(usize::from(self.scroll));
            f.render_stateful_widget(view.vertical_scrollbar, layout.vertical_track, &mut state);
        }
        if layout.horizontal_track.height > 0 {
            let mut state = ScrollbarState::new(usize::from(self.max_scroll_h()) + 1)
                .viewport_content_length(usize::from(layout.content.width))
                .position(usize::from(self.h_scroll));
            f.render_stateful_widget(
                view.horizontal_scrollbar,
                layout.horizontal_track,
                &mut state,
            );
        }
    }
}
