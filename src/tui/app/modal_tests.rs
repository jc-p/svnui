//! 弹层必须遮住下层内容；保留面板状态不等于继续绘制那个面板。

use super::*;
use crate::domain::LogEntry;
use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};
use std::collections::HashSet;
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

fn assert_base_hidden(text: &str, mode: Mode, width: u16, height: u16) {
    assert!(
        !text.contains(BASE_MARK),
        "{mode:?} {width}×{height} 不能透出主界面标题"
    );
    assert!(
        !text.contains(PREVIEW_MARK),
        "{mode:?} {width}×{height} 不能透出底层预览"
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；弹层遮挡只操作临时 file:// 仓库"]
fn modal_log_and_repo_hide_underlying_main_content_at_multiple_sizes() {
    let (_temp, mut app) = fixture();
    for (width, height) in [(120, 30), (64, 18), (160, 44)] {
        app.mode = Mode::Log;
        app.logpanel = Some(log_panel());
        let text = screen(&mut app, width, height);
        assert_base_hidden(&text, app.mode, width, height);
        assert!(text.contains(HISTORY_MARK), "当前历史正文仍须可见");

        app.logpanel = None;
        app.busy = Some("读取历史".into());
        let text = screen(&mut app, width, height);
        assert_base_hidden(&text, app.mode, width, height);
        assert!(text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>()
            .contains("正在向服务器"));

        app.log_error = Some(("LOG_ERROR_MARK".into(), "error detail".into()));
        let text = screen(&mut app, width, height);
        assert_base_hidden(&text, app.mode, width, height);
        assert!(text.contains("LOG_ERROR_MARK"));
        app.log_error = None;

        app.mode = Mode::Repo;
        app.busy = None;
        app.repo = Some(RepoPanel::new("file:///modal-repo".into()));
        let text = screen(&mut app, width, height);
        assert_base_hidden(&text, app.mode, width, height);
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
        assert_base_hidden(&text, app.mode, width, height);
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；帮助和通知详情不透出其他弹层正文"]
fn modal_help_and_notice_cover_lower_panel_text() {
    let (_temp, mut app) = fixture();
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    app.show_help = true;
    let text = screen(&mut app, 120, 36);
    assert!(!text.contains(HISTORY_MARK), "帮助层四周不能透出历史正文");
    assert_base_hidden(&text, app.mode, 120, 36);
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
    assert!(!text.contains(HISTORY_MARK), "通知详情四周不能透出历史正文");
    assert_base_hidden(&text, app.mode, 120, 36);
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
    assert_base_hidden(&draw(&mut app, &mut terminal), app.mode, 120, 30);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert_eq!(app.mode, Mode::Browse);
    let text = draw(&mut app, &mut terminal);
    assert!(text.contains(BASE_MARK));
    assert!(!text.contains(HISTORY_MARK));
}

#[test]
#[ignore = "需要 svn + svnadmin；历史搜索条在当前面板之上，帮助之下"]
fn modal_history_search_prompt_remains_visible_until_help_opens() {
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
        assert_base_hidden(&text, app.mode, width, height);
    }
    app.show_help = true;
    let text = screen(&mut app, 120, 30);
    assert!(
        !text.contains("SEARCH_QUERY_MARK"),
        "搜索条不能浮到帮助弹层之上"
    );
    assert!(!text.contains(HISTORY_MARK));
}

#[test]
#[ignore = "需要 svn + svnadmin；柔化底板不透字，当前弹框保留正常主题样式"]
fn frost_mask_retains_layout_tints_without_dimming_the_current_dialog() {
    let (_temp, mut app) = fixture();
    app.mode = Mode::Log;
    app.logpanel = Some(log_panel());
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let actual = capture(&mut app, &mut terminal);
    let text = actual
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert_base_hidden(&text, app.mode, 120, 30);
    assert!(text.contains(HISTORY_MARK));

    let area = Rect::new(0, 0, 120, 30);
    let dialog = theme::centered(area, 92, 88, 30, 8);
    let mut expected_terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    let mut expected_panel = log_panel();
    let expected = expected_terminal
        .draw(|frame| {
            theme::clear(frame, frame.area());
            expected_panel.render(frame, dialog);
        })
        .unwrap()
        .buffer
        .clone();

    let mut background_tints = HashSet::new();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &actual[(x, y)];
            if dialog.contains((x, y).into()) {
                assert_eq!(cell, &expected[(x, y)], "弹框前景不应被遮罩改变：{x},{y}");
            } else {
                assert!(
                    cell.symbol().chars().all(char::is_whitespace),
                    "遮罩外围只能保留色块，不能留下可辨识字形：{x},{y}"
                );
                if let Color::Rgb(r, g, b) = cell.bg {
                    background_tints.insert([r, g, b]);
                }
            }
        }
    }
    // 无色/默认终端色允许回退纯色；RGB主题应实际保留柔化的布局色块。
    if matches!(theme::Theme::base().bg, Some(Color::Rgb(..))) {
        assert!(
            background_tints.len() > 1,
            "RGB遮罩不能退化为原来的单一纯色背景"
        );
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；关闭柔化弹层后底板颜色及字符完全恢复"]
fn frost_mask_leaves_no_tint_in_the_restored_main_body() {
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
#[ignore = "需要 svn + svnadmin；绘制柔化底板不能改变历史详情键盘焦点"]
fn frost_backdrop_preserves_the_current_history_detail_focus() {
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
