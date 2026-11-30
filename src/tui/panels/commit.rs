//! 提交面板 —— **只负责提交信息**。
//!
//! ## 为什么不在这里选文件
//!
//! 早期版本把文件勾选也放进弹框，结果很难用：
//! - 弹框挡住了 diff，你想"看一眼改动再决定勾不勾"就得反复进出
//! - 弹框里只能用 ↑↓ 一个个挪，看不到文件在目录里的位置
//! - 全屏弹框里选文件，和外面那棵树是两套心智模型
//!
//! 改成**在文件树上直接 Space 勾选**（边看 diff 边挑），
//! 弹框只干一件事：写提交信息。这也符合 lazygit 的习惯。
//!
//! ```text
//! ┌─────────── 提交（3 个文件）────────────┐
//! │  src/main.rs                          │
//! │  src/lib.rs                           │
//! │  docs/guide.md                        │
//! │ ───────────────────────────────────── │
//! │ 提交信息                               │
//! │ ┌───────────────────────────────────┐ │
//! │ │ 修复状态同步                        │ │
//! │ └───────────────────────────────────┘ │
//! │ Ctrl+S 提交   Esc 返回并保留草稿        │
//! └───────────────────────────────────────┘
//! ```

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Borders, List, ListItem, Paragraph},
    Frame,
};
use tui_textarea::{CursorMove, TextArea};

use super::commit_gen::{self, Change};

use crate::tui::{
    icons,
    keymap::{Action, KeyMap},
    theme,
};

#[derive(Default)]
pub(crate) struct CommitMouseLayout {
    pub panel: Rect,
    pub files: Rect,
    pub editor: Rect,
    pub commands: Vec<(Rect, Action)>,
}

/// 提交面板。
///
/// 文件列表是**只读**的（勾选在文件树上做），这里只展示"将要提交什么"，
/// 让用户最后确认一眼范围。
pub struct CommitPanel {
    /// 将要提交的文件（相对路径，用于展示）。
    files: Vec<String>,
    /// 多行提交信息编辑器。
    textarea: TextArea<'static>,
    /// 底部提示（错误信息等）。
    hint: Option<String>,
    /// 文件列表滚动（文件多时）。
    scroll: usize,
    /// 本次改动（相对路径 + 状态符号），`Ctrl+G` 生成提交信息的输入。
    changes: Vec<Change>,
    /// 后台生成的候选（`Ctrl+G`）。空则用本地规则现算。
    cands: Vec<String>,
    /// 上次生成的候选（下标 + 文本）。`Some` 表示框里现在是生成出来的内容。
    gen: Option<(usize, String)>,
    /// 底部提示（绿色，非错误）。生成反馈走这里，红色留给真错误。
    notice: Option<String>,
    mouse: CommitMouseLayout,
}

impl CommitPanel {
    /// `files` 是要提交的文件显示名（已美化过的路径）。
    /// `draft` 是上次退出时存下的内容，有的话直接填进去。
    pub fn new(files: Vec<String>, draft: Option<String>, changes: Vec<Change>) -> Self {
        let mut textarea = TextArea::default();
        textarea.set_block(
            theme::block()
                .borders(Borders::ALL)
                .title(format!(" {} 提交信息 ", icons::COMMIT)),
        );
        textarea.set_placeholder_text("写点什么说明这次改动（操作按键见底栏）");
        Self::style_editor(&mut textarea);

        // 恢复草稿：按 Enter 前按过 Esc 的话，内容不该丢。
        // 只有真的有非空白内容才填 —— 空串会让 placeholder 消失，
        // 看起来像"有个空行"，反而奇怪。
        if let Some(d) = draft {
            if !d.trim().is_empty() {
                for (i, line) in d.lines().enumerate() {
                    if i > 0 {
                        textarea.insert_newline();
                    }
                    textarea.insert_str(line);
                }
            }
        }

        Self {
            files,
            textarea,
            hint: None,
            changes,
            cands: Vec::new(),
            gen: None,
            notice: None,
            scroll: 0,
            mouse: CommitMouseLayout::default(),
        }
    }

    pub fn set_hint(&mut self, hint: impl Into<String>) {
        self.hint = Some(hint.into());
    }

    /// 提交信息（去首尾空白后为空则视为未填）。
    pub fn message(&self) -> String {
        self.textarea.lines().join("\n").trim().to_string()
    }

    pub fn textarea_mut(&mut self) -> &mut TextArea<'static> {
        &mut self.textarea
    }

    /// Readline 风格的覆盖仅用于提交框，其余选择、移动与剪贴操作沿用编辑器。
    pub(crate) fn input(&mut self, key: KeyEvent) -> bool {
        match (key.code, key.modifiers) {
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => self.textarea.delete_line_by_head(),
            (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                self.textarea.insert_newline();
                true
            }
            (KeyCode::Char('z' | '_'), KeyModifiers::CONTROL) => self.textarea.undo(),
            (KeyCode::Backspace, KeyModifiers::CONTROL) => self.textarea.delete_word(),
            (KeyCode::Delete, KeyModifiers::CONTROL) => self.textarea.delete_next_word(),
            (KeyCode::Home, KeyModifiers::CONTROL) => {
                self.textarea.move_cursor(CursorMove::Top);
                self.textarea.move_cursor(CursorMove::Head);
                false
            }
            (KeyCode::End, KeyModifiers::CONTROL) => {
                self.textarea.move_cursor(CursorMove::Bottom);
                self.textarea.move_cursor(CursorMove::End);
                false
            }
            _ => self.textarea.input(key),
        }
    }

    /// 通过剪切保留撤销记录和 yank 缓冲，避免重建编辑器后丢失整份草稿。
    pub(crate) fn clear_message(&mut self) {
        self.textarea.select_all();
        if self.textarea.cut() {
            self.notice = Some("已清空提交说明 · Ctrl+Z 撤销，Ctrl+Y 恢复删除内容".into());
        }
        self.hint = None;
    }

    /// 在光标处插入文本（粘贴用）。
    pub fn insert_str(&mut self, s: &str) {
        // 换行统一：Windows 剪贴板用 CRLF，老 Mac 用单个 CR。
        // 不处理的话每行末尾会留一个 ^M，提交信息里带着很脏。
        // （注释里不写转义字面量 —— 会被当成真实回车把注释截断。）
        let cleaned = s.replace("\r\n", "\n").replace('\r', "\n");

        // 超长截断：误粘一个几 MB 的文件可以把 TextArea 拖到卡死
        // （每次渲染都要重排所有行）。
        // 必须按**字符边界**切 —— 直接切字节下标会在中文中间断开，panic。
        const MAX_CHARS: usize = 64 * 1024;
        let cleaned = if cleaned.chars().count() > MAX_CHARS {
            let end = cleaned
                .char_indices()
                .nth(MAX_CHARS)
                .map(|(i, _)| i)
                .unwrap_or(cleaned.len());
            cleaned[..end].to_string()
        } else {
            cleaned
        };

        self.textarea.insert_str(&cleaned);
    }

    /// 清掉底部提示。
    ///
    /// 粘贴（或任何编辑）之后，之前那条"提交信息不能为空"就过期了，
    /// 继续挂着会让用户以为刚粘进去的内容没生效。
    pub fn clear_hint(&mut self) {
        self.hint = None;
        // 只清提示，不清 gen：移动光标也算"编辑"，但内容没变，
        // 这时再按 Ctrl+G 应该继续轮换，而不是叫人先清空。
        // 真改动了内容也没关系 —— next_suggestion 里比对文本即可识别。
        self.notice = None;
    }

    pub fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// 是否已有外部候选（后台生成的结果）。
    pub fn has_candidates(&self) -> bool {
        !self.cands.is_empty()
    }

    /// 填入后台生成的候选。
    ///
    /// 约定：模型候选在前、规则候选在后。这样模型失败时继续按
    /// `Ctrl+G` 还能轮换到规则版本。
    pub fn set_candidates(&mut self, cands: Vec<String>) {
        self.cands = cands;
    }

    /// 生成 / 轮换提交信息（`Ctrl+G`）。返回给底部显示的一句反馈。
    ///
    /// ## 只在两种情况下动文本
    ///
    /// - 提交框是空的
    /// - 当前内容**就是**上次生成的那条（用户没手动改过）
    ///
    /// 手填过的内容一律不覆盖 —— 生成的是"起点"，
    /// 把别人写了一半的东西顶掉是最招人烦的行为。
    /// 想重新生成自己清空，比偷偷覆盖好判断。
    pub fn next_suggestion(&mut self) -> String {
        if self.changes.is_empty() {
            return "没有可分析的改动".to_string();
        }
        let cands = if self.cands.is_empty() {
            commit_gen::suggest(&self.changes)
        } else {
            self.cands.clone()
        };
        let cur = self.textarea.lines().join("\n").trim().to_string();
        let idx = match &self.gen {
            Some((i, last)) if cur == *last => (*i + 1) % cands.len(),
            Some(_) => {
                return "内容已改过，清空后再使用生成入口".to_string();
            }
            None if cur.is_empty() => 0,
            None => {
                return "已有内容，清空后再使用生成入口".to_string();
            }
        };
        let text = cands[idx].clone();
        self.textarea = Self::build_editor(&text);
        self.gen = Some((idx, text));
        self.hint = None;
        format!("已生成 {}/{}，再次生成可换下一个", idx + 1, cands.len())
    }

    /// 按给定文本重建编辑器。
    ///
    /// 为什么整体重建而不是就地改：TextArea 没有公开的"全选替换"，
    /// 靠模拟按键去删既绕又容易删不干净。这里用的都是 `new()` 里
    /// 已经在用的 API，行为可预期。
    fn build_editor(text: &str) -> TextArea<'static> {
        let mut ta = TextArea::default();
        ta.set_block(
            theme::block()
                .borders(Borders::ALL)
                .title(format!(" {} 提交信息 ", icons::COMMIT)),
        );
        ta.set_placeholder_text("写点什么说明这次改动（操作按键见底栏）");
        Self::style_editor(&mut ta);
        for (i, line) in text.lines().enumerate() {
            if i > 0 {
                ta.insert_newline();
            }
            ta.insert_str(line);
        }
        ta
    }

    fn style_editor(editor: &mut TextArea<'static>) {
        editor.set_style(theme::Theme::inset());
        editor.set_cursor_line_style(theme::Theme::inset());
        editor.set_cursor_style(theme::Theme::selected());
        editor.set_placeholder_style(theme::Theme::dim());
    }

    pub fn scroll_down(&mut self) {
        self.scroll = self.scroll.saturating_add(1);
    }

    pub fn scroll_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(1);
    }

    pub(crate) fn mouse_layout(&self) -> &CommitMouseLayout {
        &self.mouse
    }

    pub(crate) fn click_editor(&mut self, x: u16, y: u16) {
        let area = self.mouse.editor;
        if !area.contains((x, y).into()) {
            return;
        }
        // 使用锁定版本 0.13.2 的渲染命中 API，统一处理滚动、Tab 与中文宽字符。
        let Some(position) = self
            .textarea
            .cursor_at_position(ratatui::layout::Position::new(x, y))
        else {
            return;
        };
        self.textarea.move_cursor(tui_textarea::CursorMove::Jump(
            position.0.min(u16::MAX as usize) as u16,
            position.1.min(u16::MAX as usize) as u16,
        ));
    }

    fn command_button(&mut self, f: &mut Frame, area: Rect, label: &str, action: Action) {
        let width = theme::display_width(label).min(area.width as usize) as u16;
        let area = Rect::new(area.x, area.y, width, area.height);
        if area.is_empty() {
            return;
        }
        f.render_widget(Paragraph::new(label).style(theme::Theme::keycap()), area);
        self.mouse.commands.push((area, action));
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(&mut self, f: &mut Frame, area: Rect, bindings: &KeyMap) {
        let pop = editor_rect(area);
        self.mouse = CommitMouseLayout {
            panel: pop,
            ..CommitMouseLayout::default()
        };
        theme::clear_popup(f, pop);
        if pop.height < 12 {
            f.render_widget(
                Paragraph::new("提交编辑需要至少 12 行\n扩大窗口后继续，Esc 返回并保留草稿")
                    .style(theme::Theme::caution())
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .block(
                        theme::block()
                            .borders(Borders::ALL)
                            .title(format!(" {} 提交 ", icons::COMMIT)),
                    ),
                pop,
            );
            return;
        }

        let n = self.files.len();
        let block = theme::block()
            .borders(Borders::ALL)
            .title(Line::from(Span::styled(
                format!(" {} 提交（{} 个文件） ", icons::COMMIT, n),
                theme::Theme::title(),
            )))
            .border_style(theme::Theme::border_active());

        let inner = block.inner(pop);
        f.render_widget(block, pop);

        let file_height = n
            .saturating_add(2)
            .min(usize::from((inner.height / 3).clamp(3, 8))) as u16;
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(file_height), // 核对清单让位于多行说明
                Constraint::Min(4),              // 提交信息
                Constraint::Length(3),           // 提示/按键/草稿规则
            ])
            .split(inner);

        // ── 文件清单（只读）──
        // 只显示前几行 + "还有 N 个"，完整范围在文件树上看。
        // 列一长串会挤掉提交信息的空间，而那才是这里的主角。
        let list_height = chunks[0].height.saturating_sub(2) as usize;
        self.scroll = self
            .scroll
            .min(self.files.len().saturating_sub(list_height));
        let shown: Vec<ListItem> = self
            .files
            .iter()
            .skip(self.scroll)
            .take(list_height)
            .map(|s| {
                ListItem::new(Line::from(Span::styled(
                    format!("  {}", s),
                    theme::Theme::text(),
                )))
            })
            .collect();
        let rest = self.files.len().saturating_sub(self.scroll + list_height);
        let list = List::new(shown).block(
            theme::block()
                .borders(Borders::TOP | Borders::BOTTOM)
                .title(format!(" 核对文件 · {n} 项 "))
                .title_bottom(Span::styled(
                    if rest > 0 {
                        format!(" 还有 {rest} 项 · Esc 返回文件树核对 ")
                    } else {
                        " 仅提交这份清单中的文件 ".to_owned()
                    },
                    theme::Theme::dim(),
                )),
        );
        f.render_widget(list, chunks[0]);
        self.mouse.files = chunks[0];

        // ── 提交信息 ──
        f.render_widget(&self.textarea, chunks[1]);
        self.mouse.editor = chunks[1].inner(ratatui::layout::Margin::new(1, 1));

        // 动作和反馈分行：错误或生成回执不能把可点击的提交入口挤掉。
        let short = |action| {
            bindings
                .label_in(action, crate::tui::keymap::Context::Commit)
                .split(" / ")
                .next()
                .unwrap_or("未绑定")
                .to_owned()
        };
        let submit = format!(" {} 提交 ", short("commit.submit"));
        let generate = format!(" {} 生成 ", short("commit.generate"));
        let clear_key = short("commit.clear");
        let clear = if clear_key == "未绑定" {
            " 清空 ".to_owned()
        } else {
            format!(" {clear_key} 清空 ")
        };
        let row = Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1);
        let mut start = 0;
        for (action, label) in [
            (Action::CommitSubmit, submit),
            (Action::CommitGenerate, generate),
            (Action::CommitClear, clear),
        ] {
            let width = theme::display_width(&label)
                .min(usize::from(row.width.saturating_sub(start))) as u16;
            if width > 0 {
                self.command_button(f, Rect::new(row.x + start, row.y, width, 1), &label, action);
            }
            start = start.saturating_add(width).saturating_add(1).min(row.width);
        }
        if chunks[2].height >= 2 {
            // 编辑键不让给全局操作；提交框中的帮助、通知直接点击进入。
            let mut start = 0;
            for (label, action) in [
                (" 帮助 ".to_owned(), Action::Help),
                (" 通知 ".to_owned(), Action::Notice),
                (
                    format!(" {} 提交信息历史 ", short("personal.open")),
                    Action::PersonalOpen,
                ),
            ] {
                let width = theme::display_width(&label)
                    .min(usize::from(row.width.saturating_sub(start)))
                    as u16;
                if width > 0 {
                    self.command_button(
                        f,
                        Rect::new(row.x + start, row.y + 1, width, 1),
                        &label,
                        action,
                    );
                }
                start = start.saturating_add(width).saturating_add(1).min(row.width);
            }
            f.render_widget(
                Paragraph::new(" · Enter 换行 · Ctrl+U/K 清理").style(theme::Theme::dim()),
                Rect::new(row.x + start, row.y + 1, row.width - start, 1),
            );
        }
        if chunks[2].height >= 3 {
            let rect = Rect::new(row.x, row.y + 2, row.width, 1);
            if let Some(hint) = &self.hint {
                f.render_widget(
                    Paragraph::new(hint.as_str()).style(theme::Theme::danger()),
                    rect,
                );
            } else if let Some(notice) = &self.notice {
                f.render_widget(
                    Paragraph::new(notice.as_str()).style(theme::Theme::success()),
                    rect,
                );
            } else {
                self.command_button(f, rect, " Esc 返回 · 草稿保留 ", Action::Close);
            }
        }
    }
}

/// 中等宽度用右侧抽屉保留文件树；小窗口给编辑器整屏，大窗口用宽弹层。
fn editor_rect(area: Rect) -> Rect {
    if area.width < 80 || area.height < 18 {
        area
    } else if area.width < 160 {
        Rect::new(
            area.right() - 46,
            area.y + 2,
            46,
            area.height.saturating_sub(3),
        )
    } else {
        theme::centered(area, 64, 86, 60, 12)
    }
}

/// 通知放到编辑器左侧的底部空隙，避免遮住核对清单或正在输入的说明。
/// 全屏编辑没有可用空隙时保留通知全文入口，暂不叠加短回执。
pub(crate) fn toast_area(area: Rect) -> Option<Rect> {
    let editor = editor_rect(area);
    let width = editor.x.saturating_sub(area.x);
    if width < 16 {
        return None;
    }
    let height = 5.min(area.height);
    Some(Rect::new(
        area.x,
        area.bottom().saturating_sub(height + 4).max(area.y),
        width,
        height,
    ))
}

#[cfg(test)]
mod editing_tests {
    use super::*;

    fn panel(text: &str) -> CommitPanel {
        CommitPanel::new(vec!["a.rs".into()], Some(text.into()), Vec::new())
    }

    fn ctrl(panel: &mut CommitPanel, code: KeyCode) {
        panel.input(KeyEvent::new(code, KeyModifiers::CONTROL));
    }

    #[test]
    fn readline_kill_and_yank_preserve_unicode_and_other_lines() {
        let mut panel = panel("修复 token 输入\n保留正文");
        panel.textarea.move_cursor(CursorMove::Jump(0, 9));
        ctrl(&mut panel, KeyCode::Char('u'));
        assert_eq!(panel.textarea.lines(), ["输入", "保留正文"]);
        assert_eq!(panel.textarea.cursor(), (0, 0));
        ctrl(&mut panel, KeyCode::Char('y'));
        assert_eq!(panel.textarea.lines(), ["修复 token 输入", "保留正文"]);
        ctrl(&mut panel, KeyCode::Char('k'));
        assert_eq!(panel.textarea.lines(), ["修复 token ", "保留正文"]);
        ctrl(&mut panel, KeyCode::Char('z'));
        assert_eq!(panel.textarea.lines(), ["修复 token 输入", "保留正文"]);
        ctrl(&mut panel, KeyCode::Char('r'));
        assert_eq!(panel.textarea.lines(), ["修复 token ", "保留正文"]);
    }

    #[test]
    fn line_and_document_jumps_keep_text_intact() {
        let mut panel = panel("第一行\nsecond line\n最后一行");
        ctrl(&mut panel, KeyCode::Char('a'));
        assert_eq!(panel.textarea.cursor(), (2, 0));
        ctrl(&mut panel, KeyCode::Char('e'));
        assert_eq!(panel.textarea.cursor(), (2, 4));
        ctrl(&mut panel, KeyCode::Home);
        assert_eq!(panel.textarea.cursor(), (0, 0));
        ctrl(&mut panel, KeyCode::End);
        assert_eq!(panel.textarea.cursor(), (2, 4));
        assert_eq!(panel.message(), "第一行\nsecond line\n最后一行");
    }

    #[test]
    fn word_navigation_and_deletion_have_keyboard_aliases() {
        for backward in [
            KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT),
        ] {
            let mut panel = panel("alpha beta gamma");
            panel.input(backward);
            assert_eq!(panel.textarea.cursor(), (0, 11));
            panel.input(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
            assert_eq!(panel.textarea.cursor(), (0, 16));
            ctrl(&mut panel, KeyCode::Char('w'));
            assert_eq!(panel.textarea.lines(), ["alpha beta "]);
            ctrl(&mut panel, KeyCode::Backspace);
            assert_eq!(panel.textarea.lines(), ["alpha "]);
        }
        for forward in [
            KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
        ] {
            let mut panel = panel("alpha beta");
            ctrl(&mut panel, KeyCode::Char('a'));
            panel.input(forward);
            assert_eq!(panel.textarea.lines(), [" beta"]);
        }
    }

    #[test]
    fn clearing_all_is_one_undoable_edit_and_empty_clear_keeps_recovery() {
        let mut panel = panel("标题🙂\n\n正文内容");
        panel.clear_message();
        assert!(panel.message().is_empty());
        panel.clear_message();
        ctrl(&mut panel, KeyCode::Char('z'));
        assert_eq!(panel.message(), "标题🙂\n\n正文内容");
        ctrl(&mut panel, KeyCode::Char('r'));
        assert!(panel.message().is_empty());
        ctrl(&mut panel, KeyCode::Char('y'));
        assert_eq!(panel.message(), "标题🙂\n\n正文内容");
    }

    #[test]
    fn ctrl_j_inserts_a_newline_and_ctrl_d_on_empty_input_is_harmless() {
        let mut panel = panel("标题");
        ctrl(&mut panel, KeyCode::Char('j'));
        assert_eq!(panel.textarea.lines(), ["标题", ""]);
        panel.clear_message();
        ctrl(&mut panel, KeyCode::Char('d'));
        assert!(panel.message().is_empty());
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn clear_button_is_visible_and_clickable_without_a_shortcut_prefix() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut panel = CommitPanel::new(vec!["a.rs".into()], Some("草稿".into()), Vec::new());
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        let frame = terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap();
        for (action, expected) in [
            (Action::CommitClear, "清空"),
            (Action::Help, "帮助"),
            (Action::Notice, "通知"),
        ] {
            let rect = panel
                .mouse
                .commands
                .iter()
                .find_map(|(rect, candidate)| (*candidate == action).then_some(*rect))
                .unwrap();
            // 宽字符占两个终端单元格；读取按钮区域时忽略续格中的空白。
            let label: String = (rect.x..rect.right())
                .map(|x| frame.buffer[(x, rect.y)].symbol())
                .collect();
            assert_eq!(label.replace(' ', ""), expected, "{label:?}");
            assert!(rect.width > 0 && rect.height == 1);
            assert!(rect.intersection(panel.mouse.editor).is_empty());
        }
    }

    #[test]
    fn commit_feedback_never_covers_the_editor() {
        for width in [24, 64, 79, 80, 110, 159, 160, 180] {
            for height in [7, 17, 18, 34] {
                let area = Rect::new(3, 4, width, height);
                let editor = editor_rect(area);
                assert_eq!(editor.intersection(area), editor);
                if let Some(toast) = toast_area(area) {
                    assert_eq!(toast.intersection(area), toast);
                    assert!(toast.intersection(editor).is_empty());
                }
            }
        }
    }

    #[test]
    fn file_review_scrolls_without_changing_the_editor_or_submit_scope() {
        use ratatui::{backend::TestBackend, Terminal};
        let files: Vec<_> = (0..40).map(|index| format!("file_{index:02}.rs")).collect();
        let mut panel = CommitPanel::new(files.clone(), Some("manual draft".into()), Vec::new());
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        let before = terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap()
            .buffer
            .clone();
        assert!(before
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("file_00.rs"));
        for _ in 0..8 {
            panel.scroll_down();
        }
        let after = terminal
            .draw(|frame| panel.render(frame, frame.area()))
            .unwrap();
        let text = after
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!text.contains("file_00.rs"));
        assert!(text.contains("file_08.rs"));
        assert_eq!(panel.message(), "manual draft");
        assert_eq!(panel.files, files);
    }
}
