//! 通知摘要与完整详情。原文独立保留，换行、滚动和复制均不截断诊断信息。

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Borders, Paragraph, ScrollbarOrientation, ScrollbarState},
    Frame,
};

use crate::tui::{icons, keymap::KeyMap, theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

impl Level {
    /// 兼容已有字符串通知；只检查标题，避免文件路径中的“失败”等字样误报。
    pub fn of(message: &str) -> Self {
        let heading = message
            .lines()
            .next()
            .unwrap_or("")
            .split(['：', ':'])
            .next()
            .unwrap_or("");
        if heading.contains("失败") || heading.starts_with("错误") || heading.starts_with("无法")
        {
            Self::Error
        } else if ["⚠", "请", "未", "没有", "不能"]
            .iter()
            .any(|s| heading.starts_with(s))
        {
            Self::Warning
        } else if heading.starts_with("已取消") {
            Self::Info
        } else if heading.starts_with("已") {
            Self::Success
        } else {
            Self::Info
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Info => "提示",
            Self::Success => "成功",
            Self::Warning => "警告",
            Self::Error => "错误",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Info => icons::INFO,
            Self::Success => icons::SUCCESS,
            Self::Warning => icons::WARNING,
            Self::Error => icons::ERROR,
        }
    }

    pub fn style(self) -> Style {
        // 与确认面板的危险等级共用同一套色阶（见 theme 的严重度色阶）：
        // 否则同一个红在确认框里读作"危险"，在提示条里读作"普通失败"。
        let base = match self {
            Self::Info => theme::Theme::info(),
            Self::Success => theme::Theme::success(),
            Self::Warning => theme::Theme::caution(),
            Self::Error => theme::Theme::danger(),
        };
        base.add_modifier(Modifier::BOLD)
    }
}

/// 右上角通知；普通回执不抢焦点，完整原文独立保留。
///
/// 之前只有 `Option<String>`：等级靠 `Level::of()` 从文案里猜
/// （路径含"失败"就会误判成错误），而且没有生命周期 ——
/// "已勾选 3 项"会一直挂在那儿，直到被下一条覆盖。
///
/// 现在等级在**产生通知的地方**显式给出，并带上时间戳供 TTL 清理。
#[derive(Debug, Clone)]
pub struct Notice {
    pub text: String,
    pub level: Level,
    at: std::time::Instant,
}

impl Notice {
    /// 等级从文案推断。仅用于历史调用点，新代码请用下面几个显式构造器。
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            level: Level::of(&text),
            text,
            at: std::time::Instant::now(),
        }
    }

    pub fn info(text: impl Into<String>) -> Self {
        Self::with_level(text, Level::Info)
    }

    pub fn success(text: impl Into<String>) -> Self {
        Self::with_level(text, Level::Success)
    }

    pub fn warning(text: impl Into<String>) -> Self {
        Self::with_level(text, Level::Warning)
    }

    /// 错误**不过期**：它描述的是已经发生的事，用户可能还没看见。
    pub fn error(text: impl Into<String>) -> Self {
        Self::with_level(text, Level::Error)
    }

    fn with_level(text: impl Into<String>, level: Level) -> Self {
        Self {
            text: text.into(),
            level,
            at: std::time::Instant::now(),
        }
    }

    /// 提示类通知活 8 秒，警告 15 秒，错误常驻。
    ///
    /// "已勾选 3 项"这种状态回执，八秒足够；超过之后还挂着就成了噪音，
    /// 反而把真正的错误挤出视野。
    pub fn expired(&self) -> bool {
        self.expired_at(std::time::Instant::now())
    }

    /// 可注入 `now` 的判定，便于测试（总不能真等 8 秒）。
    pub fn expired_at(&self, now: std::time::Instant) -> bool {
        let ttl = match self.level {
            Level::Info | Level::Success => 8,
            Level::Warning => 15,
            Level::Error => return false,
        };
        now.saturating_duration_since(self.at) >= std::time::Duration::from_secs(ttl)
    }
}

pub enum Action {
    None,
    Close,
    Copy,
}

pub struct NoticePanel {
    message: String,
    pub level: Level,
    rows: Vec<String>,
    wrap_width: Option<u16>,
    scroll: usize,
    viewport: usize,
    feedback: Option<(Level, String)>,
    content_width: u16,
    mouse_area: Option<Rect>,
}

impl NoticePanel {
    /// 等级由文案推断。仅保留给历史调用点 —— 新代码请用 `with_level`
    /// 在产生通知的地方把等级说清楚，别让文案去猜。
    pub fn new(message: String) -> Self {
        let level = Level::of(&message);
        Self::with_level(message, level)
    }

    pub fn with_level(message: String, level: Level) -> Self {
        // 消息只在创建时测量；长诊断不在每帧重复扫描。
        let content_width = message
            .lines()
            .map(|s| Line::from(s).width())
            .max()
            .unwrap_or(0)
            .min(92) as u16;
        Self {
            level,
            message,
            rows: Vec::new(),
            wrap_width: None,
            scroll: 0,
            viewport: 0,
            feedback: None,
            content_width,
            mouse_area: None,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
    pub(crate) fn mouse_area(&self) -> Option<Rect> {
        self.mouse_area
    }

    pub fn feedback(&mut self, level: Level, message: String) {
        self.feedback = Some((level, message));
    }

    pub fn scroll_down(&mut self, n: usize) {
        self.scroll = self.scroll.saturating_add(n).min(self.max_scroll());
    }

    pub fn scroll_up(&mut self, n: usize) {
        self.scroll = self.scroll.saturating_sub(n);
    }

    fn max_scroll(&self) -> usize {
        self.rows.len().saturating_sub(self.viewport)
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::F(4) => {
                return Action::Close
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => return Action::Copy,
            KeyCode::Down | KeyCode::Char('j') => self.scroll_down(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_up(1),
            KeyCode::PageDown => self.scroll_down(self.viewport.max(1)),
            KeyCode::PageUp => self.scroll_up(self.viewport.max(1)),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = self.max_scroll(),
            _ => {}
        }
        Action::None
    }

    fn prepare_rows(&mut self, width: u16) {
        if self.wrap_width != Some(width) {
            self.rows = wrap_text(&self.message, width);
            self.wrap_width = Some(width);
        }
    }

    /// 短回执只展示正文；超过三行时才提示首选详情键，原文始终保留。
    pub fn render_toast(&mut self, f: &mut Frame, area: Rect, details_key: &str) {
        let width = (self.content_width + 4).clamp(16, 60);
        let bounds = corner_area(area, width, 5);
        if bounds.width < 6 || bounds.height < 3 {
            return;
        }
        self.prepare_rows(bounds.width.saturating_sub(4));
        let height = (self.rows.len().min(3) as u16 + 2).min(bounds.height);
        let pop = Rect::new(bounds.x, bounds.y, bounds.width, height);
        theme::clear(f, pop);
        let truncated = self.rows.len() > height.saturating_sub(2) as usize;
        let mut block = theme::block()
            .borders(Borders::ALL)
            .border_style(self.level.style().remove_modifier(Modifier::BOLD));
        // 完整的普通回执已经说明了结果；仅严重提示和长摘要需要等级标题。
        if truncated || matches!(self.level, Level::Warning | Level::Error) {
            block = block.title(Span::styled(
                format!(" {} {} ", self.level.icon(), self.level.label()),
                self.level.style(),
            ));
        }
        // 只展示实际可按的首选入口，避免兼容别名挤满边框或显示“未绑定”。
        let primary = details_key.split(" / ").next().unwrap_or("").trim();
        if truncated && !primary.is_empty() && primary != "未绑定" {
            let hint = Line::from(Span::styled(
                format!(" {primary} 详情 "),
                theme::Theme::dim(),
            ));
            if hint.width() <= pop.width.saturating_sub(2) as usize {
                block = block.title_bottom(hint.alignment(Alignment::Right));
            }
        }
        let body = padded_body(block.inner(pop));
        f.render_widget(block, pop);
        let mut lines = self
            .rows
            .iter()
            .take(body.height as usize)
            .cloned()
            .collect::<Vec<_>>();
        if self.rows.len() > lines.len() {
            if let Some(last) = lines.last_mut() {
                *last = theme::fit(&format!("{last}…"), body.width as usize);
            }
        }
        f.render_widget(
            Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>())
                .style(theme::Theme::body()),
            body,
        );
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap) {
        self.mouse_area = None;
        // 短消息详情也按内容收紧；长错误最多占窗口约三分之二，留出仓库上下文。
        let max_width = ((u32::from(area.width) * 2 / 3) as u16).clamp(40, 96);
        let width = (self.content_width + 4).clamp(40, max_width);
        let max_height = ((u32::from(area.height) * 2 / 3) as u16).max(5);
        let bounds = corner_area(area, width, max_height);
        if bounds.width < 6 || bounds.height < 3 {
            return;
        }
        self.prepare_rows(bounds.width.saturating_sub(4));
        let feedback_height = u16::from(self.feedback.is_some() && bounds.height >= 4);
        let height = self
            .rows
            .len()
            .saturating_add(2 + feedback_height as usize)
            .min(bounds.height as usize) as u16;
        let pop = Rect::new(bounds.x, bounds.y, bounds.width, height);
        self.mouse_area = Some(pop);
        let mut body = padded_body(Rect::new(
            pop.x + 1,
            pop.y + 1,
            pop.width.saturating_sub(2),
            pop.height.saturating_sub(2),
        ));
        body.height = body.height.saturating_sub(feedback_height);
        self.viewport = body.height as usize;
        self.scroll = self.scroll.min(self.max_scroll());
        let scrolling = self.rows.len() > self.viewport;
        let up = bindings.label("navigation.up");
        let down = bindings.label("navigation.down");
        let copy = bindings.label("notice.copy");
        let short = |label: &str| label.split(" / ").next().unwrap_or("未绑定").to_owned();
        let prefix = if scrolling && pop.width >= 36 {
            format!(
                "{} / {} 滚动 · {} 复制",
                short(&up),
                short(&down),
                short(&copy)
            )
        } else {
            format!("{} 复制", short(&copy))
        };
        let keys = format!(
            " {} · Esc 关闭 ",
            theme::fit(&prefix, pop.width.saturating_sub(14) as usize)
        );
        let mut block = theme::block()
            .borders(Borders::ALL)
            .title(Span::styled(
                format!(" {} {} · 详情 ", self.level.icon(), self.level.label()),
                self.level.style(),
            ))
            .title_bottom(
                Line::from(Span::styled(keys, theme::Theme::dim())).alignment(Alignment::Right),
            )
            .border_style(self.level.style().remove_modifier(Modifier::BOLD));
        if scrolling && pop.width >= 48 {
            block = block.title_top(
                Line::from(Span::styled(
                    format!(
                        " {} / {} · {}/{} ",
                        short(&bindings.label("navigation.page_up")),
                        short(&bindings.label("navigation.page_down")),
                        self.scroll + 1,
                        self.rows.len()
                    ),
                    theme::Theme::dim(),
                ))
                .alignment(Alignment::Right),
            );
        }
        theme::clear_popup(f, pop);
        f.render_widget(block, pop);
        let lines = self
            .rows
            .iter()
            .skip(self.scroll)
            .take(self.viewport)
            .map(|s| Line::from(s.as_str()))
            .collect::<Vec<_>>();
        f.render_widget(Paragraph::new(lines).style(theme::Theme::body()), body);
        if scrolling {
            let mut state = ScrollbarState::new(self.rows.len())
                .position(self.scroll)
                .viewport_content_length(self.viewport);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                Rect::new(body.x, body.y, body.width + 1, body.height),
                &mut state,
            );
        }
        if let Some((level, text)) = &self.feedback {
            let footer = Rect::new(body.x, body.bottom(), body.width, feedback_height);
            f.render_widget(
                Paragraph::new(theme::fit(text, body.width as usize)).style(level.style()),
                footer,
            );
        }
    }
}

/// 避开顶栏与主体边框；极窄、极矮窗口按实际空间缩小，支持非零原点。
/// 摘要只放在当前弹框之外；空间不足时保留全文入口，不覆盖正在操作的内容。
pub(crate) fn toast_area(area: Rect, dialog: Option<Rect>) -> Option<Rect> {
    let Some(dialog) = dialog
        .map(|dialog| dialog.intersection(area))
        .filter(|dialog| !dialog.is_empty())
    else {
        return Some(area);
    };
    // 优先使用上方空隙，保留右上角习惯；其次右、左、下方，所有候选均与弹框分离。
    [
        Rect::new(area.x, area.y, area.width, dialog.y.saturating_sub(area.y)),
        Rect::new(
            dialog.right(),
            area.y,
            area.right().saturating_sub(dialog.right()),
            area.height,
        ),
        Rect::new(area.x, area.y, dialog.x.saturating_sub(area.x), area.height),
        Rect::new(
            area.x,
            dialog.bottom(),
            area.width,
            area.bottom().saturating_sub(dialog.bottom()),
        ),
    ]
    .into_iter()
    .find(|candidate| candidate.width >= 18 && candidate.height >= 3)
}

fn corner_area(area: Rect, width: u16, height: u16) -> Rect {
    let margin = u16::from(area.width >= 12);
    let top = if area.height >= 8 { 2 } else { 0 };
    let width = width.min(area.width.saturating_sub(margin * 2));
    Rect::new(
        area.right().saturating_sub(margin + width),
        area.y + top,
        width,
        height.min(
            area.height
                .saturating_sub(top + u16::from(area.height >= 8)),
        ),
    )
}

fn padded_body(inner: Rect) -> Rect {
    Rect::new(
        inner.x + u16::from(inner.width > 0),
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    )
}

/// 按终端列宽硬换行，保留多行、空格和长路径；不使用 Paragraph 的 u16 滚动偏移。
pub(super) fn wrap_text(text: &str, width: u16) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for ch in line.trim_end_matches('\r').replace('\t', "    ").chars() {
            let cells = Line::from(ch.to_string()).width();
            if used + cells > width as usize && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(ch);
            used += cells;
        }
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn notice_wrap_preserves_long_paths_and_error_tail() {
        let message = format!(
            "提交失败：E155011\n\n/{}\nEND_OF_ERROR",
            "中文 路径/".repeat(30)
        );
        for width in [4, 12, 28, 78, 138] {
            let rows = wrap_text(&message, width);
            assert!(rows
                .iter()
                .all(|s| Line::from(s.as_str()).width() <= width as usize));
            assert_eq!(rows.concat(), message.replace('\n', ""));
            assert!(rows.iter().any(String::is_empty));
        }
    }

    #[test]
    fn toast_area_stays_outside_dialogs_and_within_nonzero_viewports() {
        for origin in [0, 3] {
            for width in [24, 40, 64, 110, 180] {
                for height in [7, 12, 18, 30, 42] {
                    let area = Rect::new(origin, origin, width, height);
                    assert_eq!(toast_area(area, None), Some(area));
                    assert_eq!(toast_area(area, Some(area)), None);
                    for dialog in [
                        theme::centered(area, 86, 84, 30, 8),
                        Rect::new(area.x + 1, area.y + 3, width / 2, height / 2),
                        Rect::new(area.right(), area.bottom(), 10, 10),
                    ] {
                        if let Some(free) = toast_area(area, Some(dialog)) {
                            assert_eq!(free.intersection(area), free);
                            assert!(free.intersection(dialog).is_empty());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn toast_in_free_top_band_preserves_the_complete_dialog() {
        let area = Rect::new(0, 0, 180, 42);
        let dialog = Rect::new(10, 3, 160, 36);
        let free = toast_area(area, Some(dialog)).unwrap();
        assert_eq!(free, Rect::new(0, 0, 180, 3));
        let mut terminal = Terminal::new(TestBackend::new(180, 42)).unwrap();
        let mut panel = NoticePanel::with_level("TOAST_VISIBLE".into(), Level::Info);
        let frame = terminal
            .draw(|f| {
                for y in dialog.y..dialog.bottom() {
                    for x in dialog.x..dialog.right() {
                        f.buffer_mut()[(x, y)].set_symbol("D");
                    }
                }
                panel.render_toast(f, free, "Ctrl+n");
            })
            .unwrap();
        for y in dialog.y..dialog.bottom() {
            for x in dialog.x..dialog.right() {
                assert_eq!(frame.buffer[(x, y)].symbol(), "D");
            }
        }
        let text: String = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("TOAST_VISIBLE"));
    }

    #[test]
    fn short_toast_only_shows_feedback_without_redundant_titles_or_keys() {
        let mut panel = NoticePanel::with_level("已取消".into(), Level::Info);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let frame = terminal
            .draw(|f| panel.render_toast(f, f.area(), "Ctrl+n / Ctrl+x n"))
            .unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert!(text.contains("已取消"));
        for redundant in ["提示", "成功", "详情", "Ctrl+"] {
            assert!(!text.contains(redundant), "短反馈不应显示 {redundant}");
        }
        let occupied = frame
            .buffer
            .content
            .iter()
            .enumerate()
            .filter(|(_, cell)| !cell.symbol().trim().is_empty())
            .map(|(i, _)| (i % 80, i / 80))
            .collect::<Vec<_>>();
        assert_eq!(
            occupied.iter().map(|(_, y)| y).max().unwrap()
                - occupied.iter().map(|(_, y)| y).min().unwrap(),
            2
        );
        assert!(
            occupied.iter().map(|(x, _)| x).max().unwrap()
                - occupied.iter().map(|(x, _)| x).min().unwrap()
                < 18,
            "短反馈应按内容收紧宽度"
        );
    }

    #[test]
    fn cancelled_feedback_is_informational_without_changing_successful_results() {
        for message in [
            "已取消",
            "已取消提交",
            "已取消分支操作",
            "已取消丢弃本地改动",
        ] {
            assert_eq!(Notice::new(message).level, Level::Info, "{message}");
            assert_eq!(NoticePanel::new(message.into()).level, Level::Info);
        }
        assert_eq!(Notice::new("已提交 3 项").level, Level::Success);
        assert_eq!(
            Notice::success("已取消订阅").level,
            Level::Success,
            "显式等级仍应优先于文案推断"
        );
    }

    #[test]
    fn notice_toasts_keep_severity_without_unnecessary_detail_hints() {
        for (message, level, color) in [
            (
                "提交失败：/a/path/失败.sql",
                Level::Error,
                theme::Theme::danger().fg,
            ),
            ("已提交 3 项", Level::Success, theme::Theme::success().fg),
            (
                "⚠️ 实际提交了 0 项",
                Level::Warning,
                theme::Theme::caution().fg,
            ),
            ("排序：状态", Level::Info, theme::Theme::info().fg),
        ] {
            assert_eq!(Level::of(message), level);
            for width in [20, 40, 100] {
                let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
                let mut panel = NoticePanel::with_level(message.into(), level);
                let frame = terminal
                    .draw(|f| panel.render_toast(f, f.area(), "F4"))
                    .unwrap();
                let text = frame
                    .buffer
                    .content
                    .iter()
                    .flat_map(|c| c.symbol().chars())
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>();
                assert!(!text.contains("F4详情"), "完整正文无需详情提示");
                assert_eq!(
                    text.contains(level.label()),
                    matches!(level, Level::Warning | Level::Error)
                );
                assert!(frame.buffer.content.iter().any(|c| Some(c.fg) == color));
            }
        }
        assert_eq!(Level::of("已复制：/失败.sql"), Level::Success);
    }

    #[test]
    fn transient_notices_expire_but_errors_persist() {
        use std::time::{Duration, Instant};
        let base = Instant::now();
        let later = |secs: u64| base + Duration::from_secs(secs);

        // 提示与成功：8 秒内还在，之后清掉。
        for notice in [Notice::info("已勾选 3 项"), Notice::success("已提交")] {
            assert!(!notice.expired_at(later(7)));
            assert!(notice.expired_at(later(9)));
        }
        // 警告宽限到 15 秒。
        let warning = Notice::warning("有 2 项未纳管");
        assert!(!warning.expired_at(later(14)));
        assert!(warning.expired_at(later(16)));
        // 错误永不过期：它描述已经发生的事，用户可能还没看见。
        let error = Notice::error("提交失败：连接被拒绝");
        assert!(!error.expired_at(later(600)));
    }

    #[test]
    fn explicit_levels_beat_guessing_from_text() {
        // 路径里含"失败"二字：文本推断会误判成错误，显式等级不会。
        let path = Notice::info("已选中 docs/失败案例.txt");
        assert_eq!(path.level, Level::Info);
        assert_eq!(Notice::error("提交失败").level, Level::Error);
        assert_eq!(Notice::warning("没有可提交的项").level, Level::Warning);
    }

    #[test]
    fn notice_scroll_and_resize_reach_complete_error_tail() {
        let message = format!(
            "提交失败：E155011\n{}\nEND_OF_ERROR",
            "very/long/中文 path/".repeat(200)
        );
        let mut panel = NoticePanel::new(message.clone());
        for (width, height) in [(100, 24), (30, 10), (80, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| panel.render(f, f.area())).unwrap();
            panel.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
            let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
            let text = frame
                .buffer
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("END_OF_ERROR"));
            assert_eq!(panel.message(), message);
            assert!(frame
                .buffer
                .content
                .iter()
                .any(|cell| Some(cell.fg) == theme::Theme::danger().fg));
            panel.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
            assert_eq!(panel.scroll, 0);
        }
    }

    #[test]
    fn short_notices_and_details_stay_compact_in_the_upper_right() {
        for (width, height) in [(30, 10), (80, 24), (180, 60)] {
            for details in [false, true] {
                let mut panel =
                    NoticePanel::with_level("已切换到 A8_V26.1.12.4_ZZJR".into(), Level::Success);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                let area = Rect::new(2, 1, width - 4, height - 2);
                let frame = terminal
                    .draw(|f| {
                        f.render_widget(
                            Paragraph::new(
                                vec![".".repeat(width as usize); height as usize].join("\n"),
                            ),
                            f.area(),
                        );
                        if details {
                            panel.render(f, area);
                        } else {
                            panel.render_toast(f, area, "F4");
                        }
                    })
                    .unwrap();
                let changed = frame
                    .buffer
                    .content
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.symbol() != ".")
                    .map(|(i, _)| ((i % width as usize) as u16, (i / width as usize) as u16))
                    .collect::<Vec<_>>();
                let left = changed.iter().map(|(x, _)| *x).min().unwrap();
                let right = changed.iter().map(|(x, _)| *x).max().unwrap();
                let top = changed.iter().map(|(_, y)| *y).min().unwrap();
                let bottom = changed.iter().map(|(_, y)| *y).max().unwrap();
                assert_eq!(right, area.right() - 2);
                assert_eq!(top, area.y + 2);
                assert!(bottom - top < 5, "短消息不能占满高度");
                assert!(left >= area.x);
                assert!(right - left < 60, "宽窗口中的短消息仍须紧凑");
                let text = frame
                    .buffer
                    .content
                    .iter()
                    .flat_map(|c| c.symbol().chars())
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>();
                if details {
                    assert!(text.contains("成功") && text.contains("Esc关闭"));
                } else {
                    assert!(!text.contains("成功") && !text.contains("F4详情"));
                }
                assert_eq!(panel.message(), "已切换到 A8_V26.1.12.4_ZZJR");
            }
        }
    }

    #[test]
    fn long_toast_is_capped_and_details_keep_copy_and_scroll() {
        let message = format!("已完成：{}\nTAIL", "中文路径/".repeat(100));
        let mut panel = NoticePanel::with_level(message.clone(), Level::Info);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let frame = terminal
            .draw(|f| panel.render_toast(f, f.area(), "Ctrl+n / Ctrl+x n"))
            .unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(text.contains('…'));
        assert!(!text.contains("TAIL"));
        let compact = text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert!(compact.contains("Ctrl+n详情"));
        assert!(!compact.contains("Ctrl+xn"), "兼容别名不应挤占摘要边框");
        let unbound = terminal
            .draw(|f| panel.render_toast(f, f.area(), "未绑定"))
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!unbound.contains("未绑定") && !unbound.contains("详情"));
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
            Action::Copy
        ));
        assert_eq!(panel.message(), message);
        terminal.draw(|f| panel.render(f, f.area())).unwrap();
        panel.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        assert!(frame
            .buffer
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
            .contains("TAIL"));
        panel.feedback(Level::Success, "已复制完整提示".into());
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .flat_map(|c| c.symbol().chars())
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        assert!(text.contains("已复制完整提示"));
        assert_eq!(panel.message(), message);
    }

    #[test]
    fn notice_render_survives_tiny_windows() {
        for width in [0, 1, 5, 12, 20] {
            for height in [0, 1, 2, 3, 7] {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                let mut panel = NoticePanel::new("错误：中文路径\nTAIL".into());
                terminal
                    .draw(|f| panel.render_toast(f, f.area(), "F4"))
                    .unwrap();
                terminal.draw(|f| panel.render(f, f.area())).unwrap();
            }
        }
    }
}
