//! 搜索条上的鼠标动作适配到原面板；查询范围和后台代次仍由原入口维护。

use super::*;
use crate::tui::search_bar::{SearchLayout, SearchTarget};

impl App {
    pub(super) fn search_mouse_hits(&mut self) {
        if self.show_help || self.show_notice || self.log_dates.is_some() {
            return;
        }
        let mut add = |target: SearchTarget, layout: SearchLayout| {
            if let Some(input) = layout.input {
                self.mouse.add(input, mouse::Target::SearchEdit(target));
            }
            if let Some(clear) = layout.clear {
                self.mouse.add(clear, mouse::Target::SearchClear(target));
            }
        };
        match self.mode {
            Mode::Browse => {
                if !self.compact_preview || !self.preview_focused {
                    add(SearchTarget::Files, self.tree.search_layout());
                }
                if self.preview_visible {
                    if let Some(panel) = &self.preview {
                        add(SearchTarget::Preview, panel.search_layout());
                    }
                }
            }
            Mode::Log => {
                if let Some(panel) = &self.logpanel {
                    add(SearchTarget::History, panel.search_layout());
                    self.mouse.add(panel.date_hit(), mouse::Target::Command(crate::tui::keymap::Action::HistoryDates));
                }
            }
            Mode::Projects => {
                if let Some(panel) = &self.projects {
                    add(SearchTarget::Projects, panel.search_layout());
                }
            }
            Mode::Diff => {
                if let Some(panel) = &self.diff {
                    add(SearchTarget::Preview, panel.search_layout());
                }
            }
            _ => {}
        }
    }

    pub(super) fn edit_search(&mut self, target: SearchTarget) -> crate::domain::Result<()> {
        self.drag = None;
        self.keymap.cancel_pending();
        match target {
            SearchTarget::Files if self.mode == Mode::Browse => {
                if let Some(panel) = self.preview.as_mut().filter(|p| p.is_searching()) {
                    panel.handle_reading_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                }
                self.preview_focused = false;
                if self.searching != Some(SearchFor::Tree) {
                    self.query = self.tree.filter().cloned().unwrap_or_default();
                    self.searching = Some(SearchFor::Tree);
                }
            }
            SearchTarget::History if self.mode == Mode::Log => {
                if self.searching != Some(SearchFor::Log) {
                    let query = self
                        .logpanel
                        .as_ref()
                        .and_then(|p| p.filter().or(p.server_search()))
                        .cloned()
                        .unwrap_or_default();
                    self.handle_log_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))?;
                    if self.searching == Some(SearchFor::Log) {
                        self.query = query;
                    }
                }
            }
            SearchTarget::Projects if self.mode == Mode::Projects => {
                if let Some(panel) = self.projects.as_mut().filter(|p| !p.searching()) {
                    panel.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
                }
            }
            SearchTarget::Preview if matches!(self.mode, Mode::Browse | Mode::Diff) => {
                self.searching = None;
                if self.mode == Mode::Browse {
                    self.preview_focused = true;
                }
                let panel = if self.mode == Mode::Diff {
                    self.diff.as_mut()
                } else {
                    self.preview.as_mut()
                };
                if let Some(panel) = panel.filter(|p| !p.is_searching()) {
                    panel.handle_reading_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn clear_search(&mut self, target: SearchTarget) {
        self.drag = None;
        self.keymap.cancel_pending();
        match target {
            SearchTarget::Files if self.mode == Mode::Browse => {
                if let Some(panel) = self.preview.as_mut().filter(|p| p.is_searching()) {
                    panel.handle_reading_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                }
                self.preview_focused = false;
                self.query.clear();
                self.searching = Some(SearchFor::Tree);
                self.tree.set_filter(None);
            }
            SearchTarget::History if self.mode == Mode::Log => {
                let reload = self.log_read_pending
                    || self
                        .logpanel
                        .as_ref()
                        .is_some_and(|p| p.server_search().is_some());
                self.query.clear();
                self.searching = Some(SearchFor::Log);
                if let Some(panel) = self.logpanel.as_mut() {
                    panel.set_filter(None);
                    panel.set_server_search(None);
                }
                // 已匹配结果只是摘要的子集。清空后恢复缓存范围并淘汰迟到结果。
                if reload {
                    self.spawn_log_load(None, self.log_page(), false);
                }
            }
            SearchTarget::Projects if self.mode == Mode::Projects => {
                if let Some(panel) = self.projects.as_mut() {
                    panel.clear_search();
                }
            }
            SearchTarget::Preview if matches!(self.mode, Mode::Browse | Mode::Diff) => {
                self.searching = None;
                if self.mode == Mode::Browse {
                    self.preview_focused = true;
                }
                let panel = if self.mode == Mode::Diff {
                    self.diff.as_mut()
                } else {
                    self.preview.as_mut()
                };
                if let Some(panel) = panel {
                    panel.clear_search();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{MouseButton, MouseEventKind};
    use ratatui::{backend::TestBackend, Terminal};
    use std::time::{Duration, Instant};

    fn draw(app: &mut App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal
            .draw(|f| app.render(f, f.area()))
            .unwrap()
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect()
    }
    fn mouse(app: &mut App, rect: Rect, kind: MouseEventKind) {
        app.handle_mouse(MouseEvent {
            kind,
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
    }
    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while (app.is_busy() || app.log_read_pending) && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_busy() && !app.log_read_pending);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；只操作临时本地工作副本"]
    fn panel_search_mouse_actions_preserve_files_and_reader_cancel_state() {
        let (_temp, mut app) = super::super::refresh_tests::temporary_app();
        app.refresh_watch = None;
        app.mouse_on = true;
        std::fs::write(app.root.join("a.txt"), "changed\n").unwrap();
        app.spawn_reload();
        settle(&mut app);
        app.tree.set_checked("a.txt", true);
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        app.handle_paste("a.txt".into());
        assert!(draw(&mut app, 110).contains("过滤文件"));
        let layout = app.tree.search_layout();
        assert!(layout.input.unwrap().intersection(layout.body).is_empty());
        mouse(&mut app, layout.input.unwrap(), MouseEventKind::ScrollDown);
        assert_eq!(app.query, "a.txt");
        mouse(
            &mut app,
            layout.clear.unwrap(),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert!(app.query.is_empty() && app.tree.filter().is_none());
        assert_eq!(app.tree.checked_abs(), vec![app.root.join("a.txt")]);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();

        app.preview = Some(PreviewPanel::file(
            "demo.txt",
            "needle first\nsecond needle\n",
        ));
        app.preview_focused = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        app.handle_paste("needle".into());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert!(draw(&mut app, 110).contains("查找正文"));
        let reading = app.preview.as_ref().unwrap().reading_state();
        let layout = app.preview.as_ref().unwrap().search_layout();
        mouse(
            &mut app,
            layout.clear.unwrap(),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert!(app
            .preview
            .as_ref()
            .unwrap()
            .reading_state()
            .query()
            .is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.preview.as_ref().unwrap().reading_state(), reading);

        // 两处都有已应用条件时，点击另一输入框只能留下一个输入所有者。
        app.tree.set_filter(Some("a.txt".into()));
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        app.handle_paste("first".into());
        draw(&mut app, 110);
        let input = app.tree.search_layout().input.unwrap();
        mouse(&mut app, input, MouseEventKind::Down(MouseButton::Left));
        assert_eq!(app.searching, Some(SearchFor::Tree));
        assert!(!app.preview.as_ref().unwrap().is_searching());
        draw(&mut app, 110);
        let input = app.preview.as_ref().unwrap().search_layout().input.unwrap();
        mouse(&mut app, input, MouseEventKind::Down(MouseButton::Left));
        assert!(app.searching.is_none());
        assert!(app.preview.as_ref().unwrap().is_searching());
        let editing = app.preview.as_ref().unwrap().reading_state();
        mouse(&mut app, input, MouseEventKind::Down(MouseButton::Left));
        assert_eq!(app.preview.as_ref().unwrap().reading_state(), editing);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();

        app.mode = Mode::Projects;
        app.projects = Some(crate::tui::panels::projects::ProjectsPanel::new(
            vec![crate::projects::Project {
                name: "demo".into(),
                path: app.root.clone(),
                source: crate::projects::Source::Registered,
                state: crate::projects::State::Ready,
            }],
            Some(app.root.clone()),
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        app.handle_paste("demo".into());
        assert!(draw(&mut app, 64).contains("过滤项目"));
        let layout = app.projects.as_ref().unwrap().search_layout();
        mouse(
            &mut app,
            layout.input.unwrap(),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert!(draw(&mut app, 64).contains("demo▏"));
        mouse(
            &mut app,
            layout.clear.unwrap(),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert!(app.projects.as_ref().unwrap().selected().is_some());
        assert_eq!(app.svn.root, app.root);
        assert!(!app.commit_inflight);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；历史清空只查询临时 file:// 仓库"]
    fn clearing_server_search_reloads_same_path_and_rejects_late_results() {
        let (_temp, mut app) = super::super::refresh_tests::temporary_app();
        app.refresh_watch = None;
        app.mouse_on = true;
        let path = app.root.join("a.txt");
        let stale = crate::domain::LogEntry {
            revision: 999999,
            author: "stale".into(),
            date: "2026-01-01".into(),
            msg: "STALE_SERVER_RESULT".into(),
            paths: vec![],
        };
        let mut panel = LogPanel::new(vec![stale.clone()]);
        panel.set_path(Some("a.txt".into()));
        panel.set_server_search(Some("stale".into()));
        app.log_path = Some(path.clone());
        app.logpanel = Some(panel);
        app.mode = Mode::Log;
        app.log_read_pending = true;
        let generation = app.log_generation;
        let text = draw(&mut app, 110);
        assert!(text.contains("搜索历史"));
        let layout = app.logpanel.as_ref().unwrap().search_layout();
        mouse(
            &mut app,
            layout.clear.unwrap(),
            MouseEventKind::Down(MouseButton::Left),
        );
        assert!(app.log_generation != generation);
        app.tx
            .send(BgDone::HistoryLoaded(generation, Err(background_error())))
            .unwrap();
        settle(&mut app);
        assert_eq!(app.log_path, Some(path));
        assert!(app.logpanel.as_ref().unwrap().server_search().is_none());
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 1);
        let text = draw(&mut app, 64);
        assert!(!text.contains("STALE_SERVER_RESULT"));
        assert!(text.contains("搜索历史") && text.contains("当前路径"));
        assert!(!app.commit_inflight);
    }
}
