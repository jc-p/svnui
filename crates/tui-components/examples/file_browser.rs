//! 树选择 → 宿主有界加载 → 阅读器预览；不依赖 SVN 或 svnui。
#[path = "support/browser.rs"]
mod browser;
#[path = "support/preview_content.rs"]
mod preview_content;
#[path = "support/reader_input.rs"]
mod reader_input;
#[path = "support/terminal.rs"]
mod terminal;
use crossterm::event::{self, Event};
use ratatui::{
    backend::{CrosstermBackend, TestBackend},
    Terminal,
};
use std::{io, path::PathBuf, time::Duration};
use unicode_width::UnicodeWidthStr;

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut root = None;
    let mut selected = None;
    let mut snapshot = false;
    while let Some(arg) = args.next() {
        if arg == "--snapshot" {
            snapshot = true;
        } else if arg == "--select" {
            selected = Some(
                args.next()
                    .and_then(|s| s.into_string().ok())
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "--select 需要 UTF-8 相对路径")
                    })?,
            );
        } else if arg.to_string_lossy().starts_with('-') || root.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "用法：file_browser [目录] [--select 相对路径] [--snapshot]",
            ));
        } else {
            root = Some(PathBuf::from(arg));
        }
    }
    let root = root.map_or_else(std::env::current_dir, Ok)?;
    let mut app = browser::Browser::new(&root)?;
    if let Some(relative) = selected {
        app.select(&relative)?;
    }
    if snapshot {
        let mut terminal =
            Terminal::new(TestBackend::new(110, 18)).unwrap_or_else(|never| match never {});
        let frame = terminal
            .draw(|frame| app.paint(frame))
            .unwrap_or_else(|never| match never {});
        for row in frame.buffer.content.chunks(110) {
            let mut index = 0;
            let mut line = String::new();
            while index < row.len() {
                let symbol = row[index].symbol();
                line.push_str(symbol);
                index += symbol.width().max(1);
            }
            println!("{line}");
        }
        return Ok(());
    }
    let _screen = terminal::Screen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    loop {
        terminal.draw(|frame| app.paint(frame))?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        if let Event::Key(key) = event::read()? {
            if app.handle_key(key) {
                break;
            }
        }
    }
    Ok(())
}
