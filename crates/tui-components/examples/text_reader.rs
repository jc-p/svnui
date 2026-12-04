//! 文本阅读器示例；与 diff 示例共用终端外壳，使用相同阅读组件。
#[path = "support/reader_shell.rs"]
mod reader_shell;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use std::io;
use tui_components::reader::{ReaderLimits, ReaderLine, TextReader};
fn main() -> io::Result<()> {
    let rows = (1..=120)
        .map(|index| {
            ReaderLine::new(Line::from(vec![
                Span::styled(
                    format!("{index:>4} "),
                    Style::default().add_modifier(Modifier::DIM),
                ),
                Span::raw(format!(
                    "事件 {index:03} · 中文搜索与视口示例 · {}",
                    "content ".repeat(12)
                )),
            ]))
            .with_search_prefix(1)
        })
        .collect();
    let reader = TextReader::with_rows(rows, ReaderLimits::default());
    reader_shell::run(reader, "文本阅读", "")
}
