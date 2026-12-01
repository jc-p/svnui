//! 本机提交信息历史：统一复制原文，不查询作者或改写当前草稿。

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    text::Line,
    widgets::{List, ListItem, ListState, Paragraph},
    Frame,
};

use crate::{
    message_history::{Entry, Page},
    tui::{
        keymap::{Context, KeyMap},
        panels::notice::Level,
        theme,
    },
};

pub enum Action {
    None,
    Close,
    Reload,
    Copy(String),
}

pub struct CommitHistoryPanel {
    entries: Vec<Entry>,
    selection: ListState,
    loading: bool,
    feedback: Option<(Level, String)>,
    scroll: usize,
    viewport: usize,
    rows: usize,
}

impl Default for CommitHistoryPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl CommitHistoryPanel {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            selection: ListState::default(),
            loading: true,
            feedback: None,
            scroll: 0,
            viewport: 0,
            rows: 0,
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn feedback(&mut self, level: Level, message: String) {
        self.feedback = Some((level, message));
    }

    pub(crate) fn loaded(&mut self, page: Page) {
        self.loading = false;
        self.entries = page.entries;
        self.selection
            .select((!self.entries.is_empty()).then_some(0));
        self.scroll = 0;
        if page.skipped > 0 {
            self.feedback(
                Level::Warning,
                format!("{} 条损坏记录已跳过，完整记录仍可复制", page.skipped),
            );
        } else if page.limited {
            self.feedback(
                Level::Info,
                "仅展示近期记录，更早内容仍保存在本地历史文件中".into(),
            );
        }
    }

    pub fn failed(&mut self, message: String) {
        self.loading = false;
        self.feedback(Level::Error, format!("读取历史失败：{message}；按 R 重试"));
    }

    fn selected(&self) -> Option<&Entry> {
        self.selection
            .selected()
            .and_then(|index| self.entries.get(index))
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        let max = self.rows.saturating_sub(self.viewport);
        let page = self.viewport.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Action::Close,
            KeyCode::Char('r' | 'R') if !self.loading => return Action::Reload,
            KeyCode::Enter => {
                if let Some(entry) = self.selected() {
                    return Action::Copy(entry.message.clone());
                }
            }
            KeyCode::Down | KeyCode::Char('j') if !self.entries.is_empty() => {
                self.selection.select(Some(
                    self.selection
                        .selected()
                        .unwrap_or(0)
                        .saturating_add(1)
                        .min(self.entries.len() - 1),
                ));
                self.scroll = 0;
                self.feedback = None;
            }
            KeyCode::Up | KeyCode::Char('k') if !self.entries.is_empty() => {
                self.selection.select(Some(
                    self.selection.selected().unwrap_or(0).saturating_sub(1),
                ));
                self.scroll = 0;
                self.feedback = None;
            }
            KeyCode::Char('J') => self.scroll = self.scroll.saturating_add(1).min(max),
            KeyCode::Char('K') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(page).min(max),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(page),
            KeyCode::Home => self.scroll = 0,
            KeyCode::End => self.scroll = max,
            _ => {}
        }
        Action::None
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap) {
        theme::clear_popup(f, area);
        let block = crate::tui::dialog::Dialog::new("提交信息历史")
            .context("本机保存")
            .block(area);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(1 + u16::from(self.feedback.is_some())),
            ])
            .split(inner);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(chunks[0]);
        let items: Vec<ListItem> = self
            .entries
            .iter()
            .map(|entry| {
                let subject = entry
                    .message
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("");
                ListItem::new(Line::from(theme::fit(
                    subject,
                    cols[0].width.saturating_sub(4) as usize,
                )))
            })
            .collect();
        f.render_stateful_widget(
            List::new(items)
                .block(
                    crate::tui::dialog::Dialog::new("最近记录")
                        .pane(true)
                        .metadata(format!("{} 条", self.entries.len()))
                        .block(cols[0]),
                )
                .highlight_style(theme::Theme::selected())
                .highlight_symbol("› "),
            cols[0],
            &mut self.selection,
        );
        let detail = crate::tui::dialog::Dialog::new("完整提交信息")
            .pane(false)
            .block(cols[1]);
        let body = detail.inner(cols[1]);
        f.render_widget(detail, cols[1]);
        let empty = if self.loading {
            "正在读取本地提交信息历史…"
        } else {
            "当前列表暂无本机提交信息记录。\n在提交框成功提交后，会自动记录完整提交信息。\n选择一条记录，按 Enter 复制，下次可粘贴复用。"
        };
        let message = self
            .selected()
            .map(|entry| entry.message.as_str())
            .unwrap_or(empty);
        let rows = super::notice::wrap_text(message, body.width);
        self.viewport = body.height as usize;
        self.rows = rows.len();
        self.scroll = self.scroll.min(self.rows.saturating_sub(self.viewport));
        f.render_widget(
            Paragraph::new(
                rows.into_iter()
                    .skip(self.scroll)
                    .take(self.viewport)
                    .map(Line::from)
                    .collect::<Vec<_>>(),
            ),
            body,
        );
        let mut footer = Vec::new();
        if let Some((level, message)) = &self.feedback {
            footer.push(Line::styled(
                theme::fit(message, chunks[1].width as usize),
                level.style(),
            ));
        }
        let refresh = bindings.label_in("personal.refresh", Context::PersonalHistory);
        let refresh = refresh.split(" / ").next().unwrap_or("R");
        let escape = " · Esc 返回";
        let width = usize::from(chunks[1].width).saturating_sub(theme::display_width(escape));
        let keys = theme::fit(
            &format!("Enter 复制全文 · ↑↓ 选择 · PgUp/PgDn 阅读 · {refresh} 刷新"),
            width,
        );
        footer.push(Line::from(format!("{keys}{escape}")));
        f.render_widget(Paragraph::new(footer).style(theme::Theme::dim()), chunks[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use std::path::PathBuf;

    fn panel(messages: &[&str]) -> CommitHistoryPanel {
        let mut panel = CommitHistoryPanel::new();
        panel.loaded(Page {
            entries: messages
                .iter()
                .map(|message| Entry {
                    project: PathBuf::from("/wc"),
                    message: (*message).into(),
                })
                .collect(),
            ..Page::default()
        });
        panel
    }

    #[test]
    fn enter_copies_the_complete_message_without_trimming_or_querying() {
        let message = "  fix（xxx）：  修改脚本\n\n完整正文🙂  \n";
        let mut panel = panel(&[message, "previous"]);
        assert!(
            matches!(panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Action::Copy(text) if text == message)
        );
        panel.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(
            matches!(panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Action::Copy(text) if text == "previous")
        );
    }

    #[test]
    fn empty_history_explains_automatic_capture_without_username_input() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut panel = panel(&[]);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let frame = terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap();
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(text.contains("成功提交后，会自动记录"));
        assert!(!text.contains("用户名") && !text.contains("查询"));
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        ));
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Action::Close
        ));
    }
}
