//! 仅供示例复用的终端外壳；不进入组件库或其正常依赖。
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    backend::{CrosstermBackend, TestBackend},
    text::{Line, Span},
    widgets::{Block, Borders},
    Frame, Terminal,
};
use std::{io, time::Duration};
use tui_components::reader::{ReaderView, TextReader};
mod reader_input;
mod terminal;

fn paint(reader: &mut TextReader, frame: &mut Frame, title: &str, navigation_hint: &str) {
    let search = reader.search_status();
    let footer = if search.editing {
        format!(
            " /{}▏ · {}处 · Enter 确认 · Esc 取消 ",
            search.query, search.count
        )
    } else if !search.query.is_empty() {
        format!(
            " /{} · {}/{} · n/N 跳转 · q 退出 ",
            search.query,
            search.current.map_or(0, |i| i + 1),
            search.count
        )
    } else {
        format!(" / 搜索 · n/N 跳转{navigation_hint} · PgUp/PgDn 翻页 · h/l 横移 · q 退出 ")
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "))
        .title_bottom(Line::from(footer));
    let inner = block.inner(frame.area());
    frame.render_widget(block, frame.area());
    reader.render(frame, inner, ReaderView::default());
}

pub fn run(mut reader: TextReader, title: &str, navigation_hint: &str) -> io::Result<()> {
    if std::env::args().any(|arg| arg == "--snapshot") {
        let mut terminal =
            Terminal::new(TestBackend::new(90, 10)).unwrap_or_else(|never| match never {});
        let frame = terminal
            .draw(|frame| paint(&mut reader, frame, title, navigation_hint))
            .unwrap_or_else(|never| match never {});
        for row in frame.buffer.content.chunks(90) {
            let mut index = 0;
            let mut line = String::new();
            while index < row.len() {
                let text = row[index].symbol();
                line.push_str(text);
                index += Span::raw(text).width().max(1);
            }
            println!("{line}");
        }
        return Ok(());
    }
    let _screen = terminal::Screen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    loop {
        terminal.draw(|frame| paint(&mut reader, frame, title, navigation_hint))?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if reader_input::handle_key(&mut reader, key) {
            continue;
        }
        if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
            break;
        }
    }
    Ok(())
}
