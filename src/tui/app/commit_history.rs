//! 提交信息历史来自本机成功提交记录；两个入口都只复制，不改写草稿。

use super::{copy_to_clipboard, spawn_background, App, BgDone, Mode};
use crate::{
    message_history,
    tui::panels::{
        commit_history::{Action, CommitHistoryPanel},
        notice::Level,
    },
};
use crossterm::event::KeyEvent;
use std::{io, path::Path};

/// 历史保存失败不撤销已经完成的 SVN 提交，也不能把成功误报为需要重试。
pub(super) fn record_success(project: &Path, message: &str, summary: String) -> String {
    match message_history::path().and_then(|path| message_history::append(&path, project, message))
    {
        Ok(()) => summary,
        Err(error) => {
            format!("{summary}\n本地提交信息历史保存失败：{error}。提交已成功，请勿重复提交。")
        }
    }
}

impl App {
    pub(super) fn open_commit_history(&mut self) {
        self.commit_history_from_commit = self.mode == Mode::Commit;
        self.reload_commit_history();
    }

    fn reload_commit_history(&mut self) {
        self.commit_history_gen = self.commit_history_gen.wrapping_add(1);
        let generation = self.commit_history_gen;
        let project = self.svn.root.clone();
        let path = message_history::path();
        self.commit_history = Some(CommitHistoryPanel::new());
        self.mode = Mode::CommitHistory;
        let tx = self.tx.clone();
        spawn_background(
            tx.clone(),
            BgDone::CommitHistory(generation, Err(io::Error::other("本地历史读取任务异常"))),
            move || {
                let result = path.and_then(|path| message_history::load(&path, &project));
                let _ = tx.send(BgDone::CommitHistory(generation, result));
            },
        );
    }

    pub(super) fn handle_commit_history_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        let action = self
            .commit_history
            .as_mut()
            .map(|panel| panel.handle_key(key))
            .unwrap_or(Action::Close);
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
            Action::Reload => self.reload_commit_history(),
            Action::Copy(message) => {
                let (level, feedback) = match copy_to_clipboard(&message) {
                    Ok(()) => (Level::Success, "已复制完整提交信息，可粘贴复用".into()),
                    Err(error) => (Level::Error, format!("复制失败：{error}；按 Enter 重试")),
                };
                if let Some(panel) = self.commit_history.as_mut() {
                    panel.feedback(level, feedback);
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::message_history::{Entry, Page};
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::{backend::TestBackend, Terminal};
    use std::{os::unix::fs::PermissionsExt, process::Command};

    /// 每个持久化回归在自己的进程和目录执行，不读取或写入用户真实历史。
    fn run_isolated(test: &str) -> bool {
        if std::env::var("SVNUI_HISTORY_TEST_CHILD").as_deref() == Ok(test) {
            return false;
        }
        let temp = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", test, "--test-threads=1"])
            .env("SVNUI_HISTORY_TEST_CHILD", test)
            .env("SVNUI_CONFIG", temp.path().join("config.toml"))
            .env("XDG_CACHE_HOME", temp.path().join("cache"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    fn wait_for_app(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while (app.is_busy()
            || app
                .commit_history
                .as_ref()
                .is_some_and(|panel| panel.is_loading()))
            && std::time::Instant::now() < deadline
        {
            app.tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.is_busy());
        assert!(!app
            .commit_history
            .as_ref()
            .is_some_and(|panel| panel.is_loading()));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅在隔离配置目录和临时本地仓库验证成功与失败提交"]
    fn successful_commit_records_exact_messages_and_failed_or_cancelled_attempts_do_not() {
        if run_isolated("tui::app::commit_history::tests::successful_commit_records_exact_messages_and_failed_or_cancelled_attempts_do_not") { return; }
        let (temp, mut app) = super::super::refresh_tests::temporary_app();
        let history = message_history::path().unwrap();
        let message = "fix（xxx）：  修改脚本\n\n保留完整正文🙂\n第二行";
        let file = app.root.join("a.txt");
        for content in ["first change\n", "second change\n"] {
            std::fs::write(&file, content).unwrap();
            app.do_commit_confirmed(message.into(), vec![file.clone()]);
            wait_for_app(&mut app);
        }
        let entries = message_history::load(&history, &app.root).unwrap().entries;
        assert_eq!(entries.len(), 2, "相同信息的两次成功提交都应保留");
        assert!(entries.iter().all(|entry| entry.message == message));
        assert_eq!(app.svn.log_rev("HEAD", false).unwrap()[0].msg, message);

        app.do_commit_confirmed("zero changes".into(), vec![file.clone()]);
        wait_for_app(&mut app);
        assert_eq!(
            message_history::load(&history, &app.root).unwrap().entries,
            entries
        );

        std::fs::write(&file, "pending change\n").unwrap();
        app.reload_sync().unwrap();
        app.tree.set_checked("a.txt", true);
        app.open_commit();
        app.commit.as_mut().unwrap().insert_str("cancelled attempt");
        app.close_commit();
        assert_eq!(
            message_history::load(&history, &app.root).unwrap().entries,
            entries
        );

        let hook = temp.path().join("repo/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
        app.do_commit_confirmed("rejected attempt".into(), vec![file]);
        wait_for_app(&mut app);
        assert_eq!(
            message_history::load(&history, &app.root).unwrap().entries,
            entries
        );
        assert_eq!(
            app.commit_drafts.get(&app.root).map(String::as_str),
            Some("rejected attempt")
        );

        // 新建 App 重新从磁盘加载，历史不依赖上一会话的内存或用户名输入。
        let mut reopened = App::new(app.svn.clone()).unwrap();
        reopened.open_commit_history();
        wait_for_app(&mut reopened);
        assert!(
            matches!(reopened.commit_history.as_mut().unwrap().handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Action::Copy(text) if text == message)
        );
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；本地历史异步结果不得穿透关闭或重开的面板"]
    fn reopened_history_ignores_stale_results_and_preserves_the_draft() {
        if run_isolated("tui::app::commit_history::tests::reopened_history_ignores_stale_results_and_preserves_the_draft") { return; }
        let (_temp, mut app) = super::super::refresh_tests::temporary_app();
        let history = message_history::path().unwrap();
        message_history::append(&history, &app.root, "saved message").unwrap();
        app.commit = Some(super::super::CommitPanel::new(
            Vec::new(),
            Some("manual draft".into()),
            Vec::new(),
        ));
        app.mode = Mode::Commit;
        app.open_commit_history();
        let stale = app.commit_history_gen;
        app.handle_commit_history_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Commit);
        app.open_commit_history();
        app.tx
            .send(BgDone::CommitHistory(
                stale,
                Ok(Page {
                    entries: vec![Entry {
                        project: app.root.clone(),
                        message: "stale message".into(),
                    }],
                    ..Page::default()
                }),
            ))
            .unwrap();
        wait_for_app(&mut app);
        assert!(
            matches!(app.commit_history.as_mut().unwrap().handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Action::Copy(text) if text == "saved message")
        );
        app.handle_commit_history_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.commit.as_ref().unwrap().message(), "manual draft");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；历史落盘失败不应将已成功的提交误报为失败"]
    fn history_write_failure_does_not_make_a_successful_commit_retryable() {
        if run_isolated("tui::app::commit_history::tests::history_write_failure_does_not_make_a_successful_commit_retryable") { return; }
        let (_temp, mut app) = super::super::refresh_tests::temporary_app();
        let history = message_history::path().unwrap();
        std::fs::create_dir_all(&history).unwrap(); // 用目录阻断历史文件写入。
        let file = app.root.join("a.txt");
        std::fs::write(&file, "committed change\n").unwrap();
        app.do_commit_confirmed("successful message".into(), vec![file]);
        wait_for_app(&mut app);
        assert_eq!(app.svn.log_rev("HEAD", false).unwrap()[0].revision, 2);
        assert!(!app.commit_inflight);
        assert!(!app.commit_drafts.contains_key(&app.root));
        assert!(record_success(&app.root, "message", "done".into())
            .contains("提交已成功，请勿重复提交"));
    }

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
                    .env("SVNUI_CONFIG", temp.path().join("config.toml"))
                    .env("XDG_CACHE_HOME", temp.path().join("cache"))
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
        let mut panel = CommitHistoryPanel::new();
        panel.loaded(Page {
            entries: vec![Entry {
                project: app.root.clone(),
                message: message.into(),
            }],
            ..Page::default()
        });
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
            assert!(text.contains("已复制完整提交信息"));
        }
        // 保留列表和选择，复制成功或失败后都可以再次操作。
        app.handle_commit_history_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(std::fs::read_to_string(clipboard).unwrap(), message);
        assert_eq!(app.mode, Mode::CommitHistory);
    }
}
