//! 按文件类型做有界词法着色；只在加载时运行，不参与重绘。
//!
//! 这里不建立语法树，也不判断代码是否合法。无法可靠继续扫描时，后续内容
//! 保持普通正文，避免长行、异常输入或不完整字符串产生大量样式片段。

use std::path::Path;

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::tui::theme::Theme;

const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_SPANS_PER_LINE: usize = 256;
const MAX_TOTAL_SPANS: usize = 64_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    Rust,
    Java,
    JavaScript,
    Sql,
    Json,
    Yaml,
    Toml,
}

impl Language {
    fn for_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "rs" => Self::Rust,
            "java" => Self::Java,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => Self::JavaScript,
            "sql" => Self::Sql,
            "json" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            _ => return None,
        })
    }

    fn c_comments(self) -> bool {
        matches!(self, Self::Rust | Self::Java | Self::JavaScript)
    }

    fn block_comments(self) -> bool {
        self.c_comments() || self == Self::Sql
    }

    fn keyword(self, word: &str) -> bool {
        match self {
            Self::Rust => matches!(
                word,
                "as" | "async"
                    | "await"
                    | "break"
                    | "const"
                    | "continue"
                    | "crate"
                    | "dyn"
                    | "else"
                    | "enum"
                    | "extern"
                    | "false"
                    | "fn"
                    | "for"
                    | "if"
                    | "impl"
                    | "in"
                    | "let"
                    | "loop"
                    | "match"
                    | "mod"
                    | "move"
                    | "mut"
                    | "pub"
                    | "ref"
                    | "return"
                    | "self"
                    | "Self"
                    | "static"
                    | "struct"
                    | "super"
                    | "trait"
                    | "true"
                    | "type"
                    | "unsafe"
                    | "use"
                    | "where"
                    | "while"
            ),
            Self::Java => matches!(
                word,
                "abstract"
                    | "assert"
                    | "boolean"
                    | "break"
                    | "byte"
                    | "case"
                    | "catch"
                    | "char"
                    | "class"
                    | "const"
                    | "continue"
                    | "default"
                    | "do"
                    | "double"
                    | "else"
                    | "enum"
                    | "extends"
                    | "false"
                    | "final"
                    | "finally"
                    | "float"
                    | "for"
                    | "if"
                    | "implements"
                    | "import"
                    | "instanceof"
                    | "int"
                    | "interface"
                    | "long"
                    | "native"
                    | "new"
                    | "null"
                    | "package"
                    | "private"
                    | "protected"
                    | "public"
                    | "record"
                    | "return"
                    | "sealed"
                    | "short"
                    | "static"
                    | "strictfp"
                    | "super"
                    | "switch"
                    | "synchronized"
                    | "this"
                    | "throw"
                    | "throws"
                    | "transient"
                    | "true"
                    | "try"
                    | "var"
                    | "void"
                    | "volatile"
                    | "while"
                    | "yield"
            ),
            Self::JavaScript => matches!(
                word,
                "abstract"
                    | "any"
                    | "as"
                    | "async"
                    | "await"
                    | "boolean"
                    | "break"
                    | "case"
                    | "catch"
                    | "class"
                    | "const"
                    | "continue"
                    | "declare"
                    | "default"
                    | "delete"
                    | "do"
                    | "else"
                    | "enum"
                    | "export"
                    | "extends"
                    | "false"
                    | "finally"
                    | "for"
                    | "from"
                    | "function"
                    | "if"
                    | "implements"
                    | "import"
                    | "in"
                    | "instanceof"
                    | "interface"
                    | "keyof"
                    | "let"
                    | "namespace"
                    | "never"
                    | "new"
                    | "null"
                    | "number"
                    | "of"
                    | "private"
                    | "protected"
                    | "public"
                    | "readonly"
                    | "return"
                    | "satisfies"
                    | "static"
                    | "string"
                    | "super"
                    | "switch"
                    | "symbol"
                    | "this"
                    | "throw"
                    | "true"
                    | "try"
                    | "type"
                    | "typeof"
                    | "undefined"
                    | "unknown"
                    | "var"
                    | "void"
                    | "while"
                    | "with"
                    | "yield"
            ),
            Self::Sql => [
                "select",
                "from",
                "where",
                "insert",
                "into",
                "values",
                "update",
                "set",
                "delete",
                "create",
                "alter",
                "drop",
                "table",
                "view",
                "index",
                "join",
                "left",
                "right",
                "inner",
                "outer",
                "on",
                "and",
                "or",
                "not",
                "null",
                "is",
                "in",
                "exists",
                "as",
                "distinct",
                "group",
                "by",
                "having",
                "order",
                "asc",
                "desc",
                "union",
                "all",
                "case",
                "when",
                "then",
                "else",
                "end",
                "begin",
                "commit",
                "rollback",
                "call",
                "true",
                "false",
                "limit",
                "offset",
                "with",
                "primary",
                "key",
                "default",
                "constraint",
                "references",
            ]
            .iter()
            .any(|keyword| word.eq_ignore_ascii_case(keyword)),
            Self::Json => matches!(word, "true" | "false" | "null"),
            Self::Yaml => matches!(word, "true" | "false" | "null" | "True" | "False" | "Null"),
            Self::Toml => matches!(word, "true" | "false"),
        }
    }
}

#[derive(Clone, Copy)]
struct Quote {
    delimiter: u8,
    triple: bool,
    escape: bool,
    doubled: bool,
    multiline: bool,
    raw_hashes: Option<usize>,
}

#[derive(Default)]
struct State {
    block_depth: usize,
    quote: Option<Quote>,
    yaml_block_indent: Option<usize>,
}

/// 返回不含行号的正文样式行；未知格式由调用方继续使用原有纯文本预览。
pub(super) fn highlight(
    path: &Path,
    content: &str,
    max_lines: usize,
) -> Option<Vec<Line<'static>>> {
    let language = Language::for_path(path)?;
    let mut state = State::default();
    let mut spans_left = MAX_TOTAL_SPANS;
    let mut plain_remainder = false;
    let lines = content
        .lines()
        .take(max_lines)
        .map(|raw| {
            let text = raw.replace('\t', "    ");
            if plain_remainder || text.len() > MAX_LINE_BYTES {
                // 跳过一行可能漏掉引号或注释终点，因此连同后续行一起降级。
                plain_remainder = true;
                return Line::from(text);
            }
            match colorize_line(
                &text,
                language,
                &mut state,
                spans_left.min(MAX_SPANS_PER_LINE),
            ) {
                Some(spans) => {
                    spans_left = spans_left.saturating_sub(spans.len());
                    Line::from(spans)
                }
                None => {
                    plain_remainder = true;
                    Line::from(text)
                }
            }
        })
        .collect();
    Some(lines)
}

fn colorize_line(
    text: &str,
    language: Language,
    state: &mut State,
    limit: usize,
) -> Option<Vec<Span<'static>>> {
    let bytes = text.as_bytes();
    if let Some(indent) = state.yaml_block_indent {
        if text.trim().is_empty() || text.len() - text.trim_start().len() > indent {
            return (limit > 0).then(|| vec![Span::styled(text.to_owned(), Theme::success())]);
        }
        state.yaml_block_indent = None;
    }
    if language == Language::Yaml && state.quote.is_none() && yaml_block_start(text) {
        state.yaml_block_indent = Some(text.len() - text.trim_start().len());
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let style;
        if state.block_depth > 0 {
            index = block_end(text, index, language, &mut state.block_depth);
            style = Theme::dim();
        } else if let Some(quote) = state.quote {
            let (end, closed) = quote_end(text, index, quote);
            index = end;
            if closed || !quote.multiline {
                state.quote = None;
            }
            style = Theme::success();
        } else if line_comment(text, index, language) {
            index = bytes.len();
            style = Theme::dim();
        } else if language.block_comments() && text[index..].starts_with("/*") {
            state.block_depth = 1;
            index = block_end(text, index + 2, language, &mut state.block_depth);
            style = Theme::dim();
        } else if let Some((quote, opening)) = opening_quote(text, index, language) {
            let (end, closed) = quote_end(text, index + opening, quote);
            index = end;
            if !closed && quote.multiline {
                state.quote = Some(quote);
            }
            style = Theme::success();
        } else if language == Language::Rust && bytes[index] == b'\'' {
            // 没有闭合的短字符字面量就是生命周期；不要把 'static 误当字符串。
            index += 1;
            while index < bytes.len() && identifier_char(text[index..].chars().next()?) {
                index += text[index..].chars().next()?.len_utf8();
            }
            style = Style::default();
        } else if bytes[index].is_ascii_digit() {
            index = number_end(text, index);
            style = Theme::caution();
        } else if identifier_start(text[index..].chars().next()?) {
            index += text[index..].chars().next()?.len_utf8();
            while index < bytes.len() && identifier_char(text[index..].chars().next()?) {
                index += text[index..].chars().next()?.len_utf8();
            }
            let word = &text[start..index];
            let config_key = matches!(language, Language::Yaml | Language::Toml)
                && text[index..]
                    .trim_start()
                    .starts_with(if language == Language::Yaml { ':' } else { '=' });
            style = if language.keyword(word) || config_key {
                Theme::props().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
        } else {
            index += text[index..].chars().next()?.len_utf8();
            style = Style::default();
        }
        // 合并相邻同样式 token，普通空白与标点不会各自分配独立 span。
        if let Some(previous) = spans.last_mut().filter(|span| span.style == style) {
            previous.content.to_mut().push_str(&text[start..index]);
        } else {
            if spans.len() == limit {
                return None;
            }
            spans.push(Span::styled(text[start..index].to_owned(), style));
        }
    }
    Some(spans)
}

fn identifier_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn yaml_block_start(text: &str) -> bool {
    let value = text
        .split_once(':')
        .map(|(_, value)| value.trim_start())
        .or_else(|| text.trim_start().strip_prefix("- ").map(str::trim_start));
    let Some(marker) = value.and_then(|value| value.split_whitespace().next()) else {
        return false;
    };
    matches!(marker.as_bytes().first(), Some(b'|' | b'>'))
        && marker[1..]
            .bytes()
            .all(|byte| matches!(byte, b'+' | b'-' | b'1'..=b'9'))
}

fn identifier_char(ch: char) -> bool {
    identifier_start(ch) || ch.is_ascii_digit()
}

fn line_comment(text: &str, index: usize, language: Language) -> bool {
    let rest = &text[index..];
    (language.c_comments() && rest.starts_with("//"))
        || (language == Language::Sql && rest.starts_with("--"))
        || (language == Language::Toml && rest.starts_with('#'))
        || (language == Language::Yaml
            && rest.starts_with('#')
            && (index == 0
                || text[..index]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace)))
}

fn block_end(text: &str, mut index: usize, language: Language, depth: &mut usize) -> usize {
    while index < text.len() {
        if text[index..].starts_with("*/") {
            *depth -= 1;
            index += 2;
            if *depth == 0 {
                break;
            }
        } else if language == Language::Rust && text[index..].starts_with("/*") {
            *depth += 1;
            index += 2;
        } else {
            index += text[index..].chars().next().unwrap().len_utf8();
        }
    }
    index
}

fn opening_quote(text: &str, index: usize, language: Language) -> Option<(Quote, usize)> {
    let rest = &text[index..];
    let raw_prefix = if rest.starts_with("br") { 2 } else { 1 };
    if language == Language::Rust && (rest.starts_with('r') || rest.starts_with("br")) {
        let hashes = rest.as_bytes()[raw_prefix..]
            .iter()
            .take_while(|&&byte| byte == b'#')
            .count();
        if rest.as_bytes().get(hashes + raw_prefix) == Some(&b'"') {
            return Some((
                Quote {
                    delimiter: b'"',
                    triple: false,
                    escape: false,
                    doubled: false,
                    multiline: true,
                    raw_hashes: Some(hashes),
                },
                hashes + raw_prefix + 1,
            ));
        }
    }
    let delimiter = *rest.as_bytes().first()?;
    if !matches!(delimiter, b'"' | b'\'' | b'`') {
        return None;
    }
    if language == Language::Yaml && !yaml_quote_start(text, index) {
        return None;
    }
    if delimiter == b'`' && language != Language::JavaScript {
        return None;
    }
    if language == Language::Json && delimiter != b'"' {
        return None;
    }
    if language == Language::Rust && delimiter == b'\'' && !rust_character(rest) {
        return None;
    }
    let triple = matches!(language, Language::Java | Language::Toml)
        && (delimiter == b'"' || language == Language::Toml)
        && rest
            .as_bytes()
            .get(..3)
            .is_some_and(|prefix| prefix.iter().all(|&byte| byte == delimiter));
    Some((
        Quote {
            delimiter,
            triple,
            escape: !(matches!(language, Language::Sql | Language::Yaml | Language::Toml)
                && delimiter == b'\''),
            doubled: matches!(language, Language::Sql | Language::Yaml),
            multiline: triple
                || delimiter == b'`'
                || (language == Language::Rust && delimiter == b'"')
                || matches!(language, Language::Sql | Language::Yaml),
            raw_hashes: None,
        },
        if triple { 3 } else { 1 },
    ))
}

/// 普通 YAML scalar 可以包含引号；只有值/键起点的引号才能开启跨行字符串。
fn yaml_quote_start(text: &str, index: usize) -> bool {
    let prefix = &text[..index];
    let trimmed = prefix.trim_end();
    match trimmed.as_bytes().last().copied() {
        None => true,
        Some(b':') => {
            prefix.len() > trimmed.len()
                || trimmed[..trimmed.len() - 1].ends_with('"')
                || trimmed[..trimmed.len() - 1].ends_with('\'')
        }
        Some(b'[' | b'{' | b',') => true,
        Some(b'-' | b'?') => trimmed[..trimmed.len() - 1]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace),
        _ => false,
    }
}

fn rust_character(text: &str) -> bool {
    let mut chars = text[1..].char_indices();
    let Some((_, first)) = chars.next() else {
        return false;
    };
    if first != '\\' {
        return chars.next().is_some_and(|(_, ch)| ch == '\'');
    }
    // 转义字面量长度有界；生命周期不会包含反斜杠。
    text[2..].chars().take(12).any(|ch| ch == '\'')
}

fn quote_end(text: &str, mut index: usize, quote: Quote) -> (usize, bool) {
    let bytes = text.as_bytes();
    while index < bytes.len() {
        if quote.escape && bytes[index] == b'\\' {
            index += 1;
            if index < bytes.len() {
                index += text[index..].chars().next().unwrap().len_utf8();
            }
        } else if bytes[index] == quote.delimiter {
            let width = if quote.triple { 3 } else { 1 };
            if quote.triple
                && !bytes
                    .get(index..index + width)
                    .is_some_and(|part| part.iter().all(|&byte| byte == quote.delimiter))
            {
                index += 1;
                continue;
            }
            if let Some(hashes) = quote.raw_hashes {
                if !bytes
                    .get(index + 1..index + 1 + hashes)
                    .is_some_and(|part| part.iter().all(|&byte| byte == b'#'))
                {
                    index += 1;
                    continue;
                }
                return (index + 1 + hashes, true);
            }
            if quote.doubled && bytes.get(index + width) == Some(&quote.delimiter) {
                index += width * 2;
                continue;
            }
            return (index + width, true);
        } else {
            index += text[index..].chars().next().unwrap().len_utf8();
        }
    }
    (index, false)
}

fn number_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut index = start;
    if bytes.get(index) == Some(&b'0')
        && bytes
            .get(index + 1)
            .is_some_and(|byte| matches!(byte, b'x' | b'X' | b'o' | b'O' | b'b' | b'B'))
    {
        let base = bytes[index + 1].to_ascii_lowercase();
        index += 2;
        while bytes.get(index).is_some_and(|&byte| {
            byte == b'_'
                || match base {
                    b'x' => byte.is_ascii_hexdigit(),
                    b'o' => matches!(byte, b'0'..=b'7'),
                    _ => matches!(byte, b'0' | b'1'),
                }
        }) {
            index += 1;
        }
    } else {
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
        {
            index += 1;
        }
        if bytes.get(index) == Some(&b'.') && bytes.get(index + 1).is_some_and(u8::is_ascii_digit) {
            index += 1;
            while bytes
                .get(index)
                .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
            {
                index += 1;
            }
        }
        if bytes
            .get(index)
            .is_some_and(|byte| matches!(byte, b'e' | b'E'))
        {
            let mut exponent = index + 1;
            if bytes
                .get(exponent)
                .is_some_and(|byte| matches!(byte, b'+' | b'-'))
            {
                exponent += 1;
            }
            if bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
                index = exponent + 1;
                while bytes
                    .get(index)
                    .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
                {
                    index += 1;
                }
            }
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(extension: &str, text: &str) -> Vec<Line<'static>> {
        highlight(Path::new(&format!("example.{extension}")), text, 5000).unwrap()
    }

    fn styled(line: &Line<'_>, value: &str, style: Style) -> bool {
        line.spans
            .iter()
            .any(|span| span.content.contains(value) && span.style == style)
    }

    fn keyword() -> Style {
        Theme::props().add_modifier(Modifier::BOLD)
    }

    #[test]
    fn common_languages_colorize_keywords_strings_comments_and_numbers() {
        for (extension, text, word, number, comment) in [
            (
                "rs",
                "let name = \"中文\"; let count = 42; // 注释",
                "let",
                "42",
                "// 注释",
            ),
            (
                "java",
                "public String name = \"中文\"; int count = 42; // 注释",
                "public",
                "42",
                "// 注释",
            ),
            (
                "ts",
                "const name: string = \"中文\"; const count = 42; // 注释",
                "const",
                "42",
                "// 注释",
            ),
            (
                "sql",
                "SELECT '中文', 42 FROM records -- 注释",
                "SELECT",
                "42",
                "-- 注释",
            ),
        ] {
            let output = lines(extension, text);
            assert!(styled(&output[0], word, keyword()), "{extension}");
            assert!(styled(&output[0], "中文", Theme::success()), "{extension}");
            assert!(styled(&output[0], number, Theme::caution()), "{extension}");
            assert!(styled(&output[0], comment, Theme::dim()), "{extension}");
            assert_eq!(output[0].to_string(), text);
        }
    }

    #[test]
    fn config_formats_use_their_own_comment_and_quote_rules() {
        let json = lines(
            "json",
            "{\"message\": \"// 中文 42 true\", \"ok\": true, \"n\": 1}",
        );
        assert!(styled(&json[0], "// 中文 42 true", Theme::success()));
        assert!(styled(&json[0], "true", keyword()));
        let yaml = lines(
            "yaml",
            "enabled: true # 中文\nurl: https://example.test/#section\ntext: 'it''s # literal'",
        );
        assert!(styled(&yaml[0], "enabled", keyword()));
        assert!(styled(&yaml[0], "# 中文", Theme::dim()));
        assert!(!styled(&yaml[1], "#section", Theme::dim()));
        assert!(styled(&yaml[2], "it''s # literal", Theme::success()));
        let toml = lines("toml", "enabled = true # 注释\ntext = 'literal \\ content'");
        assert!(styled(&toml[0], "enabled", keyword()));
        assert!(styled(&toml[0], "# 注释", Theme::dim()));
        assert!(styled(&toml[1], "literal \\ content", Theme::success()));
    }

    #[test]
    fn multiline_comments_and_strings_keep_lexical_state() {
        let rust = lines("rs", "/* let 42\n /* nested */ 中文 */ let x = 1;");
        assert!(styled(&rust[0], "let 42", Theme::dim()));
        assert!(styled(&rust[1], "nested", Theme::dim()));
        assert!(styled(&rust[1], "let", keyword()));
        let rust_string = lines("rs", "let s = \"first\n// still string 中文\"; let n = 1;");
        assert!(styled(
            &rust_string[1],
            "// still string 中文",
            Theme::success()
        ));
        assert!(styled(&rust_string[1], "let", keyword()));
        let javascript = lines("js", "const s = `first\n// still string 中文`; let n = 2;");
        assert!(styled(
            &javascript[1],
            "// still string 中文",
            Theme::success()
        ));
        assert!(styled(&javascript[1], "let", keyword()));
        let java = lines("java", "String s = \"\"\"\n// not comment\n\"\"\"; return;");
        assert!(styled(&java[1], "// not comment", Theme::success()));
        assert!(styled(&java[2], "return", keyword()));
        let toml = lines(
            "toml",
            "text = '''first\n# not comment\n'''\nenabled = true",
        );
        assert!(styled(&toml[1], "# not comment", Theme::success()));
        assert!(styled(&toml[3], "true", keyword()));
    }

    #[test]
    fn rust_lifetimes_character_literals_and_raw_strings_are_distinct() {
        let text = "fn f<'a>(s: &'a str) -> &'static str { let c = '中'; let q = '\\''; }\nlet raw = r##\"quote \" and #\n// still raw\"##; let x = 1;";
        let output = lines("rs", text);
        assert!(!styled(&output[0], "'a", Theme::success()));
        assert!(!styled(&output[0], "'static", Theme::success()));
        assert!(styled(&output[0], "'中'", Theme::success()));
        assert!(styled(&output[0], "'\\''", Theme::success()));
        assert!(styled(&output[2], "// still raw", Theme::success()));
        assert!(styled(&output[2], "let", keyword()));
        let bytes = lines(
            "rs",
            "let bytes = br#\"quote \" // still raw\"#; let next = 1;",
        );
        assert!(styled(
            &bytes[0],
            "br#\"quote \" // still raw\"#",
            Theme::success()
        ));
        assert!(styled(&bytes[0], "let", keyword()));
    }

    #[test]
    fn yaml_literal_blocks_do_not_parse_embedded_comment_or_keywords() {
        let output = lines("yaml", "script: |-\n  # still literal\n  true: 42\n\nenabled: true\n- >2-\n  folded # text\n- false");
        assert!(styled(&output[1], "# still literal", Theme::success()));
        assert!(styled(&output[2], "true: 42", Theme::success()));
        assert!(styled(&output[4], "enabled", keyword()));
        assert!(styled(&output[6], "folded # text", Theme::success()));
        assert!(styled(&output[7], "false", keyword()));
    }

    #[test]
    fn sql_doubled_quotes_do_not_end_string_or_start_comments() {
        let output = lines(
            "SQL",
            "select 'it''s -- literal', \"quoted\" FROM t; -- 42\n/* select */ SELECT 1e-3, 0xff;",
        );
        assert!(styled(&output[0], "it''s -- literal", Theme::success()));
        assert!(styled(&output[0], "FROM", keyword()));
        assert!(styled(&output[0], "-- 42", Theme::dim()));
        assert!(styled(&output[1], "/* select */", Theme::dim()));
        assert!(styled(&output[1], "1e-3", Theme::caution()));
    }

    #[test]
    fn unicode_tabs_and_empty_lines_preserve_displayed_text() {
        let text = "let 中文 = \"👩‍💻 é\";\n\n\t// 制表符\nlet number = 1.to_string();";
        let output = lines("rs", text);
        assert_eq!(
            output.iter().map(Line::to_string).collect::<Vec<_>>(),
            text.lines()
                .map(|line| line.replace('\t', "    "))
                .collect::<Vec<_>>()
        );
        assert!(!styled(&output[3], "to_string", Theme::caution()));
    }

    #[test]
    fn unknown_extensions_and_line_limits_are_explicit() {
        assert!(highlight(Path::new("README.md"), "let x = 1", 20).is_none());
        assert!(highlight(Path::new("Cargo.lock"), "version = 4", 20).is_none());
        assert_eq!(
            highlight(Path::new("main.rs"), "let x = 1;\nlet y = 2;", 1)
                .unwrap()
                .len(),
            1
        );
        assert!(highlight(Path::new("main.rs"), "let x = 1;", 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn long_lines_and_span_budgets_fall_back_without_losing_text() {
        let text = format!("{}\nlet next = 1;", "中".repeat(MAX_LINE_BYTES));
        let output = lines("rs", &text);
        assert_eq!(output[0].to_string(), text.lines().next().unwrap());
        assert!(output
            .iter()
            .flat_map(|line| &line.spans)
            .all(|span| span.style == Style::default()));
        let many = format!(
            "{}\nlet next = 1;",
            "let a = 1; ".repeat(MAX_SPANS_PER_LINE)
        );
        let output = lines("rs", &many);
        assert_eq!(output[0].to_string(), many.lines().next().unwrap());
        assert!(output
            .iter()
            .flat_map(|line| &line.spans)
            .all(|span| span.style == Style::default()));
    }

    #[test]
    fn total_style_budget_degrades_remainder_instead_of_growing_unbounded() {
        let source = format!("{}\n", "let value = 1; ".repeat(8)).repeat(5000);
        let output = lines("rs", &source);
        assert_eq!(output.len(), 5000);
        let plain = output
            .iter()
            .position(|line| line.spans.len() == 1 && line.spans[0].style == Style::default())
            .unwrap();
        assert!(plain > 0 && plain < output.len() - 1);
        assert!(
            output[..plain]
                .iter()
                .map(|line| line.spans.len())
                .sum::<usize>()
                <= MAX_TOTAL_SPANS
        );
        assert!(output[plain..]
            .iter()
            .all(|line| line.spans.len() == 1 && line.spans[0].style == Style::default()));
        assert_eq!(
            output.iter().map(Line::to_string).collect::<Vec<_>>(),
            source.lines().collect::<Vec<_>>()
        );
    }
}
