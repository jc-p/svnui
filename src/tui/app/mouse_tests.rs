//! 通过公开事件入口验证实际帧命中；所有 SVN 操作只使用临时 file:// 仓库。

use super::mouse::Target;
use super::*;
use crate::tui::keymap::{Action, KeyMap};
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};
use std::process::Command;
use tui_components::tree::TreeHitPart;

fn svn(root: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("svn")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn settle(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while app.is_busy() && Instant::now() < deadline {
        app.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!app.is_busy(), "临时 SVN 操作未在期限内完成");
}

fn fixture() -> (tempfile::TempDir, App) {
    let (temp, mut app) = super::refresh_tests::temporary_app();
    app.refresh_watch = None;
    std::fs::write(app.root.join("a.txt"), "updated a\n").unwrap();
    std::fs::write(app.root.join("b.txt"), "new b\n").unwrap();
    std::fs::write(app.root.join("未纳管.txt"), "not versioned\n").unwrap();
    svn(&app.root, &["add", "b.txt"]);
    app.spawn_reload();
    settle(&mut app);
    assert!(app
        .items
        .iter()
        .any(|item| item.rel == "a.txt" && item.sign == 'M'));
    app.mouse_on = true;
    app.keymap = KeyMap::default();
    app.notice = None;
    app.notice_panel = None;
    (temp, app)
}

fn draw(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.render(frame, frame.area()))
        .unwrap()
        .buffer
        .clone()
}

fn event(app: &mut App, kind: MouseEventKind, x: u16, y: u16) {
    app.handle_mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    });
}

fn click(app: &mut App, target: Target) {
    let area = app
        .mouse
        .target_rect(target)
        .unwrap_or_else(|| panic!("缺少已绘制控件：{target:?}"));
    event(app, MouseEventKind::Down(MouseButton::Left), area.x, area.y);
}

fn tree_point(app: &App, path: &str, part: TreeHitPart) -> (u16, u16) {
    let area = app.mouse.target_rect(Target::Tree).unwrap();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if app
                .tree
                .hit_test(x, y)
                .is_some_and(|hit| hit.path == path && hit.part == part)
            {
                return (x, y);
            }
        }
    }
    panic!("未绘制目标节点 {path} / {part:?}");
}

#[test]
#[ignore = "需要 svn + svnadmin；鼠标只操作临时本地仓库"]
fn pointer_selection_and_checking_keep_the_exact_file_scope() {
    let (_temp, mut app) = fixture();
    draw(&mut app, 180, 36);
    let (x, y) = tree_point(&app, "a.txt", TreeHitPart::Row);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.selected().unwrap().rel, "a.txt");
    assert_eq!(app.tree.checked_count(), 0, "单击文件行不能隐式勾选");
    draw(&mut app, 180, 36);
    let (x, y) = tree_point(&app, "a.txt", TreeHitPart::Check);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.checked_abs(), vec![app.root.join("a.txt")]);
    let (x, y) = tree_point(&app, "b.txt", TreeHitPart::Check);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.checked_count(), 2, "同一帧内的连续勾选不能丢失");
    assert!(!app
        .tree
        .checked_abs()
        .contains(&app.root.join("未纳管.txt")));
}

#[test]
#[ignore = "需要 svn + svnadmin；导航层级只使用临时本地仓库验证"]
fn navigation_stays_in_place_and_panel_hints_replace_the_global_action_box() {
    let (_temp, mut app) = fixture();
    app.preview_worker.cancel();
    app.preview = Some(PreviewPanel::file("reading", "preview body"));
    for width in [180, 160, 110, 80, 64, 40, 24] {
        app.preview_focused = false;
        let before = draw(&mut app, width, 30);
        let text: String = before
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(!text.contains("╭操作"), "正常窗口不应保留旧全局操作框");
        assert!(!text.contains("改动视图"), "宽屏不再重复页面摘要");
        let tree = app.mouse.target_rect(Target::Tree).unwrap();
        assert_eq!(tree.x, 0, "主体左侧不应保留导航栏");
        assert_eq!(tree.y, 1, "顶部只保留一行上下文与工具入口");
        let footer_y = tree.bottom() - 2;
        assert!(
            app.tree.hit_test(tree.x + 2, footer_y).is_none(),
            "局部提示行不能命中文件"
        );
        let hint: String = (tree.x..tree.right())
            .map(|x| before[(x, footer_y)].symbol())
            .collect();
        assert!(
            hint.contains("Enter") && (width < 40 || hint.contains('C')),
            "文件操作应归属文件面板"
        );
        let mut positions = Vec::new();
        for action in [
            Action::RepositoryHistory,
            Action::RepositoryBrowse,
            Action::ProjectSwitch,
            Action::WorkflowOpen,
            Action::Help,
        ] {
            let rect = app
                .mouse
                .target_rect(Target::Command(action))
                .expect("导航入口应可见");
            let label: String = (rect.y..rect.bottom())
                .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
                .map(|point| before[point].symbol())
                .collect();
            assert_eq!(rect.y, 0, "工具入口应并入顶栏");
            assert!(
                !label.contains(['●', '○', '▌']),
                "工具按钮不应表达页面选中态"
            );
            assert!(rect.right() <= width);
            for (_, earlier) in &positions {
                assert!(rect.intersection(*earlier).is_empty(), "顶栏工具不能重叠");
            }
            positions.push((action, rect));
        }
        app.preview_focused = true;
        draw(&mut app, width, 30);
        for (action, rect) in positions {
            assert_eq!(
                app.mouse.target_rect(Target::Command(action)),
                Some(rect),
                "切换焦点不能替换或移动导航入口"
            );
        }
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；隔离主题后检查分栏底色与间隙点击"]
fn workbench_has_no_sidebar_and_keeps_panel_background() {
    const TEST: &str = "tui::app::mouse_tests::workbench_has_no_sidebar_and_keeps_panel_background";
    if std::env::var_os("SVNUI_GUTTER_TEST_CHILD").is_none() {
        // 主题只在进程启动时初始化；隔离颜色配置，避免影响其他并行测试。
        for id in ["tokyo-night", "no-color"] {
            let temp = tempfile::tempdir().unwrap();
            let config = temp.path().join("config.toml");
            std::fs::write(&config, format!("[ui]\ntheme = {id:?}\n")).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--ignored", "--nocapture"])
                .env("SVNUI_GUTTER_TEST_CHILD", "1")
                .env("SVNUI_CONFIG", config)
                .env("SVNR_CACHE_DIR", temp.path().join("cache"))
                .env_remove("NO_COLOR")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{id}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    }
    let (_temp, mut app) = fixture();
    app.preview_worker.cancel();
    app.preview = Some(PreviewPanel::file("reading", "preview body"));
    for width in [160, 180] {
        let frame = draw(&mut app, width, 30);
        let tree = app.mouse.target_rect(Target::Tree).unwrap();
        let preview = app.mouse.target_rect(Target::Preview).unwrap();
        assert_eq!(preview.right(), width, "预览应使用移除提交栏后的剩余宽度");
        assert_eq!(tree.x, 0);
        assert_eq!(tree.right(), preview.x);
        for x in [tree.x, tree.right() - 1, preview.x, preview.right() - 1] {
            for y in tree.y..tree.bottom() {
                assert_eq!(
                    frame[(x, y)].bg,
                    theme::Theme::panel().bg.unwrap_or_default(),
                    "{width} 列面板边界应保持一致底色：({x}, {y})"
                );
            }
        }
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；图标栏悬停只操作临时工作副本"]
fn toolbar_hover_uses_real_bindings_without_opening_a_page() {
    let (_temp, mut app) = fixture();
    let raw: toml::Value = "\"browse.projects\" = [\"F6\"]".parse().unwrap();
    let (keymap, errors) = KeyMap::from_config(Some(&raw));
    assert!(errors.is_empty(), "{errors:?}");
    app.keymap = keymap;
    draw(&mut app, 180, 30);
    let project = app
        .mouse
        .target_rect(Target::Command(Action::ProjectSwitch))
        .unwrap();
    event(&mut app, MouseEventKind::Moved, project.x + 2, project.y);
    let hovered = draw(&mut app, 180, 30);
    let text: String = hovered.content.iter().map(|cell| cell.symbol()).collect();
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact.contains("项目·F6"));
    assert_eq!(app.mode, Mode::Browse, "悬停不能执行项目切换");
    let history = app
        .mouse
        .target_rect(Target::Command(Action::RepositoryHistory))
        .unwrap();
    event(&mut app, MouseEventKind::Moved, history.x + 2, history.y);
    let over_files = draw(&mut app, 180, 30);
    let compact: String = over_files
        .content
        .iter()
        .flat_map(|cell| cell.symbol().chars())
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(
        compact.contains("历史·L"),
        "中文提示不能透出文件树的续格字符"
    );
    let preview = app.mouse.target_rect(Target::Preview).unwrap();
    event(
        &mut app,
        MouseEventKind::Moved,
        preview.x + 1,
        preview.y + 1,
    );
    let cleared = draw(&mut app, 180, 30);
    let text: String = cleared.content.iter().map(|cell| cell.symbol()).collect();
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(!compact.contains("项目·F6"), "离开图标后应隐藏说明");
    event(&mut app, MouseEventKind::Moved, project.x + 2, project.y);
    let resized = draw(&mut app, 110, 30);
    let text: String = resized.content.iter().map(|cell| cell.symbol()).collect();
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(!compact.contains("项目·F6"), "缩窗后不能保留旧悬停坐标");
}

#[test]
#[ignore = "需要 svn + svnadmin；鼠标只操作临时本地仓库"]
fn pointer_buttons_work_with_disabled_keys_and_close_preserves_manual_draft() {
    let (_temp, mut app) = fixture();
    let raw: toml::Value = "\"browse.commit\" = []\n\"commit.submit\" = []"
        .parse()
        .unwrap();
    let (keymap, errors) = KeyMap::from_config(Some(&raw));
    assert!(errors.is_empty(), "{errors:?}");
    app.keymap = keymap;
    app.preview_worker.cancel();
    app.preview = Some(PreviewPanel::file("a.txt", "focus check"));
    draw(&mut app, 180, 36);
    click(&mut app, Target::Preview);
    assert!(app.preview_focused);
    // 同一工作台内改变焦点不能使仍可见的按钮失效。
    click(&mut app, Target::Command(Action::OpenCommit));
    assert_eq!(app.mode, Mode::Commit);
    app.handle_paste("human draft\n中文说明".into());
    draw(&mut app, 110, 30);
    assert!(app
        .mouse
        .target_rect(Target::Command(Action::CommitSubmit))
        .is_some());
    let mouse = app.mouse_on;
    app.handle_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::NONE))
        .unwrap();
    assert_eq!(app.mouse_on, mouse, "正文中的 M 不能关闭鼠标");
    draw(&mut app, 110, 30);
    click(&mut app, Target::Close);
    assert_eq!(app.mode, Mode::Browse);
    assert!(app.commit_drafts.get(&app.root).unwrap().contains('M'));
    assert!(app
        .commit_drafts
        .get(&app.root)
        .unwrap()
        .contains("中文说明"));
}

#[test]
#[ignore = "需要 svn + svnadmin；鼠标只操作临时本地仓库"]
fn wheel_targets_the_visible_pane_and_resize_rejects_old_coordinates() {
    let (_temp, mut app) = fixture();
    app.preview_worker.cancel();
    app.preview = Some(PreviewPanel::file(
        "preview",
        &(0..80)
            .map(|i| format!("marker{i:03}\n"))
            .collect::<String>(),
    ));
    let buffer = draw(&mut app, 110, 30);
    assert!(buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .contains("marker000"));
    let area = app.mouse.target_rect(Target::Preview).unwrap();
    let selected = app.tree.selected().unwrap().rel.clone();
    event(&mut app, MouseEventKind::ScrollDown, area.x + 3, area.y + 3);
    let buffer = draw(&mut app, 110, 30);
    assert!(!buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .contains("marker000"));
    assert_eq!(app.tree.selected().unwrap().rel, selected);
    let bar = (area.y..area.bottom())
        .find_map(|y| {
            (area.x..area.right()).find_map(|x| {
                matches!(
                    app.preview.as_ref().unwrap().hit_bar(x, y),
                    Some(BarHit::Vertical)
                )
                .then_some((x, y))
            })
        })
        .expect("长预览应显示垂直滚动条");
    event(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        bar.0,
        bar.1,
    );
    assert!(app.drag.is_some());
    event(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        bar.0,
        bar.1 + 3,
    );
    assert!(app.drag.is_some(), "从文件树切到预览焦点后仍应能连续拖拽");
    let (x, y) = tree_point(&app, "b.txt", TreeHitPart::Check);
    app.invalidate_mouse_layout();
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.checked_count(), 0);
    draw(&mut app, 64, 26);
    assert!(app.preview_focused, "窄屏继续保留当前阅读页");
    click(&mut app, Target::FocusTree);
    draw(&mut app, 64, 26);
    let (x, y) = tree_point(&app, "b.txt", TreeHitPart::Check);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.checked_abs(), vec![app.root.join("b.txt")]);
}

#[test]
#[ignore = "需要 svn + svnadmin；鼠标只操作临时本地仓库"]
fn overlay_blocks_background_and_mouse_switch_restores_copy_mode() {
    let (_temp, mut app) = fixture();
    draw(&mut app, 180, 36);
    let (x, y) = tree_point(&app, "b.txt", TreeHitPart::Check);
    app.dispatch_action(Action::Help).unwrap();
    draw(&mut app, 180, 36);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.tree.checked_count(), 0);
    assert!(app.show_help);
    click(&mut app, Target::Close);
    assert!(!app.show_help);
    draw(&mut app, 180, 36);
    click(&mut app, Target::MouseToggle);
    assert!(!app.mouse_on);
    assert_eq!(app.take_mouse_toggle(), Some(false));
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(
        app.tree.checked_count(),
        0,
        "关闭捕获后旧鼠标事件不能执行操作"
    );
    app.handle_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::NONE))
        .unwrap();
    assert!(app.mouse_on);
    assert_eq!(app.take_mouse_toggle(), Some(true));
}

#[test]
#[ignore = "需要 svn + svnadmin；只向临时 file:// 仓库提交选择的测试文件"]
fn mouse_submit_uses_locked_scope_and_does_not_commit_unselected_files() {
    let (_temp, mut app) = fixture();
    draw(&mut app, 180, 36);
    let (x, y) = tree_point(&app, "a.txt", TreeHitPart::Check);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    draw(&mut app, 180, 36);
    click(&mut app, Target::Command(Action::OpenCommit));
    assert_eq!(app.commit_paths, vec![app.root.join("a.txt")]);
    app.handle_paste("test: mouse commit".into());
    draw(&mut app, 110, 30);
    click(&mut app, Target::Command(Action::CommitSubmit));
    settle(&mut app);
    assert_eq!(app.mode, Mode::Browse);
    assert!(svn(&app.root, &["status", "b.txt"]).contains("A"));
    assert_eq!(svn(&app.root, &["cat", "a.txt"]), "updated a\n");
    assert!(svn(&app.root, &["log", "-l", "1", "a.txt"]).contains("test: mouse commit"));
    assert_eq!(app.tree.checked_count(), 0);
}

#[test]
#[ignore = "需要 svn + svnadmin；候选和忙碌分支只在临时本地仓库验证，不调用模型"]
fn mouse_generate_does_not_submit_and_busy_submit_preserves_the_candidate() {
    let (_temp, mut app) = fixture();
    draw(&mut app, 180, 36);
    click(&mut app, Target::Command(Action::OpenCommit));
    app.commit
        .as_mut()
        .unwrap()
        .set_candidates(vec!["test: local candidate".into()]);
    draw(&mut app, 110, 30);
    click(&mut app, Target::Command(Action::CommitGenerate));
    assert_eq!(app.mode, Mode::Commit);
    assert_eq!(
        app.commit.as_ref().unwrap().message(),
        "test: local candidate"
    );
    assert!(!app.commit_inflight);
    app.busy = Some("生成提交信息".into());
    draw(&mut app, 110, 30);
    click(&mut app, Target::Command(Action::CommitSubmit));
    assert_eq!(app.mode, Mode::Commit);
    assert!(!app.commit_inflight);
    assert_eq!(
        app.commit.as_ref().unwrap().message(),
        "test: local candidate"
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；编辑器鼠标定位只在临时本地仓库验证"]
fn mouse_editor_positions_the_cursor_using_unicode_display_columns() {
    let (_temp, mut app) = fixture();
    draw(&mut app, 180, 36);
    click(&mut app, Target::Command(Action::OpenCommit));
    app.handle_paste("甲乙\talpha\nsecond".into());
    draw(&mut app, 110, 30);
    let editor = app.mouse.target_rect(Target::CommitEditor).unwrap();
    event(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        editor.x + 2,
        editor.y,
    );
    app.handle_paste("X".into());
    assert_eq!(
        app.commit.as_ref().unwrap().message(),
        "甲X乙\talpha\nsecond"
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；冲突阅读区域使用临时文件与合成面板，不执行合并"]
fn conflict_text_wheel_does_not_change_the_selected_file() {
    use crate::tui::panels::conflict::{ConflictItem, ConflictPanel};
    let (_temp, mut app) = fixture();
    let mut panel = ConflictPanel::new(vec![
        ConflictItem {
            path: app.root.join("a.txt"),
            tree: false,
        },
        ConflictItem {
            path: app.root.join("b.txt"),
            tree: false,
        },
    ]);
    panel.set_content((0..80).map(|i| format!("detail{i:03}\n")).collect());
    app.conflict = Some(panel);
    app.mode = Mode::Conflict;
    let before = draw(&mut app, 180, 36);
    assert!(before
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .contains("detail000"));
    let right = app.conflict.as_ref().unwrap().mouse_columns()[1];
    event(
        &mut app,
        MouseEventKind::ScrollDown,
        right.x + 2,
        right.y + 2,
    );
    let after = draw(&mut app, 180, 36);
    assert!(!after
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .contains("detail000"));
    assert_eq!(
        app.conflict.as_ref().unwrap().selected().unwrap().path,
        app.root.join("a.txt")
    );
}

#[test]
#[ignore = "需要 svn + svnadmin；三路内容只读加载临时文件，不执行解决动作"]
fn conflict_versions_load_together_and_pointer_scrolls_only_its_pane() {
    use crate::tui::panels::conflict::{ConflictItem, ConflictPanel, Side};
    let (_temp, mut app) = fixture();
    let lines = |prefix: &str| {
        (0..80)
            .map(|i| format!("{prefix}{i:03}\n"))
            .collect::<String>()
    };
    let path = app.root.join("a.txt");
    std::fs::write(&path, lines("working")).unwrap();
    std::fs::write(app.root.join("a.txt.mine"), lines("mine")).unwrap();
    std::fs::write(app.root.join("a.txt.r1"), "base\n").unwrap();
    std::fs::write(app.root.join("a.txt.r2"), lines("theirs")).unwrap();
    app.conflict = Some(ConflictPanel::new(vec![ConflictItem {
        path: path.clone(),
        tree: false,
    }]));
    app.mode = Mode::Conflict;
    app.load_conflict_content();
    let generation = app.conflict_generation;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.tick();
        let frame = draw(&mut app, 180, 36);
        let text: String = frame.content.iter().map(|cell| cell.symbol()).collect();
        if ["mine000", "theirs000", "working000"]
            .iter()
            .all(|mark| text.contains(mark))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "三路结果未在期限内进入真实 App 渲染"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let panel = app.conflict.as_ref().unwrap();
    let reading = panel.mouse_columns()[1];
    let y = reading.y + 3;
    let x = (reading.x..reading.right())
        .find(|x| panel.side_at(*x, y) == Some(Side::Theirs))
        .unwrap()
        + 1;
    event(&mut app, MouseEventKind::ScrollDown, x, y);
    let frame = draw(&mut app, 180, 36);
    let text: String = frame.content.iter().map(|cell| cell.symbol()).collect();
    assert!(!text.contains("theirs000"));
    assert!(text.contains("mine000") && text.contains("working000"));
    assert_eq!(app.conflict.as_ref().unwrap().side(), Side::Working);
    event(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.conflict.as_ref().unwrap().side(), Side::Theirs);
    assert_eq!(
        app.conflict_generation, generation,
        "切侧不能重新加载或执行解决动作"
    );
    assert_eq!(app.mode, Mode::Conflict);
    let stale = crate::svn::client::ConflictVersions {
        mine: "stale-result".into(),
        theirs: "stale-result".into(),
        working: "stale-result".into(),
    };
    app.tx
        .send(BgDone::ConflictContent(
            generation.wrapping_sub(1),
            path,
            Ok(stale.clone()),
        ))
        .unwrap();
    app.tx
        .send(BgDone::ConflictContent(
            generation,
            app.root.join("other.txt"),
            Ok(stale),
        ))
        .unwrap();
    app.tick();
    let frame = draw(&mut app, 180, 36);
    let text: String = frame.content.iter().map(|cell| cell.symbol()).collect();
    assert!(!text.contains("stale-result"));
    assert!(text.contains("mine000") && text.contains("working000"));
}

#[test]
#[ignore = "需要 svn + svnadmin；历史信息行与滚轮入口只使用临时工作副本"]
fn history_wheel_ignores_information_rows_and_uses_the_visible_list() {
    let (_temp, mut app) = fixture();
    let entries = (1..=6)
        .map(|revision| crate::domain::LogEntry {
            revision,
            author: "test-author".into(),
            date: "2026-11-13T10:00:00Z".into(),
            msg: format!("message {revision}"),
            paths: Vec::new(),
        })
        .collect();
    app.logpanel = Some(LogPanel::new(entries));
    app.mode = Mode::Log;
    draw(&mut app, 180, 36);
    let panel = app.logpanel.as_ref().unwrap();
    let columns = panel.mouse_columns();
    let selected = panel.selected_rev();
    let x = columns[0].x + 1;
    let y = columns[0].y - 1;
    assert!(!columns.iter().any(|rect| rect.contains((x, y).into())));
    event(&mut app, MouseEventKind::ScrollDown, x, y);
    assert_eq!(app.logpanel.as_ref().unwrap().selected_rev(), selected);
    event(&mut app, MouseEventKind::ScrollDown, x, columns[0].y + 2);
    assert_ne!(app.logpanel.as_ref().unwrap().selected_rev(), selected);
}

#[test]
#[ignore = "需要 svn + svnadmin；通过两个临时工作副本制造文本冲突，验证实际打开入口"]
fn real_conflict_uses_working_copy_paths_when_process_directory_is_elsewhere() {
    let (temp, mut app) = fixture();
    let url = svn(&app.root, &["info", "--show-item", "url"]);
    svn(
        temp.path(),
        &["checkout", "--non-interactive", url.trim(), "incoming"],
    );
    let incoming = temp.path().join("incoming");
    std::fs::write(incoming.join("a.txt"), "remote-change\n").unwrap();
    svn(
        &incoming,
        &["commit", "--non-interactive", "-m", "remote change"],
    );
    svn(
        &app.root,
        &["update", "--non-interactive", "--accept", "postpone"],
    );
    app.open_conflict();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.tick();
        let frame = draw(&mut app, 180, 36);
        let text: String = frame.content.iter().map(|cell| cell.symbol()).collect();
        if text.contains("remote-change") && text.contains("updated a") && text.contains("<<<<<<<")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "实际 SVN 冲突未显示本地、传入和带标记的工作文件"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let path = &app.conflict.as_ref().unwrap().selected().unwrap().path;
    assert!(path.is_absolute() && path.starts_with(&app.root));
    assert_eq!(app.mode, Mode::Conflict);
}

#[test]
#[ignore = "需要 svn + svnadmin；鼠标配置初始化通过隔离子进程读取"]
fn startup_respects_default_and_explicit_mouse_configuration() {
    const TEST: &str =
        "tui::app::mouse_tests::startup_respects_default_and_explicit_mouse_configuration";
    if let Ok(mode) = std::env::var("SVNUI_MOUSE_STARTUP_CHILD") {
        let (_temp, mut app) = super::refresh_tests::temporary_app();
        let enabled = mode != "false";
        assert_eq!(app.mouse_on(), enabled);
        assert_eq!(
            app.take_mouse_toggle(),
            enabled.then_some(true),
            "第一帧前必须同步鼠标初值"
        );
        assert_eq!(app.take_mouse_toggle(), None);
        return;
    }
    for mode in ["default", "true", "false"] {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(
            &config,
            if mode == "default" {
                "[ui]\n".into()
            } else {
                format!("[ui]\nmouse = {mode}\n")
            },
        )
        .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--ignored", "--nocapture"])
            .env("SVNUI_MOUSE_STARTUP_CHILD", mode)
            .env("SVNUI_CONFIG", config)
            .env("SVNR_CACHE_DIR", temp.path().join("cache"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
