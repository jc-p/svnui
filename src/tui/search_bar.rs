//! 面板内的搜索显示：只分配空间和绘制，不持有查询、焦点或后台任务。

use ratatui::{
    layout::{Alignment, Rect},
    text::{Line, Span},
    widgets::{Borders, Paragraph},
    Frame,
};

use super::{icons, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchTarget {
    Files,
    History,
    Preview,
    Projects,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SearchLayout {
    pub body: Rect,
    pub input: Option<Rect>,
    pub clear: Option<Rect>,
    pub button: Option<Rect>,
}

pub(crate) struct SearchButton<'a> {
    pub icon: &'a str,
    pub active: bool,
}

pub(crate) struct SearchBar<'a> {
    pub label: &'a str,
    pub query: &'a str,
    pub placeholder: &'a str,
    pub count: &'a str,
    pub scope: &'a str,
    pub hint: &'a str,
    pub editing: bool,
}

impl SearchBar<'_> {
    /// 小窗口减少装饰行；即使正在输入，也至少给正文留一行。
    pub fn layout(area: Rect) -> SearchLayout {
        let height = if area.height >= 8 && area.width >= 24 {
            4
        } else if area.height >= 4 {
            2
        } else {
            u16::from(area.height >= 2)
        };
        let bordered = height == 4;
        let input = Rect::new(
            area.x + u16::from(bordered),
            area.y + u16::from(bordered),
            area.width.saturating_sub(u16::from(bordered) * 2),
            u16::from(height > 0),
        );
        SearchLayout {
            body: Rect::new(area.x, area.y + height, area.width, area.height - height),
            input: (!input.is_empty()).then_some(input),
            clear: (input.width >= 12).then(|| Rect::new(input.right() - 3, input.y, 3, 1)),
            button: None,
        }
    }

    pub fn render(&self, f: &mut Frame, area: Rect) -> SearchLayout {
        self.render_with_button(f, area, None)
    }

    /// 附加按钮与关键词、清空按钮分别分配命中区，避免点击按钮进入文字编辑。
    pub fn render_with_button(
        &self,
        f: &mut Frame,
        area: Rect,
        button: Option<SearchButton<'_>>,
    ) -> SearchLayout {
        let mut layout = Self::layout(area);
        let height = layout.body.y - area.y;
        let Some(mut input) = layout.input else {
            return layout;
        };
        let border_style = if self.editing {
            theme::Theme::border_active()
        } else {
            theme::Theme::border()
        };
        if height == 4 {
            let title = if area.width >= 42 {
                format!(" {} {} ", icons::PREVIEW, self.label)
            } else {
                format!(" {} ", self.label)
            };
            let mut block = theme::block()
                .borders(Borders::ALL)
                .border_style(border_style)
                .title(Span::styled(title.clone(), theme::Theme::info()));
            if theme::display_width(&title) + theme::display_width(self.count) + 4
                <= area.width as usize
            {
                block = block.title_top(
                    Line::from(Span::styled(
                        format!(" {} ", self.count),
                        theme::Theme::hotkey(),
                    ))
                    .alignment(Alignment::Right),
                );
            }
            f.render_widget(block, Rect::new(area.x, area.y, area.width, 3));
        }
        if let Some(button) = button.filter(|_| input.width >= 6) {
            let hit = Rect::new(input.right() - 3, input.y, 3, 1);
            input.width -= 3;
            layout.input = Some(input);
            layout.button = Some(hit);
            layout.clear = (input.width >= 12).then(|| Rect::new(input.right() - 3, input.y, 3, 1));
            f.render_widget(
                Paragraph::new(format!(" {} ", button.icon)).style(if button.active {
                    theme::Theme::input_active()
                } else {
                    theme::Theme::hotkey()
                }),
                hit,
            );
        }
        let clear_width = u16::from(layout.clear.is_some()) * 3;
        let content = Rect::new(input.x, input.y, input.width.saturating_sub(clear_width), 1);
        let text = if self.query.is_empty() && !self.editing {
            self.placeholder.to_owned()
        } else if self.editing {
            format!(
                "{}▏",
                tail(self.query, content.width.saturating_sub(2) as usize)
            )
        } else {
            theme::fit(self.query, content.width.saturating_sub(1) as usize)
        };
        f.render_widget(
            Paragraph::new(format!(" {text}")).style(if self.query.is_empty() {
                theme::Theme::dim()
            } else {
                theme::Theme::body()
            }),
            content,
        );
        if let Some(clear) = layout.clear {
            if self.query.is_empty() {
                layout.clear = None;
            } else {
                f.render_widget(Paragraph::new(" × ").style(theme::Theme::hotkey()), clear);
            }
        }
        if height >= 2 {
            let meta = Rect::new(area.x, area.y + height - 1, area.width, 1);
            let hint_width = theme::display_width(self.hint);
            let label = if height == 4 {
                self.scope.to_owned()
            } else {
                format!("{} · {}", self.label, self.count)
            };
            let available = (meta.width as usize).saturating_sub(hint_width + 2);
            let left = theme::fit(&label, available);
            let gap =
                (meta.width as usize).saturating_sub(theme::display_width(&left) + hint_width);
            let line = if hint_width <= meta.width as usize {
                Line::from(vec![
                    Span::styled(left, theme::Theme::dim()),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(self.hint, theme::Theme::info()),
                ])
            } else {
                Line::from(Span::styled(
                    theme::fit(self.hint, meta.width as usize),
                    theme::Theme::info(),
                ))
            };
            f.render_widget(Paragraph::new(line), meta);
        }
        layout
    }
}

/// 输入框横向跟随光标，不改变原始关键词或查询结果。
fn tail(text: &str, width: usize) -> &str {
    let mut used = 0;
    let mut start = text.len();
    for (index, ch) in text.char_indices().rev() {
        let cells = theme::display_width(&ch.to_string());
        if used + cells > width {
            break;
        }
        used += cells;
        start = index;
    }
    &text[start..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn date_button_is_visible_with_empty_query_and_separate_from_input_and_clear() {
        for query in ["", "中文关键词TAIL"] {
            for width in [12, 24, 80] {
                let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
                terminal
                    .draw(|f| {
                        let layout = SearchBar {
                            label: "搜索历史",
                            query,
                            placeholder: "关键词",
                            count: "0 条",
                            scope: "不限时间",
                            hint: "t 时间范围",
                            editing: !query.is_empty(),
                        }
                        .render_with_button(
                            f,
                            f.area(),
                            Some(SearchButton {
                                icon: icons::CALENDAR,
                                active: false,
                            }),
                        );
                        let button = layout.button.unwrap();
                        assert!(button.intersection(layout.input.unwrap()).is_empty());
                        assert!(button.intersection(layout.body).is_empty());
                        if let Some(clear) = layout.clear {
                            assert!(button.intersection(clear).is_empty());
                        }
                        assert_eq!(
                            f.buffer_mut()[(button.x + 1, button.y)].symbol(),
                            icons::CALENDAR
                        );
                    })
                    .unwrap();
            }
        }
    }

    #[test]
    fn search_layout_keeps_body_and_input_disjoint_at_every_size() {
        for width in [0, 1, 12, 24, 40, 80] {
            for height in [0, 1, 2, 4, 8, 20] {
                let mut terminal = Terminal::new(TestBackend::new(width + 4, height + 4)).unwrap();
                let area = Rect::new(2, 2, width, height);
                let frame = terminal
                    .draw(|f| {
                        let layout = SearchBar {
                            label: "搜索历史",
                            query: "很长的中文关键词/文件路径/TAIL",
                            placeholder: "说明、作者或修订号",
                            count: "3 / 20 条",
                            scope: "当前路径",
                            hint: "Enter 查询 SVN · Esc 取消",
                            editing: true,
                        }
                        .render(f, area);
                        assert_eq!(layout.body.intersection(area), layout.body);
                        if height > 0 {
                            assert!(layout.body.height > 0);
                        }
                        if let Some(input) = layout.input {
                            assert!(input.intersection(layout.body).is_empty());
                            assert_eq!(input.intersection(area), input);
                        }
                    })
                    .unwrap();
                if width >= 24 && height >= 4 {
                    let text = frame
                        .buffer
                        .content
                        .iter()
                        .map(|c| c.symbol())
                        .collect::<String>();
                    assert!(text.contains("TAIL"), "输入尾部应可见");
                }
            }
        }
    }
}
