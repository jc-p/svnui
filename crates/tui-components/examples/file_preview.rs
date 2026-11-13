//! 独立文件预览宿主；与文件浏览示例共用展示适配。
#[path = "support/preview_content.rs"]
mod preview_content;
#[path = "support/reader_shell.rs"]
mod reader_shell;
use std::{io, path::PathBuf};
fn main() -> io::Result<()> {
    let Some(path) = std::env::args_os()
        .skip(1)
        .find(|arg| arg != "--snapshot")
        .map(PathBuf::from)
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "用法：file_preview <文件路径> [--snapshot]",
        ));
    };
    let preview = preview_content::prepare(&path)?;
    let title = preview.title(&path);
    reader_shell::run(
        preview.reader,
        &title,
        if preview.readable {
            ""
        } else {
            " · 解析结果"
        },
    )
}
