//! 统一 diff 的有界行内强调；不改变原始文本或增删行的语义颜色。

use std::ops::Range;

use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

// 只比较等行数替换组中的对应行，不猜测不等长组的行对齐。
// 单行和整份预览均有预算，巨行或大批替换会退回既有整行颜色。
const MAX_LINE_CHARS: usize = 512;
const MAX_LINE_BYTES: usize = MAX_LINE_CHARS * 4 + 1;
const MAX_PAIR_CELLS: usize = 65_536;
const MAX_TOTAL_CELLS: usize = 1_000_000;
const MAX_PAIRS: usize = 128;

struct Budget {
    cells: usize,
    pairs: usize,
}

/// 只在有效文本 hunk 内识别先删后增的替换组；属性 diff 不使用 `@@` hunk。
pub(super) fn highlight(lines: &mut [Line<'static>]) {
    let mut remaining = None;
    let mut budget = Budget {
        cells: MAX_TOTAL_CELLS,
        pairs: MAX_PAIRS,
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
                        if let Some((left, right)) =
                            changed_ranges(&lines[before], &lines[after], &mut budget)
                        {
                            emphasize(&mut lines[before], &left);
                            emphasize(&mut lines[after], &right);
                        }
                    }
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

type Ranges = Vec<Range<usize>>;

fn changed_ranges(
    before: &Line<'_>,
    after: &Line<'_>,
    budget: &mut Budget,
) -> Option<(Ranges, Ranges)> {
    if budget.pairs == 0 {
        return None;
    }
    budget.pairs -= 1;
    if before
        .spans
        .iter()
        .map(|span| span.content.len())
        .sum::<usize>()
        > MAX_LINE_BYTES
        || after
            .spans
            .iter()
            .map(|span| span.content.len())
            .sum::<usize>()
            > MAX_LINE_BYTES
    {
        return None;
    }
    let before = before.to_string();
    let after = after.to_string();
    let old: Vec<char> = before[1..].chars().take(MAX_LINE_CHARS + 1).collect();
    let new: Vec<char> = after[1..].chars().take(MAX_LINE_CHARS + 1).collect();
    if old.len() > MAX_LINE_CHARS || new.len() > MAX_LINE_CHARS {
        return None;
    }
    let width = new.len() + 1;
    let cells = (old.len() + 1) * width;
    if cells > MAX_PAIR_CELLS || cells > budget.cells {
        return None;
    }
    budget.cells -= cells;
    // UTF-8 字节不能直接做 LCS；按 Unicode 标量比较，再映射回安全的字节边界。
    let mut lengths = vec![0u16; cells];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            lengths[i * width + j] = if old[i] == new[j] {
                lengths[(i + 1) * width + j + 1] + 1
            } else {
                lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
            };
        }
    }
    // 至少半条较长行保持一致才强调对应字符；无关行保留整行增删色。
    if usize::from(lengths[0]) * 2 < old.len().max(new.len()) {
        return None;
    }
    let mut old_changed = vec![false; old.len()];
    let mut new_changed = vec![false; new.len()];
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            i += 1;
            j += 1;
        } else if j < new.len()
            && (i == old.len() || lengths[i * width + j + 1] >= lengths[(i + 1) * width + j])
        {
            new_changed[j] = true;
            j += 1;
        } else {
            old_changed[i] = true;
            i += 1;
        }
    }
    Some((
        byte_ranges(&before, &old_changed),
        byte_ranges(&after, &new_changed),
    ))
}

fn byte_ranges(line: &str, changed: &[bool]) -> Ranges {
    let mut ranges: Ranges = Vec::new();
    for ((offset, ch), &changed) in line[1..].char_indices().zip(changed) {
        if changed {
            let start = offset + 1;
            let end = start + ch.len_utf8();
            match ranges.last_mut() {
                Some(range) if range.end == start => range.end = end,
                _ => ranges.push(start..end),
            }
        }
    }
    ranges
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
}
