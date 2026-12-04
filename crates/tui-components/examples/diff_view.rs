//! 输入已生成的 unified diff，阅读、搜索和导航由共享阅读器处理。
#[path = "support/reader_shell.rs"]
mod reader_shell;

use std::io;
use tui_components::diff::{DiffDocument, DiffStyle};

fn main() -> io::Result<()> {
    let raw = "--- a/example.rs\n+++ b/example.rs\n@@ -1,3 +1,3 @@\n fn greet() {\n-    println!(\"hello\");\n+    println!(\"hello 中文\");\n }\n@@ -12,2 +12,2 @@\n-timeout = 30\n+timeout = 60\n keep_context = true\n";
    let document = DiffDocument::new(raw, DiffStyle::default());
    // 截断属于来源元数据，宿主在消费文档前决定如何向用户提示。
    let title = if document.is_truncated() {
        "Diff 预览 · 范围受限"
    } else {
        "Diff 预览"
    };
    reader_shell::run(document.into_reader(), title, " · [/] 改动块")
}
