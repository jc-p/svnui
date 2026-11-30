//! 统一 diff 的有界行内强调；不改变原始文本或增删行的语义颜色。

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use ratatui::{
    style::Modifier,
    text::{Line, Span},
};
use similar::{Algorithm, ChangeTag, InlineChangeMode, InlineChangeOptions, TextDiff};

// 等长组保留逐行比较；不等长组交给 similar 在整个替换区域内细化。
// 单行、计算量和整份预览的 deadline 均有预算，超限退回既有整行颜色。
const MAX_LINE_CHARS: usize = 512;
const MAX_LINE_BYTES: usize = MAX_LINE_CHARS * 4 + 1;
const MAX_PAIR_CELLS: usize = 65_536;
const MAX_TOTAL_CELLS: usize = 1_000_000;
const MAX_PAIRS: usize = 128;
const MAX_DURATION: Duration = Duration::from_millis(20);

struct Budget {
    cells: usize,
    pairs: usize,
    deadline: Instant,
}

/// 只在有效文本 hunk 内识别先删后增的替换组；属性 diff 不使用 `@@` hunk。
pub(super) fn highlight(lines: &mut [Line<'static>]) {
    let mut remaining = None;
    let mut budget = Budget {
        cells: MAX_TOTAL_CELLS,
        pairs: MAX_PAIRS,
        deadline: Instant::now() + MAX_DURATION,
    };
    let mut index = 0;
    while index < lines.len() {
        if starts_with(&lines[index], "@@ -") {
            remaining = hunk_counts(&lines[index]);
            index += 1;
            continue;
        }
        let Some((mut old, mut new)) = remaining else {
            index += 1;
            continue;
        };
        if old == 0 && new == 0 {
            remaining = None;
            continue;
        }
        match first_char(&lines[index]) {
            Some('-') if old > 0 => {
                let mut removed = Vec::new();
                while index < lines.len() && first_char(&lines[index]) == Some('-') && old > 0 {
                    removed.push(index);
                    old -= 1;
                    index += 1;
                    skip_no_newline(lines, &mut index);
                }
                let mut added = Vec::new();
                while index < lines.len() && first_char(&lines[index]) == Some('+') && new > 0 {
                    added.push(index);
                    new -= 1;
                    index += 1;
                    skip_no_newline(lines, &mut index);
                }
                if removed.len() == added.len() && removed.len() <= budget.pairs {
                    for (before, after) in removed.into_iter().zip(added) {
                        highlight_replacement(lines, &[before], &[after], &mut budget);
                    }
                } else if !removed.is_empty() && !added.is_empty() {
                    highlight_replacement(lines, &removed, &added, &mut budget);
                }
                remaining = Some((old, new));
            }
            Some('+') if new > 0 => {
                remaining = Some((old, new - 1));
                index += 1;
            }
            Some(' ') if old > 0 && new > 0 => {
                remaining = Some((old - 1, new - 1));
                index += 1;
            }
            Some('\\') if starts_with(&lines[index], "\\ No newline at end of file") => {
                index += 1;
            }
            _ => {
                // 文件头、属性块、无效 diff 均不能借用前一个 hunk 的状态。
                remaining = None;
                index += 1;
            }
        }
    }
}

fn first_char(line: &Line<'_>) -> Option<char> {
    line.spans
        .iter()
        .find_map(|span| span.content.chars().next())
}

fn starts_with(line: &Line<'_>, prefix: &str) -> bool {
    line.spans
        .iter()
        .flat_map(|span| span.content.chars())
        .take(prefix.chars().count())
        .eq(prefix.chars())
}

fn skip_no_newline(lines: &[Line<'_>], index: &mut usize) {
    if *index < lines.len() && starts_with(&lines[*index], "\\ No newline at end of file") {
        *index += 1;
    }
}

fn hunk_counts(line: &Line<'_>) -> Option<(usize, usize)> {
    let text = line.to_string();
    let mut parts = text.split_whitespace();
    if parts.next()? != "@@" {
        return None;
    }
    let old = range_count(parts.next()?.strip_prefix('-')?)?;
    let new = range_count(parts.next()?.strip_prefix('+')?)?;
    (parts.next()? == "@@").then_some((old, new))
}

fn range_count(range: &str) -> Option<usize> {
    let mut parts = range.split(',');
    parts.next()?.parse::<usize>().ok()?;
    let count = parts.next().map_or(Some(1), |count| count.parse().ok())?;
    parts.next().is_none().then_some(count)
}

fn highlight_replacement(
    lines: &mut [Line<'static>],
    removed: &[usize],
    added: &[usize],
    budget: &mut Budget,
) {
    let pairs = removed.len().max(added.len());
    if pairs > budget.pairs || Instant::now() >= budget.deadline {
        return;
    }
    budget.pairs -= pairs;
    let Some((before, old_chars)) = replacement_text(lines, removed) else {
        return;
    };
    let Some((after, new_chars)) = replacement_text(lines, added) else {
        return;
    };
    // 用字符数乘积保守估算工作量；即使算法较快，也不放宽既有输入预算。
    let cells = (old_chars + 1) * (new_chars + 1);
    if cells > MAX_PAIR_CELLS || cells > budget.cells {
        return;
    }
    budget.cells -= cells;

    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .deadline(budget.deadline)
        .diff_lines(before.as_str(), after.as_str());
    let mut options = InlineChangeOptions::new();
    options.mode(InlineChangeMode::Graphemes);
    let mut highlights = Vec::new();
    for op in diff.ops() {
        for change in
            diff.iter_inline_changes_with_options_deadline(op, options, Some(budget.deadline))
        {
            let source = match change.tag() {
                ChangeTag::Delete => change.old_index().and_then(|index| removed.get(index)),
                ChangeTag::Insert => change.new_index().and_then(|index| added.get(index)),
                ChangeTag::Equal => None,
            };
            let Some(&source) = source else { continue };
            let mut offset = 1; // 原始补丁的 +/- 前缀不参与比较或强调。
            let mut ranges = Vec::new();
            for &(changed, text) in change.values() {
                let end = offset + text.len();
                if changed {
                    ranges.push(offset..end);
                }
                offset = end;
            }
            highlights.push((source, ranges));
        }
    }
    // 库的 deadline 是协作式检查；超时的整组结果不用来渲染部分强调。
    if Instant::now() < budget.deadline {
        for (source, ranges) in highlights {
            emphasize(&mut lines[source], &ranges);
        }
    }
}

/// 仅拼装受限替换组供比较；补齐的换行不回写原始补丁或缺失换行标记。
fn replacement_text(lines: &[Line<'_>], indices: &[usize]) -> Option<(String, usize)> {
    let mut text = String::new();
    let mut chars = 0;
    for &index in indices {
        let line = &lines[index];
        if line
            .spans
            .iter()
            .map(|span| span.content.len())
            .sum::<usize>()
            > MAX_LINE_BYTES
        {
            return None;
        }
        let line = line.to_string();
        let body = line.get(1..)?;
        let count = body.chars().take(MAX_LINE_CHARS + 1).count();
        if count > MAX_LINE_CHARS {
            return None;
        }
        chars += count;
        text.push_str(body);
        text.push('\n');
    }
    Some((text, chars))
}

fn emphasize(line: &mut Line<'static>, ranges: &[Range<usize>]) {
    if ranges.is_empty() {
        return;
    }
    let mut offset = 0;
    for span in std::mem::take(&mut line.spans) {
        let end = offset + span.content.len();
        let mut cursor = offset;
        for range in ranges {
            let left = range.start.max(offset);
            let right = range.end.min(end);
            if left >= right {
                continue;
            }
            if cursor < left {
                line.spans.push(Span::styled(
                    span.content[cursor - offset..left - offset].to_owned(),
                    span.style,
                ));
            }
            line.spans.push(Span::styled(
                span.content[left - offset..right - offset].to_owned(),
                span.style.add_modifier(Modifier::BOLD | Modifier::REVERSED),
            ));
            cursor = right;
        }
        if cursor < end {
            line.spans.push(Span::styled(
                span.content[cursor - offset..].to_owned(),
                span.style,
            ));
        }
        offset = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Style};

    fn diff(raw: &str) -> Vec<Line<'static>> {
        raw.lines()
            .map(|line| {
                let color = if line.starts_with('-') {
                    Color::Red
                } else {
                    Color::Green
                };
                Line::from(Span::styled(line.to_owned(), Style::default().fg(color)))
            })
            .collect()
    }

    fn emphasized(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .filter(|span| span.style.add_modifier.contains(Modifier::REVERSED))
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn unicode_replacements_preserve_text_colors_and_unchanged_characters() {
        let raw = "@@ -1 +1 @@\n-let 名称 = \"你好🙂\";\n+let 名称 = \"您好🙃\";";
        let mut lines = diff(raw);
        highlight(&mut lines);
        assert_eq!(
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            raw
        );
        assert_eq!(emphasized(&lines[1]), "你🙂");
        assert_eq!(emphasized(&lines[2]), "您🙃");
        assert!(lines[1]
            .spans
            .iter()
            .all(|span| span.style.fg == Some(Color::Red)));
        assert!(lines[2]
            .spans
            .iter()
            .all(|span| span.style.fg == Some(Color::Green)));
    }

    #[test]
    fn highlights_separate_edits_and_one_sided_character_insertions() {
        let mut lines = diff("@@ -1,2 +1,2 @@\n-let total = 10 + tax;\n-return value;\n+let total = 20 + fee;\n+return values;");
        highlight(&mut lines);
        assert_eq!(emphasized(&lines[1]), "1tax");
        assert_eq!(emphasized(&lines[3]), "2fee");
        assert_eq!(emphasized(&lines[2]), "");
        assert_eq!(emphasized(&lines[4]), "s");
    }

    #[test]
    fn headers_property_changes_and_pure_additions_do_not_pair() {
        let raw = "--- old-name\n+++ new-name\n@@ -0,0 +1 @@\n+only added\nProperty changes on: file\n## -1 +1 ##\n-old-property\n+new-property\n@@ -1 +0,0 @@\n-only removed";
        let mut lines = diff(raw);
        highlight(&mut lines);
        assert!(lines.iter().all(|line| emphasized(line).is_empty()));
    }

    #[test]
    fn hunk_counts_distinguish_header_like_content_from_file_headers() {
        let mut lines =
            diff("--- old-name\n+++ new-name\n@@ -1 +1 @@\n--- old value\n+++ new value");
        highlight(&mut lines);
        assert!(emphasized(&lines[0]).is_empty());
        assert!(emphasized(&lines[1]).is_empty());
        assert_eq!(emphasized(&lines[3]), "--old");
        assert_eq!(emphasized(&lines[4]), "++new");
    }

    #[test]
    fn groups_do_not_pair_across_context_or_hunks_and_unequal_groups_fall_back() {
        let mut lines = diff("@@ -1,3 +1,3 @@\n-old value\n same\n+new value\n same\n@@ -9,2 +9,1 @@\n-old first\n-old second\n+new first");
        highlight(&mut lines);
        assert!(lines.iter().all(|line| emphasized(line).is_empty()));
    }

    #[test]
    fn absent_final_newline_does_not_prevent_replacement_pairing() {
        let mut lines = diff("@@ -1 +1 @@\n-old value\n\\ No newline at end of file\n+new value\n\\ No newline at end of file");
        highlight(&mut lines);
        assert_eq!(emphasized(&lines[1]), "old");
        assert_eq!(emphasized(&lines[3]), "new");
        assert!(emphasized(&lines[2]).is_empty());
    }

    #[test]
    fn giant_lines_and_unrelated_pairs_keep_original_styles() {
        let raw = format!(
            "@@ -1,2 +1,2 @@\n-{}old\n-abcdef\n+{}new\n+uvwxyz",
            "a".repeat(4096),
            "a".repeat(4096)
        );
        let mut lines = diff(&raw);
        highlight(&mut lines);
        assert!(lines.iter().all(|line| emphasized(line).is_empty()));
        assert_eq!(
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            raw
        );
    }

    #[test]
    fn total_comparison_budget_is_hard_and_fallback_keeps_later_lines_unchanged() {
        let old = format!("{}old", "a".repeat(200));
        let new = format!("{}new", "a".repeat(200));
        let mut lines = diff(&format!(
            "@@ -1,128 +1,128 @@\n{}{}",
            format!("-{old}\n").repeat(128),
            format!("+{new}\n").repeat(128)
        ));
        highlight(&mut lines);
        assert!(!emphasized(&lines[1]).is_empty());
        assert!(emphasized(&lines[128]).is_empty());
        assert!(emphasized(&lines[256]).is_empty());
    }

    #[test]
    fn invalid_hunk_headers_never_enable_character_matching() {
        for header in ["@@ -bad +1 @@", "@@ -1 +1", "@@ -1,2,3 +1 @@"] {
            let mut lines = diff(&format!("{header}\n-old value\n+new value"));
            highlight(&mut lines);
            assert!(lines.iter().all(|line| emphasized(line).is_empty()));
        }
    }

    #[test]
    fn expired_deadline_preserves_the_entire_replacement() {
        let raw = "@@ -1 +1 @@\n-let total = 1;\n+let total = 2;";
        let mut lines = diff(raw);
        let mut budget = Budget {
            cells: MAX_TOTAL_CELLS,
            pairs: MAX_PAIRS,
            deadline: Instant::now(),
        };
        highlight_replacement(&mut lines, &[1], &[2], &mut budget);
        assert!(lines.iter().all(|line| emphasized(line).is_empty()));
        assert_eq!(budget.cells, MAX_TOTAL_CELLS);
        assert_eq!(budget.pairs, MAX_PAIRS);
        assert_eq!(
            lines.iter().map(ToString::to_string).collect::<Vec<_>>(),
            raw.lines().collect::<Vec<_>>()
        );
    }
}
