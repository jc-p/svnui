//! Nerd Fonts 3.3+ 图标入口；终端需选择 Nerd Font（建议 Mono 变体）。
//!
//! 字形来自 https://github.com/ryanoasis/nerd-fonts/blob/v3.3.0/glyphnames.json。
//! 这里只决定图标，颜色和焦点仍由 theme 与面板控制；每个图标后由调用方留一格空白。

use std::path::Path;

pub(crate) const FOLDER: &str = "\u{f024b}"; // nf-md-folder
pub(crate) const FILE: &str = "\u{f15b}"; // nf-fa-file
pub(crate) const CALENDAR: &str = "\u{f073}"; // nf-fa-calendar
pub(crate) const HISTORY: &str = "\u{f02da}"; // nf-md-history
pub(crate) const REPOSITORY: &str = "\u{f0ccf}"; // nf-md-source_repository
pub(crate) const PROJECTS: &str = "\u{f0253}"; // nf-md-folder_multiple
pub(crate) const BRANCH: &str = "\u{f062c}"; // nf-md-source_branch
pub(crate) const MOUSE: &str = "\u{f037d}"; // nf-md-mouse
pub(crate) const MOUSE_OFF: &str = "\u{f037e}"; // nf-md-mouse_off
pub(crate) const HELP: &str = "\u{f0625}"; // nf-md-help_circle_outline
pub(crate) const PREVIEW: &str = "\u{f0c7c}"; // nf-md-file_search
pub(crate) const DIFF: &str = "\u{f08aa}"; // nf-md-file_compare
pub(crate) const INFO: &str = "\u{f02fc}"; // nf-md-information
pub(crate) const IMAGE: &str = "\u{f021f}"; // nf-md-file_image
pub(crate) const COMMIT: &str = "\u{f0718}"; // nf-md-source_commit
pub(crate) const SUCCESS: &str = "\u{f05e0}"; // nf-md-check_circle
pub(crate) const WARNING: &str = "\u{f0028}"; // nf-md-alert_circle
pub(crate) const ERROR: &str = "\u{f0159}"; // nf-md-close_circle

/// 只根据文件名选择字形，不探测磁盘，删除文件和远端条目也可使用。
pub(crate) fn file(path: &str) -> &'static str {
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_ascii_lowercase();
    // 特殊文件名优先于扩展名；例如 Cargo.lock 是依赖锁，.env.local 是配置。
    match name.as_str() {
        ".gitignore" | ".gitattributes" | ".gitmodules" => return "\u{f02a2}", // nf-md-git
        "dockerfile" | "containerfile" | "docker-compose.yml" | "compose.yaml" => {
            return "\u{f0868}"; // nf-md-docker
        }
        "makefile" | "justfile" | ".env" => return "\u{f107b}", // nf-md-file_cog
        "license" | "licence" | "readme" => return "\u{f0219}", // nf-md-file_document
        _ => {}
    }
    if name.starts_with(".env.") {
        return "\u{f107b}";
    }
    let extension = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    match extension {
        "rs" => "\u{e7a8}",                                  // nf-dev-rust
        "py" | "pyi" | "pyw" => "\u{e73c}",                  // nf-dev-python
        "js" | "jsx" | "mjs" | "cjs" => "\u{e781}",          // nf-dev-javascript
        "ts" | "tsx" | "mts" | "cts" => "\u{f06e6}",         // nf-md-language_typescript
        "vue" => "\u{f0844}",                                // nf-md-vuejs
        "java" | "class" | "jar" => "\u{e738}",              // nf-dev-java
        "html" | "htm" => "\u{e736}",                        // nf-dev-html5
        "css" => "\u{e749}",                                 // nf-dev-css3
        "scss" | "sass" => "\u{e74b}",                       // nf-dev-sass
        "json" | "jsonc" | "json5" | "ipynb" => "\u{f0626}", // nf-md-code_json
        "xml" | "svg" | "bex" => "\u{f05c0}",                // nf-md-xml
        "sql" | "db" | "sqlite" | "sqlite3" => "\u{f01bc}",  // nf-md-database
        "sh" | "bash" | "zsh" | "fish" | "bat" | "cmd" | "ps1" => "\u{f07b7}", // nf-md-console_line
        "c" | "h" => "\u{f0671}",                            // nf-md-language_c
        "cpp" | "cc" | "cxx" | "hpp" | "hxx" => "\u{f0672}", // nf-md-language_cpp
        "cs" => "\u{f031b}",                                 // nf-md-language_csharp
        "go" => "\u{f07d3}",                                 // nf-md-language_go
        "rb" => "\u{f0d2d}",                                 // nf-md-language_ruby
        "php" => "\u{f031f}",                                // nf-md-language_php
        "lua" => "\u{f08b1}",                                // nf-md-language_lua
        "md" | "markdown" | "mdx" => "\u{f0354}",            // nf-md-language_markdown
        "pdf" => "\u{f0226}",                                // nf-md-file_pdf_box
        "doc" | "docx" | "odt" => "\u{f022c}",               // nf-md-file_word
        "xls" | "xlsx" | "csv" | "tsv" | "ods" => "\u{f021b}", // nf-md-file_excel
        "ppt" | "pptx" | "odp" => "\u{f0227}",               // nf-md-file_powerpoint
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" => IMAGE,
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "tgz" => "\u{f06eb}", // nf-md-folder_zip
        "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg" | "properties" => "\u{f107b}", // nf-md-file_cog
        "lock" => "\u{f033e}",                // nf-md-lock
        "txt" | "log" | "rst" => "\u{f0219}", // nf-md-file_document
        _ => FILE,
    }
}
