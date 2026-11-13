//! 本人提交说明独立于仓库历史；读取失败和取消都不改当前提交草稿。

use crossterm::event::KeyEvent;

use super::{background_error, copy_to_clipboard, spawn_background, App, BgDone, Mode};
use crate::tui::panels::commit_history::{Action, CommitHistoryPanel};
use crate::tui::panels::notice::Level;

impl App {
    pub(super) fn open_commit_history(&mut self) {
        // 面板重开本身也是新会话，即使尚未填写作者，也不能接收上次查询的结果。
        self.commit_history_gen = self.commit_history_gen.wrapping_add(1);
        self.commit_history_from_commit = self.mode == Mode::Commit;
        let author = self
            .commit_history_authors
            .get(&self.svn.root)
            .cloned()
            .unwrap_or_default();
        let auto_query = !author.is_empty();
        let mut panel = if self.commit_history_from_commit {
            CommitHistoryPanel::new(author)
        } else {
            CommitHistoryPanel::read_only(author)
        };
        let action = if auto_query {
            panel.query()
        } else {
            Action::None
        };
        self.commit_history = Some(panel);
        self.mode = Mode::CommitHistory;
        self.apply_commit_history_action(action);
    }

    pub(super) fn handle_commit_history_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        let action = self
            .commit_history
            .as_mut()
            .map(|panel| panel.handle_key(key))
            .unwrap_or(Action::Close);
        self.apply_commit_history_action(action);
        Ok(())
    }

    fn apply_commit_history_action(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Close => {
                self.commit_history_gen = self.commit_history_gen.wrapping_add(1);
                self.commit_history = None;
                self.mode = if self.commit_history_from_commit {
                    Mode::Commit
                } else {
                    Mode::Browse
                };
            }
            Action::Insert { revision, message } => {
                self.commit_history_gen = self.commit_history_gen.wrapping_add(1);
                if let Some(panel) = self.commit.as_mut() {
                    panel.insert_str(&message);
                    panel.clear_hint();
                    panel.set_notice(format!("已插入本人 r{revision} 的提交说明；可继续编辑"));
                }
                self.commit_history = None;
                self.mode = Mode::Commit;
            }
            Action::Copy { revision, message } => {
                let (level, feedback) = match copy_to_clipboard(&message) {
                    Ok(()) => (
                        Level::Success,
                        format!("已复制 r{revision} 的完整说明，可粘贴到提交说明"),
                    ),
                    Err(error) => (Level::Error, format!("复制失败：{error}；可按 Enter 重试")),
                };
                if let Some(panel) = self.commit_history.as_mut() {
                    panel.feedback(level, feedback);
                }
            }
            Action::Load { author, before } => {
                self.commit_history_authors
                    .insert(self.svn.root.clone(), author.clone());
                self.commit_history_gen = self.commit_history_gen.wrapping_add(1);
                let generation = self.commit_history_gen;
                let svn = self.svn.clone();
                let tx = self.tx.clone();
                // 按修订号分批读取；本批没有本人记录时仍保留继续向前查找的游标。
                spawn_background(
                    tx.clone(),
                    BgDone::CommitHistory(generation, before.is_some(), Err(background_error())),
                    move || {
                        let result = svn.log_by_author(&author, before, 100);
                        let _ =
                            tx.send(BgDone::CommitHistory(generation, before.is_some(), result));
                    },
                );
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{domain::LogEntry, svn::client::AuthorLogPage};
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::{backend::TestBackend, Terminal};
    use std::{os::unix::fs::PermissionsExt, process::Command};

    #[test]
    #[ignore = "需要 svn + svnadmin；子进程隔离剪贴板命令，仅使用临时仓库"]
    fn copying_personal_history_reports_result_without_modifying_the_draft() {
        const TEST: &str = "tui::app::commit_history::tests::copying_personal_history_reports_result_without_modifying_the_draft";
        if std::env::var("SVNUI_PERSONAL_COPY_CHILD").as_deref() != Ok(TEST) {
            // 子进程自己的 PATH 提供剪贴板替身；其他测试和用户剪贴板不受影响。
            let temp = tempfile::tempdir().unwrap();
            for name in ["pbcopy", "wl-copy", "xclip", "xsel"] {
                let command = temp.path().join(name);
                std::fs::write(&command,
                    "#!/bin/sh\n/bin/cat > \"$SVNUI_TEST_CLIPBOARD\"\nexit \"$SVNUI_CLIPBOARD_EXIT\"\n",
                ).unwrap();
                std::fs::set_permissions(command, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let path = std::env::join_paths(std::iter::once(temp.path().to_path_buf()).chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            ))
            .unwrap();
            for exit in ["0", "1"] {
                let output = Command::new(std::env::current_exe().unwrap())
                    .args(["--ignored", "--exact", TEST, "--test-threads=1"])
                    .env("SVNUI_PERSONAL_COPY_CHILD", TEST)
                    .env("SVNUI_TEST_CLIPBOARD", temp.path().join("clipboard.txt"))
                    .env("SVNUI_CLIPBOARD_EXIT", exit)
                    .env("PATH", &path)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "clipboard exit={exit}: {}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        }
        let clipboard = std::env::var_os("SVNUI_TEST_CLIPBOARD").expect("需要隔离剪贴板路径");
        let expect_failure = std::env::var("SVNUI_CLIPBOARD_EXIT").as_deref() == Ok("1");
        let (_temp, mut app) = super::super::refresh_tests::temporary_app();
        let original = "原来的手工草稿".to_owned();
        app.commit_drafts
            .insert(app.svn.root.clone(), original.clone());
        let message = "  历史提交说明\n\n完整第二行  \n";
        let mut panel = CommitHistoryPanel::read_only("alice".into());
        panel.query();
        panel.loaded(
            AuthorLogPage {
                entries: vec![LogEntry {
                    revision: 7,
                    author: "alice".into(),
                    date: "2026-11-13".into(),
                    msg: message.into(),
                    paths: vec![],
                }],
                next_before: None,
                scanned: 1,
            },
            false,
        );
        app.commit_history = Some(panel);
        app.commit_history_from_commit = false;
        app.mode = Mode::CommitHistory;
        let generation = app.commit_history_gen;
        app.handle_commit_history_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(std::fs::read_to_string(&clipboard).unwrap(), message);
        assert_eq!(app.mode, Mode::CommitHistory);
        assert_eq!(app.commit_history_gen, generation);
        assert_eq!(app.commit_drafts.get(&app.svn.root), Some(&original));
        assert!(!app.commit_inflight);
        let mut terminal = Terminal::new(TestBackend::new(140, 24)).unwrap();
        let frame = terminal
            .draw(|frame| app.render(frame, frame.area()))
            .unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        if expect_failure {
            assert!(text.contains("复制失败") && text.contains("Enter重试"));
        } else {
            assert!(text.contains("已复制r7的完整说明"));
        }
        // 保留列表和选择，复制成功或失败后都可以再次操作。
        app.handle_commit_history_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(std::fs::read_to_string(clipboard).unwrap(), message);
        assert_eq!(app.mode, Mode::CommitHistory);
    }
}
