//! 从 SVN 读取本人曾经使用的提交说明；回填只是编辑草稿，不执行提交。

use crate::tui::{keymap::KeyMap, panels::notice::Level};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Borders, List, ListItem, ListState, Paragraph},
    Frame,
};

use crate::{domain::LogEntry, svn::client::AuthorLogPage, tui::theme};

pub enum Action {
    None,
    Close,
    Load { author: String, before: Option<u64> },
    Insert { revision: u64, message: String },
    Copy { revision: u64, message: String },
}

pub struct CommitHistoryPanel {
    allow_insert: bool,
    author: String,
    applied_author: String,
    editing: bool,
    entries: Vec<LogEntry>,
    selection: ListState,
    next_before: Option<u64>,
    scanned: usize,
    loading: bool,
    error: Option<String>,
    feedback: Option<(Level, String)>,
    scroll: usize,
    viewport: usize,
    rows: usize,
}

impl CommitHistoryPanel {
    pub fn new(author: String) -> Self {
        Self {
            allow_insert: true,
            author,
            applied_author: String::new(),
            editing: true,
            entries: Vec::new(),
            selection: ListState::default(),
            next_before: None,
            scanned: 0,
            loading: false,
            error: None,
            feedback: None,
            scroll: 0,
            viewport: 0,
            rows: 0,
        }
    }

    pub fn editing_author(&self) -> bool {
        self.editing
    }

    /// 主面板入口只复制说明，不修改提交草稿。
    pub fn read_only(author: String) -> Self {
        let mut panel = Self::new(author);
        panel.allow_insert = false;
        panel
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn feedback(&mut self, level: Level, message: String) {
        // 剪贴板反馈独立于查询状态，不能把仍在读取的分页误标为结束。
        self.feedback = Some((level, message));
    }

    pub fn insert_author(&mut self, text: &str) {
        if self.editing {
            self.author
                .extend(text.chars().filter(|ch| !ch.is_control()));
        }
    }

    pub fn query(&mut self) -> Action {
        let author = self.author.trim().to_string();
        if author.is_empty() {
            self.error = Some("请输入你的 SVN 用户名，再按 Enter 查看历史说明".into());
            return Action::None;
        }
        self.author = author.clone();
        self.applied_author = author.clone();
        self.editing = false;
        self.loading = true;
        self.error = None;
        self.feedback = None;
        self.entries.clear();
        self.selection.select(None);
        self.next_before = None;
        self.scanned = 0;
        self.scroll = 0;
        self.rows = 0;
        Action::Load {
            author,
            before: None,
        }
    }

    pub fn loaded(&mut self, page: AuthorLogPage, append: bool) {
        self.loading = false;
        self.error = None;
        self.next_before = page.next_before;
        self.scanned += page.scanned;
        if !append {
            self.entries.clear();
        }
        for entry in page.entries {
            // UI 再守一次作者边界，失败或迟到的结果不能混入其他人的说明。
            if entry.author == self.applied_author
                && !self
                    .entries
                    .iter()
                    .any(|old| old.revision == entry.revision)
            {
                self.entries.push(entry);
            }
        }
        if self.selection.selected().is_none() && !self.entries.is_empty() {
            self.selection.select(Some(0));
        }
    }

    pub fn failed(&mut self, message: String) {
        self.loading = false;
        self.error = Some(message);
    }

    fn selected(&self) -> Option<&LogEntry> {
        self.selection
            .selected()
            .and_then(|index| self.entries.get(index))
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        if key.code == KeyCode::Esc {
            return Action::Close;
        }
        if self.editing {
            match key.code {
                KeyCode::Enter => return self.query(),
                KeyCode::Backspace => {
                    self.author.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.author.clear()
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.author.push(ch)
                }
                _ => {}
            }
            return Action::None;
        }
        let page = self.viewport.saturating_sub(1).max(1);
        let max = self.rows.saturating_sub(self.viewport);
        match key.code {
            KeyCode::Char('q') => return Action::Close,
            KeyCode::F(2) => {
                self.editing = true;
                self.feedback = None;
            }
            KeyCode::Char('r' | 'R') if !self.loading => return self.query(),
            KeyCode::Char('n' | 'N') if !self.loading => {
                if let Some(before) = self.next_before {
                    self.loading = true;
                    return Action::Load {
                        author: self.applied_author.clone(),
                        before: Some(before),
                    };
                }
            }
            KeyCode::Enter => {
                if let Some(entry) = self.selected().filter(|entry| !entry.msg.trim().is_empty()) {
                    return if self.allow_insert {
                        Action::Insert {
                            revision: entry.revision,
                            message: entry.msg.clone(),
                        }
                    } else {
                        Action::Copy {
                            revision: entry.revision,
                            message: entry.msg.clone(),
                        }
                    };
                }
            }
            KeyCode::Down | KeyCode::Char('j') if !self.entries.is_empty() => {
                let next = self
                    .selection
                    .selected()
                    .unwrap_or(0)
                    .saturating_add(1)
                    .min(self.entries.len() - 1);
                self.selection.select(Some(next));
                self.scroll = 0;
                self.feedback = None;
            }
            KeyCode::Up | KeyCode::Char('k') if !self.entries.is_empty() => {
                let next = self.selection.selected().unwrap_or(0).saturating_sub(1);
                self.selection.select(Some(next));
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
        let action = if self.allow_insert {
            "插入说明"
        } else {
            "复制说明"
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(format!(" 本人提交历史 · 选择并{action} "))
            .border_style(theme::Theme::border_active());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let status = self
            .feedback
            .clone()
            .or_else(|| {
                self.error
                    .as_ref()
                    .map(|error| (Level::Error, error.clone()))
            })
            .or_else(|| {
                self.loading
                    .then(|| (Level::Info, "正在读取你的提交历史…".into()))
            });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(if self.editing { 3 } else { 1 }),
                Constraint::Min(1),
                Constraint::Length(1 + u16::from(status.is_some())),
            ])
            .split(inner);
        let primary = |id: &str| {
            bindings
                .label(id)
                .split(" / ")
                .next()
                .unwrap_or("未绑定")
                .to_owned()
        };
        if self.editing {
            let author = theme::block()
                .borders(Borders::ALL)
                .title(" SVN 用户名 ")
                .border_style(theme::Theme::border_active());
            let body = author.inner(chunks[0]);
            f.render_widget(author, chunks[0]);
            f.render_widget(
                Paragraph::new(theme::fit(
                    &format!("{}▏", self.author),
                    body.width as usize,
                )),
                body,
            );
        } else {
            f.render_widget(
                Paragraph::new(theme::fit(
                    &format!(
                        " 用户名：{} · {} 修改用户名",
                        self.applied_author,
                        primary("personal.edit_author")
                    ),
                    chunks[0].width as usize,
                ))
                .style(theme::Theme::dim()),
                chunks[0],
            );
        }

        if self.editing && self.entries.is_empty() {
            let instruction = format!(
                "输入你的 SVN 用户名，查看你在当前项目提交过的说明。\n\n历史会以列表显示，选择一条后按 Enter {action}。"
            );
            let lines = super::notice::wrap_text(&instruction, chunks[1].width);
            f.render_widget(
                Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>()),
                chunks[1],
            );
        } else {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
                .split(chunks[1]);
            let title = if self.loading && self.entries.is_empty() {
                " 历史说明 · 读取中 ".to_owned()
            } else if cols[0].width < 20 {
                format!(" {} 条 ", self.entries.len())
            } else {
                format!(" 历史说明 · {} 条 ", self.entries.len())
            };
            let items: Vec<ListItem> = self
                .entries
                .iter()
                .map(|entry| {
                    ListItem::new(vec![
                        Line::from(Span::styled(
                            format!(
                                "r{} · {}",
                                entry.revision,
                                entry.date.get(..10).unwrap_or(&entry.date)
                            ),
                            theme::Theme::dim(),
                        )),
                        Line::from(theme::fit(
                            entry.subject(),
                            cols[0].width.saturating_sub(4) as usize,
                        )),
                    ])
                })
                .collect();
            f.render_stateful_widget(
                List::new(items)
                    .block(theme::block().borders(Borders::ALL).title(title))
                    .highlight_style(theme::Theme::selected())
                    .highlight_symbol("› "),
                cols[0],
                &mut self.selection,
            );
            let detail = theme::block().borders(Borders::ALL).title(" 完整说明 ");
            let body = detail.inner(cols[1]);
            f.render_widget(detail, cols[1]);
            let message = self
                .selected()
                .map(|entry| entry.msg.clone())
                .unwrap_or_else(|| {
                    if self.loading {
                        "正在读取你的提交说明…".into()
                    } else if let Some(error) = &self.error {
                        format!(
                            "读取失败：{error}\n按 {} 重试，或按 {} 修改用户名。",
                            primary("personal.refresh"),
                            primary("personal.edit_author")
                        )
                    } else if self.next_before.is_some() {
                        format!(
                            "这批记录中没有你的提交说明。\n按 {} 查看更早的记录。",
                            primary("personal.more")
                        )
                    } else {
                        "当前项目中没有找到你的提交说明。\n请检查用户名是否与 SVN 提交记录一致。"
                            .into()
                    }
                });
            let rows = super::notice::wrap_text(&message, body.width);
            self.viewport = body.height as usize;
            self.rows = rows.len();
            self.scroll = self.scroll.min(self.rows.saturating_sub(self.viewport));
            let lines = rows
                .into_iter()
                .skip(self.scroll)
                .take(self.viewport)
                .map(Line::from)
                .collect::<Vec<_>>();
            f.render_widget(Paragraph::new(lines), body);
        }

        // 只展示一套操作提示；错误、读取和复制反馈另占一行，不能遮住主要动作。
        let back = if self.allow_insert {
            "提交框"
        } else {
            "主面板"
        };
        let escape = if chunks[2].width >= 60 {
            format!(" · Esc 返回{back}")
        } else {
            " · Esc 返回".to_owned()
        };
        let key_width = (chunks[2].width as usize).saturating_sub(theme::display_width(&escape));
        let candidates = if self.editing {
            vec!["Enter 查看历史".to_owned()]
        } else {
            let more = self
                .next_before
                .map(|_| format!(" · {} 更早", primary("personal.more")))
                .unwrap_or_default();
            let verb = if self.allow_insert {
                "插入"
            } else {
                "复制"
            };
            vec![
                format!(
                    "Enter {verb}全文 · {}/{} 选择 · {}/{} 阅读{more} · {} 修改用户名",
                    primary("navigation.up"),
                    primary("navigation.down"),
                    primary("navigation.page_up"),
                    primary("navigation.page_down"),
                    primary("personal.edit_author")
                ),
                format!(
                    "Enter {verb} · {}/{} 选择",
                    primary("navigation.up"),
                    primary("navigation.down")
                ),
                format!("Enter {verb}"),
            ]
        };
        let keys = candidates
            .into_iter()
            .find(|hint| theme::display_width(hint) <= key_width)
            .unwrap_or_default();
        let mut footer = Vec::new();
        if let Some((level, message)) = status {
            footer.push(Line::from(Span::styled(
                theme::fit(&message, chunks[2].width as usize),
                level.style(),
            )));
        }
        footer.push(Line::from(theme::fit(
            &format!("{keys}{escape}"),
            chunks[2].width as usize,
        )));
        f.render_widget(Paragraph::new(footer), chunks[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_does_not_duplicate_an_inflight_request_and_retry_still_works() {
        let mut panel = CommitHistoryPanel::new("alice".into());
        panel.query();
        assert!(panel.is_loading());
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT)),
            Action::None
        ));
        panel.failed("连接超时".into());
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT)),
            Action::Load { before: None, .. }
        ));
    }

    fn entry(author: &str, message: &str, revision: u64) -> LogEntry {
        LogEntry {
            revision,
            author: author.into(),
            date: "2026-10-30".into(),
            msg: message.into(),
            paths: vec![],
        }
    }

    #[test]
    fn only_exact_author_is_shown_and_enter_returns_the_original_message() {
        let mut panel = CommitHistoryPanel::new("alice".into());
        assert!(matches!(panel.query(), Action::Load { before: None, .. }));
        panel.loaded(
            AuthorLogPage {
                entries: vec![
                    entry("bob", "他人提到 alice", 3),
                    entry("Alice", "另一位作者", 2),
                    entry("alice", "我的说明\n第二行", 1),
                ],
                next_before: None,
                scanned: 3,
            },
            false,
        );
        assert_eq!(panel.entries.len(), 1);
        match panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            Action::Insert { revision, message } => {
                assert_eq!(revision, 1);
                assert_eq!(message, "我的说明\n第二行");
            }
            _ => panic!("Enter 应只回填选中的说明"),
        }
    }

    #[test]
    fn empty_matching_page_can_continue_and_author_input_treats_q_as_text() {
        let mut panel = CommitHistoryPanel::new(String::new());
        assert!(matches!(panel.query(), Action::None));
        panel.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        panel.insert_author("?用户\n");
        assert_eq!(panel.author, "q?用户");
        panel.query();
        panel.loaded(
            AuthorLogPage {
                entries: vec![],
                next_before: Some(40),
                scanned: 100,
            },
            false,
        );
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT)),
            Action::Load {
                before: Some(40),
                ..
            }
        ));
        panel.failed("模拟连接失败".into());
        assert!(!panel.is_loading());
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Action::Close
        ));
    }

    #[test]
    fn long_personal_message_can_be_read_to_the_end_in_narrow_windows() {
        for (width, height) in [(30, 10), (40, 12), (80, 24), (140, 40)] {
            let mut panel = CommitHistoryPanel::new("alice".into());
            panel.query();
            let message = format!("{}\nSELF_END", "自己写过的长提交说明。".repeat(80));
            panel.loaded(
                AuthorLogPage {
                    entries: vec![entry("alice", &message, 1)],
                    next_before: None,
                    scanned: 1,
                },
                false,
            );
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| panel.render(frame, theme::centered(frame.area(), 92, 88, 30, 10)))
                .unwrap();
            assert!(panel.viewport > 0, "最小支持窗口也要保留可阅读的正文行");
            panel.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
            let frame = terminal
                .draw(|frame| panel.render(frame, theme::centered(frame.area(), 92, 88, 30, 10)))
                .unwrap();
            let text: String = frame
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(
                text.contains("SELF_END"),
                "{width}×{height} 必须能看到本人说明末尾"
            );
        }
    }

    #[test]
    fn main_panel_copies_the_complete_selected_message_and_skips_empty_messages() {
        let mut panel = CommitHistoryPanel::read_only("alice".into());
        panel.query();
        let original = "  完整说明\n\n第二行含中文与空格  \n";
        panel.loaded(
            AuthorLogPage {
                entries: vec![entry("alice", original, 2), entry("alice", " \n", 1)],
                next_before: Some(1),
                scanned: 2,
            },
            false,
        );
        match panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            Action::Copy { revision, message } => {
                assert_eq!(revision, 2);
                assert_eq!(message, original);
            }
            _ => panic!("主面板 Enter 应复制选中的完整说明"),
        }
        // 复制反馈不能打断仍在读取的分页。
        panel.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));
        panel.feedback(Level::Success, "已复制".into());
        assert!(panel.is_loading());
        panel.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(panel.feedback.is_none());
        assert!(matches!(
            panel.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        ));
    }

    #[test]
    fn personal_history_prioritizes_the_list_and_copy_hint_after_query() {
        use ratatui::{backend::TestBackend, Terminal};
        let screen = |panel: &mut CommitHistoryPanel, width| {
            let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
            terminal
                .draw(|frame| panel.render(frame, frame.area()))
                .unwrap()
                .buffer
                .content
                .iter()
                .flat_map(|cell| cell.symbol().chars())
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        };
        let mut panel = CommitHistoryPanel::read_only(String::new());
        let setup = screen(&mut panel, 100);
        assert!(setup.contains("SVN用户名") && setup.contains("Enter查看历史"));
        assert!(!setup.contains("0条"), "尚未查询不能显示成空历史");
        panel.insert_author("alice");
        panel.query();
        panel.loaded(
            AuthorLogPage {
                entries: vec![entry("alice", "我的提交说明", 7)],
                next_before: None,
                scanned: 1,
            },
            false,
        );
        for width in [30, 80, 140] {
            let text = screen(&mut panel, width);
            assert!(text.contains("Enter复制"));
            assert!(text.contains("Esc返回"));
            assert!(text.contains("1条"));
            for obsolete in ["Enter查询", "只读查看", "检查1条候选"] {
                assert!(!text.contains(obsolete), "不应再显示 {obsolete}");
            }
            assert!(panel.viewport >= 10, "查询后正文应得到释放的输入区高度");
        }
        panel.feedback(Level::Error, "复制失败，可按 Enter 重试".into());
        let failed = screen(&mut panel, 100);
        assert!(failed.contains("复制失败") && failed.contains("Enter复制"));
        assert_eq!(panel.selected().unwrap().revision, 7);
        panel.failed("更早记录读取失败".into());
        panel.feedback(Level::Success, "已复制完整说明".into());
        assert!(screen(&mut panel, 100).contains("已复制完整说明"));
        panel.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert!(panel.feedback.is_none(), "修改用户名后不能沿用上次复制反馈");
    }
}
