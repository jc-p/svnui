//! 右侧预览面板。
//!
//! 先按类型及大小分流：图片独立绘制，压缩包/大文件显示提示；普通文本按状态预览：
//!
//! | 选中 | 显示 |
//! |---|---|
//! | 目录 | 子项统计 + 状态汇总 |
//! | 有改动（M/A/D/R/C/T/!） | 彩色 diff |
//! | 未版本化（?） | 文件内容 + 顶部提示 |
//! | 干净文件 | 文件内容 |
//!
//! 干净文件也能预览很重要：浏览代码时不用为了看一眼内容就退出。
//!
//! 同一类型既用于右栏内嵌（`render_pane`），也用于全屏弹框（`render`）。

mod syntax;

use crate::tui::image_support::ImageSupport;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, ScrollbarOrientation},
    Frame,
};
use ratatui_image::{protocol::StatefulProtocol, StatefulImage};

use crate::tui::keymap::{Context, KeyMap};
use crate::tui::search_bar::{SearchBar, SearchLayout};
use crate::tui::{icons, theme};

/// 预览内容从哪来。影响标题措辞和是否需要"先 add"这类提示。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Diff,
    File,
    Notice,
    Image,
    /// `svn blame`：每行最后一个改动者。
    Blame,
}

impl Kind {
    fn icon(self) -> &'static str {
        match self {
            Self::Diff => icons::DIFF,
            Self::File => icons::PREVIEW,
            Self::Notice => icons::INFO,
            Self::Image => icons::IMAGE,
            Self::Blame => icons::COMMIT,
        }
    }
}

#[cfg(test)]
use ratatui::text::Text;
use tui_components::diff::{DiffDocument, DiffLimits, DiffStyle};
pub use tui_components::reader::BarHit;
pub(crate) use tui_components::reader::ReadingState;
use tui_components::reader::{
    ReaderAction, ReaderLimits, ReaderLine, ReaderStyle, ReaderView, TextReader,
};
#[cfg(test)]
use tui_components::reader::{MAX_SEARCH_CHARS, MAX_SEARCH_MATCHES};

/// 内容生成、业务提示和图片仍属于宿主，阅读状态及文本绘制交给组件。
pub struct PreviewPanel {
    kind: Kind,
    title: String,
    reader: TextReader,
    banner: Option<String>,
    image: Option<StatefulProtocol>,
    search_layout: SearchLayout,
}

/// 宿主文件与变更预览的预算保持 5000 行。
const MAX_LINES: usize = 5000;

impl PreviewPanel {
    pub fn diff(title: impl Into<String>, raw: &str) -> Self {
        let document = DiffDocument::with_limits(
            raw,
            diff_style(),
            DiffLimits {
                max_lines: MAX_LINES,
            },
        );
        let mut lines = document.into_lines();
        // 只在建立预览时染行底色；保留正文、文件头和行内差异强调。
        for line in &mut lines {
            if let Some(first) = line.spans.first() {
                if !first.content.starts_with("+++") && !first.content.starts_with("---") {
                    if let Some(sign) = first.content.chars().next() {
                        line.style = line.style.patch(theme::Theme::diff_row(sign));
                    }
                }
            }
        }
        Self::with_lines(Kind::Diff, title, lines, None)
    }

    pub(crate) fn diff_with_limits(
        title: impl Into<String>,
        raw: &str,
        stdout_truncated: bool,
        stderr_truncated: bool,
    ) -> Self {
        let mut panel = Self::diff(title, raw);
        let lines_truncated = raw.lines().nth(MAX_LINES).is_some();
        if stdout_truncated || lines_truncated {
            panel.banner = Some(format!(
                "预览已截断 · 最多显示 {MAX_LINES} 行 · 返回文件树后按 E 编辑或 o 系统打开查看完整文件"
            ));
        } else if stderr_truncated {
            panel.banner = Some("SVN 诊断输出已截断 · diff 正文完整".into());
        }
        panel
    }

    pub fn file(title: impl Into<String>, content: &str) -> Self {
        Self::file_inner(title, content, None)
    }

    pub(crate) fn file_at_path(
        title: impl Into<String>,
        content: &str,
        path: &std::path::Path,
    ) -> Self {
        Self::file_inner(title, content, Some(path))
    }

    fn file_inner(title: impl Into<String>, content: &str, path: Option<&std::path::Path>) -> Self {
        let total = content.lines().count();
        let source = path
            .and_then(|path| syntax::highlight(path, content, MAX_LINES))
            .unwrap_or_else(|| {
                content
                    .lines()
                    .take(MAX_LINES)
                    .map(|line| Line::from(line.replace('\t', "    ")))
                    .collect()
            });
        let lines: Vec<Line<'static>> = source
            .into_iter()
            .enumerate()
            .map(|(i, mut line)| {
                line.spans.insert(
                    0,
                    Span::styled(format!("{:>5} ", i + 1), theme::Theme::dim()),
                );
                line
            })
            .collect();

        let banner = if total > MAX_LINES {
            Some(format!(" 只显示前 {} 行（共 {} 行）", MAX_LINES, total))
        } else {
            None
        };
        Self::with_lines(Kind::File, title, lines, banner)
    }

    pub fn notice(title: impl Into<String>, msg: impl Into<String>) -> Self {
        Self::with_lines(
            Kind::Notice,
            title,
            vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("  {}", msg.into()),
                    theme::Theme::dim(),
                )),
            ],
            None,
        )
    }

    pub(crate) fn image(
        title: impl Into<String>,
        pixels: image::DynamicImage,
        bytes: u64,
        picker: &ImageSupport,
    ) -> Self {
        let (width, height) = (pixels.width(), pixels.height());
        let mut panel = Self::with_lines(
            Kind::Image,
            title,
            Vec::new(),
            Some(format!("{width} × {height} · {bytes} 字节 · 自动适应窗口")),
        );
        let pixels = if width > 1600 || height > 1600 {
            pixels.thumbnail(1600, 1600)
        } else {
            pixels
        };
        panel.image = Some(picker.new_resize_protocol(pixels));
        panel
    }

    pub fn file_with_banner(
        title: impl Into<String>,
        content: &str,
        banner: impl Into<String>,
    ) -> Self {
        Self::file(title, content).with_banner(banner)
    }

    pub(crate) fn with_banner(mut self, banner: impl Into<String>) -> Self {
        self.banner = Some(banner.into());
        self
    }

    #[cfg(test)]
    pub(crate) fn lines_text(&self) -> Vec<String> {
        self.reader
            .lines()
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|sp| sp.content.clone())
                    .collect::<String>()
            })
            .collect()
    }

    pub fn blame(title: impl Into<String>, content: &str) -> Self {
        let total = content.lines().count();
        let lines: Vec<Line<'static>> = content
            .lines()
            .take(MAX_LINES)
            .map(|l| {
                // svn blame 的前两列是右对齐的定宽字段，但不能假设宽度：
                // 作者名长度不同时列宽会变，用 split_whitespace 拆更稳。
                let mut it = l.splitn(3, char::is_whitespace);
                let rev = it.next().unwrap_or("").to_string();
                let author = it.next().unwrap_or("").to_string();
                let rest = it
                    .next()
                    .unwrap_or("")
                    .trim_start_matches(|c: char| c.is_whitespace());
                let spans = vec![
                    Span::styled(format!("{rev:>6} "), theme::Theme::dim()),
                    Span::styled(format!("{author:<12} "), theme::Theme::author()),
                    Span::raw(rest.replace('\t', "    ")),
                ];
                Line::from(spans)
            })
            .collect();
        let banner = if total > MAX_LINES {
            Some(format!(" 只显示前 {} 行（共 {} 行）", MAX_LINES, total))
        } else {
            None
        };
        Self::with_lines(Kind::Blame, title, lines, banner)
    }

    /// 接收现成样式行；内容解释仍由调用方负责。
    pub fn with_lines(
        kind: Kind,
        title: impl Into<String>,
        lines: Vec<Line<'static>>,
        banner: Option<String>,
    ) -> Self {
        let anchors = if kind == Kind::Diff {
            lines
                .iter()
                .take(tui_components::reader::MAX_LAYOUT_LINES)
                .enumerate()
                .filter_map(|(index, line)| {
                    let first = line.spans.first()?.content.as_ref();
                    (first.starts_with("@@") || first.starts_with("##")).then_some(index as u16)
                })
                .collect()
        } else {
            Vec::new()
        };
        let rows = lines
            .into_iter()
            .map(|line| {
                // 保留既有文件行号规则，组件只接收显式前置 span，不识别业务种类。
                let prefix = usize::from(
                    kind == Kind::File
                        && line.spans.len() >= 2
                        && line.spans[0].content.trim().parse::<usize>().is_ok(),
                );
                ReaderLine::new(line).with_search_prefix(prefix)
            })
            .collect();
        let mut reader = TextReader::with_rows(rows, ReaderLimits::default());
        reader.set_anchors(anchors);
        let banner = if reader.content_truncated() {
            let notice = format!("阅读范围受限 · 最多显示 {} 行", reader.limits().max_lines);
            Some(match banner {
                Some(existing) => format!("{existing} · {notice}"),
                None => notice,
            })
        } else {
            banner
        };
        Self {
            kind,
            title: title.into(),
            reader,
            banner,
            image: None,
            search_layout: SearchLayout::default(),
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn is_empty(&self) -> bool {
        self.reader.is_empty() && self.image.is_none()
    }
    pub(crate) fn reading_state(&self) -> ReadingState {
        self.reader.reading_state()
    }
    pub(crate) fn restore_reading_state(&mut self, state: &ReadingState) {
        self.reader.restore_reading_state(state);
    }
    pub(crate) fn is_searching(&self) -> bool {
        self.reader.is_searching()
    }
    pub(crate) fn append_search_text(&mut self, text: &str) -> bool {
        self.reader.append_search_text(text)
    }

    /// 输入态先消费按键；业务键位与允许搜索的内容种类仍由宿主决定。
    pub(crate) fn handle_reading_key(&mut self, key: KeyEvent) -> bool {
        if self.reader.is_searching() {
            match key.code {
                KeyCode::Esc => {
                    self.reader.handle_action(ReaderAction::CancelSearch);
                }
                KeyCode::Enter => {
                    self.reader.handle_action(ReaderAction::ConfirmSearch);
                }
                KeyCode::Backspace => {
                    self.reader.handle_action(ReaderAction::Backspace);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.reader.handle_action(ReaderAction::ClearSearch);
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !ch.is_control() =>
                {
                    self.reader.append_search_text(ch.encode_utf8(&mut [0; 4]));
                }
                _ => {}
            }
            return true;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || !matches!(self.kind, Kind::File | Kind::Diff | Kind::Blame)
        {
            return false;
        }
        let action = match key.code {
            KeyCode::Char('/') => ReaderAction::BeginSearch,
            KeyCode::Char('n') => ReaderAction::NextMatch,
            KeyCode::Char('N') => ReaderAction::PreviousMatch,
            KeyCode::Char(']') if self.kind == Kind::Diff => ReaderAction::NextAnchor,
            KeyCode::Char('[') if self.kind == Kind::Diff => ReaderAction::PreviousAnchor,
            _ => return false,
        };
        self.reader.handle_action(action)
    }

    fn search_count(&self) -> String {
        let search = self.reader.search_status();
        format!(
            "{}/{}{} 处",
            search.current.map_or(0, |index| index + 1),
            search.count,
            if search.truncated { "+" } else { "" }
        )
    }

    pub(crate) fn search_layout(&self) -> SearchLayout {
        self.search_layout
    }

    pub(crate) fn clear_search(&mut self) {
        if !self.reader.is_searching() {
            self.reader.handle_action(ReaderAction::BeginSearch);
        }
        self.reader.handle_action(ReaderAction::ClearSearch);
    }

    #[cfg(test)]
    fn highlighted_line(&self, index: usize) -> Line<'static> {
        self.reader
            .highlighted_line(index, reader_style())
            .expect("valid test line")
    }

    // 保留既有调用接口，避免按键映射和鼠标控制与组件迁移耦合。
    pub fn scroll_down(&mut self, n: u16) {
        self.reader.scroll_down(n);
    }
    pub fn scroll_up(&mut self, n: u16) {
        self.reader.scroll_up(n);
    }
    pub fn scroll_top(&mut self) {
        self.reader.scroll_top();
    }
    pub fn scroll_right(&mut self, n: u16) {
        self.reader.scroll_right(n);
    }
    pub fn scroll_left(&mut self, n: u16) {
        self.reader.scroll_left(n);
    }
    pub fn scroll_home(&mut self) {
        self.reader.scroll_home();
    }
    pub fn page_step(&self) -> u16 {
        self.reader.page_step()
    }
    pub fn vertical_page_step(&self) -> u16 {
        self.reader.vertical_page_step()
    }
    pub fn max_scroll_v(&self) -> u16 {
        self.reader.max_scroll_v()
    }
    pub fn hit_bar(&self, x: u16, y: u16) -> Option<BarHit> {
        self.reader.hit_bar(x, y)
    }
    pub fn drag_v(&mut self, y: u16) {
        self.reader.drag_v(y);
    }
    pub fn drag_h(&mut self, x: u16) {
        self.reader.drag_h(x);
    }

    pub fn render_pane(&mut self, f: &mut Frame, area: Rect, focused: bool) {
        self.render_pane_with_bindings(f, area, focused, &KeyMap::default());
    }

    pub(crate) fn render_pane_with_bindings(
        &mut self,
        f: &mut Frame,
        area: Rect,
        focused: bool,
        bindings: &KeyMap,
    ) {
        let label = match self.kind {
            Kind::Diff => "改动",
            Kind::File => "预览",
            Kind::Notice => "信息",
            Kind::Image => "图片",
            Kind::Blame => "逐行追溯",
        };
        // 保留焦点图标的独立色阶，不能 format! 成字符串后丢掉 Span 样式。
        let mut title = theme::focus_title(format!("{} {label}", self.kind.icon()), focused);
        title.spans.push(Span::styled(
            format!("· {} ", self.title),
            if focused {
                theme::Theme::title()
            } else {
                theme::Theme::dim()
            },
        ));
        let block = theme::block()
            .borders(Borders::ALL)
            .title(title)
            .title_bottom(if self.reader.is_searching() {
                String::new()
            } else {
                let focus = bindings.label_in("navigation.focus_next", Context::Preview);
                if focused {
                    let search = bindings.label_in("search", Context::Preview);
                    let hunks = if self.kind == Kind::Diff {
                        format!(
                            " · {}/{} 改动块",
                            bindings.label_in("preview.previous_hunk", Context::Preview),
                            bindings.label_in("preview.next_hunk", Context::Preview)
                        )
                    } else {
                        String::new()
                    };
                    format!(" 预览操作 · {search} 搜索{hunks} · {focus}/Esc 返回文件树 ")
                } else {
                    format!(" {focus} 激活预览 ")
                }
            })
            .border_style(if focused {
                theme::Theme::border_active()
            } else {
                theme::Theme::border()
            });
        self.paint(f, area, block, bindings, Context::Preview);
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default(), Context::Diff);
    }

    pub(crate) fn render_with_bindings(
        &mut self,
        f: &mut Frame,
        area: Rect,
        bindings: &KeyMap,
        context: Context,
    ) {
        if context == Context::Diff {
            theme::clear_popup(f, area);
        } else {
            theme::clear(f, area);
        }

        let name = match self.kind {
            Kind::Diff => "差异对比",
            Kind::File => "文件预览",
            Kind::Notice => "通知",
            Kind::Image => "图片预览",
            Kind::Blame => "逐行追溯",
        };
        let block = crate::tui::dialog::Dialog::new(format!("{} {name}", self.kind.icon()))
            .context(&self.title)
            .block(area)
            .title_bottom(if self.reader.is_searching() {
                Line::from("")
            } else if self.image.is_some() {
                Line::from(" 图片 · 自动适应窗口 · Esc 返回 ")
            } else if self.reader.is_empty() {
                Line::from(" （无内容）").alignment(Alignment::Center)
            } else {
                Line::from(format!(
                    " {} 行 | {} 搜索 | {}/{} 滚动 | {}/{} 翻页 | {}/{} 横移 ",
                    self.reader.lines().len(),
                    bindings.label_in("search", context),
                    bindings.label_in("navigation.up", context),
                    bindings.label_in("navigation.down", context),
                    bindings.label_in("navigation.page_up", context),
                    bindings.label_in("navigation.page_down", context),
                    bindings.label_in("navigation.left", context),
                    bindings.label_in("navigation.right", context)
                ))
                .alignment(Alignment::Right)
            });

        self.paint(f, area, block, bindings, context);
    }

    fn paint(
        &mut self,
        f: &mut Frame,
        area: Rect,
        block: Block<'_>,
        bindings: &KeyMap,
        context: Context,
    ) {
        let mut inner = block.inner(area);
        f.render_widget(block, area);
        self.search_layout = SearchLayout::default();
        let search = self.reader.search_status();
        if self.image.is_none() && (search.editing || !search.query.is_empty()) {
            let count = self.search_count();
            let hint = if search.editing {
                "Enter 确认 · Esc 取消".to_owned()
            } else {
                format!(
                    "{} 下一处 · {} 上一处",
                    bindings
                        .label_in("preview.next_match", context)
                        .split(" / ")
                        .next()
                        .unwrap_or("未绑定"),
                    bindings
                        .label_in("preview.previous_match", context)
                        .split(" / ")
                        .next()
                        .unwrap_or("未绑定")
                )
            };
            self.search_layout = SearchBar {
                label: "查找正文",
                query: search.query,
                placeholder: "当前正文中的文本",
                count: &count,
                scope: "当前正文 · 区分大小写 · 不含行号",
                hint: &hint,
                editing: search.editing,
            }
            .render(f, inner);
            inner = self.search_layout.body;
        }

        // 有横幅就把内容区切出一行的位置给它
        let body_area = match &self.banner {
            Some(b) if inner.height >= 2 => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Min(1)])
                    .split(inner);
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(b.as_str(), theme::Theme::props()))),
                    chunks[0],
                );
                chunks[1]
            }
            _ => inner,
        };

        if let Some(image) = self.image.as_mut() {
            self.reader.layout(body_area);
            f.render_stateful_widget(StatefulImage::default(), body_area, image);
            if let Some(Err(error)) = image.last_encoding_result() {
                self.image = None;
                self.kind = Kind::Notice;
                self.banner = None;
                self.reader
                    .replace_lines(vec![Line::from(format!("无法绘制图片：{error}"))]);
                theme::clear(f, body_area);
                f.render_widget(Paragraph::new(self.reader.lines().to_vec()), body_area);
            }
            return;
        }

        self.reader.render(
            f,
            body_area,
            ReaderView {
                style: reader_style(),
                vertical_scrollbar: theme::scrollbar(ScrollbarOrientation::VerticalRight),
                horizontal_scrollbar: theme::scrollbar(ScrollbarOrientation::HorizontalBottom),
            },
        );
    }
}

fn reader_style() -> ReaderStyle {
    ReaderStyle {
        anchor: theme::Theme::cursor_row(true),
        current_match: theme::Theme::selected()
            .remove_modifier(Modifier::REVERSED)
            .add_modifier(Modifier::UNDERLINED),
        other_match: Style::default().add_modifier(Modifier::UNDERLINED),
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;

    #[test]
    fn property_block_navigation_remains_a_host_extension() {
        let mut panel = PreviewPanel::diff("properties", "Property changes on: file\n______\n## -1 +1 ##\n-old\n+new\n## -4 +4 ##\n-before\n+after");
        assert!(key(&mut panel, KeyCode::Char(']')));
        assert_eq!(panel.reader.current_anchor(), Some(2));
        assert!(key(&mut panel, KeyCode::Char(']')));
        assert_eq!(panel.reader.current_anchor(), Some(5));
        assert!(key(&mut panel, KeyCode::Char('[')));
        assert_eq!(panel.reader.current_anchor(), Some(2));
    }

    #[test]
    fn styled_line_limit_keeps_existing_banner_and_reports_truncation() {
        let lines = (0..=tui_components::reader::MAX_LAYOUT_LINES)
            .map(|_| Line::from("trace row"))
            .collect();
        let panel = PreviewPanel::with_lines(Kind::Notice, "trace", lines, Some("原有提示".into()));
        assert_eq!(
            panel.reader.lines().len(),
            tui_components::reader::MAX_LAYOUT_LINES
        );
        let banner = panel.banner.unwrap();
        assert!(banner.contains("原有提示"));
        assert!(banner.contains("阅读范围受限"));
    }

    fn key(panel: &mut PreviewPanel, code: KeyCode) -> bool {
        panel.handle_reading_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn search(panel: &mut PreviewPanel, query: &str) {
        assert!(key(panel, KeyCode::Char('/')));
        assert!(panel.append_search_text(query));
        assert!(key(panel, KeyCode::Enter));
    }

    #[test]
    fn unicode_search_visits_every_occurrence_and_wraps_both_ways() {
        let mut panel = PreviewPanel::diff("中文", "+中文 中文\n-中文\n unchanged");
        search(&mut panel, "中文");
        assert_eq!(panel.reader.search_status().count, 3);
        assert_eq!(panel.reader.search_status().current, Some(0));
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!(panel.reader.search_status().current, Some(1));
        assert_eq!(panel.reader.search_status().current_hit.unwrap().column, 6);
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!(
            (
                panel.reader.search_status().current,
                panel.reader.vertical_offset()
            ),
            (Some(2), 1)
        );
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!(panel.reader.search_status().current, Some(0));
        key(&mut panel, KeyCode::Char('N'));
        assert_eq!(panel.reader.search_status().current, Some(2));
    }

    #[test]
    fn highlighting_preserves_diff_colors_and_original_text() {
        let mut panel = PreviewPanel::diff("colors", "+中文 中文\n-中文");
        search(&mut panel, "中文");
        let added = panel.highlighted_line(0);
        let removed = panel.highlighted_line(1);
        assert_eq!(added.to_string(), "+中文 中文");
        assert_eq!(removed.to_string(), "-中文");
        assert!(added
            .spans
            .iter()
            .all(|span| span.style.fg == theme::Theme::added().fg));
        assert!(removed
            .spans
            .iter()
            .all(|span| span.style.fg == theme::Theme::deleted().fg));
        assert!(added
            .spans
            .iter()
            .any(|span| span.content == "中文"
                && span.style.add_modifier.contains(Modifier::UNDERLINED)));
    }

    #[test]
    fn search_does_not_match_generated_file_line_numbers() {
        let mut panel = PreviewPanel::file("lines", "alpha\nbeta\n");
        search(&mut panel, "1");
        assert!((panel.reader.search_status().count == 0));
        assert!(panel.search_count().contains("0/0"));
        key(&mut panel, KeyCode::Char('n'));
        key(&mut panel, KeyCode::Char('N'));
        assert_eq!(panel.reader.vertical_offset(), 0);
    }

    #[test]
    fn cancelling_search_restores_query_and_both_scroll_offsets() {
        let mut panel = PreviewPanel::diff("cancel", "+first\n+second\n+first");
        search(&mut panel, "first");
        key(&mut panel, KeyCode::Char('n'));
        panel.reader.scroll_to(panel.reader.vertical_offset(), 4);
        key(&mut panel, KeyCode::Char('/'));
        panel.append_search_text("second");
        assert_eq!(panel.reader.vertical_offset(), 1);
        assert!(key(&mut panel, KeyCode::Char('q')), "q 应作为搜索文本消费");
        key(&mut panel, KeyCode::Esc);
        assert!(!panel.is_searching());
        assert_eq!(panel.reader.search_status().query, "first");
        assert_eq!(panel.reader.search_status().current, Some(1));
        assert_eq!(
            (
                panel.reader.vertical_offset(),
                panel.reader.horizontal_offset()
            ),
            (2, 4)
        );
    }

    #[test]
    fn restoring_after_refresh_rebuilds_matches_without_retaining_content() {
        let mut original = PreviewPanel::file("file", "alpha\nbeta beta\ngamma");
        search(&mut original, "beta");
        key(&mut original, KeyCode::Char('n'));
        original
            .reader
            .scroll_to(original.reader.vertical_offset(), 2);
        let state = original.reading_state();
        let mut refreshed = PreviewPanel::file("file", "changed\nbeta beta\nmore");
        refreshed.restore_reading_state(&state);
        assert_eq!(refreshed.reader.search_status().count, 2);
        assert_eq!(refreshed.reader.search_status().current, Some(1));
        assert_eq!(
            (
                refreshed.reader.vertical_offset(),
                refreshed.reader.horizontal_offset()
            ),
            (1, 2)
        );
        let mut shorter = PreviewPanel::file("file", "empty");
        shorter.restore_reading_state(&state);
        assert_eq!(shorter.reader.vertical_offset(), 0);
        assert!((shorter.reader.search_status().count == 0));
        assert_eq!(shorter.reader.search_status().current, None);
    }

    #[test]
    fn hunk_navigation_skips_headers_and_stops_at_boundaries() {
        let mut panel = PreviewPanel::diff(
            "diff",
            "--- old\n+++ new\n@@ -1 +1 @@\n-old\n+new\n@@ -8 +8 @@\n-more\n+other",
        );
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.reader.vertical_offset(), 0);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.reader.vertical_offset(), 2);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.reader.vertical_offset(), 5);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.reader.vertical_offset(), 5);
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.reader.vertical_offset(), 2);
        // 一屏能容纳全文时 paint 会把 scroll 夹到 0，导航仍须继续到下一块。
        panel.reader.layout(Rect::new(0, 0, 80, 20));
        assert_eq!(panel.reader.vertical_offset(), 0);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.reader.current_anchor(), Some(5));
        panel.reader.layout(Rect::new(0, 0, 80, 20));
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.reader.current_anchor(), Some(2));
        let mut file = PreviewPanel::file("file", "@@ ordinary text");
        assert!(!key(&mut file, KeyCode::Char(']')));
    }

    #[test]
    fn search_limits_bound_input_and_match_storage() {
        let mut panel = PreviewPanel::diff("bounded", &"+a".repeat(MAX_SEARCH_MATCHES + 1));
        search(&mut panel, "a");
        assert_eq!(panel.reader.search_status().count, MAX_SEARCH_MATCHES);
        assert!(panel.reader.search_status().truncated);
        assert!(panel.search_count().contains('+'));
        key(&mut panel, KeyCode::Char('/'));
        panel.append_search_text(&format!("{}\n\r\t", "中".repeat(MAX_SEARCH_CHARS + 20)));
        assert_eq!(
            panel.reader.search_status().query.chars().count(),
            MAX_SEARCH_CHARS
        );
        key(&mut panel, KeyCode::Backspace);
        assert_eq!(
            panel.reader.search_status().query.chars().count(),
            MAX_SEARCH_CHARS - 1
        );
    }
}

#[cfg(test)]
mod scrollbar_tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    fn draw(panel: &mut PreviewPanel, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| panel.render_pane(f, f.area(), true))
            .unwrap()
            .buffer
            .clone()
    }

    #[test]
    fn viewport_slicing_matches_full_paragraph_with_chinese_and_long_lines() {
        let raw = (0..100)
            .map(|i| format!("+第{i:03}行：中文与很长的内容{}", "x".repeat(80)))
            .collect::<Vec<_>>()
            .join("\n");
        let mut panel = PreviewPanel::diff("viewport", &raw);
        for (v, h, width, height) in [
            (0, 0, 40, 12),
            (30, 7, 40, 12),
            (99, 90, 24, 6),
            (70, 2, 60, 20),
        ] {
            panel.reader.scroll_to(v, h);
            let actual = draw(&mut panel, width, height);
            let area = Rect::new(
                1,
                1,
                panel.reader.layout_info().content.width,
                panel.reader.layout_info().content.height,
            );
            let mut expected = Buffer::empty(Rect::new(0, 0, width, height));
            ratatui::widgets::Widget::render(
                Paragraph::new(Text::from(panel.reader.lines().to_vec())).scroll((
                    panel.reader.vertical_offset(),
                    panel.reader.horizontal_offset(),
                )),
                area,
                &mut expected,
            );
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    assert_eq!(
                        actual[(x, y)].symbol(),
                        expected[(x, y)].symbol(),
                        "at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn preview_diff_limits_are_visible_without_changing_patch_lines() {
        let raw = "+original patch line\n";
        for (stdout_cut, stderr_cut, expected) in
            [(true, false, "预览已截断"), (false, true, "诊断输出已截断")]
        {
            let panel = PreviewPanel::diff_with_limits("file", raw, stdout_cut, stderr_cut);
            assert!(panel.banner.as_deref().unwrap().contains(expected));
            if stdout_cut {
                assert!(panel
                    .banner
                    .as_deref()
                    .unwrap()
                    .contains("返回文件树后按 E"));
            }
            assert_eq!(panel.reader.lines()[0].to_string(), "+original patch line");
        }
        assert!(PreviewPanel::diff_with_limits("file", raw, false, false)
            .banner
            .is_none());
        let exact = "+line\n".repeat(MAX_LINES);
        assert!(PreviewPanel::diff_with_limits("file", &exact, false, false)
            .banner
            .is_none());
        let over = format!("{exact}+one more\n");
        let panel = PreviewPanel::diff_with_limits("file", &over, false, false);
        assert_eq!(panel.reader.lines().len(), MAX_LINES);
        assert!(panel.banner.unwrap().contains("预览已截断"));
    }

    #[test]
    fn scrollbars_have_neutral_styles_and_do_not_cover_content() {
        let raw = (0..20)
            .map(|i| format!("+line{i:02}-{}-tail{i:02}\n", "x".repeat(30)))
            .collect::<String>();
        let mut panel = PreviewPanel::diff("changes.txt", &raw);
        let buffer = draw(&mut panel, 24, 10);
        for y in panel.reader.layout_info().vertical_track.y
            ..panel.reader.layout_info().vertical_track.bottom()
        {
            let cell = &buffer[(panel.reader.layout_info().vertical_track.x, y)];
            assert!(matches!(cell.symbol(), "│" | "┃"));
            assert!([theme::Theme::text().fg, theme::Theme::border().fg].contains(&Some(cell.fg)));
            assert_eq!(Some(cell.bg), theme::Theme::base().bg);
        }
        for x in panel.reader.layout_info().horizontal_track.x
            ..panel.reader.layout_info().horizontal_track.right()
        {
            let cell = &buffer[(x, panel.reader.layout_info().horizontal_track.y)];
            assert!(matches!(cell.symbol(), "─" | "━"));
            assert!([theme::Theme::text().fg, theme::Theme::border().fg].contains(&Some(cell.fg)));
            assert_eq!(Some(cell.bg), theme::Theme::base().bg);
        }
        assert_eq!(buffer[(1, 1)].symbol(), "+");
        assert_eq!(Some(buffer[(1, 1)].fg), theme::Theme::added().fg);
        assert_eq!(
            buffer[(
                panel.reader.layout_info().vertical_track.x,
                panel.reader.layout_info().vertical_track.y
            )]
                .symbol(),
            "┃"
        );
        assert_eq!(
            buffer[(
                panel.reader.layout_info().horizontal_track.x,
                panel.reader.layout_info().horizontal_track.y
            )]
                .symbol(),
            "━"
        );
        let corner = (
            panel.reader.layout_info().vertical_track.x,
            panel.reader.layout_info().horizontal_track.y,
        );
        assert_eq!(buffer[corner].symbol(), " ");
        assert_eq!(panel.hit_bar(corner.0, corner.1), None);

        panel.scroll_down(u16::MAX);
        panel.scroll_right(u16::MAX);
        let buffer = draw(&mut panel, 24, 10);
        assert_eq!(
            buffer[(
                panel.reader.layout_info().vertical_track.x,
                panel.reader.layout_info().vertical_track.bottom() - 1
            )]
                .symbol(),
            "┃"
        );
        assert_eq!(
            buffer[(
                panel.reader.layout_info().horizontal_track.right() - 1,
                panel.reader.layout_info().horizontal_track.y
            )]
                .symbol(),
            "━"
        );
        let last_row = (1..panel.reader.layout_info().vertical_track.x)
            .map(|x| buffer[(x, panel.reader.layout_info().vertical_track.bottom() - 1)].symbol())
            .collect::<String>();
        assert!(
            last_row.ends_with("tail19"),
            "最后一行和长行末尾应完整可见：{last_row}"
        );
    }

    #[test]
    fn drag_tracks_reach_both_ends_and_exclude_text() {
        let mut panel = PreviewPanel::diff("long", &format!("+{}\n", "x".repeat(50)).repeat(30));
        draw(&mut panel, 24, 10);
        let (v, h) = (
            panel.reader.layout_info().vertical_track,
            panel.reader.layout_info().horizontal_track,
        );
        assert_eq!(panel.hit_bar(v.x, v.y), Some(BarHit::Vertical));
        assert_eq!(panel.hit_bar(h.x, h.y), Some(BarHit::Horizontal));
        assert_eq!(panel.hit_bar(1, 1), None);
        panel.drag_v(v.bottom() - 1);
        panel.drag_h(h.right() - 1);
        assert_eq!(panel.reader.vertical_offset(), panel.max_scroll_v());
        assert_eq!(
            panel.reader.horizontal_offset(),
            panel.reader.max_scroll_h()
        );
        panel.drag_v(v.y);
        panel.drag_h(h.x);
        assert_eq!(
            (
                panel.reader.vertical_offset(),
                panel.reader.horizontal_offset()
            ),
            (0, 0)
        );
    }

    #[test]
    fn gutters_account_for_each_other_and_use_display_width() {
        let mut fit = PreviewPanel::diff("fit", "+中文");
        draw(&mut fit, 7, 4);
        assert_eq!(fit.reader.layout_info().content.width, 5);
        assert_eq!(fit.reader.layout_info().vertical_track, Rect::default());
        assert_eq!(fit.reader.layout_info().horizontal_track, Rect::default());
        for (lines, width) in [(4, 11), (5, 10)] {
            let mut panel =
                PreviewPanel::diff("edge", &format!("{}\n", "x".repeat(width)).repeat(lines));
            draw(&mut panel, 12, 6);
            assert_eq!(
                (
                    panel.reader.layout_info().content.width,
                    panel.reader.layout_info().content.height
                ),
                (9, 3)
            );
            assert_eq!(panel.reader.layout_info().vertical_track.height, 3);
            assert_eq!(panel.reader.layout_info().horizontal_track.width, 9);
        }
        for width in 0..5 {
            for height in 0..5 {
                draw(&mut fit, width, height);
            }
        }
    }
}

/// diff 着色。`+` 绿、`-` 红、`@` 青、其余压暗。
fn diff_style() -> DiffStyle {
    DiffStyle {
        added: theme::Theme::added(),
        removed: theme::Theme::deleted(),
        header: theme::Theme::props(),
        context: theme::Theme::dim(),
    }
}

/// 保留文本读取入口；图片内容由图片面板绘制，其他类型遵守相同的大小和归档限制。
pub fn read_file(path: &std::path::Path) -> std::io::Result<String> {
    use super::file_preview::{self, FileContent};
    Ok(match file_preview::load(path)? {
        FileContent::Text(text) | FileContent::Document(text) => text,
        FileContent::Disabled(reason) => reason,
        FileContent::Image { .. } => "图片文件，请使用图片预览面板查看".into(),
    })
}

#[cfg(test)]
mod highlight_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn code_preview_uses_explicit_path_and_preserves_text_and_line_numbers() {
        let text = "fn main() {\n\tlet 名称 = \"中文\"; // note\n}";
        let panel =
            PreviewPanel::file_at_path("decorated title · 工作副本", text, Path::new("main.rs"));
        assert_eq!(
            panel.lines_text(),
            vec![
                "    1 fn main() {",
                "    2     let 名称 = \"中文\"; // note",
                "    3 }",
            ]
        );
        assert!(panel.reader.lines()[0].spans.iter().skip(1).any(|span| span
            .content
            .contains("fn")
            && span.style.fg == theme::Theme::props().fg
            && span.style.add_modifier.contains(Modifier::BOLD)));
        let plain = PreviewPanel::file_at_path("looks-like.rs", text, Path::new("notes.txt"));
        assert_eq!(plain.lines_text(), panel.lines_text());
        assert!(plain.reader.lines().iter().all(|line| line
            .spans
            .iter()
            .skip(1)
            .all(|span| span.style == Style::default())));
    }

    #[test]
    fn diff_emphasis_preserves_patch_and_search_can_override_reverse_style() {
        let raw = "Index: a.rs\n--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-let total = 1;\n+let total = 2;";
        let mut panel = PreviewPanel::diff("a.rs", raw);
        assert_eq!(panel.lines_text(), raw.lines().collect::<Vec<_>>());
        assert!(panel.reader.lines()[4]
            .spans
            .iter()
            .any(|span| span.content.contains('1')
                && span.style.add_modifier.contains(Modifier::REVERSED)
                && span.style.fg == theme::Theme::deleted().fg));
        assert!(panel.reader.lines()[5]
            .spans
            .iter()
            .any(|span| span.content.contains('2')
                && span.style.add_modifier.contains(Modifier::REVERSED)
                && span.style.fg == theme::Theme::added().fg));
        panel.handle_reading_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        panel.append_search_text("total = 2");
        panel.handle_reading_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let line = panel.highlighted_line(5);
        assert_eq!(line.to_string(), "+let total = 2;");
        assert!(line.spans.iter().any(|span| span.content == "2"
            && span.style.sub_modifier.contains(Modifier::REVERSED)
            && !span.style.add_modifier.contains(Modifier::REVERSED)));
    }

    #[test]
    fn unicode_search_spans_multiple_syntax_tokens_without_changing_source() {
        let mut panel =
            PreviewPanel::file_at_path("source", "let 名称 = \"中文\";", Path::new("file.rs"));
        panel.handle_reading_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        panel.append_search_text("名称 = \"中文\"");
        panel.handle_reading_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(panel.reader.search_status().count, 1);
        assert_eq!(
            panel.highlighted_line(0).to_string(),
            "    1 let 名称 = \"中文\";"
        );
        assert_eq!(
            panel.reader.search_status().current_hit.unwrap().start,
            "    1 let ".len()
        );
    }

    #[test]
    fn yaml_plain_scalar_quotes_do_not_change_following_boolean_style() {
        for value in ["John's book", "He said \"hello\""] {
            let text = format!("message: {value}\nenabled: true");
            let panel = PreviewPanel::file_at_path("config", &text, Path::new("config.yaml"));
            assert_eq!(panel.lines_text()[0], format!("    1 message: {value}"));
            assert!(
                panel.reader.lines()[1]
                    .spans
                    .iter()
                    .skip(1)
                    .any(|span| span.content == "true"
                        && span.style.add_modifier.contains(Modifier::BOLD)),
                "plain scalar中的引号不能把下一行染成字符串：{value}"
            );
        }
        for text in ["message: \"hello\"", "- \"hello\"", "[\"hello\"]"] {
            let panel = PreviewPanel::file_at_path("config", text, Path::new("config.yaml"));
            assert!(panel.reader.lines()[0]
                .spans
                .iter()
                .skip(1)
                .any(|span| span.content == "\"hello\"" && span.style == theme::Theme::success()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// blame 的每行是「版本 作者 正文」。作者名长度不固定，
    /// 所以不能按固定列宽切，必须按空白拆。
    #[test]
    fn blame_splits_rev_author_and_text() {
        let out = "  41   pengjiecheng fn main() {\n  17   alice       let x = 1;";
        let panel = PreviewPanel::blame("a.rs", out);
        assert_eq!(panel.kind, Kind::Blame);
        // 两行都进来了，且正文没被吃掉。
        let flat: String = panel.lines_text().join("\n");
        assert!(flat.contains("fn main() {"), "{flat}");
        assert!(flat.contains("let x = 1;"), "{flat}");
        assert!(flat.contains("pengjiecheng"), "{flat}");
        assert!(flat.contains("alice"), "{flat}");
    }

    #[test]
    fn blame_keeps_tab_free_text_readable() {
        let panel = PreviewPanel::blame("a.rs", "  1   bob\tif (x) {");
        assert!(!panel.lines_text().join("").contains('\t'));
    }
}
