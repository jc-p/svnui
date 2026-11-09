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

mod intraline;
mod syntax;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Paragraph, ScrollbarOrientation, ScrollbarState},
    Frame,
};
use ratatui_image::{protocol::StatefulProtocol, StatefulImage};
use crate::tui::image_support::ImageSupport;

use crate::tui::theme;
use crate::tui::keymap::{Context, KeyMap};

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

/// 滚动条命中结果。拖拽滚动条时用。
///
/// 竖向条（最右一列）和横向条（最底一行）分开：
/// 两者映射的目标不同（行 vs 列），混在一起没法算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BarHit {
    Vertical,
    Horizontal,
}

/// 只保存阅读状态，不保留文件正文，供同一文件刷新或切换视图时恢复。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadingState {
    scroll: u16,
    h_scroll: u16,
    query: String,
    current: Option<(usize, usize)>,
    hunk: Option<u16>,
}

struct SearchMatch {
    line: usize,
    start: usize,
    end: usize,
    column: u16,
}

#[derive(Default)]
struct Search {
    query: String,
    matches: Vec<SearchMatch>,
    current: Option<usize>,
    /// Esc 恢复进入搜索前的位置和查询；不复制正文或命中索引。
    before_edit: Option<ReadingState>,
    truncated: bool,
}

/// 预览面板。
pub struct PreviewPanel {
    kind: Kind,
    title: String,
    lines: Vec<Line<'static>>,
    /// 内容构造时计算，避免每帧遍历全部文本。
    max_width: u16,
    /// 顶部横幅（提示语）。占内容区第一行，**不随滚动移动**。
    banner: Option<String>,
    image: Option<StatefulProtocol>,
    scroll: u16,
    /// 横向滚动偏移（列）。长行超出右边界时用。
    h_scroll: u16,
    /// 上一次渲染时的可视宽度（列）。
    ///
    /// 「横向翻页」要按屏宽算步长 —— 写死 8 列的话，
    /// 宽屏上要按十几次才能翻完一屏，跟"翻页"这个名字不符。
    /// 面板自己最清楚画出来有多宽，所以在 paint 里记一笔，
    /// 外部（键盘/鼠标）翻页时直接问它要步长。
    vis_w: u16,
    /// 上一次渲染时的可视高度（行）。竖向滚动位置的最大值要用。
    vis_h: u16,
    /// 滚动条独占的区域；正文不绘制到这些格子里，拖拽也使用同一范围。
    v_bar_area: Rect,
    h_bar_area: Rect,
    search: Search,
    hunks: Vec<u16>,
    /// 末尾改动块会被视口夹紧；记录导航目标，避免反复跳到同一块。
    current_hunk: Option<u16>,
}

/// 单个预览最多显示多少行。
///
/// 几万行的文件全解析成 Line 会让 hover 明显卡住。
const MAX_LINES: usize = 5000;
/// 单字符搜索也不能为整份大文件分配无限命中条目。
const MAX_SEARCH_MATCHES: usize = 10_000;
const MAX_SEARCH_CHARS: usize = 256;

impl PreviewPanel {
    // ── 构造 ──────────────────────────────────────────────

    /// 保留整行增删语义，再在有界的替换组内强调具体变化。
    pub fn diff(title: impl Into<String>, raw: &str) -> Self {
        let mut lines: Vec<Line<'static>> = raw.lines().take(MAX_LINES).map(colorize_diff).collect();
        intraline::highlight(&mut lines);
        Self::with_lines(Kind::Diff, title, lines, None)
    }

    /// 只读预览的截断提示独立显示，不混入 diff 正文。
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

    /// 文件内容。行号暗色显示，正文不套 diff 着色规则。
    pub fn file(title: impl Into<String>, content: &str) -> Self {
        Self::file_inner(title, content, None)
    }

    /// 文件路径用于识别语言，不从展示标题推断，避免装饰文字影响扩展名。
    pub(crate) fn file_at_path(
        title: impl Into<String>,
        content: &str,
        path: &std::path::Path,
    ) -> Self {
        Self::file_inner(title, content, Some(path))
    }

    fn file_inner(title: impl Into<String>, content: &str, path: Option<&std::path::Path>) -> Self {
        let total = content.lines().count();
        let source = path.and_then(|path| syntax::highlight(path, content, MAX_LINES))
            .unwrap_or_else(|| content.lines().take(MAX_LINES)
                .map(|line| Line::from(line.replace('\t', "    "))).collect());
        let lines: Vec<Line<'static>> = source.into_iter()
            .enumerate()
            .map(|(i, mut line)| {
                line.spans.insert(0, Span::styled(format!("{:>5} ", i + 1), theme::Theme::dim()));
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

    /// 提示（不是 diff 也不是文件内容）。
    pub fn notice(title: impl Into<String>, msg: impl Into<String>) -> Self {
        Self::with_lines(
            Kind::Notice,
            title,
            vec![
                Line::from(""),
                Line::from(Span::styled(format!("  {}", msg.into()), theme::Theme::dim())),
            ],
            None,
        )
    }

    /// 解码在后台完成；缩略图限制后续按窗口尺寸编码时的开销。
    pub(crate) fn image(title: impl Into<String>, pixels: image::DynamicImage, bytes: u64, picker: &ImageSupport) -> Self {
        let (width, height) = (pixels.width(), pixels.height());
        let mut panel = Self::with_lines(Kind::Image, title, Vec::new(), Some(format!(
            "{width} × {height} · {bytes} 字节 · 自动适应窗口"
        )));
        let pixels = if width > 1600 || height > 1600 {
            pixels.thumbnail(1600, 1600)
        } else {
            pixels
        };
        panel.image = Some(picker.new_resize_protocol(pixels));
        panel
    }

    /// 同 `notice`，但额外带一条横幅（用于"未版本化，按 A add"这类）。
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

    /// 已渲染行的纯文本（测试用：验证解析结果，不依赖终端绘制）。
    #[cfg(test)]
    pub(crate) fn lines_text(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|sp| sp.content.clone())
                    .collect::<String>()
            })
            .collect()
    }

    /// `svn blame` 结果。
    ///
    /// 输出形如 ` 41 pengjiecheng fn main() {`，每行三部分：版本、作者、正文。
    /// 作者用 `author()` 语义色（和提交历史里同一个色）——
    /// 同一件事在两个面板里不该是两种颜色。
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
                let rest = it.next().unwrap_or("").trim_start_matches(|c: char| c.is_whitespace());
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

    /// 直接用现成的着色行构造（历史版本 diff 用）。
    pub fn with_lines(
        kind: Kind,
        title: impl Into<String>,
        lines: Vec<Line<'static>>,
        banner: Option<String>,
    ) -> Self {
        let max_width = lines.iter().map(Line::width).max().unwrap_or(0)
            .min(u16::MAX as usize) as u16;
        let hunks = if kind == Kind::Diff {
            lines.iter().enumerate().filter_map(|(index, line)| {
                let first = line.spans.first()?.content.as_ref();
                (first.starts_with("@@") || first.starts_with("##")).then_some(index as u16)
            }).collect()
        } else {
            Vec::new()
        };
        Self {
            max_width,
            kind,
            title: title.into(),
            lines,
            banner,
            image: None,
            scroll: 0,
            h_scroll: 0,
            vis_w: 0,
            vis_h: 0,
            v_bar_area: Rect::default(),
            h_bar_area: Rect::default(),
            search: Search::default(),
            hunks,
            current_hunk: None,
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.image.is_none()
    }

    pub(crate) fn reading_state(&self) -> ReadingState {
        ReadingState {
            scroll: self.scroll,
            h_scroll: self.h_scroll,
            query: self.search.query.clone(),
            current: self.search.current.and_then(|index| self.search.matches.get(index))
                .map(|hit| (hit.line, hit.start)),
            hunk: self.current_hunk,
        }
    }

    pub(crate) fn restore_reading_state(&mut self, state: &ReadingState) {
        self.search.query.clone_from(&state.query);
        self.rebuild_matches();
        self.search.current = state.current.and_then(|position| {
            self.search.matches.iter().position(|hit| (hit.line, hit.start) == position)
        });
        self.scroll = state.scroll.min(self.lines.len().saturating_sub(1) as u16);
        self.h_scroll = state.h_scroll.min(self.max_width);
        self.current_hunk = state.hunk.filter(|line| self.hunks.contains(line));
    }

    pub(crate) fn is_searching(&self) -> bool {
        self.search.before_edit.is_some()
    }

    /// 输入模式必须先于 App 的 q/Esc/文件操作处理，防止搜索字符穿透。
    pub(crate) fn handle_reading_key(&mut self, key: KeyEvent) -> bool {
        if self.is_searching() {
            match key.code {
                KeyCode::Esc => {
                    if let Some(before) = self.search.before_edit.take() {
                        self.restore_reading_state(&before);
                    }
                }
                KeyCode::Enter => self.search.before_edit = None,
                KeyCode::Backspace => {
                    self.search.query.pop();
                    self.query_changed();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search.query.clear();
                    self.query_changed();
                }
                KeyCode::Char(ch) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !ch.is_control() && self.search.query.chars().count() < MAX_SEARCH_CHARS => {
                    self.search.query.push(ch);
                    self.query_changed();
                }
                _ => {}
            }
            return true;
        }
        if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || !matches!(self.kind, Kind::File | Kind::Diff | Kind::Blame)
        {
            return false;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.search.before_edit = Some(self.reading_state());
                self.search.query.clear();
                self.rebuild_matches();
            }
            KeyCode::Char('n') => self.next_match(false),
            KeyCode::Char('N') => self.next_match(true),
            KeyCode::Char(']') if self.kind == Kind::Diff => self.jump_hunk(false),
            KeyCode::Char('[') if self.kind == Kind::Diff => self.jump_hunk(true),
            _ => return false,
        }
        true
    }

    /// 粘贴同样只进入当前搜索框；去除换行等控制字符并沿用输入长度限制。
    pub(crate) fn append_search_text(&mut self, text: &str) -> bool {
        if !self.is_searching() {
            return false;
        }
        let remaining = MAX_SEARCH_CHARS.saturating_sub(self.search.query.chars().count());
        self.search.query.extend(text.chars().filter(|ch| !ch.is_control()).take(remaining));
        self.query_changed();
        true
    }

    fn query_changed(&mut self) {
        self.rebuild_matches();
        let origin = self.search.before_edit.as_ref().map_or(self.scroll, |state| state.scroll);
        self.search.current = self.search.matches.iter().position(|hit| hit.line >= origin as usize)
            .or_else(|| (!self.search.matches.is_empty()).then_some(0));
        self.reveal_match();
    }

    /// 只在查询或正文改变时建立索引，绘制与 n/N 导航不重新扫描全部文本。
    fn rebuild_matches(&mut self) {
        self.search.matches.clear();
        self.search.current = None;
        self.search.truncated = false;
        if self.search.query.is_empty() {
            return;
        }
        for (line_index, line) in self.lines.iter().enumerate() {
            let text = line.to_string();
            // 普通文件的第一段是行号，不把它算作文件内容的命中。
            let prefix = if self.kind == Kind::File && line.spans.len() >= 2
                && line.spans[0].content.trim().parse::<usize>().is_ok()
            {
                line.spans[0].content.len()
            } else {
                0
            };
            let mut previous_start = 0;
            let mut column = 0usize;
            for (offset, _) in text[prefix..].match_indices(&self.search.query) {
                if self.search.matches.len() == MAX_SEARCH_MATCHES {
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
        let Some(hit) = self.search.current.and_then(|index| self.search.matches.get(index)) else {
            return;
        };
        self.scroll = hit.line as u16;
        self.current_hunk = None;
        // 按显示列定位，不能把 UTF-8 字节偏移直接作为横向滚动距离。
        self.h_scroll = hit.column.saturating_sub(self.vis_w / 3);
    }

    fn jump_hunk(&mut self, reverse: bool) {
        let position = self.current_hunk.unwrap_or(self.scroll);
        let target = if reverse {
            self.hunks.iter().rev().find(|&&line| line < position)
        } else {
            self.hunks.iter().find(|&&line| line > position)
        };
        if let Some(&line) = target {
            self.scroll = line;
            self.h_scroll = 0;
            self.current_hunk = Some(line);
        }
    }

    fn search_hint(&self, bindings: &KeyMap, context: Context) -> Option<String> {
        if self.is_searching() {
            Some(format!(" /{}▏ · {}处 · Enter 确认 · Esc 取消 ",
                self.search.query, self.search.matches.len()))
        } else if !self.search.query.is_empty() {
            let count = self.search.matches.len();
            let index = self.search.current.map_or(0, |index| index + 1);
            Some(format!(" /{} · {index}/{count}{} · {}/{} 下/上一处 ", self.search.query,
                if self.search.truncated { "+" } else { "" },
                bindings.label_in("preview.next_match", context), bindings.label_in("preview.previous_match", context)))
        } else {
            None
        }
    }

    /// 只拆分当前可视行，命中样式叠加在原 span 上，保留 diff 的红绿语义色。
    fn highlighted_line(&self, line_index: usize) -> Line<'static> {
        let source = &self.lines[line_index];
        let mut line = source.clone();
        if self.current_hunk == Some(line_index as u16) {
            line.style = line.style.patch(theme::Theme::selected());
        }
        let start = self.search.matches.partition_point(|hit| hit.line < line_index);
        let end = self.search.matches.partition_point(|hit| hit.line <= line_index);
        if start == end {
            return line;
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
                    line.spans.push(Span::styled(span.content[cursor - span_start..left - span_start].to_string(), span.style));
                }
                let emphasis = if self.search.current == Some(start + index) {
                    theme::Theme::selected().remove_modifier(Modifier::REVERSED)
                        .add_modifier(Modifier::UNDERLINED)
                } else {
                    Style::default().add_modifier(Modifier::UNDERLINED)
                };
                line.spans.push(Span::styled(span.content[left - span_start..right - span_start].to_string(), span.style.patch(emphasis)));
                cursor = right;
            }
            if cursor < span_end {
                line.spans.push(Span::styled(span.content[cursor - span_start..].to_string(), span.style));
            }
            span_start = span_end;
        }
        line
    }

    // ── 滚动 ──────────────────────────────────────────────

    pub fn scroll_down(&mut self, n: u16) {
        self.current_hunk = None;
        self.scroll = self.scroll.saturating_add(n);
    }

    pub fn scroll_up(&mut self, n: u16) {
        self.current_hunk = None;
        self.scroll = self.scroll.saturating_sub(n);
    }

    pub fn scroll_top(&mut self) {
        self.current_hunk = None;
        self.scroll = 0;
    }

    /// 横向滚动。正数向右，负数向左。
    pub fn scroll_right(&mut self, n: u16) {
        self.h_scroll = self.h_scroll.saturating_add(n);
    }

    pub fn scroll_left(&mut self, n: u16) {
        self.h_scroll = self.h_scroll.saturating_sub(n);
    }

    /// 回到最左（列 0）。
    pub fn scroll_home(&mut self) {
        self.h_scroll = 0;
    }

    /// 横向翻页步长：约 3/4 屏宽，至少 8 列。
    ///
    /// 不到整屏是为了留一点重叠 —— 翻过去还能看到上一页末尾两三个词，
    /// 不然接缝处上下文直接断掉，读 diff 时很别扭。
    pub fn page_step(&self) -> u16 {
        let w = self.vis_w.saturating_sub(2);
        std::cmp::max(8, w * 3 / 4)
    }

    /// 纵向翻页保留一行重叠，方便衔接上下文。
    pub fn vertical_page_step(&self) -> u16 {
        self.vis_h.saturating_sub(1).max(1)
    }

    /// 按终端显示列计算宽度，中文等宽字符同样计入横向滚动范围。
    fn max_line_width(&self) -> u16 {
        self.max_width
    }

    fn clamp_scroll(&mut self, visible_h: u16) {
        let max = self.lines.len().saturating_sub(visible_h as usize) as u16;
        if self.scroll > max {
            self.scroll = max;
        }
    }

    // ── 滚动条拖拽 ────────────────────────────────────────

    /// 竖向最大滚动位置（行）。
    pub fn max_scroll_v(&self) -> u16 {
        self.lines.len().saturating_sub(self.vis_h as usize) as u16
    }

    /// 横向最大滚动位置（列）。
    fn max_scroll_h(&self) -> u16 {
        self.max_line_width().saturating_sub(self.vis_w)
    }

    /// 只命中独立轨道，右下角空白和正文不参与拖拽。
    pub fn hit_bar(&self, x: u16, y: u16) -> Option<BarHit> {
        let v = self.v_bar_area;
        if v.width > 0 && x == v.x && y >= v.y && y < v.bottom() {
            return Some(BarHit::Vertical);
        }
        let h = self.h_bar_area;
        if h.height > 0 && y == h.y && x >= h.x && x < h.right() {
            return Some(BarHit::Horizontal);
        }
        None
    }

    /// 把竖向条上的 y 坐标映射成滚动位置。
    ///
    /// 按比例映射而不是"移动了多少就滚多少"：
    /// 后者在长文件里拖到底都滚不完，滑块和鼠标会越离越远。
    pub fn drag_v(&mut self, y: u16) {
        self.current_hunk = None;
        let a = self.v_bar_area;
        let max = self.max_scroll_v();
        if a.height == 0 || max == 0 {
            return;
        }
        let span = (a.height - 1).max(1) as u64;
        let rel = y.saturating_sub(a.y) as u64;
        self.scroll = ((rel * max as u64) / span).min(max as u64) as u16;
    }

    /// 把横向条上的 x 坐标映射成滚动位置。
    pub fn drag_h(&mut self, x: u16) {
        let a = self.h_bar_area;
        let max = self.max_scroll_h();
        if a.width == 0 || max == 0 {
            return;
        }
        let span = (a.width - 1).max(1) as u64;
        let rel = x.saturating_sub(a.x) as u64;
        self.h_scroll = ((rel * max as u64) / span).min(max as u64) as u16;
    }

    // ── 渲染 ──────────────────────────────────────────────

    /// 内嵌在右栏。
    pub fn render_pane(&mut self, f: &mut Frame, area: Rect, focused: bool) {
        self.render_pane_with_bindings(f, area, focused, &KeyMap::default());
    }

    pub(crate) fn render_pane_with_bindings(&mut self, f: &mut Frame, area: Rect, focused: bool, bindings: &KeyMap) {
        let label = match self.kind {
            Kind::Diff => "改动",
            Kind::File => "预览",
            Kind::Notice => "信息",
            Kind::Image => "图片",
            Kind::Blame => "逐行追溯",
        };
        // 保留焦点图标的独立色阶，不能 format! 成字符串后丢掉 Span 样式。
        let mut title = theme::focus_title(label, focused);
        title.spans.push(Span::styled(
            format!("· {} ", self.title),
            if focused { theme::Theme::title() } else { theme::Theme::dim() },
        ));
        let block = theme::block()
            .borders(Borders::ALL)
            .title(title)
            .title_bottom(self.search_hint(bindings, Context::Preview).unwrap_or_else(|| {
                let focus = bindings.label_in("navigation.focus_next", Context::Preview);
                if focused {
                    let search = bindings.label_in("search", Context::Preview);
                    let hunks = if self.kind == Kind::Diff { format!(" · {}/{} 改动块", bindings.label_in("preview.previous_hunk", Context::Preview), bindings.label_in("preview.next_hunk", Context::Preview)) } else { String::new() };
                    format!(" 预览操作 · {search} 搜索{hunks} · {focus}/Esc 返回文件树 ")
                } else { format!(" {focus} 激活预览 ") }
            }))
            .border_style(if focused { theme::Theme::border_active() } else { theme::Theme::border() });
        self.paint(f, area, block);
    }

    /// 全屏弹框。
    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default(), Context::Diff);
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap, context: Context) {
        if context == Context::Diff {
            theme::clear_popup(f, area);
        } else {
            theme::clear(f, area);
        }

        let block = theme::block()
            .borders(Borders::ALL)
            .title(format!(" {} （Esc 返回）", self.title))
            .title_bottom(if let Some(hint) = self.search_hint(bindings, context) {
                Line::from(hint)
            } else if self.image.is_some() {
                Line::from(" 图片 · 自动适应窗口 · Esc 返回 ")
            } else if self.lines.is_empty() {
                Line::from(" （无内容）").alignment(Alignment::Center)
            } else {
                Line::from(format!(
                    " {} 行 | {} 搜索 | {}/{} 滚动 | {}/{} 翻页 | {}/{} 横移 ",
                    self.lines.len(), bindings.label_in("search", context),
                    bindings.label_in("navigation.up", context), bindings.label_in("navigation.down", context),
                    bindings.label_in("navigation.page_up", context), bindings.label_in("navigation.page_down", context),
                    bindings.label_in("navigation.left", context), bindings.label_in("navigation.right", context)
                ))
                .alignment(Alignment::Right)
            })
            .border_style(theme::Theme::border_active());

        self.paint(f, area, block);
    }

    /// 画框 → 横幅（占内容第一行，不滚动）→ 正文（可滚动）。
    fn paint(&mut self, f: &mut Frame, area: Rect, block: Block<'_>) {
        let inner = block.inner(area);
        f.render_widget(block, area);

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
            self.v_bar_area = Rect::default();
            self.h_bar_area = Rect::default();
            self.vis_w = body_area.width;
            self.vis_h = body_area.height;
            self.scroll = 0;
            self.h_scroll = 0;
            f.render_stateful_widget(StatefulImage::default(), body_area, image);
            if let Some(Err(error)) = image.last_encoding_result() {
                self.image = None;
                self.kind = Kind::Notice;
                self.banner = None;
                self.lines = vec![Line::from(format!("无法绘制图片：{error}"))];
                self.max_width = self.lines[0].width().min(u16::MAX as usize) as u16;
                theme::clear(f, body_area);
                f.render_widget(Paragraph::new(self.lines.clone()), body_area);
            }
            return;
        }

        let max_w = self.max_line_width();
        let mut visible_w = body_area.width;
        let mut visible_h = body_area.height;
        let (mut bar_v, mut bar_h) = (false, false);
        // 任一轨道占位都可能使另一方向溢出；两轮即可稳定布局。
        // 极小区域至少保留一列/行正文，避免轨道吞掉整个内容区。
        for _ in 0..2 {
            bar_v = body_area.width > 1 && self.lines.len() > visible_h as usize;
            bar_h = body_area.height > 1 && max_w > visible_w;
            visible_w = body_area.width.saturating_sub(u16::from(bar_v));
            visible_h = body_area.height.saturating_sub(u16::from(bar_h));
        }
        self.vis_w = visible_w;
        self.vis_h = visible_h;
        self.clamp_scroll(visible_h);
        self.h_scroll = self.h_scroll.min(max_w.saturating_sub(visible_w));
        let content = Rect::new(body_area.x, body_area.y, visible_w, visible_h);
        self.v_bar_area = if bar_v {
            Rect::new(content.right(), content.y, 1, visible_h)
        } else {
            Rect::default()
        };
        self.h_bar_area = if bar_h {
            Rect::new(content.x, content.bottom(), visible_w, 1)
        } else {
            Rect::default()
        };

        // 未启用换行；只克隆当前视口，纵向偏移已由切片处理。
        let visible: Vec<_> = (self.scroll as usize..self.lines.len())
            .take(visible_h as usize).map(|index| self.highlighted_line(index)).collect();
        f.render_widget(
            Paragraph::new(Text::from(visible)).scroll((0, self.h_scroll)),
            content,
        );

        if bar_v {
            // ScrollbarState 的最后位置是 content_length - 1；这里传可滚动位置数，
            // 再单独传可视高度，保证正文到底时滑块也贴到轨道末端。
            let mut state = ScrollbarState::new(self.max_scroll_v() as usize + 1)
                .viewport_content_length(visible_h as usize)
                .position(self.scroll as usize);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                self.v_bar_area,
                &mut state,
            );
        }
        if bar_h {
            let mut state = ScrollbarState::new(self.max_scroll_h() as usize + 1)
                .viewport_content_length(visible_w as usize)
                .position(self.h_scroll as usize);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::HorizontalBottom),
                self.h_bar_area,
                &mut state,
            );
        }
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;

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
        assert_eq!(panel.search.matches.len(), 3);
        assert_eq!(panel.search.current, Some(0));
        assert_eq!(panel.search.matches[1].column, 6);
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!(panel.search.current, Some(1));
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!((panel.search.current, panel.scroll), (Some(2), 1));
        key(&mut panel, KeyCode::Char('n'));
        assert_eq!(panel.search.current, Some(0));
        key(&mut panel, KeyCode::Char('N'));
        assert_eq!(panel.search.current, Some(2));
    }

    #[test]
    fn highlighting_preserves_diff_colors_and_original_text() {
        let mut panel = PreviewPanel::diff("colors", "+中文 中文\n-中文");
        search(&mut panel, "中文");
        let added = panel.highlighted_line(0);
        let removed = panel.highlighted_line(1);
        assert_eq!(added.to_string(), "+中文 中文");
        assert_eq!(removed.to_string(), "-中文");
        assert!(added.spans.iter().all(|span| span.style.fg == theme::Theme::added().fg));
        assert!(removed.spans.iter().all(|span| span.style.fg == theme::Theme::deleted().fg));
        assert!(added.spans.iter().any(|span| span.content == "中文"
            && span.style.add_modifier.contains(Modifier::UNDERLINED)));
    }

    #[test]
    fn search_does_not_match_generated_file_line_numbers() {
        let mut panel = PreviewPanel::file("lines", "alpha\nbeta\n");
        search(&mut panel, "1");
        assert!(panel.search.matches.is_empty());
        assert!(panel.search_hint(&KeyMap::default(), Context::Preview).unwrap().contains("0/0"));
        key(&mut panel, KeyCode::Char('n'));
        key(&mut panel, KeyCode::Char('N'));
        assert_eq!(panel.scroll, 0);
    }

    #[test]
    fn cancelling_search_restores_query_and_both_scroll_offsets() {
        let mut panel = PreviewPanel::diff("cancel", "+first\n+second\n+first");
        search(&mut panel, "first");
        key(&mut panel, KeyCode::Char('n'));
        panel.h_scroll = 4;
        key(&mut panel, KeyCode::Char('/'));
        panel.append_search_text("second");
        assert_eq!(panel.scroll, 1);
        assert!(key(&mut panel, KeyCode::Char('q')), "q 应作为搜索文本消费");
        key(&mut panel, KeyCode::Esc);
        assert!(!panel.is_searching());
        assert_eq!(panel.search.query, "first");
        assert_eq!(panel.search.current, Some(1));
        assert_eq!((panel.scroll, panel.h_scroll), (2, 4));
    }

    #[test]
    fn restoring_after_refresh_rebuilds_matches_without_retaining_content() {
        let mut original = PreviewPanel::file("file", "alpha\nbeta beta\ngamma");
        search(&mut original, "beta");
        key(&mut original, KeyCode::Char('n'));
        original.h_scroll = 2;
        let state = original.reading_state();
        let mut refreshed = PreviewPanel::file("file", "changed\nbeta beta\nmore");
        refreshed.restore_reading_state(&state);
        assert_eq!(refreshed.search.matches.len(), 2);
        assert_eq!(refreshed.search.current, Some(1));
        assert_eq!((refreshed.scroll, refreshed.h_scroll), (1, 2));
        let mut shorter = PreviewPanel::file("file", "empty");
        shorter.restore_reading_state(&state);
        assert_eq!(shorter.scroll, 0);
        assert!(shorter.search.matches.is_empty());
        assert_eq!(shorter.search.current, None);
    }

    #[test]
    fn hunk_navigation_skips_headers_and_stops_at_boundaries() {
        let mut panel = PreviewPanel::diff("diff", "--- old\n+++ new\n@@ -1 +1 @@\n-old\n+new\n@@ -8 +8 @@\n-more\n+other");
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.scroll, 0);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.scroll, 2);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.scroll, 5);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.scroll, 5);
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.scroll, 2);
        // 一屏能容纳全文时 paint 会把 scroll 夹到 0，导航仍须继续到下一块。
        panel.clamp_scroll(20);
        assert_eq!(panel.scroll, 0);
        key(&mut panel, KeyCode::Char(']'));
        assert_eq!(panel.current_hunk, Some(5));
        panel.clamp_scroll(20);
        key(&mut panel, KeyCode::Char('['));
        assert_eq!(panel.current_hunk, Some(2));
        let mut file = PreviewPanel::file("file", "@@ ordinary text");
        assert!(!key(&mut file, KeyCode::Char(']')));
    }

    #[test]
    fn search_limits_bound_input_and_match_storage() {
        let mut panel = PreviewPanel::diff("bounded", &"+a".repeat(MAX_SEARCH_MATCHES + 1));
        search(&mut panel, "a");
        assert_eq!(panel.search.matches.len(), MAX_SEARCH_MATCHES);
        assert!(panel.search.truncated);
        assert!(panel.search_hint(&KeyMap::default(), Context::Preview).unwrap().contains('+'));
        key(&mut panel, KeyCode::Char('/'));
        panel.append_search_text(&format!("{}\n\r\t", "中".repeat(MAX_SEARCH_CHARS + 20)));
        assert_eq!(panel.search.query.chars().count(), MAX_SEARCH_CHARS);
        key(&mut panel, KeyCode::Backspace);
        assert_eq!(panel.search.query.chars().count(), MAX_SEARCH_CHARS - 1);
    }
}

#[cfg(test)]
mod scrollbar_tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    fn draw(panel: &mut PreviewPanel, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| panel.render_pane(f, f.area(), true)).unwrap().buffer.clone()
    }

    #[test]
    fn viewport_slicing_matches_full_paragraph_with_chinese_and_long_lines() {
        let raw = (0..100).map(|i| format!("+第{i:03}行：中文与很长的内容{}", "x".repeat(80)))
            .collect::<Vec<_>>().join("\n");
        let mut panel = PreviewPanel::diff("viewport", &raw);
        for (v, h, width, height) in [(0, 0, 40, 12), (30, 7, 40, 12), (99, 90, 24, 6), (70, 2, 60, 20)] {
            panel.scroll = v;
            panel.h_scroll = h;
            let actual = draw(&mut panel, width, height);
            let area = Rect::new(1, 1, panel.vis_w, panel.vis_h);
            let mut expected = Buffer::empty(Rect::new(0, 0, width, height));
            ratatui::widgets::Widget::render(
                Paragraph::new(Text::from(panel.lines.clone())).scroll((panel.scroll, panel.h_scroll)),
                area, &mut expected,
            );
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    assert_eq!(actual[(x, y)].symbol(), expected[(x, y)].symbol(), "at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn preview_diff_limits_are_visible_without_changing_patch_lines() {
        let raw = "+original patch line\n";
        for (stdout_cut, stderr_cut, expected) in [
            (true, false, "预览已截断"),
            (false, true, "诊断输出已截断"),
        ] {
            let panel = PreviewPanel::diff_with_limits("file", raw, stdout_cut, stderr_cut);
            assert!(panel.banner.as_deref().unwrap().contains(expected));
            if stdout_cut {
                assert!(panel.banner.as_deref().unwrap().contains("返回文件树后按 E"));
            }
            assert_eq!(panel.lines[0].to_string(), "+original patch line");
        }
        assert!(PreviewPanel::diff_with_limits("file", raw, false, false).banner.is_none());
        let exact = "+line\n".repeat(MAX_LINES);
        assert!(PreviewPanel::diff_with_limits("file", &exact, false, false).banner.is_none());
        let over = format!("{exact}+one more\n");
        let panel = PreviewPanel::diff_with_limits("file", &over, false, false);
        assert_eq!(panel.lines.len(), MAX_LINES);
        assert!(panel.banner.unwrap().contains("预览已截断"));
    }

    #[test]
    fn scrollbars_have_neutral_styles_and_do_not_cover_content() {
        let raw = (0..20).map(|i| format!("+line{i:02}-{}-tail{i:02}\n", "x".repeat(30))).collect::<String>();
        let mut panel = PreviewPanel::diff("changes.txt", &raw);
        let buffer = draw(&mut panel, 24, 10);
        for y in panel.v_bar_area.y..panel.v_bar_area.bottom() {
            let cell = &buffer[(panel.v_bar_area.x, y)];
            assert!(matches!(cell.symbol(), "│" | "┃"));
            assert!([theme::Theme::text().fg, theme::Theme::border().fg].contains(&Some(cell.fg)));
            assert_eq!(Some(cell.bg), theme::Theme::base().bg);
        }
        for x in panel.h_bar_area.x..panel.h_bar_area.right() {
            let cell = &buffer[(x, panel.h_bar_area.y)];
            assert!(matches!(cell.symbol(), "─" | "━"));
            assert!([theme::Theme::text().fg, theme::Theme::border().fg].contains(&Some(cell.fg)));
            assert_eq!(Some(cell.bg), theme::Theme::base().bg);
        }
        assert_eq!(buffer[(1, 1)].symbol(), "+");
        assert_eq!(Some(buffer[(1, 1)].fg), theme::Theme::added().fg);
        assert_eq!(buffer[(panel.v_bar_area.x, panel.v_bar_area.y)].symbol(), "┃");
        assert_eq!(buffer[(panel.h_bar_area.x, panel.h_bar_area.y)].symbol(), "━");
        let corner = (panel.v_bar_area.x, panel.h_bar_area.y);
        assert_eq!(buffer[corner].symbol(), " ");
        assert_eq!(panel.hit_bar(corner.0, corner.1), None);

        panel.scroll_down(u16::MAX);
        panel.scroll_right(u16::MAX);
        let buffer = draw(&mut panel, 24, 10);
        assert_eq!(buffer[(panel.v_bar_area.x, panel.v_bar_area.bottom() - 1)].symbol(), "┃");
        assert_eq!(buffer[(panel.h_bar_area.right() - 1, panel.h_bar_area.y)].symbol(), "━");
        let last_row = (1..panel.v_bar_area.x).map(|x| buffer[(x, panel.v_bar_area.bottom() - 1)].symbol()).collect::<String>();
        assert!(last_row.ends_with("tail19"), "最后一行和长行末尾应完整可见：{last_row}");
    }

    #[test]
    fn drag_tracks_reach_both_ends_and_exclude_text() {
        let mut panel = PreviewPanel::diff("long", &format!("+{}\n", "x".repeat(50)).repeat(30));
        draw(&mut panel, 24, 10);
        let (v, h) = (panel.v_bar_area, panel.h_bar_area);
        assert_eq!(panel.hit_bar(v.x, v.y), Some(BarHit::Vertical));
        assert_eq!(panel.hit_bar(h.x, h.y), Some(BarHit::Horizontal));
        assert_eq!(panel.hit_bar(1, 1), None);
        panel.drag_v(v.bottom() - 1);
        panel.drag_h(h.right() - 1);
        assert_eq!(panel.scroll, panel.max_scroll_v());
        assert_eq!(panel.h_scroll, panel.max_scroll_h());
        panel.drag_v(v.y);
        panel.drag_h(h.x);
        assert_eq!((panel.scroll, panel.h_scroll), (0, 0));
    }

    #[test]
    fn gutters_account_for_each_other_and_use_display_width() {
        let mut fit = PreviewPanel::diff("fit", "+中文");
        draw(&mut fit, 7, 4);
        assert_eq!(fit.vis_w, 5);
        assert_eq!(fit.v_bar_area, Rect::default());
        assert_eq!(fit.h_bar_area, Rect::default());
        for (lines, width) in [(4, 11), (5, 10)] {
            let mut panel = PreviewPanel::diff("edge", &format!("{}\n", "x".repeat(width)).repeat(lines));
            draw(&mut panel, 12, 6);
            assert_eq!((panel.vis_w, panel.vis_h), (9, 3));
            assert_eq!(panel.v_bar_area.height, 3);
            assert_eq!(panel.h_bar_area.width, 9);
        }
        for width in 0..5 {
            for height in 0..5 {
                draw(&mut fit, width, height);
            }
        }
    }
}

/// diff 着色。`+` 绿、`-` 红、`@` 青、其余压暗。
fn colorize_diff(l: &str) -> Line<'static> {
    let style = if l.starts_with("+++") || l.starts_with("---") {
        theme::Theme::dim()
    } else if l.starts_with('+') {
        theme::Theme::added()
    } else if l.starts_with('-') {
        theme::Theme::deleted()
    } else if l.starts_with("@@") || l.starts_with("===") || l.starts_with("Index:") {
        theme::Theme::props()
    } else {
        theme::Theme::dim()
    };
    Line::from(Span::styled(l.to_string(), style))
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
        let panel = PreviewPanel::file_at_path("decorated title · 工作副本", text, Path::new("main.rs"));
        assert_eq!(panel.lines_text(), vec![
            "    1 fn main() {", "    2     let 名称 = \"中文\"; // note", "    3 }",
        ]);
        assert!(panel.lines[0].spans.iter().skip(1)
            .any(|span| span.content.contains("fn")
                && span.style.fg == theme::Theme::props().fg
                && span.style.add_modifier.contains(Modifier::BOLD)));
        let plain = PreviewPanel::file_at_path("looks-like.rs", text, Path::new("notes.txt"));
        assert_eq!(plain.lines_text(), panel.lines_text());
        assert!(plain.lines.iter().all(|line| line.spans.iter().skip(1)
            .all(|span| span.style == Style::default())));
    }

    #[test]
    fn diff_emphasis_preserves_patch_and_search_can_override_reverse_style() {
        let raw = "Index: a.rs\n--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-let total = 1;\n+let total = 2;";
        let mut panel = PreviewPanel::diff("a.rs", raw);
        assert_eq!(panel.lines_text(), raw.lines().collect::<Vec<_>>());
        assert!(panel.lines[4].spans.iter().any(|span|
            span.content.contains('1') && span.style.add_modifier.contains(Modifier::REVERSED)
                && span.style.fg == theme::Theme::deleted().fg));
        assert!(panel.lines[5].spans.iter().any(|span|
            span.content.contains('2') && span.style.add_modifier.contains(Modifier::REVERSED)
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
        let mut panel = PreviewPanel::file_at_path("source", "let 名称 = \"中文\";", Path::new("file.rs"));
        panel.handle_reading_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        panel.append_search_text("名称 = \"中文\"");
        panel.handle_reading_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(panel.search.matches.len(), 1);
        assert_eq!(panel.highlighted_line(0).to_string(), "    1 let 名称 = \"中文\";");
        assert_eq!(panel.search.matches[0].start, "    1 let ".len());
    }

    #[test]
    fn yaml_plain_scalar_quotes_do_not_change_following_boolean_style() {
        for value in ["John's book", "He said \"hello\""] {
            let text = format!("message: {value}\nenabled: true");
            let panel = PreviewPanel::file_at_path("config", &text, Path::new("config.yaml"));
            assert_eq!(panel.lines_text()[0], format!("    1 message: {value}"));
            assert!(panel.lines[1].spans.iter().skip(1).any(|span|
                span.content == "true" && span.style.add_modifier.contains(Modifier::BOLD)),
                "plain scalar中的引号不能把下一行染成字符串：{value}");
        }
        for text in ["message: \"hello\"", "- \"hello\"", "[\"hello\"]"] {
            let panel = PreviewPanel::file_at_path("config", text, Path::new("config.yaml"));
            assert!(panel.lines[0].spans.iter().skip(1).any(|span|
                span.content == "\"hello\"" && span.style == theme::Theme::success()));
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
        let flat: String = panel
            .lines_text()
            .join("\n");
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
