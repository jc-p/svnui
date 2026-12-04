//! 提交历史。
//!
//! `L` 打开工作副本历史，`l` 打开当前路径历史。列表里 Enter 看版本 diff（`-v` 才拿得到改动文件，
//! 所以延迟到选中时再取，避免第一次打开就跑全量 verbose）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::Arc;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{
        List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use crate::domain::{LogEntry, LogPath};
use crate::tui::{icons, theme};
use crate::tui::keymap::{Context, KeyMap};
use crate::tui::search_bar::{SearchBar, SearchButton, SearchLayout};
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollBar {
    Timeline,
    DetailVertical,
    DetailHorizontal,
}

impl ScrollBar {
    fn index(self) -> usize {
        match self {
            Self::Timeline => 0,
            Self::DetailVertical => 1,
            Self::DetailHorizontal => 2,
        }
    }
    fn horizontal(self) -> bool {
        self == Self::DetailHorizontal
    }
    fn coordinate(self, x: u16, y: u16) -> u16 {
        if self.horizontal() {
            x
        } else {
            y
        }
    }
}

#[derive(Clone, Copy)]
struct ScrollRail {
    area: Rect,
    thumb_start: u16,
    thumb_len: u16,
    max_offset: usize,
    offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollDrag {
    bar: ScrollBar,
    pointer: u16,
    offset: usize,
}

pub struct LogPanel {
    /// 完整列表（不过滤）。
    entries: Vec<LogEntry>,
    /// 与 entries 同步缓存，避免每次重绘都解析时间、查询系统时区。
    display_dates: Vec<String>,
    /// 过滤后可见的**下标**。搜索时用它，避免 clone 整个 Vec。
    visible: Vec<usize>,
    /// 本地过滤词（小写）。设置它会**真的过滤** visible。
    filter: Option<String>,
    /// 已应用的查询词（沿用既有字段名）；后台已在摘要中匹配，只用于高亮。
    server_search: Option<String>,
    /// None 为整个工作副本；路径范围同时显示在标题和空结果状态中。
    path: Option<String>,
    coverage: Option<String>,
    dates: String,
    dates_active: bool,
    date_hit: Rect,
    history_exhausted: bool,
    state: ListState,
    /// 选中版本的改动文件（懒加载）。
    detail: Option<Arc<Vec<LogPath>>>,
    detail_error: Option<String>,
    /// 正文行游标；只有落在改动路径上时才可打开单项 diff。
    detail_cursor: Option<usize>,
    detail_paths_start: Option<usize>,
    /// 当前在看的修订号，避免重复请求。
    detail_rev: Option<u64>,
    /// 区间对比的基准版本（`d` 标记）。
    ///
    /// 单版本 diff（Enter）回答"这一版改了什么"；
    /// "这两个版本之间到底动了多少"只能靠区间。
    mark: Option<u64>,
    detail_focused: bool,
    detail_scroll: usize,
    detail_h_scroll: usize,
    detail_view_height: usize,
    detail_view_width: usize,
    /// 仅保留当前版本的排版；重绘只复制可视行，不重复拼接全部改动路径。
    detail_lines: Vec<Line<'static>>,
    detail_line_widths: Vec<usize>,
    detail_width: usize,
    detail_dirty: bool,
    mouse_columns: [Rect; 2],
    scroll_rails: [Option<ScrollRail>; 3],
    /// ListState 的偏移仍按提交计数，指针纵坐标按当前节点行数换算。
    timeline_row_height: usize,
    search_layout: SearchLayout,
}

impl LogPanel {
    pub fn new(entries: Vec<LogEntry>) -> Self {
        let mut state = ListState::default();
        if !entries.is_empty() {
            state.select(Some(0));
        }
        let visible = (0..entries.len()).collect();
        let display_dates = entries
            .iter()
            .map(|entry| format_log_date(&entry.date))
            .collect();
        Self {
            entries,
            display_dates,
            visible,
            filter: None,
            server_search: None,
            path: None,
            coverage: None,
            dates: "不限时间".into(),
            dates_active: false,
            date_hit: Rect::default(),
            history_exhausted: false,
            state,
            detail: None,
            detail_error: None,
            detail_cursor: None,
            detail_paths_start: None,
            detail_rev: None,
            mark: None,
            detail_focused: false,
            detail_scroll: 0,
            detail_h_scroll: 0,
            detail_view_height: 1,
            detail_view_width: 1,
            detail_lines: Vec::new(),
            detail_line_widths: Vec::new(),
            detail_width: 0,
            detail_dirty: true,
            mouse_columns: [Rect::default(); 2],
            scroll_rails: [None; 3],
            timeline_row_height: 1,
            search_layout: SearchLayout::default(),
        }
    }

    /// 设置搜索词（None 或空串 = 不过滤）。
    ///
    /// 搜 message / 作者 / 版本号 —— 找某个提交时最常用这三个。
    pub fn set_filter(&mut self, f: Option<String>) {
        self.filter = f.map(|s| s.to_lowercase()).filter(|s| !s.is_empty());
        // 编辑中的查询与已确认查询分开，避免保留旧高亮。
        if self.filter.is_some() {
            self.server_search = None;
        }
        self.rebuild_visible();
    }

    /// 记录后台已匹配的关键词；保留方法名以兼容现有调用。
    pub fn set_server_search(&mut self, kw: Option<String>) {
        self.server_search = kw.filter(|s| !s.trim().is_empty());
        self.filter = None;
        self.rebuild_visible();
    }

    pub fn server_search(&self) -> Option<&String> {
        self.server_search.as_ref()
    }

    pub fn set_path(&mut self, path: Option<String>) {
        self.path = path;
    }

    pub(crate) fn set_dates(&mut self, dates: &crate::history_dates::DateRange) {
        self.dates = dates.label();
        self.dates_active = !dates.is_empty();
    }

    pub(crate) fn date_hit(&self) -> Rect { self.date_hit }

    pub(crate) fn set_coverage(&mut self, coverage: String, exhausted: bool) {
        self.coverage = Some(coverage);
        self.history_exhausted = exhausted;
    }

    pub(crate) fn history_read_failed(&mut self) {
        if let Some(coverage) = self.coverage.as_mut() {
            *coverage = coverage.replace(" · 后台读取中", "");
            coverage.push_str(" · 更新失败，已保留当前范围");
        }
    }

    /// 缓存先显示、增量更新后替换，保留仍存在的选择、详情位置和对比基准。
    pub(crate) fn replace_entries(&mut self, entries: Vec<LogEntry>) {
        let previous = self.selected_rev();
        self.display_dates = entries.iter().map(|entry| format_log_date(&entry.date)).collect();
        self.entries = entries;
        self.filter = None;
        self.visible = (0..self.entries.len()).collect();
        let selected = previous.and_then(|rev| self.entries.iter().position(|entry| entry.revision == rev))
            .or_else(|| (!self.entries.is_empty()).then_some(0));
        self.state.select(selected);
        if self.selected_rev() != previous { self.on_selection_changed(); }
        self.detail_dirty = true;
    }

    /// 追加更多历史（"加载更多"）。
    ///
    /// 去重按 revision：svn 可能在两次查询之间产生了新提交，
    /// 导致翻页时同一个版本号出现两次。
    pub fn extend(&mut self, more: Vec<LogEntry>) {
        let have: std::collections::HashSet<u64> =
            self.entries.iter().map(|e| e.revision).collect();
        for e in more {
            if !have.contains(&e.revision) {
                self.display_dates.push(format_log_date(&e.date));
                self.entries.push(e);
            }
        }
        self.rebuild_visible();
    }

    pub fn filter(&self) -> Option<&String> {
        self.filter.as_ref()
    }

    fn rebuild_visible(&mut self) {
        let previous_rev = self.selected_rev();
        self.visible = match &self.filter {
            None => (0..self.entries.len()).collect(),
            Some(f) => self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.msg.to_lowercase().contains(f)
                        || e.author.to_lowercase().contains(f)
                        || e.revision.to_string().contains(f)
                })
                .map(|(i, _)| i)
                .collect(),
        };
        if self.visible.is_empty() {
            self.state.select(None);
        } else {
            let cur = self
                .state
                .selected()
                .unwrap_or(0)
                .min(self.visible.len() - 1);
            self.state.select(Some(cur));
        }
        if self.selected_rev() != previous_rev {
            self.on_selection_changed();
        }
    }

    /// 当前已加载多少条。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 基准版本。
    pub fn mark(&self) -> Option<u64> {
        self.mark
    }

    /// 标记/取消基准版本。重复标记同一个版本视为取消。
    pub fn toggle_mark(&mut self, rev: u64) -> bool {
        if self.mark == Some(rev) {
            self.mark = None;
            return false;
        }
        self.mark = Some(rev);
        true
    }

    pub fn selected_rev(&self) -> Option<u64> {
        self.state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.entries.get(i))
            .map(|e| e.revision)
    }

    pub fn need_detail(&self) -> Option<u64> {
        let rev = self.selected_rev()?;
        if self.detail_rev == Some(rev) {
            None
        } else {
            Some(rev)
        }
    }

    pub fn set_detail(&mut self, rev: u64, paths: Vec<LogPath>) {
        self.set_shared_detail(rev, Arc::new(paths));
    }

    pub(crate) fn set_shared_detail(&mut self, rev: u64, paths: Arc<Vec<LogPath>>) {
        // 快速切换版本时，上一版本的详情可能后到，不能覆盖当前版本。
        if self.selected_rev() != Some(rev) {
            return;
        }
        self.detail_rev = Some(rev);
        self.detail = Some(paths);
        self.detail_error = None;
        self.detail_dirty = true;
    }

    pub(crate) fn set_detail_error(&mut self, rev: u64, error: String) {
        if self.selected_rev() != Some(rev) {
            return;
        }
        self.detail_rev = Some(rev);
        self.detail = None;
        self.detail_error = Some(error);
        self.detail_dirty = true;
    }

    pub(crate) fn selected_path(&self) -> Option<&LogPath> {
        if !self.detail_focused {
            return None;
        }
        let index = self.detail_cursor?.checked_sub(self.detail_paths_start?)?;
        self.detail.as_ref()?.get(index)
    }

    /// 选中项变了：清掉上一版的改动文件。
    ///
    /// 不清的话右栏会短暂显示**上一个版本**的改动文件，
    /// 配上新版本的标题 —— 数据张冠李戴，比白屏更难发现问题。
    fn on_selection_changed(&mut self) {
        self.detail = None;
        self.detail_error = None;
        self.detail_cursor = None;
        self.detail_paths_start = None;
        self.detail_rev = None;
        self.detail_scroll = 0;
        self.detail_h_scroll = 0;
        self.detail_lines.clear();
        self.detail_line_widths.clear();
        self.detail_width = 0;
        self.detail_dirty = true;
    }

    pub fn move_up(&mut self) {
        let i = match self.state.selected() {
            Some(i) if i > 0 => i - 1,
            Some(_) => return,
            None if !self.visible.is_empty() => 0,
            None => return,
        };
        self.state.select(Some(i));
        self.on_selection_changed();
    }

    pub fn move_down(&mut self) {
        if self.visible.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) if i + 1 < self.visible.len() => i + 1,
            Some(_) => return,
            None => 0,
        };
        self.state.select(Some(i));
        self.on_selection_changed();
    }

    /// 只接管焦点和详情阅读；列表选择仍由 App 处理，避免滚动触发联网查询。
    pub(crate) fn handle_reading_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if !self.detail_focused {
                return false;
            }
            self.ensure_detail();
            match key.code {
                KeyCode::Char('d') => {
                    self.detail_scroll = self
                        .detail_scroll
                        .saturating_add(self.detail_view_height.max(1))
                }
                KeyCode::Char('u') => {
                    self.detail_scroll = self
                        .detail_scroll
                        .saturating_sub(self.detail_view_height.max(1))
                }
                _ => return false,
            }
            self.clamp_detail_scroll();
            return true;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.detail_focused = !self.detail_focused;
            if self.detail_focused {
                self.ensure_detail();
                if self.detail_cursor.is_none() {
                    self.detail_cursor = self.detail_paths_start;
                    self.reveal_detail_cursor();
                }
            }
            return true;
        }
        if !self.detail_focused {
            return false;
        }
        self.ensure_detail();
        match key.code {
            KeyCode::Esc => self.detail_focused = false,
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_detail_cursor(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_detail_cursor(-1);
            }
            KeyCode::PageDown => {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_add(self.detail_view_height.max(1))
            }
            KeyCode::PageUp => {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_sub(self.detail_view_height.max(1))
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.detail_scroll = 0;
                self.detail_cursor = Some(0);
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.detail_scroll = usize::MAX;
                self.detail_cursor = Some(self.detail_lines.len().saturating_sub(1));
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.detail_h_scroll = self.detail_h_scroll.saturating_add(2)
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.detail_h_scroll = self.detail_h_scroll.saturating_sub(2)
            }
            KeyCode::Char('>') => {
                self.detail_h_scroll = self
                    .detail_h_scroll
                    .saturating_add(self.detail_view_width.max(1))
            }
            KeyCode::Char('<') => {
                self.detail_h_scroll = self
                    .detail_h_scroll
                    .saturating_sub(self.detail_view_width.max(1))
            }
            KeyCode::Char('0') => self.detail_h_scroll = 0,
            _ => return false,
        }
        self.clamp_detail_scroll();
        true
    }

    fn move_detail_cursor(&mut self, step: isize) {
        let row = self.detail_cursor.unwrap_or(self.detail_scroll);
        self.detail_cursor = Some(
            row.saturating_add_signed(step)
                .min(self.detail_lines.len().saturating_sub(1)),
        );
        self.reveal_detail_cursor();
    }

    fn reveal_detail_cursor(&mut self) {
        let Some(row) = self.detail_cursor else {
            return;
        };
        if row < self.detail_scroll {
            self.detail_scroll = row;
        } else if row >= self.detail_scroll.saturating_add(self.detail_view_height.max(1)) {
            self.detail_scroll = row.saturating_sub(self.detail_view_height.saturating_sub(1));
        }
        self.clamp_detail_scroll();
    }

    pub(crate) fn detail_focused(&self) -> bool {
        self.detail_focused
    }

    pub(crate) fn mouse_columns(&self) -> [Rect; 2] {
        self.mouse_columns
    }

    pub(crate) fn search_layout(&self) -> SearchLayout {
        self.search_layout
    }

    /// 记录当前帧真实绘制的滑块，避免命中几何与组件的像素舍入不一致。
    fn capture_scroll_rail(
        &mut self,
        f: &mut Frame,
        bar: ScrollBar,
        area: Rect,
        max_offset: usize,
        offset: usize,
    ) {
        let length = if bar.horizontal() {
            area.width
        } else {
            area.height
        };
        let symbol = if bar.horizontal() { "━" } else { "┃" };
        let mut painted = (0..length).filter(|&index| {
            let point = if bar.horizontal() {
                (area.x + index, area.y)
            } else {
                (area.x, area.y + index)
            };
            f.buffer_mut()[point].symbol() == symbol
        });
        if let Some(first) = painted.next() {
            let last = painted.next_back().unwrap_or(first);
            self.scroll_rails[bar.index()] = Some(ScrollRail {
                area,
                thumb_start: first,
                thumb_len: last - first + 1,
                max_offset,
                offset,
            });
        }
    }

    pub(crate) fn begin_scroll_drag(&mut self, x: u16, y: u16) -> Option<ScrollDrag> {
        for bar in [
            ScrollBar::Timeline,
            ScrollBar::DetailVertical,
            ScrollBar::DetailHorizontal,
        ] {
            let Some(rail) =
                self.scroll_rails[bar.index()].filter(|rail| rail.area.contains((x, y).into()))
            else {
                continue;
            };
            let pointer = bar.coordinate(x, y);
            let origin = bar.coordinate(rail.area.x, rail.area.y);
            let relative = pointer.saturating_sub(origin);
            self.detail_focused = bar != ScrollBar::Timeline;
            let offset =
                if relative >= rail.thumb_start && relative < rail.thumb_start + rail.thumb_len {
                    // 抓住滑块时保留当前位置；不把鼠标误当成滑块左端而跳动。
                    rail.offset
                } else {
                    let length = if bar.horizontal() {
                        rail.area.width
                    } else {
                        rail.area.height
                    };
                    let travel = length.saturating_sub(rail.thumb_len).max(1);
                    let thumb = relative.saturating_sub(rail.thumb_len / 2).min(travel);
                    ((u128::from(thumb) * rail.max_offset as u128) / u128::from(travel)) as usize
                };
            self.set_scroll_offset(bar, offset);
            return Some(ScrollDrag {
                bar,
                pointer,
                offset,
            });
        }
        None
    }

    pub(crate) fn scroll_drag_to(&mut self, drag: ScrollDrag, x: u16, y: u16) {
        let Some(rail) = self.scroll_rails[drag.bar.index()] else {
            return;
        };
        let pointer = drag.bar.coordinate(x, y);
        let origin = drag.bar.coordinate(rail.area.x, rail.area.y);
        let length = if drag.bar.horizontal() {
            rail.area.width
        } else {
            rail.area.height
        };
        let travel = length.saturating_sub(rail.thumb_len).max(1);
        let offset = if pointer == drag.pointer {
            drag.offset.min(rail.max_offset)
        } else if pointer <= origin {
            0
        } else if pointer >= origin.saturating_add(length.saturating_sub(1)) {
            rail.max_offset
        } else {
            let delta = i128::from(pointer) - i128::from(drag.pointer);
            (drag.offset as i128 + delta * rail.max_offset as i128 / i128::from(travel))
                .clamp(0, rail.max_offset as i128) as usize
        };
        self.set_scroll_offset(drag.bar, offset);
    }

    fn set_scroll_offset(&mut self, bar: ScrollBar, offset: usize) {
        match bar {
            ScrollBar::Timeline => {
                self.detail_focused = false;
                let height = self.mouse_columns[0].height.saturating_sub(2) as usize;
                let capacity = (height / self.timeline_row_height).max(1);
                let offset = offset.min(self.visible.len().saturating_sub(capacity));
                *self.state.offset_mut() = offset;
                if !self.visible.is_empty() {
                    let selected = self
                        .state
                        .selected()
                        .unwrap_or(offset)
                        .clamp(offset, (offset + capacity - 1).min(self.visible.len() - 1));
                    if self.state.selected() != Some(selected) {
                        self.state.select(Some(selected));
                        self.on_selection_changed();
                    }
                }
            }
            ScrollBar::DetailVertical => {
                self.detail_scroll = offset;
                self.clamp_detail_scroll();
            }
            ScrollBar::DetailHorizontal => {
                self.detail_h_scroll = offset;
                self.clamp_detail_scroll();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn scrollbar_area(&self, bar: ScrollBar) -> Option<Rect> {
        self.scroll_rails[bar.index()].map(|rail| rail.area)
    }

    /// 使用实际分栏识别指针位置；滚轮不能在详情区误切换历史版本。
    pub(crate) fn mouse_focus(&mut self, x: u16, y: u16, select: bool) {
        let columns = self.mouse_columns();
        if columns[0].contains((x, y).into()) {
            self.detail_focused = false;
            let content = columns[0].inner(ratatui::layout::Margin::new(1, 1));
            if select && content.contains((x, y).into()) {
                let row = usize::from(y - content.y);
                // 时间线只绘制完整节点，底部不足一个节点的余量不能命中下一提交。
                if row / self.timeline_row_height
                    >= content.height as usize / self.timeline_row_height
                {
                    return;
                }
                let index = self.state.offset() + row / self.timeline_row_height;
                if index < self.visible.len() && self.state.selected() != Some(index) {
                    self.state.select(Some(index));
                    self.on_selection_changed();
                }
            }
        } else if columns[1].contains((x, y).into()) && !self.detail_focused {
            self.detail_focused = true;
            self.ensure_detail();
            if self.detail_cursor.is_none() {
                self.detail_cursor = self.detail_paths_start;
                self.reveal_detail_cursor();
            }
        }
    }

    fn clamp_detail_scroll(&mut self) {
        self.detail_scroll = self.detail_scroll.min(
            self.detail_lines
                .len()
                .saturating_sub(self.detail_view_height),
        );
        self.detail_h_scroll = self
            .detail_h_scroll
            .min(self.detail_width.saturating_sub(self.detail_view_width));
        // 翻页和窗口缩放后，游标始终对应当前可见的一行，避免 Enter 打开屏外文件。
        if let Some(row) = self.detail_cursor.as_mut() {
            *row = (*row).max(self.detail_scroll).min(
                self.detail_scroll
                    .saturating_add(self.detail_view_height.max(1) - 1)
                    .min(self.detail_lines.len().saturating_sub(1)),
            );
        }
    }

    fn ensure_detail(&mut self) {
        if !self.detail_dirty {
            return;
        }
        let selected = self
            .state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.entries.get(i).map(|entry| (entry, &self.display_dates[i])));
        let mut lines = Vec::new();
        self.detail_paths_start = None;
        if let Some((entry, date)) = selected {
            lines.push(Line::from(Span::styled(
                format!(" 作者  {}", entry.author),
                theme::Theme::author(),
            )));
            lines.push(Line::from(Span::styled(
                format!(" 时间  {date}"),
                theme::Theme::dim(),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(" 提交说明", theme::Theme::props())));
            lines.extend(entry.msg.lines().map(|line| Line::from(format!(" {line}"))));
            lines.push(Line::from(""));
            match &self.detail {
                Some(paths) if !paths.is_empty() => {
                    lines.push(Line::from(Span::styled(
                        format!(" 本次提交的全部改动文件（{}）", paths.len()),
                        theme::Theme::props(),
                    )));
                    let directory = common_directory(paths);
                    if !directory.is_empty() {
                        lines.push(Line::from(Span::styled(
                            format!(" 公共目录  {directory}"),
                            theme::Theme::dim(),
                        )));
                    }
                    // 展示可省略公共目录，游标仍按原始 paths 下标打开完整路径。
                    self.detail_paths_start = Some(lines.len());
                    lines.extend(paths.iter().map(|path| colorize_path(path, directory)));
                }
                Some(_) => lines.push(Line::from(Span::styled(
                    " 该版本没有文件改动记录",
                    theme::Theme::dim(),
                ))),
                None => lines.push(Line::from(Span::styled(
                    self.detail_error
                        .as_ref()
                        .map(|e| format!(" 读取失败：{e}"))
                        .unwrap_or_else(|| " 正在读取改动文件…".into()),
                    theme::Theme::dim(),
                ))),
            }
        } else {
            lines.push(Line::from(Span::styled(" 读取中…", theme::Theme::dim())));
        }
        self.detail_line_widths = lines.iter().map(Line::width).collect();
        self.detail_width = self.detail_line_widths.iter().copied().max().unwrap_or(0);
        self.detail_lines = lines;
        self.detail_dirty = false;
        if self.detail_focused && self.detail_cursor.is_none() {
            self.detail_cursor = self.detail_paths_start;
            self.reveal_detail_cursor();
        }
        self.clamp_detail_scroll();
    }

    fn render_detail(&mut self, f: &mut Frame, inner: Rect) {
        // 滚动条绘在边框上，正文使用完整内区，不额外留出深色轨道。
        let body = inner;
        let vertical = self.detail_lines.len() > body.height as usize;
        let horizontal = self.detail_width > body.width as usize;
        self.detail_view_height = body.height as usize;
        self.detail_view_width = body.width as usize;
        self.clamp_detail_scroll();
        let end = self
            .detail_scroll
            .saturating_add(self.detail_view_height)
            .min(self.detail_lines.len());
        let visible: Vec<_> = self.detail_lines[self.detail_scroll..end]
            .iter()
            .enumerate()
            .map(|(index, line)| {
                // 公共目录可能远长于文件名；只横移溢出行，短文件名保持可读。
                // 宽度在构造正文时缓存，重绘不重复测量全部路径。
                let offset = if self.detail_line_widths[self.detail_scroll + index] > self.detail_view_width {
                    self.detail_h_scroll
                } else { 0 };
                let mut line = visible_line(line, offset, self.detail_view_width);
                if self.detail_focused && self.selected_path().is_some()
                    && self.detail_cursor == Some(self.detail_scroll + index) {
                    line = line.style(theme::Theme::selected());
                }
                line
            })
            .collect();
        f.render_widget(Paragraph::new(ratatui::text::Text::from(visible)), body);
        if !body.is_empty() && vertical {
            let area = Rect::new(body.right(), body.y, 1, body.height);
            let mut state = ScrollbarState::new(self.detail_lines.len())
                .position(self.detail_scroll)
                .viewport_content_length(self.detail_view_height);
            f.render_stateful_widget(
                history_scrollbar(ScrollbarOrientation::VerticalRight, self.detail_focused),
                area,
                &mut state,
            );
            self.capture_scroll_rail(f, ScrollBar::DetailVertical, area, self.detail_lines.len().saturating_sub(self.detail_view_height), self.detail_scroll);
        }
        if !body.is_empty() && horizontal {
            let area = Rect::new(body.x, body.bottom(), body.width, 1);
            let mut state = ScrollbarState::new(self.detail_width)
                .position(self.detail_h_scroll)
                .viewport_content_length(self.detail_view_width);
            f.render_stateful_widget(
                history_scrollbar(ScrollbarOrientation::HorizontalBottom, self.detail_focused),
                area,
                &mut state,
            );
            self.capture_scroll_rail(f, ScrollBar::DetailHorizontal, area, self.detail_width.saturating_sub(self.detail_view_width), self.detail_h_scroll);
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap) {
        self.render_with_search(f, area, bindings, None, false);
    }

    pub(crate) fn render_with_search(
        &mut self,
        f: &mut Frame,
        area: Rect,
        bindings: &KeyMap,
        editing: Option<&str>,
        loading: bool,
    ) {
        self.search_layout = SearchLayout::default();
        self.scroll_rails = [None; 3];
        self.date_hit = Rect::default();
        theme::clear_popup(f, area);
        self.ensure_detail();
        let context = if self.detail_focused {
            Context::LogDetails
        } else {
            Context::Log
        };
        let label = |id: &str| {
            bindings
                .label_in(id, context)
                .split(" / ")
                .next()
                .unwrap_or("未绑定")
                .to_string()
        };
        let scope = self.path.as_deref().unwrap_or("整个工作副本");
        let context = self.coverage.as_ref().map_or_else(|| scope.to_owned(), |coverage| format!("{scope} · {coverage}"));
        let mut dialog = crate::tui::dialog::Dialog::new("提交历史").context(context);
        if let Some(rev) = self.mark {
            dialog = dialog.badge(format!("基准 r{rev}"), theme::Theme::caution());
        }
        let block = dialog.block(area);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(0), Constraint::Length(1)])
            .split(inner);

        let query = editing
            .or(self.filter.as_deref())
            .or(self.server_search.as_deref())
            .unwrap_or("");
        let search_scope = format!("{} · {} · {} 时间范围",
            if self.path.is_some() { "当前路径" } else { "整个工作副本" },
            self.dates, label("history.dates"));
        // 常驻搜索条让日期入口在未输入关键词时也可发现。
        let content = {
            let count = if loading {
                "查询中…".to_owned()
            } else if editing.is_none() && self.server_search.is_some() {
                format!("返回 {} 条", self.visible.len())
            } else {
                format!("{} / {} 条", self.visible.len(), self.entries.len())
            };
            let hint = if loading {
                "正在查询…".to_owned()
            } else if editing.is_some() {
                "Enter 搜索 · Esc 取消".to_owned()
            } else {
                format!("{} 修改关键词", label("search"))
            };
            self.search_layout = SearchBar {
                label: "搜索历史",
                query,
                placeholder: "提交说明、作者或修订号",
                count: &count,
                scope: &search_scope,
                hint: &hint,
                editing: editing.is_some(),
            }
            .render_with_button(f, rows[0], Some(SearchButton {
                icon: icons::CALENDAR,
                active: self.dates_active,
            }));
            self.date_hit = self.search_layout.button.unwrap_or_default();
            self.search_layout.body
        };

        // 详情与路径继续共用同一条阅读游标；窄屏用原有 Tab 在两栏间切换。
        let single_pane = inner.width < 72;
        let cols = if single_pane {
            if self.detail_focused {
                [Rect::default(), content]
            } else {
                [content, Rect::default()]
            }
        } else {
            let left_width = if area.width >= 100 {
                (area.width / 3).clamp(32, 48)
            } else {
                26
            };
            let split = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(left_width),
                    Constraint::Length(1),
                    Constraint::Min(0),
                ])
                .split(content);
            [split[0], split[2]]
        };
        self.mouse_columns = cols;
        self.timeline_row_height = if !single_pane && area.width >= 100 && content.height >= 12 {
            2
        } else {
            1
        };

        let list_block = crate::tui::dialog::Dialog::new(format!("{} 版本", icons::HISTORY))
            .pane(!self.detail_focused)
            .metadata(format!("{} 条", self.visible.len()))
            .block(cols[0]);
        let list_inner = list_block.inner(cols[0]);
        // 每个节点等高，只构造视口中的条目；全局偏移仍用于鼠标命中与滚动条。
        let capacity = (list_inner.height as usize / self.timeline_row_height).max(1);
        let mut start = self.state.offset().min(self.visible.len().saturating_sub(1));
        if let Some(selected) = self.state.selected() {
            if selected < start {
                start = selected;
            } else if selected >= start + capacity {
                start = selected + 1 - capacity;
            }
        }
        let end = start.saturating_add(capacity).min(self.visible.len());
        let items: Vec<ListItem> = self.visible[start..end]
            .iter()
            .map(|&index| self.timeline_item(index, cols[0].width.saturating_sub(2) as usize))
            .collect();
        let mut viewport_state = ListState::default();
        viewport_state.select(self.state.selected().map(|selected| selected - start));
        f.render_stateful_widget(
            List::new(items)
                .block(list_block)
                .highlight_style(theme::Theme::selected()),
            cols[0],
            &mut viewport_state,
        );
        if list_inner.width > 0 && list_inner.height > 0 {
            *self.state.offset_mut() = start + viewport_state.offset();
        }
        if self.visible.len() > capacity && cols[0].width >= 2 && list_inner.height > 0 {
            let mut scrollbar = ScrollbarState::new(self.visible.len())
                .position(self.state.offset())
                .viewport_content_length(capacity);
            // 避开标题、圆角和底边；位置对应已显示的窗口，不随窗口内选择跳动。
            let rail = Rect::new(cols[0].right() - 1, list_inner.y, 1, list_inner.height);
            f.render_stateful_widget(
                history_scrollbar(ScrollbarOrientation::VerticalRight, !self.detail_focused),
                rail,
                &mut scrollbar,
            );
            self.capture_scroll_rail(f, ScrollBar::Timeline, rail, self.visible.len().saturating_sub(capacity), self.state.offset());
        }

        let block = crate::tui::dialog::Dialog::new("提交详情")
            .pane(self.detail_focused)
            .block(cols[1]);
        let inner = block.inner(cols[1]);
        f.render_widget(block, cols[1]);
        if self.visible.is_empty() {
            let hint = if self.coverage.is_some() && !self.history_exhausted {
                format!("{} 继续更早 · {} 修改关键词 · {} 重查", label("history.more"), label("search"), label("refresh"))
            } else {
                format!("{} 搜索 · {} 刷新", label("search"), label("refresh"))
            };
            let empty_area = if single_pane && !self.detail_focused {
                list_inner
            } else {
                inner
            };
            let title = if self.coverage.is_some() { "当前已检查范围内没有匹配的提交" } else { "没有匹配的提交" };
            f.render_widget(theme::empty_state(title, &[&hint]), empty_area);
        } else if cols[1].width > 0 && cols[1].height > 0 {
            self.render_detail(f, inner);
        }

        // 搜索时 Enter 属于输入框，不能同时提示它打开版本 diff。
        if editing.is_some() {
            return;
        }
        let revert_hint = if self.path.is_none() {
            format!(" | {} 回退到此版本", label("history.revert"))
        } else {
            String::new()
        };
        let full = if self.detail_focused {
            format!(" {} 文件 diff · {}/{} 选择/滚动 · {}/{} 翻页 · {}/{} 首尾 · {}/{} 横移 · {}/Esc 返回列表 ",
                label("navigation.open"), label("navigation.up"), label("navigation.down"),
                label("navigation.page_up"), label("navigation.page_down"),
                label("navigation.home"), label("navigation.end"),
                label("navigation.left"), label("navigation.right"), label("navigation.focus_next"))
        } else {
            format!(" {} 详情 | {}/{} 选版本 | {} 改动 | {} 基准 | {} 对比{revert_hint} | {} 刷新 | {} 搜索 | {} 更早 | Esc 返回 ",
                label("navigation.focus_next"), label("navigation.up"), label("navigation.down"),
                label("navigation.open"), label("history.mark"), label("history.compare"),
                label("refresh"), label("search"), label("history.more"))
        };
        let compact = if self.detail_focused {
            format!(
                " {} 文件 diff · {}/{} 横移 · Esc 返回列表 ",
                label("navigation.open"),
                label("navigation.left"),
                label("navigation.right")
            )
        } else {
            format!(
                " {} 改动 · {} 详情 · {} 基准 · {} 对比 · Esc 返回 ",
                label("navigation.open"),
                label("navigation.focus_next"),
                label("history.mark"),
                label("history.compare")
            )
        };
        let minimal = if self.detail_focused {
            " Esc 返回列表 ".to_owned()
        } else {
            format!(" {} 详情 · Esc 返回 ", label("navigation.focus_next"))
        };
        let hints = [full, compact, minimal]
            .into_iter()
            .find(|hint| theme::display_width(hint) <= rows[1].width as usize)
            .unwrap_or_default();
        let mut spans = vec![Span::raw(" ")];
        for (index, hint) in hints.trim().split(['|', '·']).enumerate() {
            if index > 0 {
                spans.push(Span::styled(" · ", theme::Theme::dim()));
            }
            let (key, description) = hint.trim().split_once(' ').unwrap_or((hint.trim(), ""));
            spans.push(Span::styled(key.to_owned(), theme::Theme::hotkey()));
            spans.push(Span::styled(format!(" {description}"), theme::Theme::dim()));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), rows[1]);
    }

    /// 可见节点只使用已有元数据；选中背景与基准标记表达不同状态。
    fn timeline_item(&self, index: usize, width: usize) -> ListItem<'static> {
        let entry = &self.entries[index];
        let query = self
            .filter
            .as_deref()
            .or(self.server_search.as_deref())
            .unwrap_or("");
        let highlight = |text: String, style| {
            tui_components::text::highlight_case_insensitive(
                &text,
                query,
                style,
                theme::Theme::caution().add_modifier(ratatui::style::Modifier::UNDERLINED),
            )
        };
        let marked = self.mark == Some(entry.revision);
        let selected = self.selected_rev() == Some(entry.revision);
        let marker = if marked {
            "◆"
        } else if selected {
            "●"
        } else {
            "○"
        };
        let marker_style = if marked {
            theme::Theme::caution()
        } else {
            theme::Theme::hotkey()
        };
        let day = self.display_dates[index]
            .get(..10)
            .unwrap_or(&self.display_dates[index]);
        let prefix = if marked && self.timeline_row_height == 1 {
            format!("{marker} 基准 ")
        } else {
            format!("{marker} ")
        };
        let remaining = width.saturating_sub(theme::display_width(&prefix));
        let mut spans = vec![Span::styled(prefix, marker_style)];
        if self.timeline_row_height == 2 {
            // 日常浏览优先展示说明；修订号仍由选择、搜索和版本操作持有。
            let suffix = if marked { " · 基准" } else { "" };
            spans.extend(highlight(
                theme::fit(entry.subject(), remaining.saturating_sub(theme::display_width(suffix))),
                theme::Theme::body(),
            ));
            spans.push(Span::styled(suffix, theme::Theme::caution()));
            let day = theme::fit(day, width.saturating_sub(5));
            let author_width = width.saturating_sub(theme::display_width(&day) + 5);
            let mut metadata = vec![Span::styled("│ ", theme::Theme::dim())];
            metadata.extend(highlight(
                theme::fit(&entry.author, author_width),
                theme::Theme::author(),
            ));
            metadata.push(Span::styled(format!(" · {day}"), theme::Theme::dim()));
            return ListItem::new(vec![Line::from(spans), Line::from(metadata)]);
        }
        if width >= 48 {
            let day = theme::fit(day, 10);
            let author = theme::fit(&entry.author, 12);
            let metadata_width = theme::display_width(&author) + theme::display_width(&day) + 6;
            spans.extend(highlight(
                theme::fit(entry.subject(), remaining.saturating_sub(metadata_width)),
                theme::Theme::body(),
            ));
            spans.push(Span::styled(" · ", theme::Theme::dim()));
            spans.extend(highlight(author, theme::Theme::author()));
            spans.push(Span::styled(format!(" · {day}"), theme::Theme::dim()));
        } else {
            spans.extend(highlight(
                theme::fit(entry.subject(), remaining),
                theme::Theme::body(),
            ));
        }
        ListItem::new(Line::from(spans))
    }
}

/// 历史边框上的位置提示：滑块以线宽和亮度区别于细边框，底色仍与面板一致。
fn history_scrollbar(orientation: ScrollbarOrientation, focused: bool) -> Scrollbar<'static> {
    use ratatui::style::{Modifier, Style};
    let symbol = match orientation {
        ScrollbarOrientation::HorizontalBottom | ScrollbarOrientation::HorizontalTop => "━",
        _ => "┃",
    };
    let surface = Style::reset().patch(theme::Theme::panel());
    let border = if focused { theme::Theme::border_active() } else { theme::Theme::border() };
    theme::scrollbar(orientation)
        .thumb_symbol(symbol)
        .thumb_style(surface.patch(theme::Theme::body()).add_modifier(Modifier::BOLD))
        .track_style(surface.patch(border))
}

#[cfg(test)]
mod pointer_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn pointer_focus_keeps_detail_reading_separate_from_revision_selection() {
        let entry = |revision| LogEntry {
            revision,
            author: "test".into(),
            date: String::new(),
            msg: "detail line\n".repeat(40),
            paths: Vec::new(),
        };
        let mut panel = LogPanel::new(vec![entry(2), entry(1)]);
        panel.set_detail(2, Vec::new());
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap();
        let right = panel.mouse_columns[1];
        panel.mouse_focus(right.x + 2, right.y + 2, false);
        assert!(panel.detail_focused());
        assert!(panel.handle_reading_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert_eq!(panel.selected_rev(), Some(2));
        let left = panel.mouse_columns[0];
        panel.mouse_focus(
            left.x + 2,
            left.y + 1 + panel.timeline_row_height as u16,
            true,
        );
        assert!(!panel.detail_focused());
        assert_eq!(panel.selected_rev(), Some(1));
        assert_eq!(panel.need_detail(), Some(1));
    }
}

/// 按显示列裁剪可视正文。宽字符落在左/右边界时补空格，不把半个汉字
/// 当作完整字符向后推一列，保证横滚到底仍能看到路径最后一个字符。
fn visible_line(line: &Line<'_>, offset: usize, width: usize) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut column = 0usize;
    let end = offset.saturating_add(width);
    for span in &line.spans {
        for grapheme in span.styled_graphemes(line.style) {
            let next = column.saturating_add(Span::raw(grapheme.symbol).width());
            if column >= end {
                break;
            }
            if next > offset {
                let padding;
                let content = if column < offset || next > end {
                    padding = " ".repeat(next.min(end).saturating_sub(column.max(offset)));
                    padding.as_str()
                } else {
                    grapheme.symbol
                };
                if let Some(previous) = spans.last_mut().filter(|s| s.style == grapheme.style) {
                    previous.content.to_mut().push_str(content);
                } else {
                    spans.push(Span::styled(content.to_owned(), grapheme.style));
                }
            }
            column = next;
        }
        if column >= end {
            break;
        }
    }
    Line::from(spans)
}

/// 只折叠较长的目录前缀，按 `/` 边界比较，避免把相似文件名误认为目录。
fn common_directory(paths: &[LogPath]) -> &str {
    let Some(first) = paths.first().filter(|_| paths.len() > 1) else {
        return "";
    };
    let first = first.path.as_str();
    let mut end = first.rfind('/').map_or(0, |index| index + 1);
    for path in &paths[1..] {
        while end > 0 && !path.path.as_str().starts_with(&first[..end]) {
            end = first[..end - 1].rfind('/').map_or(0, |index| index + 1);
        }
    }
    let directory = &first[..end];
    if theme::display_width(directory) >= 24 {
        directory
    } else {
        ""
    }
}

/// 状态色只标记动作，目录弱化，文件名保持清晰，避免长路径整行抢占注意力。
fn colorize_path(path: &LogPath, directory: &str) -> Line<'static> {
    let style = match path.action {
        'A' => theme::Theme::added(),
        'D' => theme::Theme::deleted(),
        'M' => theme::Theme::modified(),
        'R' => theme::Theme::structural(),
        _ => theme::Theme::dim(),
    };
    let relative = path
        .path
        .as_str()
        .strip_prefix(directory)
        .unwrap_or(path.path.as_str());
    let split = relative.rfind('/').map_or(0, |index| index + 1);
    Line::from(vec![
        Span::styled(format!(" {} ", path.action), style),
        Span::styled(relative[..split].to_owned(), theme::Theme::dim()),
        Span::styled(relative[split..].to_owned(), theme::Theme::body()),
    ])
}

fn format_log_date(raw: &str) -> String {
    if raw.is_empty() {
        return "未知时间".into();
    }
    let Ok(timestamp) = OffsetDateTime::parse(raw, &Rfc3339) else {
        // 兼容旧数据的纯日期；异常输入保留原文，避免伪造时间。
        return raw.to_string();
    };
    // 无法取得本地时区时保留原时区，显示偏移量以免把 UTC 误认成本地时间。
    let local = UtcOffset::local_offset_at(timestamp)
        .ok()
        .and_then(|offset| timestamp.checked_to_offset(offset))
        .unwrap_or(timestamp);
    format_log_timestamp(local)
}

fn format_log_timestamp(timestamp: OffsetDateTime) -> String {
    let offset = timestamp.offset().to_string();
    let offset = offset.strip_suffix(":00").unwrap_or(&offset);
    format!(
        "{} {:02}:{:02}:{:02} {}",
        timestamp.date(),
        timestamp.hour(),
        timestamp.minute(),
        timestamp.second(),
        offset,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn virtual_timeline_keeps_selection_and_pointer_positions_after_paging_and_resize() {
        let mut panel = LogPanel::new((1..=2000).rev().map(entry).collect());
        for _ in 0..1200 {
            panel.move_down();
        }
        for (width, height) in [(180, 30), (80, 12), (60, 20), (240, 60)] {
            let buffer = draw(&mut panel, width, height);
            assert!(!text(&buffer).contains("r800"));
            assert!(width < 72 || text(&buffer).contains("提交详情"));
            assert_eq!(panel.selected_rev(), Some(800));
            let area = panel.mouse_columns()[0];
            let top_revision = panel.entries[panel.visible[panel.state.offset()]].revision;
            panel.mouse_focus(area.x + 1, area.y + 1, true);
            assert_eq!(panel.selected_rev(), Some(top_revision));
            while panel.selected_rev().unwrap() > 800 {
                panel.move_down();
            }
        }
    }

    #[test]
    #[ignore = "只读性能测量；可用 SVNUI_PERF_WC 指向工作副本，远端访问需单独授权"]
    fn history_render_performance() {
        use std::{hint::black_box, path::Path, time::{Duration, Instant}};
        let entries = if let Ok(root) = std::env::var("SVNUI_PERF_WC") {
            let trust = std::env::var("SVNUI_PERF_TRUST_CERT").as_deref() == Ok("1");
            let svn = crate::svn::Svn::discover(Path::new(&root), Duration::from_secs(5), trust).unwrap();
            svn.log_summary_page(100, &[], None, None).unwrap()
        } else {
            (1..=2000).rev().map(|rev| {
                let mut entry = entry(rev);
                entry.msg = format!("修复大型工作副本的历史查询与详情性能 CFA8-{rev}\n完整说明");
                entry
            }).collect()
        };
        let mut panel = LogPanel::new(entries);
        let mut terminal = Terminal::new(TestBackend::new(240, 60)).unwrap();
        terminal.draw(|f| panel.render(f, f.area())).unwrap();
        let iterations = 100;
        let start = Instant::now();
        for _ in 0..iterations {
            // 保留旧实现的全部条目构造作为同输入对照，不声称是旧版整帧耗时。
            black_box(panel.visible.iter().map(|&index| panel.timeline_item(index, 46)).collect::<Vec<_>>());
        }
        let all_items_us = start.elapsed().as_micros() / iterations;
        let start = Instant::now();
        for _ in 0..iterations {
            terminal.draw(|f| panel.render(f, f.area())).unwrap();
        }
        eprintln!("history_perf entries={} old_all_items_us={} new_full_panel_us={}", panel.len(), all_items_us, start.elapsed().as_micros() / iterations);
    }

    fn draw(panel: &mut LogPanel, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap()
            .buffer
            .clone()
    }

    fn text(buffer: &Buffer) -> String {
        buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect()
    }

    #[test]
    fn log_timestamp_displays_local_time_and_handles_date_rollover() {
        let offset = UtcOffset::from_hms(8, 0, 0).unwrap();
        for (raw, expected) in [
            ("2026-11-12T09:29:42.123456Z", "2026-11-12 17:29:42 +08:00"),
            ("2026-12-31T20:29:42Z", "2027-01-01 04:29:42 +08:00"),
            ("2026-11-12T09:29:42-05:00", "2026-11-12 22:29:42 +08:00"),
        ] {
            let timestamp = OffsetDateTime::parse(raw, &Rfc3339)
                .unwrap()
                .to_offset(offset);
            assert_eq!(format_log_timestamp(timestamp), expected);
        }
        let timestamp = OffsetDateTime::parse("2026-11-12T09:29:42-03:30", &Rfc3339).unwrap();
        assert_eq!(format_log_timestamp(timestamp), "2026-11-12 09:29:42 -03:30");
    }

    #[test]
    fn log_date_preserves_legacy_and_invalid_values() {
        for raw in ["2026-11-12", "无效时间", "2026-99-99T09:29:42Z"] {
            assert_eq!(format_log_date(raw), raw);
        }
        assert_eq!(format_log_date(""), "未知时间");
    }

    #[test]
    fn log_dates_render_and_stay_aligned_after_loading_more() {
        let mut first = entry(10);
        first.date = "2026-11-12T09:29:42.123456Z".into();
        let mut panel = LogPanel::new(vec![first.clone()]);
        let date = panel.display_dates[0].clone();
        let rendered = draw(&mut panel, 120, 18);
        let rendered: String = rendered.content.iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains(&date));
        assert!(!rendered.contains("T09:29"));
        let mut second = entry(9);
        second.date = "2026-12-31T20:29:42Z".into();
        panel.extend(vec![first, second]);
        assert_eq!(panel.display_dates.len(), 2);
        panel.state.select(Some(1));
        panel.detail_dirty = true;
        let date = panel.display_dates[1].clone();
        let rendered = draw(&mut panel, 120, 18);
        let rendered: String = rendered.content.iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains(&date));
        assert_eq!(panel.entries[0].date, "2026-11-12T09:29:42.123456Z");
    }

    fn long_history() -> LogPanel {
        let mut current = entry(10);
        current.msg = "完整的提交说明\n第二行说明".into();
        let mut panel = LogPanel::new(vec![current, entry(9)]);
        panel.set_detail(
            10,
            (0..155)
                // 不同分组无法折叠长目录，继续覆盖横向滚动的原始回归场景。
                .map(|index| {
                    LogPath::new(
                        'M',
                        format!("/trunk/分组{}/{}尾部{index:03}.sql", index % 2, "中文目录/".repeat(12)),
                    )
                })
                .collect(),
        );
        panel
    }

    #[test]
    fn shared_directory_is_shown_once_without_changing_selected_svn_paths() {
        let directory = "/trunk/doc/发行包/客户版本/安装脚本/";
        let paths = vec![
            LogPath::new('A', format!("{directory}新增.sql")),
            LogPath::new('M', format!("{directory}修改.sql")),
        ];
        let mut panel = LogPanel::new(vec![entry(10)]);
        panel.set_detail(10, paths.clone());
        let buffer = draw(&mut panel, 120, 24);
        let rendered = text(&buffer);
        assert!(rendered.contains("公共目录"));
        assert!(rendered.contains("A新增.sql"));
        assert!(rendered.contains("M修改.sql"));
        let lines = panel
            .detail_lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(lines.matches(directory).count(), 1);
        let columns = panel.mouse_columns();
        assert_eq!(columns[1].x, columns[0].right() + 1);
        panel.handle_reading_key(key(KeyCode::Tab));
        assert_eq!(panel.selected_path().unwrap().path, paths[0].path);
        panel.handle_reading_key(key(KeyCode::Down));
        assert_eq!(panel.selected_path().unwrap().path, paths[1].path);
    }

    #[test]
    fn shared_directory_requires_complete_segments_and_multiple_files() {
        let prefix = "/trunk/很长的公共目录名称/";
        assert_eq!(common_directory(&[]), "");
        assert_eq!(
            common_directory(&[LogPath::new('M', format!("{prefix}a.sql"))]),
            ""
        );
        assert_eq!(
            common_directory(&[
                LogPath::new('M', format!("{prefix}相似文件a.sql")),
                LogPath::new('M', format!("{prefix}相似文件b.sql")),
            ]),
            prefix
        );
        assert_eq!(
            common_directory(&[
                LogPath::new('M', format!("{prefix}a.sql")),
                LogPath::new('D', "/branches/其他目录/b.sql"),
            ]),
            ""
        );
        assert_eq!(
            common_directory(&[
                LogPath::new('A', "/trunk/a.sql"),
                LogPath::new('M', "/trunk/b.sql"),
            ]),
            ""
        );
    }

    #[test]
    fn details_focus_pages_to_last_of_155_paths_without_changing_revision() {
        let mut panel = long_history();
        let initial = text(&draw(&mut panel, 100, 18));
        assert!(initial.contains("完整的提交说明"));
        assert!(
            !panel.handle_reading_key(key(KeyCode::Down)),
            "列表移动仍交给App"
        );
        assert!(panel.handle_reading_key(key(KeyCode::Tab)));
        assert!(panel.detail_focused);
        let page = panel.detail_view_height;
        panel.handle_reading_key(key(KeyCode::PageDown));
        assert_eq!(panel.detail_scroll, page);
        assert_eq!(panel.selected_rev(), Some(10));
        panel.handle_reading_key(key(KeyCode::End));
        panel.handle_reading_key(key(KeyCode::Char('>')));
        panel.handle_reading_key(key(KeyCode::Char('>')));
        panel.handle_reading_key(key(KeyCode::Char('>')));
        let end = text(&draw(&mut panel, 100, 18));
        assert!(end.contains("尾部154.sql"), "详情尾部应可完整读到：{end}");
        assert_eq!(
            panel.detail_scroll,
            panel.detail_lines.len() - panel.detail_view_height
        );
        assert!(panel.handle_reading_key(key(KeyCode::Esc)));
        assert!(!panel.detail_focused);
        assert!(
            !panel.handle_reading_key(key(KeyCode::Esc)),
            "列表Esc交给App关闭历史"
        );
    }

    #[test]
    fn chinese_paths_horizontal_scroll_uses_display_columns_and_clamps_after_resize() {
        let mut panel = long_history();
        draw(&mut panel, 90, 14);
        panel.handle_reading_key(key(KeyCode::Tab));
        panel.handle_reading_key(key(KeyCode::End));
        for _ in 0..30 {
            panel.handle_reading_key(key(KeyCode::Right));
        }
        assert!(panel.detail_h_scroll > 0);
        let narrow = text(&draw(&mut panel, 90, 14));
        assert!(!narrow.contains("/trunk/"), "横滚不能仍显示路径起点");
        for _ in 0..30 {
            panel.handle_reading_key(key(KeyCode::Char('>')));
        }
        let tail = text(&draw(&mut panel, 90, 14));
        assert!(tail.contains("尾部154.sql"));
        draw(&mut panel, 240, 50);
        assert_eq!(panel.detail_h_scroll, 0, "宽窗口容纳整行时应恢复有效偏移");
        assert_eq!(
            panel.detail_scroll,
            panel.detail_lines.len() - panel.detail_view_height
        );
        panel.handle_reading_key(key(KeyCode::Home));
        assert_eq!(panel.detail_scroll, 0);
    }

    #[test]
    fn async_details_keep_same_revision_position_and_ignore_late_other_revision() {
        let mut panel = long_history();
        draw(&mut panel, 100, 20);
        panel.handle_reading_key(key(KeyCode::Tab));
        panel.handle_reading_key(key(KeyCode::PageDown));
        panel.handle_reading_key(key(KeyCode::Right));
        let before = (panel.detail_scroll, panel.detail_h_scroll);
        panel.set_detail(9, vec![LogPath::new('M', "/迟到的错误路径")]);
        assert!(!text(&draw(&mut panel, 100, 20)).contains("迟到"));
        assert_eq!((panel.detail_scroll, panel.detail_h_scroll), before);
        panel.set_detail(
            10,
            (0..160)
                .map(|n| LogPath::new('M', format!("/{}-{n}", "路径".repeat(40))))
                .collect(),
        );
        draw(&mut panel, 100, 20);
        assert_eq!((panel.detail_scroll, panel.detail_h_scroll), before);
        panel.move_down();
        assert_eq!(panel.selected_rev(), Some(9));
        assert_eq!((panel.detail_scroll, panel.detail_h_scroll), (0, 0));
        assert!(panel.detail.is_none());
        assert!(text(&draw(&mut panel, 100, 20)).contains("正在读取改动文件"));
    }

    #[test]
    fn control_page_keys_and_empty_narrow_details_remain_readable() {
        let mut panel = long_history();
        draw(&mut panel, 100, 20);
        panel.handle_reading_key(key(KeyCode::BackTab));
        assert!(panel.handle_reading_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)));
        assert_eq!(panel.detail_scroll, panel.detail_view_height);
        panel.handle_reading_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(panel.detail_scroll, 0);
        assert!(
            !panel.handle_reading_key(key(KeyCode::Char('d'))),
            "小写d仍交给App设置比较基准"
        );
        let mut empty = LogPanel::new(Vec::new());
        empty.handle_reading_key(key(KeyCode::Tab));
        empty.handle_reading_key(key(KeyCode::End));
        for width in [0, 1, 12, 30, 60] {
            for height in [0, 1, 3, 8] {
                draw(&mut empty, width, height);
            }
        }
        assert_eq!(empty.detail_scroll, 0);
    }

    #[test]
    fn detail_cursor_selects_exact_paths_and_never_selects_errors_or_message_lines() {
        let mut panel = long_history();
        draw(&mut panel, 100, 18);
        assert!(panel.selected_path().is_none());
        panel.handle_reading_key(key(KeyCode::Tab));
        let first = panel.selected_path().unwrap().clone();
        assert!(first.path.as_str().ends_with("尾部000.sql"));
        panel.handle_reading_key(key(KeyCode::Down));
        assert!(panel.selected_path().unwrap().path.as_str().ends_with("尾部001.sql"));
        let cursor = panel.detail_cursor;
        panel.handle_reading_key(key(KeyCode::Tab));
        assert!(panel.selected_path().is_none());
        panel.handle_reading_key(key(KeyCode::Tab));
        assert_eq!(panel.detail_cursor, cursor, "返回详情应保留文件选择");
        panel.handle_reading_key(key(KeyCode::Home));
        assert!(panel.selected_path().is_none(), "提交说明不是可打开的路径");
        panel.handle_reading_key(key(KeyCode::End));
        assert!(panel.selected_path().unwrap().path.as_str().ends_with("尾部154.sql"));
        draw(&mut panel, 80, 8);
        assert!(panel.selected_path().is_some(), "缩小窗口后仍能选择可见文件");
        panel.move_down();
        assert!(panel.selected_path().is_none(), "换版本不能沿用旧路径");
        panel.set_detail_error(9, "权限不足".into());
        panel.handle_reading_key(key(KeyCode::End));
        assert!(panel.selected_path().is_none());
        let rendered = text(&draw(&mut panel, 100, 18));
        assert!(rendered.contains("读取失败：权限不足"));
        panel.set_detail(9, vec![first]);
        draw(&mut panel, 100, 18);
        panel.handle_reading_key(key(KeyCode::End));
        assert!(panel.selected_path().is_some(), "重新加载成功后恢复选择");
    }

    #[test]
    fn entering_details_reveals_first_file_after_a_long_commit_message() {
        let mut current = entry(10);
        current.msg = "多行说明\n".repeat(100);
        let mut panel = LogPanel::new(vec![current]);
        panel.set_detail(10, vec![LogPath::new('M', "/记录 @.sql")]);
        draw(&mut panel, 100, 18);
        panel.handle_reading_key(key(KeyCode::Tab));
        let rendered = text(&draw(&mut panel, 100, 18));
        assert!(rendered.contains("/记录@.sql"));
        assert_eq!(panel.selected_path().unwrap().path.as_str(), "/记录 @.sql");
        panel.handle_reading_key(key(KeyCode::Home));
        assert!(text(&draw(&mut panel, 100, 18)).contains("多行说明"));
        assert!(panel.selected_path().is_none());
    }

    fn entry(rev: u64) -> LogEntry {
        LogEntry {
            revision: rev,
            author: "a".into(),
            date: "2026-01-01".into(),
            msg: "m".into(),
            paths: Vec::new(),
        }
    }

    #[test]
    fn path_history_title_empty_state_and_late_detail_keep_their_scope() {
        let mut panel = LogPanel::new(vec![entry(10), entry(9)]);
        panel.set_path(Some("tracked/记录 @.txt".into()));
        panel.set_detail(9, vec![LogPath::new('M', "/迟到的其他版本详情")]);
        assert!(panel.detail.is_none());
        panel.set_detail(10, vec![LogPath::new('M', "/tracked/记录 @.txt")]);
        assert!(panel.detail.is_some());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(240, 24)).unwrap();
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        // 宽字符占用的续格带有空白，文本断言忽略这些布局格。
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(text.contains("tracked/记录@.txt"));
        assert!(!text.contains("r回退到此版本"));
        assert!(text.contains("本次提交的全部改动文件"));
        panel.set_filter(Some("不存在的提交".into()));
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(text.contains("tracked/记录@.txt"));
        assert!(text.contains("没有匹配的提交"));
        let mut root_panel = LogPanel::new(vec![entry(10)]);
        let frame = terminal.draw(|f| root_panel.render(f, f.area())).unwrap();
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(text.contains("整个工作副本"));
        assert!(text.contains("r回退到此版本"));
    }

    /// 标记是"开关"：同一个版本再按一次应该取消，
    /// 否则用户改主意想换个基准时得先 Esc 重进。
    #[test]
    fn mark_toggles_and_reports_its_state() {
        let mut panel = LogPanel::new(vec![entry(10), entry(11), entry(12)]);
        assert_eq!(panel.mark(), None);
        assert!(panel.toggle_mark(11));
        assert_eq!(panel.mark(), Some(11));
        assert!(panel.toggle_mark(12), "换个基准直接生效，不用先取消");
        assert_eq!(panel.mark(), Some(12));
        assert!(!panel.toggle_mark(12), "同一个版本再按一次 = 取消");
        assert_eq!(panel.mark(), None);
    }

    #[test]
    fn wide_timeline_prioritizes_subjects_and_keeps_independent_mark_state() {
        let mut first = entry(1234);
        first.author = "很长的中文作者名称和后缀@example.test".into();
        first.msg = "feat: 历史时间线\n完整第二行说明 END_OF_MESSAGE".into();
        let author = first.author.clone();
        let message = first.msg.clone();
        let mut second = entry(1233);
        second.msg = "fix: 返回位置".into();
        let mut panel = LogPanel::new(vec![first, second]);
        panel.toggle_mark(1233);
        panel.set_detail(1234, vec![LogPath::new('M', "/trunk/真实改动.sql")]);
        let buffer = draw(&mut panel, 180, 24);
        let list = panel.mouse_columns()[0];
        let timeline: String = (list.y..list.bottom())
            .flat_map(|y| (list.x..list.right()).map(move |x| (x, y)))
            .flat_map(|point| buffer[point].symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        for expected in [
            "●feat:历史时间线",
            "◆fix:返回位置·基准",
            "feat:历史时间线",
            "fix:返回位置",
            "2026-01-01",
        ] {
            assert!(
                timeline.contains(expected),
                "时间线中缺少 {expected}：{timeline}"
            );
        }
        assert!(!timeline.contains("r1234") && !timeline.contains("r1233"));
        let detail = panel
            .detail_lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(detail.contains(&author));
        assert!(detail.contains("完整第二行说明 END_OF_MESSAGE"));
        assert!(detail.contains("/trunk/真实改动.sql"));
        assert_eq!(panel.entries[0].msg, message);
        assert_eq!(panel.selected_rev(), Some(1234));
        assert_eq!(panel.mark(), Some(1233));
        assert!(text(&buffer).contains("基准r1233"));
        let path = "很长的查询目录/".repeat(30);
        panel.set_path(Some(path.clone()));
        let buffer = draw(&mut panel, 180, 24);
        assert!((175..179).all(|x| matches!(buffer[(x, 0)].symbol(), " " | "─")));
        assert_eq!(buffer[(179, 0)].symbol(), "╮");
        assert_eq!(panel.path.as_deref(), Some(path.as_str()));
    }

    #[test]
    fn search_subject_is_highlighted_in_wide_and_single_pane_timelines() {
        let mut record = entry(1234);
        record.msg = "NEEDLE subject".into();
        let mut panel = LogPanel::new(vec![record]);
        panel.set_filter(Some("needle".into()));
        for width in [180, 64] {
            let buffer = draw(&mut panel, width, 30);
            let list = panel.mouse_columns()[0];
            let cell = (list.y..list.bottom())
                .flat_map(|y| (list.x..list.right()).map(move |x| (x, y)))
                .map(|point| &buffer[point])
                .find(|cell| cell.symbol() == "N")
                .expect("宽窄列表均应显示摘要中的命中词");
            assert_eq!(cell.fg, theme::Theme::caution().fg.unwrap());
            assert!(cell.modifier.contains(ratatui::style::Modifier::UNDERLINED));
        }
    }

    #[test]
    fn scrollbar_grab_keeps_offset_and_drag_reaches_both_ends() {
        let mut panel = long_history();
        draw(&mut panel, 140, 28);
        let rail = panel.scroll_rails[ScrollBar::DetailHorizontal.index()].unwrap();
        let grab = rail.area.x + rail.thumb_start + rail.thumb_len / 2;
        let drag = panel.begin_scroll_drag(grab, rail.area.y).unwrap();
        assert_eq!(panel.detail_h_scroll, 0);
        panel.scroll_drag_to(drag, grab, rail.area.y);
        assert_eq!(panel.detail_h_scroll, 0, "原地拖动不能跳转");
        panel.scroll_drag_to(drag, u16::MAX, rail.area.y);
        assert_eq!(panel.detail_h_scroll, rail.max_offset);
        draw(&mut panel, 140, 28);
        let end = panel.scroll_rails[ScrollBar::DetailHorizontal.index()].unwrap();
        let grab = end.area.x + end.thumb_start + end.thumb_len / 2;
        let drag = panel.begin_scroll_drag(grab, end.area.y).unwrap();
        assert_eq!(panel.detail_h_scroll, end.max_offset);
        panel.scroll_drag_to(drag, 0, end.area.y);
        assert_eq!(panel.detail_h_scroll, 0);
        assert!(panel.begin_scroll_drag(end.area.right(), end.area.y).is_none(), "圆角不能命中滚动轨道");
    }

    #[test]
    fn history_scrollbars_are_distinct_from_borders_and_follow_the_visible_window() {
        let mut panel = LogPanel::new((1..=200).rev().map(entry).collect());
        let paths: Vec<_> = (0..150).map(|index| LogPath::new('M', format!("/{}-{index}.sql", "路径".repeat(80)))).collect();
        panel.set_detail(200, paths.clone());
        let buffer = draw(&mut panel, 140, 28);
        let [list, detail] = panel.mouse_columns();
        let inner = detail.inner(ratatui::layout::Margin::new(1, 1));
        assert_eq!(panel.detail_view_width, inner.width as usize, "滚动条不能挤占正文列");
        assert_eq!(panel.detail_view_height, inner.height as usize, "滚动条不能挤占正文行");
        let background = theme::Theme::panel().bg.unwrap_or(ratatui::style::Color::Reset);
        for rect in [list, detail] {
            assert_eq!(buffer[(rect.right() - 1, rect.y)].symbol(), "╮");
            assert_eq!(buffer[(rect.right() - 1, rect.bottom() - 1)].symbol(), "╯");
            let mut thumbs = 0;
            let mut tracks = 0;
            for y in rect.y + 1..rect.bottom() - 1 {
                let cell = &buffer[(rect.right() - 1, y)];
                assert_eq!(cell.bg, background);
                match cell.symbol() {
                    "┃" => { thumbs += 1; assert_eq!(cell.fg, theme::Theme::body().fg.unwrap_or(ratatui::style::Color::Reset)); }
                    "│" => tracks += 1,
                    symbol => panic!("意外的竖向滚动条字符：{symbol}"),
                }
            }
            assert!(thumbs > 0 && tracks > 0, "滑块必须与轨道有不同的可见字符");
        }
        let mut horizontal_thumbs = 0;
        let mut horizontal_tracks = 0;
        for x in inner.x..inner.right() {
            let cell = &buffer[(x, detail.bottom() - 1)];
            assert_eq!(cell.bg, background);
            match cell.symbol() {
                "━" => horizontal_thumbs += 1,
                "─" => horizontal_tracks += 1,
                symbol => panic!("意外的横向滚动条字符：{symbol}"),
            }
        }
        assert!(horizontal_thumbs > 0 && horizontal_tracks > 0, "横向滚动条也必须能辨认滑块位置");
        let rail = |buffer: &Buffer| (list.y + 1..list.bottom() - 1)
            .map(|y| buffer[(list.right() - 1, y)].clone()).collect::<Vec<_>>();
        let before = rail(&buffer);
        let capacity = (list.height as usize - 2) / panel.timeline_row_height;
        for _ in 1..capacity { panel.move_down(); }
        let after = draw(&mut panel, 140, 28);
        assert_eq!(panel.state.offset(), 0);
        assert_eq!(rail(&after), before, "窗口内切换选中项时滚动条不应跳动");
        panel.state.select(Some(0));
        panel.on_selection_changed();
        panel.set_detail(200, paths);
        panel.handle_reading_key(key(KeyCode::Tab));
        panel.handle_reading_key(key(KeyCode::End));
        for _ in 0..10 { panel.handle_reading_key(key(KeyCode::Char('>'))); }
        let end = text(&draw(&mut panel, 140, 28));
        assert!(end.contains("149.sql"), "贴边滚动条不能遮挡最后一个文件名");
    }

    #[test]
    fn browsing_hides_revision_labels_but_revision_search_and_selection_still_work() {
        let mut record = entry(387373);
        record.msg = "fix: 明确的提交说明".into();
        let mut panel = LogPanel::new(vec![record, entry(387334)]);
        for (width, height) in [(180, 30), (90, 20), (60, 20)] {
            let rendered = text(&draw(&mut panel, width, height));
            assert!(!rendered.contains("r387373"));
            assert!(!rendered.contains("r387334"));
            assert!(rendered.contains("fix:"));
            assert!(rendered.contains("提交详情") || width < 72);
        }
        panel.set_filter(Some("387373".into()));
        assert_eq!(panel.visible.len(), 1);
        assert_eq!(panel.selected_rev(), Some(387373));
        assert!(text(&draw(&mut panel, 180, 30)).contains("明确的提交说明"));
    }

    #[test]
    fn history_search_and_calendar_are_visible_before_typing_and_show_the_selected_range() {
        let mut panel = LogPanel::new(vec![entry(7)]);
        let buffer = draw(&mut panel, 120, 24);
        let rendered = text(&buffer);
        assert!(rendered.contains("搜索历史"));
        assert!(rendered.contains(icons::CALENDAR));
        assert!(rendered.contains("不限时间"));
        let button = panel.date_hit();
        assert!(button.intersection(panel.search_layout().input.unwrap()).is_empty());
        panel.set_dates(&crate::history_dates::DateRange::parse("2026-03-01", "2026-03-02").unwrap());
        assert!(text(&draw(&mut panel, 120, 24)).contains("2026-03-01至2026-03-02"));
    }

    #[test]
    fn timeline_pointer_uses_nodes_after_scroll_and_ignores_unpainted_remainder() {
        let mut panel = LogPanel::new((71..=100).rev().map(entry).collect());
        let (height, buffer) = (21..27).find_map(|height| {
            let buffer = draw(&mut panel, 180, height);
            let inner = panel.mouse_columns()[0].inner(ratatui::layout::Margin::new(1, 1));
            (panel.timeline_row_height == 2 && inner.height % 2 > 0).then_some((height, buffer))
        }).expect("需要包含不完整节点尾行的窗口");
        let list = panel.mouse_columns()[0];
        let inner = list.inner(ratatui::layout::Margin::new(1, 1));
        assert_eq!(panel.timeline_row_height, 2);
        assert!(inner.height % 2 > 0, "正文须包含不足一个历史节点的空白尾行");
        let remainder_y = inner.bottom() - 1;
        assert_eq!(buffer[(inner.x, remainder_y)].symbol(), " ");
        panel.mouse_focus(inner.x, remainder_y, true);
        assert_eq!(panel.selected_rev(), Some(100));

        panel.state.select(Some(20));
        panel.on_selection_changed();
        draw(&mut panel, 180, height);
        let offset = panel.state.offset();
        assert!(offset > 0);
        for line in 0..2 {
            panel.mouse_focus(inner.x, inner.y + line, true);
            assert_eq!(panel.state.selected(), Some(offset));
            assert_eq!(panel.selected_rev(), Some(100 - offset as u64));
        }
    }

    #[test]
    fn narrow_history_uses_full_width_and_keeps_path_selection_when_switching_panes() {
        let mut panel = long_history();
        let list = text(&draw(&mut panel, 60, 18));
        assert!(!list.contains("r10"));
        assert!(list.contains("完整的提交说明"));
        assert!(list.contains("Tab详情") && list.contains("Esc返回"));
        assert_eq!(panel.mouse_columns()[0].width, 58, "两侧各留一列外框");
        assert_eq!(panel.mouse_columns()[1], Rect::default());
        panel.handle_reading_key(key(KeyCode::Tab));
        draw(&mut panel, 60, 18);
        panel.handle_reading_key(key(KeyCode::Down));
        let selected = panel.selected_path().unwrap().clone();
        let position = (
            panel.detail_cursor,
            panel.detail_scroll,
            panel.detail_h_scroll,
        );
        assert_eq!(panel.mouse_columns()[1].width, 58, "详情使用外框内的完整宽度");
        panel.handle_reading_key(key(KeyCode::Esc));
        draw(&mut panel, 60, 18);
        panel.handle_reading_key(key(KeyCode::Tab));
        draw(&mut panel, 60, 18);
        assert_eq!(panel.selected_path().unwrap().path, selected.path);
        assert_eq!(
            (
                panel.detail_cursor,
                panel.detail_scroll,
                panel.detail_h_scroll
            ),
            position
        );
        assert_eq!(panel.selected_rev(), Some(10));
        for width in [0, 1, 12, 30] {
            for height in [0, 1, 3, 8] {
                draw(&mut panel, width, height);
            }
        }
    }
}
