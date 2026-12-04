//! 弹框外保留变暗的上下文；弹框内不透字，保留状态的非活动面板不能覆盖前景。

use super::*;
use crate::domain::LogEntry;
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};
use std::path::Path;
use std::process::Command;

const BASE_MARK: &str = "BASE_ROOT_MARK";
const PREVIEW_MARK: &str = "BASE_PREVIEW_MARK";
const HISTORY_MARK: &str = "HISTORY_PANEL_MARK";

fn run(program: &str, args: &[&str], cwd: &Path) {
    let output = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> (tempfile::TempDir, App) {
    let temp = tempfile::tempdir().unwrap();
    run("svnadmin", &["create", "repo"], temp.path());
    let url = format!("file://{}/repo", temp.path().display());
    run(
        "svn",
        &["checkout", "--non-interactive", &url, "wc"],
        temp.path(),
    );
    let wc = temp.path().join("wc");
    std::fs::write(wc.join("base-file.txt"), "base\n").unwrap();
    let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
    let mut app = App::new(svn).unwrap();
    app.refresh_watch = None;
    app.preview_worker.cancel();
    app.title = BASE_MARK.into();
    app.preview = Some(PreviewPanel::file(
        "base",
        &format!("{PREVIEW_MARK}\n").repeat(80),
    ));
    app.notice = None;
    app.notice_panel = None;
    app.busy = None;
    (temp, app)
}

fn log_panel() -> LogPanel {
    LogPanel::new(vec![LogEntry {
        revision: 12,
        author: "test-author".into(),
        date: "2026-11-07T10:00:00Z".into(),
        msg: HISTORY_MARK.into(),
        paths: Vec::new(),
    }])
}

fn draw(app: &mut App, terminal: &mut Terminal<TestBackend>) -> String {
    let frame = terminal
        .draw(|frame| app.render(frame, frame.area()))
        .unwrap();
    frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    draw(
        app,
        &mut Terminal::new(TestBackend::new(width, height)).unwrap(),
    )
}

fn capture(app: &mut App, terminal: &mut Terminal<TestBackend>) -> Buffer {
    terminal
        .draw(|frame| app.render(frame, frame.area()))
        .unwrap()
        .buffer
        .clone()
}

fn assert_base_visible(text: &str, mode: Mode, width: u16, height: u16) {
    assert!(
        text.contains(BASE_MARK),
        "{mode:?} {width}×{height} 弹框外仍应保留主界面标题"
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；弹层遮挡只操作临时 file:// 仓库"]
fn modal_log_and_repo_preserve_main_context_at_multiple_sizes() {
    let (_temp, mut app) = fixture();
    for (width, height) in [(120, 30), (64, 18), (160, 44)] {
        app.mode = Mode::Log;
        app.logpanel = Some(log_panel());
        let text = screen(&mut app, width, height);
        assert_base_visible(&text, app.mode, width, height);
        assert!(text.contains(HISTORY_MARK), "当前历史正文仍须可见");

        app.logpanel = None;
        app.busy = Some("读取历史".into());
        let text = screen(&mut app, width, height);
        assert_base_visible(&text, app.mode, width, height);
        let popup = app.mouse.dialog.unwrap();
        assert!(popup.width <= 72 && popup.height <= 9, "历史加载框应保持紧凑");
        assert!(text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .contains("正在向服务器"));

        app.log_error = Some(("LOG_ERROR_MARK".into(), "error detail".into()));
        let text = screen(&mut app, width, height);
        assert_base_visible(&text, app.mode, width, height);
        assert!(text.contains("LOG_ERROR_MARK"));
        app.log_error = None;

        app.mode = Mode::Repo;
        app.busy = None;
        app.repo = Some(RepoPanel::new("file:///modal-repo".into()));
        let text = screen(&mut app, width, height);
        assert_base_visible(&text, app.mode, width, height);
        assert!(text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .contains("仓库"));
        app.repo = None;
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；保留历史状态时 diff 必须位于当前显示层"]
fn modal_diff_does_not_render_retained_history_over_it() {
    let (_temp, mut app) = fixture();
    app.logpanel = Some(log_panel());
    app.diff = Some(PreviewPanel::diff("current diff", "+DIFF_FRONT_MARK"));
    app.mode = Mode::Diff;
    for (width, height) in [(120, 30), (64, 18)] {
        let text = screen(&mut app, width, height);
        assert!(text.contains("DIFF_FRONT_MARK"), "当前 diff 正文必须可见");
        assert!(
            !text.contains(HISTORY_MARK),
            "保留的历史状态不能盖在 diff 上面"
        );
        assert_base_visible(&text, app.mode, width, height);
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；上层弹框内部不透字，外围保留变暗的上下文"]
fn modal_help_and_notice_keep_lower_panel_context_outside_the_dialog() {
    let (_temp, mut app) = fixture();
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    let lower = capture(&mut app, &mut terminal);
    let previous_close = app.mouse.target_rect(super::mouse::Target::Close);
    app.show_help = true;
    let actual = capture(&mut app, &mut terminal);
    let popup = HelpPanel::popup_area(Rect::new(0, 0, 120, 36));
    for y in 0..36 {
        for x in 0..120 {
            if !popup.contains((x, y).into())
                && !previous_close.is_some_and(|close| close.contains((x, y).into()))
            {
                assert_eq!(
                    actual[(x, y)].symbol(),
                    lower[(x, y)].symbol(),
                    "帮助框外应保留下层字符；下层关闭按钮随前景切换隐藏：{x},{y}"
                );
            }
        }
    }
    let text: String = actual.content.iter().map(|cell| cell.symbol()).collect();
    assert_base_visible(&text, app.mode, 120, 36);
    assert!(text
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .contains("快捷键"));

    app.show_help = false;
    app.set_notice("NOTICE_TOP_MARK");
    app.show_notice = true;
    let text = screen(&mut app, 120, 36);
    assert!(text.contains("NOTICE_TOP_MARK"));
    assert!(text.contains(HISTORY_MARK), "通知框外仍可辨认历史上下文");
    assert_base_visible(&text, app.mode, 120, 36);
}

#[test]
#[ignore = "需要 svn + svnadmin；退出弹层后同一终端正确恢复主界面"]
fn modal_closing_history_restores_main_view_in_same_terminal() {
    let (_temp, mut app) = fixture();
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let initial = draw(&mut app, &mut terminal);
    assert!(initial.contains(BASE_MARK));
    assert!(
        initial.contains(PREVIEW_MARK),
        "基准主界面的预览标记必须确实绘制出来"
    );
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    assert_base_visible(&draw(&mut app, &mut terminal), app.mode, 120, 30);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert_eq!(app.mode, Mode::Browse);
    let text = draw(&mut app, &mut terminal);
    assert!(text.contains(BASE_MARK));
    assert!(!text.contains(HISTORY_MARK));
}

#[test]
#[ignore = "需要 svn + svnadmin；历史搜索条在当前面板之上，帮助之下"]
fn modal_history_search_prompt_is_dimmed_outside_the_help_dialog() {
    let (_temp, mut app) = fixture();
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    app.searching = Some(SearchFor::Log);
    app.query = "SEARCH_QUERY_MARK".into();
    for (width, height) in [(120, 30), (64, 18)] {
        let text = screen(&mut app, width, height);
        assert!(
            text.contains("SEARCH_QUERY_MARK"),
            "历史面板不能盖住搜索输入"
        );
        assert_base_visible(&text, app.mode, width, height);
    }
    // 搜索条置顶后，小窗口里会被帮助框正常遮挡；用较高窗口验证框外的查询仍保留且变暗。
    let mut terminal = Terminal::new(TestBackend::new(120, 42)).unwrap();
    let before = capture(&mut app, &mut terminal);
    app.show_help = true;
    let after = capture(&mut app, &mut terminal);
    let text = after
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(
        text.contains("SEARCH_QUERY_MARK"),
        "帮助框外的搜索条应作为变暗的上下文保留"
    );
    let query_y = (0..42)
        .find(|&y| {
            (0..120)
                .map(|x| before[(x, y)].symbol())
                .collect::<String>()
                .contains("SEARCH_QUERY_MARK")
        })
        .expect("基准搜索行必须包含查询正文");
    let query_x = (0..120)
        .find(|&x| before[(x, query_y)].symbol() == "S")
        .expect("基准搜索行必须包含查询正文");
    let query = &after[(query_x, query_y)];
    assert_eq!(query.symbol(), "S");
    assert!(
        query.fg != before[(query_x, query_y)].fg
            || query.modifier.contains(ratatui::style::Modifier::DIM),
        "搜索条应处于变暗的背景层"
    );
    app.show_help = false;
    assert!(draw(&mut app, &mut terminal).contains("SEARCH_QUERY_MARK"));
    assert_eq!(app.query, "SEARCH_QUERY_MARK");
    assert_eq!(app.searching, Some(SearchFor::Log));
}

#[test]
#[ignore = "需要 svn + svnadmin；通知避让使用临时工作副本，不执行冲突解决"]
fn notice_summary_preserves_active_dialog_and_details_remain_accessible() {
    use crate::tui::panels::conflict::{ConflictItem, ConflictPanel};
    for (width, height) in [(180, 42), (110, 30), (64, 30)] {
        for mode in [Mode::Log, Mode::Conflict] {
            let (_temp, mut app) = fixture();
            if mode == Mode::Log {
                app.logpanel = Some(log_panel());
            } else {
                let path = app.root.join("base-file.txt");
                let mut panel = ConflictPanel::new(vec![ConflictItem {
                    path: path.clone(),
                    tree: false,
                }]);
                assert!(panel.set_versions(
                    &path,
                    "ours".into(),
                    "theirs".into(),
                    "working".into()
                ));
                app.conflict = Some(panel);
            }
            app.mode = mode;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let base = capture(&mut app, &mut terminal);
            let dialog = app.mouse.dialog.expect("当前弹框应登记实际范围");
            app.notice = Some(Notice::info("SUMMARY_MUST_NOT_COVER_DIALOG"));
            let actual = capture(&mut app, &mut terminal);
            for y in dialog.y..dialog.bottom() {
                for x in dialog.x..dialog.right() {
                    assert_eq!(
                        actual[(x, y)],
                        base[(x, y)],
                        "{mode:?} {width}×{height} 通知覆盖弹框：({x}, {y})"
                    );
                }
            }
            assert_eq!(
                app.notice_panel.as_ref().unwrap().message(),
                "SUMMARY_MUST_NOT_COVER_DIALOG"
            );
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL))
                .unwrap();
            assert!(app.show_notice, "摘要无法显示时也必须能打开通知全文");
        }
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；帮助位于主界面或历史之上时，背景只降低一次对比度"]
fn modal_topmost_help_dims_background_once_and_keeps_its_body_opaque() {
    let (_temp, mut app) = fixture();
    let area = Rect::new(0, 0, 120, 36);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    let base = capture(&mut app, &mut terminal);
    let mut reference = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    let single_mask = reference
        .draw(|frame| {
            *frame.buffer_mut() = base.clone();
            theme::modal_mask(frame, area);
        })
        .unwrap()
        .buffer
        .clone();
    let popup = HelpPanel::popup_area(area);
    for mode in [Mode::Browse, Mode::Log] {
        app.mode = mode;
        app.logpanel = Some(log_panel());
        app.show_help = true;
        let actual = capture(&mut app, &mut terminal);
        assert_eq!(
            actual[(1, 0)],
            single_mask[(1, 0)],
            "{mode:?} 主界面不能重复变暗"
        );
        if mode == Mode::Browse {
            for y in area.height - 3..area.height {
                for x in 0..area.width {
                    assert_eq!(
                        actual[(x, y)].symbol(),
                        base[(x, y)].symbol(),
                        "底栏必须保留主界面的有效快捷键，不能变成未绑定：{x},{y}"
                    );
                }
            }
        }
        let expected = reference
            .draw(|frame| {
                app.help_panel.render(frame, popup);
                theme::close_button(frame, popup);
            })
            .unwrap()
            .buffer
            .clone();
        for y in popup.y..popup.bottom() {
            for x in popup.x..popup.right() {
                assert_eq!(
                    actual[(x, y)],
                    expected[(x, y)],
                    "{mode:?} 帮助框内不能混入底层文字或样式：{x},{y}"
                );
            }
        }
    }
    app.show_help = false;
    app.set_notice("NOTICE_ONCE_MARK");
    app.show_notice = true;
    let notice = capture(&mut app, &mut terminal);
    assert_eq!(
        notice[(1, 0)],
        single_mask[(1, 0)],
        "通知详情也只能对底层弱化一次"
    );
    assert!(notice
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .contains("NOTICE_ONCE_MARK"));
}

#[test]
#[ignore = "需要 svn + svnadmin；背景保留正文并变暗，当前弹框保持不透明和正常样式"]
fn modal_backdrop_preserves_text_without_dimming_the_current_dialog() {
    let (_temp, mut app) = fixture();
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let baseline = capture(&mut app, &mut terminal);
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    let actual = capture(&mut app, &mut terminal);
    let text = actual
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert_base_visible(&text, app.mode, 120, 30);
    assert!(text.contains(HISTORY_MARK));

    let area = Rect::new(0, 0, 120, 30);
    let dialog = crate::tui::dialog::Size::Browser.area(area);
    let mut expected_terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut expected_panel = log_panel();
    let expected = expected_terminal
        .draw(|frame| {
            theme::clear(frame, frame.area());
            expected_panel.render(frame, dialog);
            theme::close_button(frame, dialog);
        })
        .unwrap()
        .buffer
        .clone();

    let mut retained_body_glyphs = 0;
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &actual[(x, y)];
            if dialog.contains((x, y).into()) {
                assert_eq!(cell, &expected[(x, y)], "弹框前景不应被遮罩改变：{x},{y}");
            } else if y > 0 && y < area.height - 1 {
                assert_eq!(
                    cell.symbol(),
                    baseline[(x, y)].symbol(),
                    "弹框外不能清空底层文字：{x},{y}"
                );
                if !cell.symbol().chars().all(char::is_whitespace) {
                    retained_body_glyphs += 1;
                    assert!(
                        cell.fg != baseline[(x, y)].fg
                            || cell.modifier.contains(ratatui::style::Modifier::DIM),
                        "背景正文必须弱化：{x},{y}"
                    );
                }
            }
        }
    }
    assert!(retained_body_glyphs > 0, "弹框外应有可以辨认的正文");
}

#[test]
#[ignore = "需要 svn + svnadmin；关闭弹框后底板颜色及字符完全恢复"]
fn modal_mask_leaves_no_tint_in_the_restored_main_body() {
    let (_temp, mut app) = fixture();
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let original = capture(&mut app, &mut terminal);
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    capture(&mut app, &mut terminal);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert_eq!(app.mode, Mode::Browse);
    let restored = capture(&mut app, &mut terminal);
    // 顶部的“几秒前”会随时钟变化，只比较主内容区域。
    for y in 1..27 {
        for x in 0..120 {
            assert_eq!(
                restored[(x, y)],
                original[(x, y)],
                "关闭弹层后不能残留遮罩颜色或改变正文：{x},{y}"
            );
        }
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；绘制遮罩不能改变历史详情键盘焦点"]
fn modal_backdrop_preserves_the_current_history_detail_focus() {
    let (_temp, mut app) = fixture();
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_key(key(KeyCode::Tab)).unwrap();
    screen(&mut app, 120, 30);
    screen(&mut app, 40, 9);
    screen(&mut app, 120, 30);
    app.handle_key(key(KeyCode::Char('l'))).unwrap();
    assert_eq!(app.mode, Mode::Log, "详情焦点中的l应横滚，不能关闭历史");
    app.handle_key(key(KeyCode::Esc)).unwrap();
    assert_eq!(app.mode, Mode::Log, "遮罩绘制和缩窗不能把详情焦点丢回列表");
    app.handle_key(key(KeyCode::Esc)).unwrap();
    assert_eq!(app.mode, Mode::Browse);
}

#[test]
#[ignore = "需要 svn + svnadmin；工作台草稿与自定义键位只使用临时本地仓库"]
fn on_demand_commit_keeps_draft_and_uses_configured_keys() {
    let (_temp, mut app) = fixture();
    run("svn", &["add", "base-file.txt"], &app.root);
    let svn = Svn::discover(&app.root, Duration::from_secs(5), false).unwrap();
    app = App::new(svn).unwrap();
    app.refresh_watch = None;
    app.preview_worker.cancel();
    app.notice = None;
    app.notice_panel = None;
    let draft = "manual draft\nsecond line";
    app.commit_drafts.insert(app.svn.root.clone(), draft.into());
    let raw: toml::Value = "\"browse.commit\" = [\"F2\"]\n\"browse.projects\" = [\"F6\"]"
        .parse()
        .unwrap();
    let (keymap, errors) = super::super::keymap::KeyMap::from_config(Some(&raw));
    assert!(errors.is_empty(), "{errors:?}");
    app.keymap = keymap;
    let text = screen(&mut app, 180, 36);
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(!compact.contains("说明预览·只读"));
    assert!(!compact.contains("manualdraft"));
    assert!(compact.contains("F2提交"));
    assert!(compact.contains("草稿"));
    assert!(app.commit.is_none(), "浏览界面不能隐式创建提交编辑器");
    assert_eq!(
        app.commit_drafts.get(&app.svn.root).map(String::as_str),
        Some(draft)
    );
    assert_eq!(app.tree.checked_count(), 0, "绘制预览不能自动勾选文件");
    app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE)).unwrap();
    assert_eq!(app.mode, Mode::Commit);
    assert_eq!(app.commit.as_ref().unwrap().message(), draft);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
    screen(&mut app, 110, 24);
    assert_eq!(
        app.commit_drafts.get(&app.svn.root).map(String::as_str),
        Some(draft)
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；窄屏单栏键盘切换只使用临时本地仓库"]
fn workbench_compact_tab_switches_one_visible_pane_and_escape_returns_to_tree() {
    let (_temp, mut app) = fixture();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let tree = screen(&mut app, 64, 22);
    assert!(!tree.contains(PREVIEW_MARK));
    assert!(!app.preview_visible);
    app.handle_key(key(KeyCode::Tab)).unwrap();
    let preview = screen(&mut app, 64, 22);
    assert!(preview.contains(PREVIEW_MARK));
    assert!(app.preview_visible && app.preview_focused);
    app.handle_key(key(KeyCode::Esc)).unwrap();
    let tree = screen(&mut app, 64, 22);
    assert!(!tree.contains(PREVIEW_MARK));
    assert_eq!(app.mode, Mode::Browse);
    assert!(!app.preview_focused);
    screen(&mut app, 180, 36);
    assert!(app.preview_visible, "恢复宽屏后两栏都应可见");
}
