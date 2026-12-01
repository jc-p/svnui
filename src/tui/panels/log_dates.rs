//! 历史日期范围编辑器；草稿独立保存，取消不会改变当前查询。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Margin, Rect},
    text::Line,
    widgets::{Borders, Paragraph},
    Frame,
};

use crate::{history_dates::DateRange, tui::theme};
use time::{Date, OffsetDateTime};

pub(crate) enum DateAction {
    Keep,
    Cancel,
    Apply(DateRange),
}

pub(crate) struct LogDatePanel {
    fields: [String; 2],
    cursor: [usize; 2],
    focus: usize,
    error: Option<String>,
    hits: [Rect; 4],
}

impl LogDatePanel {
    pub fn new(dates: &DateRange) -> Self {
        Self::with_today(
            dates,
            OffsetDateTime::now_local()
                .map(|now| now.date())
                .map_err(|_| "无法读取本地今天，请检查系统时区".to_owned()),
        )
    }

    fn with_today(dates: &DateRange, today: Result<Date, String>) -> Self {
        // 仅为首次选择预填今天；已应用的单边日期仍按用户的原值编辑。
        let (end, error) = if dates.is_empty() {
            match today {
                Ok(day) => (Some(day), None),
                Err(error) => (None, Some(error)),
            }
        } else {
            (dates.end, None)
        };
        let fields =
            [dates.start, end].map(|day| day.map(|day| day.to_string()).unwrap_or_default());
        let cursor = fields.each_ref().map(String::len);
        Self {
            fields,
            cursor,
            focus: 0,
            error,
            hits: [Rect::default(); 4],
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> DateAction {
        match key.code {
            KeyCode::Esc => return DateAction::Cancel,
            KeyCode::Tab => self.focus = (self.focus + 1) % 4,
            KeyCode::BackTab => self.focus = (self.focus + 3) % 4,
            KeyCode::Enter => return self.apply(),
            KeyCode::Char(' ') if self.focus >= 2 => return self.apply(),
            _ if self.focus >= 2 => {}
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.fields[self.focus].clear();
                self.cursor[self.focus] = 0;
                self.error = None;
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && (ch.is_ascii_digit() || ch == '-') =>
            {
                if self.fields[self.focus].len() < 10 {
                    self.fields[self.focus].insert(self.cursor[self.focus], ch);
                    self.cursor[self.focus] += 1;
                    self.error = None;
                }
            }
            KeyCode::Backspace => {
                if self.cursor[self.focus] > 0 {
                    self.cursor[self.focus] -= 1;
                    self.fields[self.focus].remove(self.cursor[self.focus]);
                    self.error = None;
                }
            }
            KeyCode::Delete => {
                if self.cursor[self.focus] < self.fields[self.focus].len() {
                    self.fields[self.focus].remove(self.cursor[self.focus]);
                    self.error = None;
                }
            }
            KeyCode::Left => self.cursor[self.focus] = self.cursor[self.focus].saturating_sub(1),
            KeyCode::Right => {
                self.cursor[self.focus] =
                    (self.cursor[self.focus] + 1).min(self.fields[self.focus].len())
            }
            KeyCode::Home => self.cursor[self.focus] = 0,
            KeyCode::End => self.cursor[self.focus] = self.fields[self.focus].len(),
            _ => {}
        }
        DateAction::Keep
    }

    pub fn paste(&mut self, text: &str) {
        if self.focus >= 2 {
            return;
        }
        let text = text.trim();
        if text.len() <= 10
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'-')
        {
            self.fields[self.focus] = text.to_owned();
            self.cursor[self.focus] = text.len();
            self.error = None;
        } else {
            self.error = Some("请粘贴 YYYY-MM-DD 格式的单个日期".into());
        }
    }

    fn apply(&mut self) -> DateAction {
        if self.focus == 2 {
            return DateAction::Apply(DateRange::default());
        }
        match DateRange::parse(&self.fields[0], &self.fields[1]) {
            Ok(dates) => DateAction::Apply(dates),
            Err(error) => {
                self.error = Some(error);
                DateAction::Keep
            }
        }
    }

    pub fn click(&mut self, x: u16, y: u16) -> DateAction {
        if let Some(focus) = self
            .hits
            .iter()
            .position(|rect| rect.contains((x, y).into()))
        {
            self.focus = focus;
            if focus >= 2 {
                return self.apply();
            }
            self.cursor[focus] = self.fields[focus].len();
        }
        DateAction::Keep
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) -> Rect {
        let width = area.width.min(66);
        let height = area.height.min(13);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        theme::clear_popup(f, rect);
        let block = theme::block()
            .borders(Borders::ALL)
            .title(" 搜索提交日志 · 时间范围 ");
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let body = inner.inner(Margin::new(1, 0));
        self.hits = [Rect::default(); 4];
        let mut row = |offset: u16, text: Line<'_>| {
            if offset < body.height {
                f.render_widget(
                    Paragraph::new(text),
                    Rect::new(body.x, body.y + offset, body.width, 1),
                );
            }
        };
        row(
            0,
            Line::from("按本地日期，包含两端当天；结束日期默认今天。"),
        );
        row(1, Line::from("格式 YYYY-MM-DD，留空表示不限。"));
        for index in 0..2 {
            let y = 3 + index as u16 * 2;
            if y >= body.height {
                continue;
            }
            let hit = Rect::new(body.x, body.y + y, body.width, 1);
            self.hits[index] = hit;
            let label = if index == 0 {
                "开始日期"
            } else {
                "结束日期"
            };
            let value = if self.fields[index].is_empty() {
                "YYYY-MM-DD"
            } else {
                &self.fields[index]
            };
            let style = if self.focus == index {
                theme::Theme::input_active()
            } else {
                theme::Theme::input()
            };
            row(y, Line::styled(format!(" {label}  {value:<10} "), style));
        }
        if body.height > 7 {
            let clear_width = body.width.min(16);
            let apply_x = body.x.saturating_add(clear_width).min(body.right());
            self.hits[2] = Rect::new(body.x, body.y + 7, clear_width, 1);
            self.hits[3] = Rect::new(
                apply_x,
                body.y + 7,
                body.right().saturating_sub(apply_x).min(10),
                1,
            );
            for (index, label) in [(2, "[ 不限时间 ]"), (3, "[ 应用 ]")] {
                let style = if self.focus == index {
                    theme::Theme::input_active()
                } else {
                    theme::Theme::input()
                };
                f.render_widget(Paragraph::new(label).style(style), self.hits[index]);
            }
        }
        if body.height > 8 {
            f.render_widget(
                Paragraph::new(
                    self.error
                        .as_deref()
                        .unwrap_or("Tab 切换 · Enter 应用 · Ctrl+U 清空 · Esc 取消"),
                )
                .style(if self.error.is_some() {
                    theme::Theme::danger()
                } else {
                    theme::Theme::dim()
                }),
                Rect::new(body.x, body.y + 8, body.width, 1),
            );
        }
        if self.focus < 2 {
            let hit = self.hits[self.focus];
            let x = hit
                .x
                .saturating_add(11)
                .saturating_add(self.cursor[self.focus] as u16);
            if hit.height > 0 && x < hit.right() {
                f.set_cursor_position((x, hit.y));
            }
        }
        rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn first_open_defaults_end_to_today_and_preserves_existing_ranges() {
        let today = Date::from_calendar_date(2026, time::Month::December, 1).unwrap();
        let mut panel = LogDatePanel::with_today(&DateRange::default(), Ok(today));
        assert_eq!(panel.fields, ["", "2026-12-01"]);
        panel.handle_key(key(KeyCode::Tab));
        panel.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(
            matches!(panel.handle_key(key(KeyCode::Enter)), DateAction::Apply(dates) if dates.is_empty())
        );
        for (start, end) in [
            ("2026-03-01", ""),
            ("", "2026-03-02"),
            ("2026-03-01", "2026-03-02"),
        ] {
            let dates = DateRange::parse(start, end).unwrap();
            let panel = LogDatePanel::with_today(&dates, Ok(today));
            assert_eq!(panel.fields, [start, end]);
        }
    }

    #[test]
    fn edits_validates_and_clears_without_leaking_draft() {
        let mut panel = LogDatePanel::new(&DateRange::default());
        panel.paste("2026-02-29");
        assert!(matches!(
            panel.handle_key(key(KeyCode::Enter)),
            DateAction::Keep
        ));
        assert!(panel.error.is_some());
        panel.paste("2024-02-29");
        panel.handle_key(key(KeyCode::Tab));
        panel.paste("2024-03-01");
        assert!(matches!(
            panel.handle_key(key(KeyCode::Enter)),
            DateAction::Apply(_)
        ));
        panel.handle_key(key(KeyCode::Tab));
        assert!(
            matches!(panel.handle_key(key(KeyCode::Enter)), DateAction::Apply(dates) if dates.is_empty())
        );
        assert!(matches!(
            panel.handle_key(key(KeyCode::Esc)),
            DateAction::Cancel
        ));
    }

    #[test]
    fn popup_layout_is_bounded_and_buttons_are_clickable() {
        for (width, height) in [(90, 30), (40, 12), (10, 4), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut panel = LogDatePanel::new(&DateRange::default());
            terminal
                .draw(|f| {
                    panel.render(f, f.area());
                })
                .unwrap();
            if height >= 13 {
                let hit = panel.hits[2];
                assert!(
                    matches!(panel.click(hit.x, hit.y), DateAction::Apply(dates) if dates.is_empty())
                );
            }
        }
    }
}
