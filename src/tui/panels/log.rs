//! 提交历史。
//!
//! `L` 打开工作副本历史，`l` 打开当前路径历史。列表里 Enter 看版本 diff（`-v` 才拿得到改动文件，
//! 所以延迟到选中时再取，避免第一次打开就跑全量 verbose）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{
        Borders, List, ListItem, ListState, Paragraph, ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use crate::domain::{LogEntry, LogPath};
use crate::tui::theme;
use crate::tui::keymap::{Context, KeyMap};
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

pub struct LogPanel {
    /// 完整列表（不过滤）。
    entries: Vec<LogEntry>,
    /// 与 entries 同步缓存，避免每次重绘都解析时间、查询系统时区。
    display_dates: Vec<String>,
    /// 过滤后可见的**下标**。搜索时用它，避免 clone 整个 Vec。
    visible: Vec<usize>,
    /// 本地过滤词（小写）。设置它会**真的过滤** visible。
    filter: Option<String>,
    /// 服务端搜索词。只用于标题显示，**不过滤**。
    ///
    /// 用 `svn log --search` 时结果已经是服务器筛过的，
    /// 再本地过滤一遍属于重复劳动，还可能因为大小写差异误杀。
    /// 但标题得让用户知道"当前看的是搜索结果"，所以单独记一个。
    server_search: Option<String>,
    /// None 为整个工作副本；路径范围同时显示在标题和空结果状态中。
    path: Option<String>,
    state: ListState,
    /// 选中版本的改动文件（懒加载）。
    detail: Option<Vec<LogPath>>,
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
    detail_width: usize,
    detail_dirty: bool,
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
            detail_width: 0,
            detail_dirty: true,
        }
    }

    /// 设置搜索词（None 或空串 = 不过滤）。
    ///
    /// 搜 message / 作者 / 版本号 —— 找某个提交时最常用这三个。
    pub fn set_filter(&mut self, f: Option<String>) {
        self.filter = f.map(|s| s.to_lowercase()).filter(|s| !s.is_empty());
        // 两者互斥：本地一过滤，服务端结果就不再是"当前视图"了
        if self.filter.is_some() {
            self.server_search = None;
        }
        self.rebuild_visible();
    }

    /// 标记"这批结果是服务端搜 `kw` 得来的"。
    /// 只影响标题，不过滤。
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
                format!(" {}    {}", date, entry.author),
                theme::Theme::dim(),
            )));
            lines.push(Line::from(""));
            lines.extend(entry.msg.lines().map(|line| Line::from(format!(" {line}"))));
            lines.push(Line::from(""));
            match &self.detail {
                Some(paths) if !paths.is_empty() => {
                    lines.push(Line::from(Span::styled(
                        format!(" 本次提交的全部改动文件（{}）", paths.len()),
                        theme::Theme::props(),
                    )));
                    self.detail_paths_start = Some(lines.len());
                    lines.extend(paths.iter().map(|path| {
                        colorize_path(&format!(" {} {}", path.action, path.path))
                    }));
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
        self.detail_width = lines.iter().map(Line::width).max().unwrap_or(0);
        self.detail_lines = lines;
        self.detail_dirty = false;
        if self.detail_focused && self.detail_cursor.is_none() {
            self.detail_cursor = self.detail_paths_start;
            self.reveal_detail_cursor();
        }
        self.clamp_detail_scroll();
    }

    fn render_detail(&mut self, f: &mut Frame, inner: Rect) {
        // 两条滚动条各占正文外的一行/列，避免覆盖路径或彼此的拇指。
        let (mut vertical, mut horizontal) = (false, false);
        for _ in 0..3 {
            let width = inner.width.saturating_sub(u16::from(vertical));
            let height = inner.height.saturating_sub(u16::from(horizontal));
            let next = (
                self.detail_lines.len() > height as usize && inner.width > 1,
                self.detail_width > width as usize && inner.height > 1,
            );
            if next == (vertical, horizontal) {
                break;
            }
            (vertical, horizontal) = next;
        }
        let body = Rect::new(
            inner.x,
            inner.y,
            inner.width.saturating_sub(u16::from(vertical)),
            inner.height.saturating_sub(u16::from(horizontal)),
        );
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
                let mut line = visible_line(line, self.detail_h_scroll, self.detail_view_width);
                if self.detail_focused && self.selected_path().is_some()
                    && self.detail_cursor == Some(self.detail_scroll + index) {
                    line = line.style(theme::Theme::selected());
                }
                line
            })
            .collect();
        f.render_widget(Paragraph::new(ratatui::text::Text::from(visible)), body);
        if vertical {
            let area = Rect::new(body.right(), body.y, 1, body.height);
            let mut state = ScrollbarState::new(
                self.detail_lines
                    .len()
                    .saturating_sub(self.detail_view_height)
                    + 1,
            )
            .position(self.detail_scroll)
            .viewport_content_length(self.detail_view_height);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                area,
                &mut state,
            );
        }
        if horizontal {
            let area = Rect::new(body.x, body.bottom(), body.width, 1);
            let mut state =
                ScrollbarState::new(self.detail_width.saturating_sub(self.detail_view_width) + 1)
                    .position(self.detail_h_scroll)
                    .viewport_content_length(self.detail_view_width);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::HorizontalBottom),
                area,
                &mut state,
            );
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap) {
        theme::clear_popup(f, area);
        self.ensure_detail();
        let context = if self.detail_focused { Context::LogDetails } else { Context::Log };
        let label = |id: &str| bindings.label_in(id, context).split(" / ").next().unwrap_or("未绑定").to_string();

        // 左栏固定 28 列：内容就是 "2026-05-12 pengjiecheng"，定宽，
        // 用百分比的话终端一宽就多余、一窄又挤。
        //   - 10 日期 + 1 空格 + 12 作者 = 23
        //   - +2 边框 + 1 滚动条 + 2 余量 = 28
        //
        // 作者给 12 是因为常见账号名就是这么长（`pengjiecheng`），
        // 之前 8 会截成 `pengjie...` —— 同一批人就分不清谁是谁了。
        //
        // 终端太窄时退回百分比：固定 28 列会把右栏挤没了，
        // 宁可左栏跟着缩。
        let left_w = if area.width >= 78 {
            28
        } else {
            (area.width / 3).max(16)
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left_w), Constraint::Min(20)])
            .split(area);

        // ── 左：提交列表
        let items: Vec<ListItem> = self
            .visible
            .iter()
            .filter_map(|&i| self.entries.get(i).map(|entry| (entry, &self.display_dates[i])))
            .map(|(e, date)| {
                // 只显示 日期 + 提交人。
                //
                // message 已移到右上块完整显示 —— 列表里塞它也放不下几个字，
                // 而右栏按上下分块后有整块空间，多行都能看完。
                // 这里只剩两列定宽内容，所以左栏可以用**固定宽度**（见下）。
                ListItem::new(Line::from(vec![
                    // 日期用白色，不能用 dim()：
                    // 高亮行是 bg(DarkGray)，dim 的前景色也是 DarkGray，
                    // 深灰叠深灰 = 选中行上日期直接消失。
                    Span::styled(
                        date.get(..10).unwrap_or(date).to_string(),
                        theme::Theme::body(),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("{:<12}", truncate(&e.author, 12)),
                        theme::Theme::author(),
                    ),
                ]))
            })
            .collect();

        let scope = self.path.as_deref().unwrap_or("整个工作副本");
        let title = match (&self.filter, &self.server_search) {
            (Some(f), _) => format!(" 提交历史（搜索：{}，{} 条）", f, self.visible.len()),
            (None, Some(kw)) => {
                format!(" 提交历史（搜索：{}，{} 条）", kw, self.entries.len())
            }
            (None, None) => format!(" 提交历史（{} 条）", self.entries.len()),
        };
        // 基准版本要看得见：不然按 D 时用户不知道自己在跟谁比。
        let title = match self.mark {
            Some(m) => format!("{title} · 基准 r{m}，按 {} 与当前版本对比", label("history.compare")),
            None => title,
        };
        let revert_hint = if self.path.is_some() {
            String::new()
        } else {
            format!(" | {} 回退到此版本", label("history.revert"))
        };
        // 路径和操作提示放在宽详情栏，避免被固定 28 列的列表截断。
        let shortcuts = if self.detail_focused {
            format!(" {} 文件 diff · {}/{} 选择/滚动 · {}/{} 翻页 · {}/{} 首尾 · {}/{} 横移 · {}/Esc 返回列表 ",
                label("navigation.open"),
                label("navigation.up"), label("navigation.down"), label("navigation.page_up"), label("navigation.page_down"),
                label("navigation.home"), label("navigation.end"), label("navigation.left"), label("navigation.right"),
                label("navigation.focus_next"))
        } else {
            format!(" {} 详情 | {}/{} 选版本 | {} 改动 | {} 基准 | {} 对比{revert_hint} | {} 刷新 | {} 搜索 | {} 更早 | Esc 返回 ",
                label("navigation.focus_next"), label("navigation.up"), label("navigation.down"), label("navigation.open"),
                label("history.mark"), label("history.compare"), label("refresh"), label("search"), label("history.more"))
        };
        let list_block = theme::block()
            .borders(Borders::ALL)
            .title(theme::focus_title(title, !self.detail_focused))
            .border_style(if self.detail_focused {
                theme::Theme::border()
            } else {
                theme::Theme::border_active()
            });

        let list = List::new(items)
            .block(list_block)
            .highlight_style(theme::Theme::selected());

        f.render_stateful_widget(list, cols[0], &mut self.state);

        // 滚动条：不加的话长列表根本看不出有多少条
        if self.visible.len() as u16 > cols[0].height.saturating_sub(2) {
            let mut sb = ScrollbarState::new(self.visible.len())
                .position(self.state.selected().unwrap_or(0));
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                cols[0],
                &mut sb,
            );
        }

        // ── 右：选中版本的详情
        // 搜不到时明确提示，别让人以为界面坏了
        if self.visible.is_empty() {
            let block = theme::block()
                .borders(Borders::ALL)
                .title(theme::focus_title(
                    format!("{scope} · 提交历史"),
                    self.detail_focused,
                ))
                .title_bottom(Line::from(shortcuts).alignment(Alignment::Right))
                .border_style(if self.detail_focused {
                    theme::Theme::border_active()
                } else {
                    theme::Theme::border()
                });
            let inner = block.inner(cols[1]);
            f.render_widget(block, cols[1]);
            f.render_widget(
                theme::empty_state("没有匹配的提交", &["按 / 换个关键词；按 R 刷新"]),
                inner,
            );
            return;
        }

        // ── 右栏内容：本地信息立即渲染，联网部分作为补充
        //
        // 之前右栏只有"改动文件"，必须等 `svn log -r N -v` 回来才有内容，
        // 移动光标时一路白屏 —— 大仓库上就是"卡"。
        // 现在改成：author / 日期 / 完整 message 全部来自**本地已有数据**，
        // 选中即出，零延迟；改动文件异步加载完再追加到下面。
        let sel = self
            .state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.entries.get(i));

        // 版本号移到标题：左列不显示了，但看详情时要能看到是哪个版本
        let title = match sel {
            Some(e) => format!(" {scope} · r{} · {} ", e.revision, truncate(&e.author, 12)),
            None => format!(" {scope} · 详情 "),
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(theme::focus_title(title, self.detail_focused))
            .title_bottom(Line::from(shortcuts).alignment(Alignment::Right))
            .border_style(if self.detail_focused {
                theme::Theme::border_active()
            } else {
                theme::Theme::border()
            });

        let inner = block.inner(cols[1]);
        f.render_widget(block, cols[1]);
        self.render_detail(f, inner);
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

/// `-v` 输出形如 `   M /trunk/src/a.txt`，按动作字母着色。
fn colorize_path(l: &str) -> Line<'static> {
    let t = l.trim_start();
    let style = match t.chars().next() {
        Some('A') => theme::Theme::added(),
        Some('D') => theme::Theme::deleted(),
        Some('M') => theme::Theme::modified(),
        Some('R') => theme::Theme::structural(),
        _ => theme::Theme::dim(),
    };
    Line::from(Span::styled(l.to_string(), style))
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

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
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
                .map(|index| LogPath::new('M', format!("/trunk/{}尾部{index:03}.sql", "中文目录/".repeat(12))))
                .collect(),
        );
        panel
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
}
