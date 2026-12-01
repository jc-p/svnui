//! 统一的等待指示组件。
//!
//! ## 为什么要有这个文件
//!
//! 之前顶栏里是手写的一段拼接：spinner、滑动色块、计时各拼一遍，
//! 别的地方再要"等待中"就得复制一遍。而**复制一遍的结果一定是某一处
//! 忘了同步** —— 有的地方在动、有的地方是静止字符，看着像 bug。
//!
//! 这里把"帧怎么算"和"长什么样"收在一处，调用方只给三样东西：
//! 正在干什么、过了多久、可选的补充信息。
//!
//! ## 帧号为什么不存计数器
//!
//! 帧号只由"过了多少毫秒"推出来，不存计数器。存计数器就得在每次重绘
//! 时 `++`，而重绘时机由事件循环的 poll 决定 —— 一旦某个分支忘了 ++，
//! 动画就卡住不动，表现为一个**静止的色块**（这正是之前 `⟳` 给人的
//! 感觉）。由时间推导则永远在动。
//!
//! ## 两种形态
//!
//! - `spans()`：一行，给顶部状态栏这类"条状"区域。
//! - `render()`：带边框的居中块，给整屏等待用（`Clear` 由调用方负责）。
//!
//! 两种共用同一套帧计算，所以不管出现在哪儿，动起来都是同一个节奏。

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use crate::tui::{
    dialog::{Dialog, Size},
    theme,
};

/// spinner 的帧序列。
///
/// 盲文点字：字体覆盖好、只占 1 列宽，比 `|/-\` 那套 ASCII 转起来细腻。
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// spinner 每帧停留多久。
const FRAME_MS: u128 = 100;

/// 滑动色块：轨道总宽 / 滑块宽。
const TRACK_W: usize = 10;
const BLOCK_W: usize = 3;

/// 滑块走一格停留多久。
const SLIDE_MS: u128 = 120;

/// 转动的等待指示。
///
/// 入参是"已经过了多少毫秒"，出参是该时刻该显示的那一帧。
pub fn frame(ms: u128) -> &'static str {
    SPINNER_FRAMES[(ms / FRAME_MS) as usize % SPINNER_FRAMES.len()]
}

/// 往复滑动的色块（不确定进度条）。
///
/// 走到头再折返回来。用 `░` 铺轨道、`▓` 做滑块，**总宽度恒定** ——
/// 顶栏不会因为动画推进而忽长忽短、把右边的字推来推去。
pub fn slide(ms: u128) -> String {
    let span = TRACK_W - BLOCK_W; // 滑块能走到的最远处
    let period = span * 2; // 一去一回
    let t = (ms / SLIDE_MS) as usize % period;
    let start = if t < span { t } else { period - 1 - t };
    format!(
        "{}{}{}",
        "░".repeat(start),
        "▓".repeat(BLOCK_W),
        "░".repeat(TRACK_W - BLOCK_W - start)
    )
}

/// 等待指示。
///
/// `ms` 由调用方算好后传进来（通常是 `start.elapsed().as_millis()`），
/// 组件自己不记时间 —— 记时间就得管生命周期，而 busy 的起止在
/// `App` 里已经统一了，组件只管"给定时刻该长什么样"。
pub struct Loading<'a> {
    label: &'a str,
    ms: u128,
    /// 补充信息，比如检出的"正在落盘第几项"。
    detail: Option<&'a str>,
    context: Option<&'a str>,
    /// 是否显示计时。
    with_elapsed: bool,
}

impl<'a> Loading<'a> {
    /// 等待状态只有少量文字，避免随终端尺寸扩张成空白大面板。
    pub(crate) fn popup_area(area: Rect) -> Rect {
        Size::Compact {
            width: 72,
            height: 9,
        }
        .area(area)
    }

    pub fn new(label: &'a str, ms: u128) -> Self {
        Self {
            label,
            ms,
            detail: None,
            context: None,
            with_elapsed: true,
        }
    }

    /// 补一行细节（如 `1284 项 …A8/xxx.c`）。
    pub fn detail(mut self, d: Option<&'a str>) -> Self {
        self.detail = d;
        self
    }

    pub(crate) fn context(mut self, context: &'a str) -> Self {
        self.context = Some(context);
        self
    }
    /// 拼成一行，给顶栏这类条状区域。
    ///
    /// 返回 `Vec<Span>` 而不是单个 `Span`：三段各有自己的颜色，
    /// 合成一个 Span 就只能共用一种，计时和细节会跟正文糊在一起。
    pub fn spans(&self) -> Vec<Span<'static>> {
        let mut v = vec![
            Span::styled(format!(" {} ", frame(self.ms)), theme::Theme::props()),
            Span::styled(format!("{} ", slide(self.ms)), theme::Theme::props()),
            Span::styled(format!("{} …", self.label), theme::Theme::title()),
        ];

        if let Some(d) = self.detail {
            if !d.is_empty() {
                v.push(Span::styled(format!(" {}", d), theme::Theme::dim()));
            }
        }

        if self.with_elapsed {
            v.push(Span::styled(
                format!(" {:.1}s ", self.ms as f64 / 1000.0),
                theme::Theme::props(),
            ));
        }

        v
    }

    /// 一行版（不需要拆 Span 时用）。
    pub fn line(&self) -> Line<'static> {
        Line::from(self.spans())
    }

    /// 带边框的居中块。
    ///
    /// 给"整屏只剩等待"的场景（比如还没有工作副本、正在拉大仓库）。
    /// `Clear` 不在这里画 —— 调用方才知道底下盖着什么。
    pub fn render(&self, f: &mut Frame, area: Rect) {
        let mut dialog = Dialog::new(self.label);
        if let Some(context) = self.context {
            dialog = dialog.context(context);
        }
        let block = dialog.block(area);

        let inner = block.inner(area);
        f.render_widget(block, area);

        let detail = self
            .detail
            .filter(|detail| !detail.is_empty())
            .unwrap_or("正在处理，请稍候");
        let hint = "进行中，请稍候（Esc 不会中断已启动的操作）";
        let width = usize::from(inner.width.max(1));
        let detail_height = theme::display_width(detail).div_ceil(width).min(2) as u16;
        let hint_height = theme::display_width(hint).div_ceil(width).min(2) as u16;
        let height = (3 + detail_height + hint_height).min(inner.height);
        let body = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(height) / 2,
            inner.width,
            height,
        );
        // 内容整体居中；状态、说明和辅助提示之间各留一行。
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(detail_height),
                Constraint::Length(1),
                Constraint::Length(hint_height),
            ])
            .split(body);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {}  处理中", frame(self.ms)),
                    theme::Theme::props(),
                ),
                Span::styled(
                    if self.with_elapsed {
                        format!("  ·  已耗时 {:.1}s", self.ms as f64 / 1000.0)
                    } else {
                        String::new()
                    },
                    theme::Theme::dim(),
                ),
            ]))
            .alignment(Alignment::Center),
            rows[0],
        );

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(detail, theme::Theme::text())))
                .wrap(Wrap { trim: true })
                .alignment(Alignment::Center),
            rows[2],
        );

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, theme::Theme::dim())))
                .wrap(Wrap { trim: true })
                .alignment(Alignment::Center),
            rows[4],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn popup_stays_compact_and_centered_inside_offset_viewports() {
        for (width, height) in [(0, 0), (1, 1), (30, 5), (64, 18), (160, 44)] {
            let viewport = Rect::new(3, 2, width, height);
            let popup = Loading::popup_area(viewport);
            assert_eq!(popup.intersection(viewport), popup);
            assert!(popup.width <= 72 && popup.height <= 9);
            assert!(viewport.right() - popup.right() >= popup.x - viewport.x);
            assert!(viewport.bottom() - popup.bottom() >= popup.y - viewport.y);
        }
    }

    #[test]
    fn loading_centers_content_and_keeps_timer_detail_and_escape_hint() {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        let frame = terminal
            .draw(|frame| {
                Loading::new("读取提交历史", 30_000)
                    .detail(Some("正在向服务器取提交记录"))
                    .render(frame, frame.area());
            })
            .unwrap();
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(text.contains("30.0s"));
        assert!(text.contains("正在向服务器取提交记录"));
        assert!(text.contains("Esc不会中断已启动的操作"));
        assert!((6..14).any(|y| (1..79).any(|x| frame.buffer[(x, y)].symbol() == "处")));
        assert!((1..5).all(|y| (1..79).all(|x| frame.buffer[(x, y)].symbol() == " ")));
    }

    #[test]
    fn loading_renders_in_tiny_and_narrow_viewports() {
        for (width, height) in [(0, 0), (1, 1), (12, 3), (30, 9)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    Loading::new("读取提交历史", 0)
                        .detail(Some("正在向服务器取提交记录"))
                        .render(frame, frame.area());
                })
                .unwrap();
        }
    }
}
