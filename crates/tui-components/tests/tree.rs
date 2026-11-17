#![cfg(feature = "tree")]

use std::{io, path::Path};

use ratatui::{
    backend::TestBackend,
    buffer::Buffer,
    style::{Color, Style},
    widgets::{Block, Borders},
    Terminal,
};
use tui_components::tree::{
    ChildEntry, Entry, EntryData, Tree, TreeHitPart, TreeMode, TreeStyle, TreeView,
};
use ratatui::layout::Rect;

#[derive(Clone, Default)]
struct Selection(bool);

impl EntryData for Selection {
    fn is_selectable(&self) -> bool {
        self.0
    }
}

fn entry(path: &str, selectable: bool) -> Entry<Selection> {
    Entry {
        rel: path.into(),
        is_dir: false,
        data: Selection(selectable),
    }
}

fn child(name: &str, is_dir: bool) -> ChildEntry<()> {
    ChildEntry {
        name: name.into(),
        is_dir,
        data: (),
    }
}

fn paint_hits(tree: &mut Tree<Selection>, area: Rect) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(64, 16)).unwrap();
    terminal
        .draw(|frame| {
            tree.render(
                frame,
                area,
                TreeView {
                    block: Block::default().borders(Borders::ALL),
                    ..TreeView::default()
                },
            )
        })
        .unwrap()
        .buffer
        .clone()
}

#[test]
fn filter_highlight_updates_cached_rows_without_changing_selection_or_hits() {
    let mut tree = Tree::new();
    tree.build_from_entries(&[entry("Needle.rs", true)], Path::new("/demo"));
    tree.toggle_check();
    tree.set_filter(Some("needle".into()));
    let area = Rect::new(3, 2, 42, 10);
    let original = paint_hits(&mut tree, area);
    let index = original
        .content
        .iter()
        .position(|cell| cell.symbol() == "N")
        .unwrap();
    let point = ((index % 64) as u16, (index / 64) as u16);
    let hit = tree.hit_test(point.0, point.1).unwrap();
    for color in [Color::Red, Color::Green] {
        tree.set_filter_highlight(Style::default().fg(color));
        let painted = paint_hits(&mut tree, area);
        assert_eq!(painted[point].fg, color);
        assert_eq!(painted[point].symbol(), "N");
        assert_eq!(tree.hit_test(point.0, point.1).unwrap(), hit);
        assert_eq!(tree.checked_abs(), vec![Path::new("/demo/Needle.rs")]);
    }
}

#[test]
fn pointer_hits_follow_drawn_glyphs_and_compressed_unicode_paths() {
    let mut tree = Tree::new();
    tree.build_from_entries(
        &[
            entry("资料/工程/甲.rs", true),
            entry("资料/工程/乙.rs", true),
            entry("z.txt", false),
        ],
        Path::new("/demo"),
    );
    let area = Rect::new(3, 2, 42, 10);
    let buffer = paint_hits(&mut tree, area);
    let row = area.y + 1;
    let arrow = (area.x..area.right())
        .find(|&x| matches!(buffer[(x, row)].symbol(), "▾" | "▸"))
        .unwrap();
    let check = (area.x..area.right())
        .find(|&x| buffer[(x, row)].symbol() == "[")
        .unwrap();
    let hit = tree.hit_test(arrow, row).unwrap();
    assert_eq!(hit.path, "资料/工程");
    assert_eq!(hit.part, TreeHitPart::Expand);
    assert_eq!(
        tree.hit_test(check + 1, row).unwrap().part,
        TreeHitPart::Check
    );
    assert_eq!(
        tree.hit_test(area.right() - 2, row).unwrap().part,
        TreeHitPart::Row
    );
    assert!(tree.hit_test(area.x, area.y).is_none(), "边框不能命中节点");
    assert!(
        tree.hit_test(area.x + 4, area.bottom() - 2).is_none(),
        "空白行不能命中最后一个节点"
    );
}

#[test]
fn pointer_hits_use_the_rendered_viewport_and_reject_stale_projections() {
    let mut tree = Tree::new();
    let entries: Vec<_> = (0..40)
        .map(|index| entry(&format!("file_{index:02}.rs"), true))
        .collect();
    tree.build_from_entries(&entries, Path::new("/demo"));
    tree.select_path("file_30.rs");
    let area = Rect::new(2, 1, 40, 7);
    paint_hits(&mut tree, area);
    let shown = tree.visible_paths()[tree.viewport_offset()].clone();
    assert_eq!(tree.hit_test(20, 2).unwrap().path, shown);
    tree.set_viewport_offset(0);
    assert_eq!(
        tree.hit_test(20, 2).unwrap().path,
        shown,
        "尚未重绘时仍对应屏幕上的那一行"
    );
    tree.set_filter(Some("file_03".into()));
    assert!(
        tree.hit_test(20, 2).is_none(),
        "过滤后不能让旧行号命中新文件"
    );
    paint_hits(&mut tree, Rect::new(2, 1, 18, 7));
    assert_eq!(tree.hit_test(12, 2).unwrap().path, "file_03.rs");
    assert!(tree.hit_test(30, 2).is_none(), "缩窗后不能命中旧面板范围");
}

#[test]
fn changing_checkmarks_keeps_pending_pointer_targets_but_collapsing_invalidates_them() {
    let mut tree = Tree::new();
    tree.build_from_entries(
        &[entry("src/a.rs", true), entry("src/b.rs", true)],
        Path::new("/demo"),
    );
    paint_hits(&mut tree, Rect::new(0, 0, 40, 10));
    let before = tree.hit_test(20, 1).unwrap();
    tree.select_path(&before.path);
    tree.toggle_check();
    assert_eq!(
        tree.hit_test(20, 1).unwrap(),
        before,
        "连续点击不能因为勾选样式缓存失效而丢失"
    );
    tree.toggle();
    assert!(tree.hit_test(20, 2).is_none(), "折叠后不得命中旧子节点");
}

#[test]
fn compressed_directory_selection_keeps_real_paths_and_host_eligibility() {
    let mut tree = Tree::new();
    tree.build_from_entries(
        &[
            entry("db/vendor/project/a.sql", true),
            entry("db/vendor/project/b.sql", true),
            entry("db/vendor/project/readme.txt", false),
            entry("other/c.sql", true),
        ],
        Path::new("/demo"),
    );
    assert_eq!(tree.visible_paths()[0], "db/vendor/project");
    assert!(tree.select_path("db/vendor/project"));
    tree.toggle();
    assert_eq!(tree.toggle_check(), Some(true));
    assert_eq!(
        tree.checked_abs(),
        vec![
            Path::new("/demo/db/vendor/project/a.sql"),
            Path::new("/demo/db/vendor/project/b.sql"),
        ]
    );
    assert_eq!(tree.hidden_checked_count(), 2);
    tree.set_filter(Some("a.sql".into()));
    assert_eq!(tree.invert_scope(), 1);
    assert_eq!(tree.checked_nodes()[0].rel, "db/vendor/project/b.sql");
}

#[test]
fn refresh_prunes_disabled_selection_and_preserves_reading_position() {
    let mut tree = Tree::new();
    let root = Path::new("/demo");
    tree.build_from_entries(
        &[entry("a", true), entry("b", true), entry("c", true)],
        root,
    );
    tree.select_path("b");
    tree.set_checked("b", true);
    tree.set_viewport_offset(1);
    tree.refresh_from_entries(
        &[entry("a", true), entry("b", false), entry("c", true)],
        root,
        &mut |_| -> io::Result<Vec<ChildEntry<Selection>>> { panic!("Outline 不应加载") },
    );
    assert_eq!(tree.selected().unwrap().rel, "b");
    assert_eq!(tree.viewport_offset(), 1);
    assert_eq!(tree.checked_count(), 0);
    assert_eq!(tree.toggle_check(), None);
}

#[test]
fn lazy_results_sort_directories_first_and_do_not_load_twice() {
    let mut tree = Tree::<()>::new();
    tree.build_from_entries(&[], Path::new("/demo"));
    tree.set_mode(TreeMode::Lazy);
    let request = tree.request_children("").unwrap();
    assert!(tree
        .apply_children(
            &request,
            vec![
                child("z.txt", false),
                child("src", true),
                child("A.txt", false)
            ]
        )
        .unwrap());
    assert_eq!(tree.visible_paths(), ["src", "A.txt", "z.txt"]);
    assert!(tree.select_path("src"));
    assert!(tree.toggle());
    let request = tree.request_children("src").unwrap();
    tree.apply_children(&request, vec![child("中文.txt", false)])
        .unwrap();
    assert!(tree.node("src/中文.txt").is_some());
    assert!(!tree.toggle());
    assert!(!tree.toggle(), "已加载目录再次展开无需加载");
}

#[test]
fn stale_directory_result_cannot_revive_removed_nodes_after_refresh() {
    let mut tree = Tree::<()>::new();
    tree.build_from_entries(
        &[Entry {
            rel: "old".into(),
            is_dir: true,
            data: (),
        }],
        Path::new("/demo"),
    );
    let old = tree.request_children("old").unwrap();
    let root_request = tree.request_children("").unwrap();
    tree.build_from_entries(&[], Path::new("/demo"));
    assert!(!tree
        .apply_children(&old, vec![child("late.txt", false)])
        .unwrap());
    assert!(!tree
        .apply_children(&root_request, vec![child("old", true)])
        .unwrap());
    assert!(tree.visible_paths().is_empty());
    assert!(tree.node("old").is_none());
}

#[test]
fn switching_projection_preserves_the_compressed_directory_identity() {
    let mut tree = Tree::<()>::new();
    let root = Path::new("/demo");
    let entries = [Entry {
        rel: "db/vendor/project/a.sql".into(),
        is_dir: false,
        data: (),
    }];
    tree.build_from_entries(&entries, root);
    assert!(tree.select_path("db/vendor/project"));
    tree.switch_mode(TreeMode::Lazy, &entries, root, &mut |_| Ok(Vec::new()));
    assert_eq!(tree.selected().unwrap().rel, "db/vendor/project");
    assert_eq!(tree.selected_index(), Some(2));
    tree.switch_mode(TreeMode::Outline, &entries, root, &mut |_| {
        panic!("Outline 不应读取目录")
    });
    assert_eq!(tree.selected().unwrap().rel, "db/vendor/project");
    assert_eq!(tree.selected_index(), Some(0));
}

#[test]
fn invalid_child_names_are_rejected_before_any_result_is_applied() {
    for invalid in ["", ".", "..", "../escape", "/absolute", "a/b", "a/"] {
        let mut tree = Tree::<()>::new();
        tree.build_from_entries(&[], Path::new("/demo"));
        let request = tree.request_children("").unwrap();
        let error = tree
            .apply_children(&request, vec![child("valid", false), child(invalid, false)])
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(tree.visible_paths().is_empty());
        assert!(tree.node("valid").is_none());
    }
}

#[test]
fn failed_load_does_not_mark_directory_as_loaded() {
    let mut tree = Tree::<()>::new();
    tree.build_from_entries(
        &[Entry {
            rel: "src".into(),
            is_dir: true,
            data: (),
        }],
        Path::new("/demo"),
    );
    tree.set_mode(TreeMode::Lazy);
    assert!(!tree.toggle());
    assert!(tree.toggle());
    let error = tree
        .load_dir("src", &mut |_| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    tree.toggle();
    assert!(tree.toggle(), "失败后再次展开仍应请求加载");
}

#[test]
fn cached_rows_follow_palette_changes_and_tiny_viewports() {
    let mut tree = Tree::<()>::new();
    tree.build_from_entries(
        &[Entry {
            rel: "file.txt".into(),
            is_dir: false,
            data: (),
        }],
        Path::new("/demo"),
    );
    tree.set_checked("file.txt", true);
    let mut terminal = Terminal::new(TestBackend::new(30, 5)).unwrap();
    for color in [Color::Green, Color::Yellow] {
        let options = TreeView {
            block: Block::default().borders(Borders::ALL),
            style: TreeStyle {
                checked: Style::default().fg(color),
                ..TreeStyle::default()
            },
            cursor_style: Style::default().fg(Color::Blue),
            ..TreeView::default()
        };
        let frame = terminal
            .draw(|frame| tree.render(frame, frame.area(), options))
            .unwrap();
        let selected: Vec<_> = frame
            .buffer
            .content
            .iter()
            .filter(|cell| cell.symbol() == "x" && cell.fg == color)
            .collect();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].fg, color);
        assert!(!selected[0]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED));
        let cursor = frame
            .buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "›")
            .unwrap();
        assert_eq!(cursor.fg, Color::Blue, "光标色不应覆盖行内状态色");
    }
    let mut tiny = Terminal::new(TestBackend::new(1, 1)).unwrap();
    tiny.draw(|frame| {
        tree.render(
            frame,
            frame.area(),
            TreeView {
                block: Block::default().borders(Borders::ALL),
                ..TreeView::default()
            },
        )
    })
    .unwrap();
}

fn body_text(buffer: &Buffer) -> String {
    let width = usize::from(buffer.area.width);
    buffer
        .content
        .chunks(width)
        .skip(1)
        .take(usize::from(buffer.area.height.saturating_sub(2)))
        .flat_map(|row| row.iter().skip(1).take(width.saturating_sub(2)))
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn guides_follow_visible_siblings_and_can_be_disabled_without_changing_targets() {
    let mut tree = Tree::<()>::new();
    let paths = ["src/a.txt", "src/nested/b.txt", "src/z.txt"];
    let entries: Vec<_> = paths
        .into_iter()
        .map(|rel| Entry {
            rel: rel.into(),
            is_dir: false,
            data: (),
        })
        .collect();
    tree.build_from_entries(&entries, Path::new("/demo"));
    tree.select_path("src/nested/b.txt");
    tree.toggle_check();
    let mut terminal = Terminal::new(TestBackend::new(70, 10)).unwrap();
    for show_guides in [true, false, true] {
        let frame = terminal
            .draw(|frame| {
                tree.render(
                    frame,
                    frame.area(),
                    TreeView {
                        block: Block::default().borders(Borders::ALL),
                        show_guides,
                        ..TreeView::default()
                    },
                )
            })
            .unwrap();
        let text = body_text(frame.buffer);
        assert_eq!(text.contains("├─"), show_guides);
        assert_eq!(text.contains("│ └─"), show_guides);
        assert_eq!(text.matches('›').count(), 1);
        assert_eq!(
            tree.checked_abs(),
            vec![Path::new("/demo/src/nested/b.txt")]
        );
    }
}

#[test]
fn narrow_labels_preserve_extensions_graphemes_and_real_paths_after_resize() {
    let mut tree = Tree::<()>::new();
    let path = "👨‍👩‍👧‍👦very_long_文件树展示与交互_组合e\u{301}.rs";
    tree.build_from_entries(
        &[Entry {
            rel: path.into(),
            is_dir: false,
            data: (),
        }],
        Path::new("/demo"),
    );
    tree.toggle_check();
    for width in [100, 30, 100] {
        let mut terminal = Terminal::new(TestBackend::new(width, 5)).unwrap();
        let frame = terminal
            .draw(|frame| {
                tree.render(
                    frame,
                    frame.area(),
                    TreeView {
                        block: Block::default().borders(Borders::ALL),
                        ..TreeView::default()
                    },
                )
            })
            .unwrap();
        let text = body_text(frame.buffer);
        assert_eq!(text.contains('…'), width == 30);
        assert!(text.contains(".rs"));
        assert!(frame
            .buffer
            .content
            .iter()
            .any(|cell| cell.symbol() == "👨‍👩‍👧‍👦"));
        assert!(frame
            .buffer
            .content
            .iter()
            .any(|cell| cell.symbol() == "e\u{301}"));
        assert_eq!(tree.selected().unwrap().rel, path);
        assert_eq!(tree.checked_abs(), vec![Path::new("/demo").join(path)]);
    }
}
