//! 弹框公共外壳：尺寸按内容类型选择，标题嵌在边框中，不占正文行。
//!
//! 标题优先级：关闭区与危险等级 > 操作名 > 范围与统计。
//! 文本按终端显示列宽截断；关闭区与鼠标命中使用同一个矩形。
//! 正文布局、底部按键和取消行为仍由各面板负责。
//!
//! 等待和简单确认使用按内容收紧的 Compact；编辑使用 Form，并保留
//! 检出 16 行、分支表单 18 行等硬下限；历史、仓库和 diff 使用 Browser。
//! 提交编辑器的窄屏/抽屉布局以及通知的右上角位置属于已有交互约定。

use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders},
};

use super::theme::{self, Theme};

pub(crate) enum Size {
    Compact { width: u16, height: u16 },
    Form { min_height: u16 },
    Browser,
}

impl Size {
    pub(crate) fn area(self, viewport: Rect) -> Rect {
        let (width, height) = match self {
            Self::Compact { width, height } => (
                width.min(viewport.width.saturating_sub(4).max(viewport.width.min(30))),
                height.min(viewport.height),
            ),
            Self::Form { min_height } => (
                (u32::from(viewport.width) * 85 / 100) as u16,
                ((u32::from(viewport.height) * 80 / 100) as u16).max(min_height),
            ),
            Self::Browser => (
                (u32::from(viewport.width) * 92 / 100) as u16,
                (u32::from(viewport.height) * 90 / 100) as u16,
            ),
        };
        let width = match self {
            Self::Form { .. } => width.clamp(60, 96),
            Self::Browser => width.max(30),
            Self::Compact { .. } => width,
        }
        .min(viewport.width);
        let height = match self {
            Self::Browser => height.max(8),
            _ => height,
        }
        .min(viewport.height);
        Rect::new(
            viewport.x + viewport.width.saturating_sub(width) / 2,
            viewport.y + viewport.height.saturating_sub(height) / 2,
            width,
            height,
        )
    }
}

/// 与原有鼠标关闭按钮保持相同位置；所有标题必须先扣除此区域。
pub(crate) fn close_area(area: Rect) -> Option<Rect> {
    (area.width >= 8 && area.height >= 3).then(|| Rect::new(area.right() - 5, area.y, 3, 1))
}

pub(crate) struct Dialog {
    title: String,
    context: Option<String>,
    metadata: Option<String>,
    badge: Option<(String, Style)>,
    focus: Option<bool>,
    accent: Style,
    border: Style,
    closable: bool,
}

impl Dialog {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            context: None,
            metadata: None,
            badge: None,
            focus: None,
            accent: Theme::title(),
            border: Theme::border_active(),
            closable: true,
        }
    }

    pub(crate) fn context(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }

    pub(crate) fn metadata(mut self, metadata: impl Into<String>) -> Self {
        self.metadata = Some(metadata.into());
        self
    }

    pub(crate) fn badge(mut self, badge: impl Into<String>, style: Style) -> Self {
        self.badge = Some((badge.into(), style));
        self
    }

    pub(crate) fn accent(mut self, style: Style) -> Self {
        self.accent = style;
        self.border = style;
        self
    }

    /// 子面板也使用同一标题规则，但不占用宿主的关闭区。
    pub(crate) fn pane(mut self, focused: bool) -> Self {
        self.focus = Some(focused);
        self.closable = false;
        self
    }

    pub(crate) fn block(self, area: Rect) -> Block<'static> {
        let mut available = usize::from(area.width.saturating_sub(2));
        let close_width = if self.closable && close_area(area).is_some() {
            5
        } else {
            0
        };
        available = available.saturating_sub(close_width);
        let secondary = Theme::dim().remove_modifier(Modifier::BOLD);
        let title = single_line(&self.title);
        let badge = self
            .badge
            .map(|(text, style)| (format!(" [{}]", single_line(&text)), style));
        let badge_width = badge
            .as_ref()
            .map_or(0, |(text, _)| theme::display_width(text));
        let marker = match self.focus {
            Some(true) => "● ",
            Some(false) => "○ ",
            None => "",
        };
        let fixed = theme::display_width(marker) + badge_width + 2;

        // 统计放不下时整段隐藏，不挤掉操作名、等级或右上角关闭按钮。
        let metadata = self
            .metadata
            .map(|text| format!(" {} ", single_line(&text)))
            .filter(|text| {
                theme::display_width(text) + fixed + theme::display_width(&title).min(8) + 1
                    <= available
            });
        let metadata_width = metadata
            .as_ref()
            .map_or(0, |text| theme::display_width(text) + 1);
        let title_budget = available.saturating_sub(fixed + metadata_width);
        let mut spans = vec![Span::raw(" ")];
        if !marker.is_empty() {
            spans.push(Span::styled(
                marker,
                if self.focus == Some(true) {
                    Theme::hotkey()
                } else {
                    secondary
                },
            ));
        }
        spans.push(Span::styled(
            fit(&title, title_budget),
            if self.focus == Some(false) {
                secondary
            } else {
                self.accent
            },
        ));
        if let Some((badge, style)) = badge {
            spans.push(Span::styled(
                fit(
                    &badge,
                    available.saturating_sub(theme::display_width(marker) + 2),
                ),
                style,
            ));
        }
        if let Some(context) = self.context {
            let remaining = title_budget.saturating_sub(theme::display_width(&title));
            if remaining >= 5 {
                spans.push(Span::styled(
                    fit(&format!(" · {}", single_line(&context)), remaining),
                    secondary,
                ));
            }
        }
        spans.push(Span::raw(" "));
        let border = if self.focus == Some(false) {
            Theme::border()
        } else {
            self.border
        };
        let mut block = theme::block()
            .borders(Borders::ALL)
            .title_style(Style::default())
            .border_style(border.remove_modifier(Modifier::BOLD))
            .title(Line::from(spans));
        if let Some(metadata) = metadata {
            block = block.title_top(
                Line::from(Span::styled(
                    format!("{metadata}{}", " ".repeat(close_width)),
                    secondary,
                ))
                .alignment(Alignment::Right),
            );
        }
        block
    }
}

fn single_line(text: &str) -> String {
    text.trim()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// 复用 ratatui 的字素迭代器，避免截断中文、组合音标或 emoji 序列。
pub(crate) fn fit(text: &str, width: usize) -> String {
    if theme::display_width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let span = Span::raw(text);
    let mut output = String::new();
    let mut used = 0;
    for grapheme in span.styled_graphemes(Style::default()) {
        let columns = theme::display_width(grapheme.symbol);
        if used + columns > width - 1 {
            break;
        }
        output.push_str(grapheme.symbol);
        used += columns;
    }
    output.push('…');
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

    fn draw(width: u16, dialog: Dialog, close: bool) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width + 6, 9)).unwrap();
        terminal
            .draw(|frame| {
                let area = Rect::new(3, 2, width, 5);
                frame.render_widget(dialog.block(area), area);
                if close {
                    theme::close_button(frame, area);
                }
            })
            .unwrap()
            .buffer
            .clone()
    }

    fn row(buffer: &Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn long_titles_metadata_and_controls_never_overwrite_close_or_corners() {
        for width in [8, 12, 18, 30, 48, 72, 120] {
            let make = || {
                Dialog::new("读取提交历史".repeat(30))
                    .context("/中文目录/项目/分支\n不允许换行\t范围")
                    .metadata("100 / 100 条")
            };
            let plain = draw(width, make(), false);
            let closed = draw(width, make(), true);
            let area = Rect::new(3, 2, width, 5);
            let close = close_area(area).unwrap();
            for x in close.x..close.right() {
                assert!(
                    matches!(plain[(x, area.y)].symbol(), " " | "─"),
                    "标题侵占关闭区，宽度 {width}"
                );
            }
            assert_eq!(closed[(close.x + 1, area.y)].symbol(), "×");
            assert_eq!(closed[(area.x, area.y)].symbol(), "╭");
            assert_eq!(closed[(area.right() - 1, area.y)].symbol(), "╮");
            assert!(!row(&closed, area.y).contains("\t"));
        }
    }

    #[test]
    fn danger_badge_survives_long_titles_and_metadata_is_dropped_first() {
        let buffer = draw(
            32,
            Dialog::new("删除工作副本和本地文件".repeat(20))
                .badge("高危·不可撤销", Theme::danger())
                .metadata("100 / 100 条"),
            true,
        );
        let header = row(&buffer, 2).replace(' ', "");
        assert!(header.contains("[高危·不可撤销]"));
        assert!(!header.contains("100/100"));
        assert!(header.contains('…'));
    }

    #[test]
    fn operation_precedes_long_path_and_focus_marker_has_stable_width() {
        let buffer = draw(
            48,
            Dialog::new("提交历史").context("很长的路径/".repeat(20)),
            true,
        );
        let header = row(&buffer, 2).replace(' ', "");
        assert!(header.contains("提交历史"));
        assert!(header.contains('…'));
        for focused in [true, false] {
            let buffer = draw(
                32,
                Dialog::new("版本").pane(focused).metadata("100 条"),
                false,
            );
            let header = row(&buffer, 2).replace(' ', "");
            assert!(header.contains(if focused { "●版本" } else { "○版本" }));
            assert!(header.contains("100条"));
        }
    }

    #[test]
    fn truncation_preserves_graphemes_and_terminal_column_limits() {
        assert_eq!(fit("e\u{301}e\u{301}e\u{301}", 2), "e\u{301}…");
        for text in ["中文标题", "👩‍💻👩‍💻👩‍💻", "e\u{301}e\u{301}e\u{301}"]
        {
            for width in 0..12 {
                assert!(theme::display_width(&fit(text, width)) <= width);
            }
        }
    }

    #[test]
    fn sizes_stay_within_viewport_and_forms_keep_required_height() {
        for (width, height) in [(0, 0), (1, 1), (30, 8), (80, 24), (240, 80)] {
            let viewport = Rect::new(4, 3, width, height);
            for size in [
                Size::Compact {
                    width: 72,
                    height: 9,
                },
                Size::Form { min_height: 18 },
                Size::Browser,
            ] {
                let area = size.area(viewport);
                assert_eq!(area.intersection(viewport), area);
            }
            let form = Size::Form { min_height: 18 }.area(viewport);
            assert!(form.height >= height.min(18));
        }
    }
}
