//! 保留原文及显示宽度的文本强调，不持有过滤或搜索状态。

use ratatui::{style::Style, text::Span};

/// 与 `to_lowercase().contains()` 相同的匹配规则；小写展开仍映射回原始字符边界。
pub fn highlight_case_insensitive(
    text: &str,
    query: &str,
    base: Style,
    hit: Style,
) -> Vec<Span<'static>> {
    if query.is_empty() {
        return vec![Span::styled(text.to_owned(), base)];
    }
    let needle = query.to_lowercase();
    // 整串转换保留希腊语词尾 sigma 等上下文规则，和过滤端的 String::to_lowercase 一致。
    let folded = text.to_lowercase();
    let mut origins = Vec::new();
    for (start, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            origins.extend(std::iter::repeat_n(
                (start, start + ch.len_utf8()),
                lower.len_utf8(),
            ));
        }
    }
    let mut spans = Vec::new();
    let mut cursor = 0;
    for (offset, matched) in folded.match_indices(&needle) {
        let start = origins[offset].0;
        let end = origins[offset + matched.len() - 1].1;
        if start < cursor {
            continue;
        }
        if start > cursor {
            spans.push(Span::styled(text[cursor..start].to_owned(), base));
        }
        spans.push(Span::styled(text[start..end].to_owned(), base.patch(hit)));
        cursor = end;
    }
    if cursor < text.len() || spans.is_empty() {
        spans.push(Span::styled(text[cursor..].to_owned(), base));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{style::Modifier, text::Line};

    #[test]
    fn highlights_preserve_unicode_original_and_terminal_width() {
        let text = "İSTANBUL / 中文路径 / Menu.menu";
        let base = Style::default();
        let hit = base.add_modifier(Modifier::UNDERLINED);
        for query in ["i", "\u{307}", "中文", "MENU", "不存在", ""] {
            let spans = highlight_case_insensitive(text, query, base, hit);
            assert_eq!(
                spans.iter().map(|s| s.content.as_ref()).collect::<String>(),
                text
            );
            assert_eq!(Line::from(spans.clone()).width(), Line::from(text).width());
            if !query.is_empty() && text.to_lowercase().contains(&query.to_lowercase()) {
                assert!(spans
                    .iter()
                    .any(|s| s.style.add_modifier.contains(Modifier::UNDERLINED)));
            }
        }
    }

    #[test]
    fn highlights_follow_contextual_lowercase_used_by_filtering() {
        let text = "ΟΣ / İSTANBUL";
        let base = Style::default();
        let hit = base.add_modifier(Modifier::UNDERLINED);
        for query in ["ος", "ς", "i\u{307}"] {
            assert!(text.to_lowercase().contains(&query.to_lowercase()));
            let spans = highlight_case_insensitive(text, query, base, hit);
            assert_eq!(
                spans.iter().map(|s| s.content.as_ref()).collect::<String>(),
                text
            );
            assert!(spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::UNDERLINED)));
        }
    }
}
