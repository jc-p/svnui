//! 独立文件树：宿主负责终端、按键与目录读取，组件只接收数据并绘制。
use std::{io, path::Path, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    backend::{CrosstermBackend, TestBackend},
    text::Line,
    widgets::{Block, Borders, Scrollbar, ScrollbarOrientation},
    Terminal,
};
use tui_components::tree::{ChildEntry, Entry, Tree, TreeMode, TreeView};
use unicode_width::UnicodeWidthStr;
#[path = "support/terminal.rs"]
mod terminal;

fn children(path: &Path) -> io::Result<Vec<ChildEntry<()>>> {
    std::fs::read_dir(path)?
        .map(|entry| {
            let entry = entry?;
            Ok(ChildEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: entry.file_type()?.is_dir(),
                data: (),
            })
        })
        .collect()
}

fn view(tree: &Tree<()>, query: &str, editing: bool, width: u16) -> TreeView<'static> {
    let position = tree.selected_index().map_or(0, |index| index + 1);
    let footer = if editing && width < 50 {
        format!(" / {query} · Esc 清空 ")
    } else if editing {
        format!(" 搜索: {query} · Enter 确认 · Esc 清空 ")
    } else if width < 50 {
        format!(
            " {position}/{} · 选 {} · q退出 ",
            tree.visible_paths().len(),
            tree.checked_count()
        )
    } else {
        format!(
            " j/k 移动 · Enter 展开 · Space 勾选 · / 搜索 · q 退出 · 已选 {} ",
            tree.checked_count()
        )
    };
    TreeView {
        block: Block::default()
            .borders(Borders::ALL)
            .title(" 独立文件树 ")
            .title_bottom(Line::from(footer)),
        empty_message: "当前已加载范围无条目",
        scrollbar: Some(Scrollbar::new(ScrollbarOrientation::VerticalRight)),
        ..TreeView::default()
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let root = std::env::current_dir()?;
    let mut tree = Tree::<()>::new();
    // 一次性快照模式不启动终端会话，供 CI 和组件接入验证使用。
    if args.iter().any(|arg| arg == "--snapshot") {
        tree.build_from_entries(
            &[
                Entry {
                    rel: "src/components/文件树.rs".into(),
                    is_dir: false,
                    data: (),
                },
                Entry {
                    rel: "src/components/reader.rs".into(),
                    is_dir: false,
                    data: (),
                },
                Entry {
                    rel: "README.md".into(),
                    is_dir: false,
                    data: (),
                },
            ],
            &root,
        );
        tree.select_path("src/components");
        tree.toggle_check();
        // TestBackend 的错误类型是 Infallible，不需要把不可能的错误转成 I/O 错误。
        let mut terminal =
            Terminal::new(TestBackend::new(90, 9)).unwrap_or_else(|never| match never {});
        let frame = terminal
            .draw(|frame| tree.render(frame, frame.area(), view(&tree, "", false, 90)))
            .unwrap_or_else(|never| match never {});
        for row in frame.buffer.content.chunks(90) {
            // 跳过宽字素占据的续格，直接打印时才不会给中文重复插入空白。
            let mut index = 0;
            let mut line = String::new();
            while index < row.len() {
                let text = row[index].symbol();
                line.push_str(text);
                index += text.width().max(1);
            }
            println!("{line}");
        }
        return Ok(());
    }
    let root = args.first().map(Path::new).unwrap_or(&root);
    tree.build_from_entries(&[], root);
    tree.set_mode(TreeMode::Lazy);
    tree.load_dir("", &mut children)?;
    let _screen = terminal::Screen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut query = String::new();
    let mut editing = false;
    loop {
        terminal.draw(|frame| {
            let area = frame.area();
            let options = view(&tree, &query, editing, area.width);
            tree.render(frame, area, options);
        })?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if editing {
            match key.code {
                KeyCode::Esc => {
                    query.clear();
                    editing = false;
                }
                KeyCode::Enter => editing = false,
                KeyCode::Backspace => {
                    query.pop();
                }
                KeyCode::Char(ch) => query.push(ch),
                _ => {}
            }
            tree.set_filter_with_loader(Some(query.clone()), &mut children);
            continue;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Down | KeyCode::Char('j') => {
                tree.move_down();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                tree.move_up();
            }
            KeyCode::Char(' ') => {
                tree.toggle_check();
            }
            KeyCode::Char('/') => editing = true,
            KeyCode::Enter if tree.toggle() => {
                if let Some(request) = tree
                    .selected()
                    .and_then(|node| tree.request_children(&node.rel))
                {
                    let result = children(request.path())?;
                    tree.apply_children(&request, result)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
