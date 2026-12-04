//! 配置按键先解析为动作，再进入既有路由；正文输入和危险操作仍由原状态机处理。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::Rect,
    widgets::{Borders, Paragraph},
    Frame,
};

use super::{theme, App, HelpPanel, Mode, Notice};
use crate::tui::keymap::{Action, Context, Resolution};
use crate::tui::panels::help::HelpAction;

impl App {
    pub fn handle_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        if key.kind == KeyEventKind::Release {
            return Ok(());
        }
        self.clear_tree_click();
        self.sync_notice();
        if !self.show_help && !self.show_notice && self.mode == Mode::Log {
            if let Some(panel) = self.log_dates.as_mut() {
                let action = panel.handle_key(key);
                self.apply_log_date_action(action);
                return Ok(());
            }
        }
        let context = self.key_context();
        let text_input = matches!(
            context,
            Context::Commit
                | Context::Workflow
                | Context::Checkout
                | Context::ProjectSearch
                | Context::Search
                | Context::PreviewSearch
                | Context::Help
        );
        match self.keymap.resolve(context, key, text_input) {
            Resolution::Action(action) => self.dispatch_action(action),
            // 旧分支中部分单键只检查 Char，不检查 Alt/Ctrl；未绑定的修饰变体
            // 不能借道成为删除/撤销。文本编辑保留原快捷键。
            Resolution::Pass
                if !text_input
                    && matches!(key.code, KeyCode::Char(_))
                    && key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Ok(())
            }
            Resolution::Pass => self.handle_key_inner(key),
            Resolution::Pending | Resolution::Consumed => Ok(()),
        }
    }

    /// 鼠标与按键在解析之后共用动作入口，不把鼠标重新解释成用户自定义按键。
    pub(super) fn dispatch_action(&mut self, action: Action) -> crate::domain::Result<()> {
        if self.log_dates.is_some() && !self.show_help && !self.show_notice {
            return Ok(());
        }
        let context = self.key_context();
        self.keymap.cancel_pending();
        if self.show_help && !matches!(action, Action::Help | Action::Notice) {
            // 搜索态的导航动作使用非文本键，不能把方向键转换成 j/k 写进查询。
            let code = match action {
                Action::Up => KeyCode::Up,
                Action::Down => KeyCode::Down,
                Action::Left => KeyCode::Left,
                Action::Right => KeyCode::Right,
                Action::PageUp => KeyCode::PageUp,
                Action::PageDown => KeyCode::PageDown,
                Action::Home => KeyCode::Home,
                Action::End => KeyCode::End,
                Action::FocusNext => KeyCode::Tab,
                Action::FocusPrevious => KeyCode::BackTab,
                Action::Open => KeyCode::Enter,
                Action::Close => KeyCode::Esc,
                _ => return Ok(()),
            };
            return self.handle_help_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        match action.id() {
            "history.dates" => {
                // 搜索框按钮直接打开日期，不把快捷键 t 写进正在编辑的关键词。
                self.open_log_dates();
                Ok(())
            }
            "commit.clear" => {
                if self.mode == Mode::Commit {
                    if let Some(panel) = self.commit.as_mut() {
                        panel.clear_message();
                    }
                }
                Ok(())
            }
            "global.help" => {
                if self.show_help {
                    self.show_help = false;
                } else {
                    self.show_notice = false;
                    self.help_panel =
                        HelpPanel::with_context(&self.keymap, self.panel_key_context());
                    self.show_help = true;
                }
                Ok(())
            }
            "global.notice" => {
                self.show_help = false;
                self.show_notice = !self.show_notice && self.notice_panel.is_some();
                Ok(())
            }
            "browse.mouse" => {
                self.toggle_mouse();
                Ok(())
            }
            _ => self.handle_key_inner(action.canonical_key(context)),
        }
    }

    pub(super) fn handle_help_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        match self.help_panel.handle_key(key) {
            HelpAction::None => Ok(()),
            HelpAction::Close => {
                self.show_help = false;
                Ok(())
            }
            HelpAction::Execute(action) => {
                let context = self.panel_key_context();
                // 后台结果可能已切换页面；不能用旧命令列表向新页面注入动作。
                if !HelpPanel::can_execute(action, context) {
                    self.help_panel = HelpPanel::with_context(&self.keymap, context);
                    self.notice = Some(Notice::info("当前页面已变化，请重新选择操作"));
                    return Ok(());
                }
                self.show_help = false;
                if context == Context::Preview
                    && ((!action.available_in(Context::Preview)
                        && action.available_in(Context::Browse))
                        || action.is_branch_navigation())
                {
                    self.preview_focused = false;
                }
                if action.is_branch_navigation() && context != Context::Workflow {
                    self.dispatch_action(Action::WorkflowOpen)?;
                    if self.mode != Mode::Workflow {
                        return Ok(());
                    }
                }
                // 范围、忙碌及危险确认仍由正常动作分发处理，不直接调用 SVN。
                self.dispatch_action(action)
            }
        }
    }

    pub(super) fn key_context(&self) -> Context {
        if self.show_notice {
            return Context::Notice;
        }
        if self.show_help {
            return Context::Help;
        }
        self.panel_key_context()
    }

    /// 弹框背后的底栏仍描述原页面；帮助和通知只改变实际收键上下文。
    pub(super) fn panel_key_context(&self) -> Context {
        if self.local_preview_searching() {
            return Context::PreviewSearch;
        }
        if self.searching.is_some() {
            return Context::Search;
        }
        match self.mode {
            Mode::Browse if self.preview_focused => Context::Preview,
            Mode::Browse => Context::Browse,
            Mode::Commit => Context::Commit,
            Mode::CommitHistory => Context::PersonalHistory,
            Mode::Log if self.logpanel.as_ref().is_some_and(|p| p.detail_focused()) => {
                Context::LogDetails
            }
            Mode::Log => Context::Log,
            Mode::Diff => Context::Diff,
            Mode::Workflow => Context::Workflow,
            Mode::Checkout => Context::Checkout,
            Mode::Repo => Context::Repo,
            Mode::Projects if self.projects.as_ref().is_some_and(|p| p.searching()) => {
                Context::ProjectSearch
            }
            Mode::Projects => Context::Projects,
            Mode::Confirm => Context::Confirm,
            Mode::Conflict => Context::Conflict,
        }
    }

    pub(super) fn render_key_sequence(&self, f: &mut Frame, area: Rect) {
        let Some(hint) = self.keymap.pending_hint() else {
            return;
        };
        if area.width < 8 || area.height < 3 {
            return;
        }
        let rect = Rect::new(area.x + 1, area.bottom() - 3, area.width - 2, 3);
        theme::clear(f, rect);
        f.render_widget(
            Paragraph::new(theme::fit(&hint, rect.width.saturating_sub(2) as usize)).block(
                theme::block()
                    .borders(Borders::ALL)
                    .title(" 快捷键 · Esc 取消 "),
            ),
            rect,
        );
    }

    /// 只扫描提示原文一次；替换结果不再解析，用户显式绑定 Fx 也不会被二次改写。
    pub(super) fn bound_hint(&self, original: &str) -> String {
        let context = self.panel_key_context();
        let label = |id: &str| {
            self.keymap
                .label_in(id, context)
                .split(" / ")
                .next()
                .unwrap_or("未绑定")
                .to_string()
        };
        let mut replacements: Vec<(String, String)> = Vec::new();
        let mut add = |source: &str, id: &str| replacements.push((source.into(), label(id)));
        add("Ctrl+S/F2", "commit.submit");
        add("Shift+F4", "global.notice");
        for (source, id) in [
            ("F1 分支", "workflow.branch"),
            ("F2 标签", "workflow.tag"),
            ("F3 切换", "workflow.switch"),
            ("F4 合并预演", "workflow.merge"),
        ] {
            let suffix = source.split_once(' ').map_or("", |(_, suffix)| suffix);
            replacements.push((source.into(), format!("{} {suffix}", label(id))));
        }
        for (source, id) in [
            ("F1", "global.help"),
            ("F3", "personal.open"),
            ("F4", "global.notice"),
            ("F5", "refresh"),
        ] {
            replacements.push((source.into(), label(id)));
        }
        replacements.push(("F2".into(), label("commit.submit")));
        let mut pairs = vec![
            ("? ", "global.help"),
            ("q ", "navigation.close"),
            ("Tab ", "navigation.focus_next"),
            ("R ", "refresh"),
            ("/ ", "search"),
            ("o ", "file.open_external"),
        ];
        if !matches!(
            context,
            Context::Commit
                | Context::Workflow
                | Context::Checkout
                | Context::Search
                | Context::PreviewSearch
                | Context::ProjectSearch
        ) {
            pairs.push(("Enter ", "navigation.open"));
        }
        if context == Context::Browse {
            pairs.extend([
                ("Space ", "browse.select"),
                ("Ctrl+A ", "browse.select_all"),
                ("C ", "browse.commit"),
                ("a ", "browse.add"),
                ("A ", "browse.add_all"),
                ("r ", "browse.revert"),
                ("E ", "browse.edit"),
                ("T ", "browse.toggle_files"),
                ("V ", "browse.repository"),
                ("S ", "browse.sort"),
                ("l ", "browse.path_history"),
                ("L ", "browse.repository_history"),
            ]);
        }
        if context == Context::Preview {
            pairs.push(("v ", "preview.toggle"));
            replacements.push((
                "n/N ".into(),
                format!(
                    "{}/{} ",
                    label("preview.next_match"),
                    label("preview.previous_match")
                ),
            ));
            replacements.push((
                "[/] ".into(),
                format!(
                    "{}/{} ",
                    label("preview.previous_hunk"),
                    label("preview.next_hunk")
                ),
            ));
            replacements.push((
                "↑↓ ".into(),
                format!("{}/{} ", label("navigation.up"), label("navigation.down")),
            ));
        }
        for (source, id) in pairs {
            replacements.push((source.into(), format!("{} ", label(id))));
        }
        replacements.sort_by_key(|(source, _)| std::cmp::Reverse(source.len()));
        let mut output = String::new();
        let mut remaining = original;
        while !remaining.is_empty() {
            if let Some((source, target)) = replacements
                .iter()
                .find(|(source, _)| remaining.starts_with(source))
            {
                output.push_str(target);
                remaining = &remaining[source.len()..];
            } else if let Some(ch) = remaining.chars().next() {
                output.push(ch);
                remaining = &remaining[ch.len_utf8()..];
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::keymap::KeyMap;

    fn app() -> (tempfile::TempDir, App) {
        let (temp, mut app) = super::super::refresh_tests::temporary_app();
        app.keymap = KeyMap::default();
        app.notice = None;
        app.notice_panel = None;
        std::fs::write(app.root.join("a.txt"), "modified\n").unwrap();
        app.reload_sync().unwrap();
        (temp, app)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }
    fn chord(app: &mut App, ch: char) {
        app.handle_key(ctrl('x')).unwrap();
        app.handle_key(key(KeyCode::Char(ch))).unwrap();
    }
    fn bind(app: &mut App, text: &str) {
        let raw: toml::Value = toml::from_str(text).unwrap();
        let (bindings, warnings) = KeyMap::from_config(Some(&raw));
        assert!(warnings.is_empty(), "{warnings:?}");
        app.keymap = bindings;
    }
    fn commit(app: &mut App) {
        app.handle_key(key(KeyCode::Char('C'))).unwrap();
        assert_eq!(app.mode, Mode::Commit);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；提交编辑与草稿的真实 App 路由"]
    fn commit_readline_keys_reach_editor_without_opening_global_panels() {
        let (_temp, mut app) = app();
        commit(&mut app);
        app.commit
            .as_mut()
            .unwrap()
            .insert_str("first line\n第二行");
        app.handle_key(ctrl('p')).unwrap();
        assert_eq!(app.commit.as_mut().unwrap().textarea_mut().cursor().0, 0);
        app.handle_key(ctrl('n')).unwrap();
        assert_eq!(app.commit.as_mut().unwrap().textarea_mut().cursor().0, 1);
        app.handle_key(ctrl('e')).unwrap();
        app.handle_key(ctrl('u')).unwrap();
        assert_eq!(app.commit.as_ref().unwrap().message(), "first line");
        app.handle_key(ctrl('y')).unwrap();
        assert_eq!(app.commit.as_ref().unwrap().message(), "first line\n第二行");
        assert!(!app.show_help);
        assert!(!app.show_notice);
        assert_eq!(app.mode, Mode::Commit);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；提交编辑与草稿的真实 App 路由"]
    fn clear_commit_can_be_undone_and_restored_as_a_draft() {
        let (_temp, mut app) = app();
        commit(&mut app);
        let message = "修复输入体验\n\n保留正文🙂";
        app.commit.as_mut().unwrap().insert_str(message);
        app.dispatch_action(crate::tui::keymap::Action::CommitClear)
            .unwrap();
        assert!(app.commit.as_ref().unwrap().message().is_empty());
        app.handle_key(ctrl('z')).unwrap();
        assert_eq!(app.commit.as_ref().unwrap().message(), message);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
        commit(&mut app);
        assert_eq!(app.commit.as_ref().unwrap().message(), message);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；提交编辑与草稿的真实 App 路由"]
    fn remapped_clear_and_newlines_never_submit() {
        let (_temp, mut app) = app();
        bind(&mut app, "\"commit.clear\" = [\"alt+c\"]");
        commit(&mut app);
        app.commit.as_mut().unwrap().insert_str("草稿");
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT))
            .unwrap();
        assert!(app.commit.as_ref().unwrap().message().is_empty());
        app.handle_key(ctrl('z')).unwrap();
        app.handle_key(key(KeyCode::Enter)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(
            app.commit.as_mut().unwrap().textarea_mut().lines(),
            ["草稿", "", ""]
        );
        assert_eq!(app.mode, Mode::Commit);
        assert!(!app.show_help);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；默认 F 键不触发操作，界面动作仍能打开帮助和通知"]
    fn help_and_notice_actions_remain_accessible_without_function_keys() {
        let (_temp, mut app) = app();
        for mode in [Mode::Browse, Mode::Commit, Mode::Workflow] {
            if mode == Mode::Commit {
                commit(&mut app);
                app.commit.as_mut().unwrap().insert_str("保留提交草稿");
            } else if mode == Mode::Workflow {
                app.mode = mode;
                app.workflow = Some(crate::tui::panels::workflow::WorkflowPanel::default());
            }
            app.handle_key(key(KeyCode::F(1))).unwrap();
            assert!(!app.show_help, "默认 F1 不应触发帮助：{mode:?}");
            app.dispatch_action(Action::Help).unwrap();
            assert!(app.show_help, "{mode:?}");
            app.dispatch_action(Action::Help).unwrap();
            assert!(!app.show_help, "{mode:?}");
            app.notice = Some(Notice::info("全局通知入口验证"));
            app.handle_key(key(KeyCode::F(4))).unwrap();
            assert!(!app.show_notice, "默认 F4 不应触发通知：{mode:?}");
            app.dispatch_action(Action::Notice).unwrap();
            assert!(app.show_notice, "{mode:?}");
            app.dispatch_action(Action::Notice).unwrap();
            assert!(!app.show_notice, "{mode:?}");
            assert_eq!(app.mode, mode);
        }
        assert_eq!(app.commit.as_ref().unwrap().message(), "保留提交草稿");
        assert!(!app.commit_inflight);
    }

    #[test]
    fn keymap_same_action_prefix_conflicts_fall_back_before_any_action() {
        let raw: toml::Value =
            toml::from_str("\"browse.revert\" = [\"alt+r\", \"alt+r Y\"]").unwrap();
        let (_, warnings) = KeyMap::from_config(Some(&raw));
        assert!(
            !warnings.is_empty(),
            "同一动作也不能同时占用完整键与序列前缀"
        );
    }

    #[test]
    fn keymap_display_labels_respect_input_and_page_specific_scopes() {
        let map = KeyMap::default();
        assert_eq!(map.label_in("global.help", Context::Commit), "未绑定");
        assert_eq!(map.label_in("refresh", Context::Browse), "R");
        let entry = map
            .help_entries()
            .into_iter()
            .find(|entry| entry.action == "navigation.page_up")
            .unwrap();
        assert!(!entry.context.contains("文件树"));
        assert!(entry.context.contains("预览"));
    }

    #[test]
    fn keymap_protected_enter_is_neither_executed_nor_advertised_in_commit() {
        let raw: toml::Value =
            toml::from_str("\"global.help\"=[\"enter\"]\n\"navigation.open\"=[]").unwrap();
        let (mut map, warnings) = KeyMap::from_config(Some(&raw));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(map.label_in("global.help", Context::Commit), "未绑定");
        assert!(matches!(
            map.resolve(Context::Commit, key(KeyCode::Enter), true),
            Resolution::Pass
        ));
        let entry = map
            .help_entries()
            .into_iter()
            .find(|entry| entry.action == "global.help")
            .unwrap();
        assert!(!entry.context.contains("提交编辑"));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；局部操作与历史焦点提示必须显示改绑后的实际键"]
    fn keymap_route_custom_plain_action_hints_match_the_active_bindings() {
        use ratatui::{backend::TestBackend, Terminal};
        let (_temp, mut app) = app();
        bind(&mut app, "\"browse.commit\" = [\"alt+c\"]\n\"refresh\" = [\"ctrl+x z\"]\n\"navigation.focus_next\" = [\"alt+f\"]");
        let mut terminal = Terminal::new(TestBackend::new(160, 32)).unwrap();
        let mut draw = |app: &mut App| {
            terminal
                .draw(|frame| app.render(frame, frame.area()))
                .unwrap()
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        };
        let text = draw(&mut app);
        assert!(text.contains("Alt+c提交"));
        // 刷新提示属于空匹配文件面板；普通文件只显示当前项的局部操作。
        app.tree
            .set_filter(Some("__no_match_for_keymap_test__".into()));
        let text = draw(&mut app);
        assert!(text.contains("Ctrl+xz刷新"));
        assert!(!text.contains("C提交") && !text.contains("R刷新"));
        app.tree.set_filter(None);
        app.logpanel = Some(crate::tui::panels::log::LogPanel::new(vec![
            crate::domain::LogEntry {
                revision: 3,
                author: "reader".into(),
                date: "2026-11-07".into(),
                msg: "历史正文".into(),
                paths: vec![],
            },
        ]));
        app.mode = Mode::Log;
        let text = draw(&mut app);
        assert!(text.contains("Alt+f详情"));
        assert!(!text.contains("Tab详情"));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；输入保护和直接帮助快捷键的真实App路由"]
    fn keymap_route_keeps_commit_text_and_opens_help_from_its_action() {
        let (_temp, mut app) = app();
        commit(&mut app);
        for ch in "?qvh".chars() {
            app.handle_key(key(KeyCode::Char(ch))).unwrap();
        }
        assert_eq!(app.commit.as_ref().unwrap().message(), "?qvh");
        assert!(!app.show_help && !app.should_quit);
        app.handle_key(ctrl('y')).unwrap();
        assert!(!app.show_help, "Ctrl+Y 保留给编辑器 yank");
        app.handle_key(key(KeyCode::F(1))).unwrap();
        assert!(!app.show_help);
        app.dispatch_action(Action::Help).unwrap();
        assert!(app.show_help);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert!(!app.show_help);
        assert_eq!(app.commit.as_ref().unwrap().message(), "?qvh");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；禁用提交必须封住全部旧提交入口"]
    fn keymap_route_disabled_submit_cannot_bypass_through_legacy_aliases() {
        let (_temp, mut app) = app();
        commit(&mut app);
        app.handle_paste("提交正文".into());
        bind(&mut app, "\"commit.submit\" = []");
        for event in [
            ctrl('s'),
            key(KeyCode::F(2)),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        ] {
            app.handle_key(event).unwrap();
            assert!(!app.commit_inflight);
            assert_eq!(app.mode, Mode::Commit);
            assert_eq!(app.commit.as_ref().unwrap().message(), "提交正文");
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；改绑的旧大小写入口和修饰变体均不得绕过映射"]
    fn keymap_route_rebound_commit_and_disabled_write_keys_keep_their_boundaries() {
        let (_temp, mut app) = app();
        bind(
            &mut app,
            "\"browse.commit\" = [\"ctrl+x c\"]\n\"browse.delete\" = []\n\"browse.revert\" = []",
        );
        for ch in ['C', 'c', 'r', 'd'] {
            app.handle_key(key(KeyCode::Char(ch))).unwrap();
            assert!(app.commit.is_none() && app.confirm.is_none());
        }
        for ch in ['r', 'd'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT))
                .unwrap();
            assert!(app.confirm.is_none());
        }
        assert_eq!(
            std::fs::read_to_string(app.root.join("a.txt")).unwrap(),
            "modified\n"
        );
        chord(&mut app, 'c');
        assert_eq!(app.mode, Mode::Commit);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；粘贴和无效序列不得拼成提交或删除"]
    fn keymap_route_paste_and_invalid_sequence_never_trigger_write_operations() {
        let (_temp, mut app) = app();
        bind(
            &mut app,
            "\"personal.open\" = [\"ctrl+x h\"]\n\"commit.submit\" = [\"ctrl+s\", \"ctrl+x s\"]",
        );
        chord(&mut app, 'd');
        assert!(app.confirm.is_none() && app.root.join("a.txt").exists());
        commit(&mut app);
        app.handle_key(ctrl('x')).unwrap();
        app.handle_paste("粘贴正文".into());
        app.handle_key(key(KeyCode::Char('s'))).unwrap();
        assert_eq!(app.commit.as_ref().unwrap().message(), "粘贴正文s");
        assert!(!app.commit_inflight && app.keymap.pending_hint().is_none());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；自定义帮助和通知入口使用当前生效的映射"]
    fn keymap_route_custom_help_and_notice_are_accessible_without_fx() {
        let (_temp, mut app) = app();
        bind(&mut app, "\"global.help\" = [\"ctrl+x k\"]");
        app.handle_key(key(KeyCode::Char('?'))).unwrap();
        assert!(!app.show_help);
        app.handle_key(ctrl('y')).unwrap();
        assert!(!app.show_help, "改绑后直接帮助键也应停用");
        chord(&mut app, 'k');
        assert!(app.show_help);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        app.set_notice("通知正文");
        app.handle_key(ctrl('n')).unwrap();
        assert!(app.show_notice);
        app.handle_key(ctrl('n')).unwrap();
        assert!(!app.show_notice);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；Workflow页签和全局帮助直接触发且互不冲突"]
    fn keymap_route_workflow_tabs_and_global_help_have_distinct_shortcuts() {
        use crate::svn::workflow::WorkflowOperation;
        let (_temp, mut app) = app();
        app.mode = Mode::Workflow;
        app.workflow = Some(crate::tui::panels::workflow::WorkflowPanel::default());
        for (ch, operation) in [
            ('t', WorkflowOperation::Tag),
            ('w', WorkflowOperation::Switch),
            ('e', WorkflowOperation::MergePreview),
            ('b', WorkflowOperation::Branch),
        ] {
            app.handle_key(ctrl(ch)).unwrap();
            assert_eq!(
                app.workflow.as_ref().unwrap().request().operation,
                operation
            );
            assert!(!app.show_help && !app.show_notice);
        }
        app.handle_key(ctrl('y')).unwrap();
        assert!(app.show_help);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Workflow);
        assert!(!app.show_help);
    }
}
