#![cfg(feature = "diff")]

use ratatui::{
    style::{Color, Modifier, Style},
    text::Line,
};
use tui_components::{
    diff::{DiffDocument, DiffLimits, DiffStyle},
    reader::{ReaderAction, ReaderStyle},
};

fn emphasized(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .filter(|span| span.style.add_modifier.contains(Modifier::REVERSED))
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn unequal_replacements_highlight_edits_and_preserve_patch_order() {
    let raw = "@@ -1,2 +1,3 @@\n-let total = 10;\n-return total;\n+let total = 20;\n+audit(total);\n+return total;";
    let document = DiffDocument::new(raw, DiffStyle::default());
    let lines = document.lines();
    assert_eq!(emphasized(&lines[1]), "1");
    assert_eq!(emphasized(&lines[3]), "2");
    assert!(emphasized(&lines[2]).is_empty());
    assert!(emphasized(&lines[5]).is_empty());
    assert_eq!(
        lines.iter().map(Line::to_string).collect::<Vec<_>>(),
        raw.lines().collect::<Vec<_>>()
    );
    for (index, color) in [
        (1, Color::Red),
        (2, Color::Red),
        (3, Color::Green),
        (4, Color::Green),
        (5, Color::Green),
    ] {
        assert!(lines[index]
            .spans
            .iter()
            .all(|span| span.style.fg == Some(color)));
    }
}

#[test]
fn combining_marks_and_joined_emoji_are_emphasized_as_whole_graphemes() {
    for (old, new) in [("e\u{301}", "e\u{300}"), ("👩‍💻", "👨‍💻")] {
        let raw = format!("@@ -1 +1 @@\n-let label = \"{old}\";\n+let label = \"{new}\";");
        let document = DiffDocument::new(&raw, DiffStyle::default());
        assert_eq!(emphasized(&document.lines()[1]), old);
        assert_eq!(emphasized(&document.lines()[2]), new);
        assert_eq!(
            document
                .lines()
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>(),
            raw.lines().collect::<Vec<_>>()
        );
    }
}

#[test]
fn semantic_colors_preserve_headers_and_unknown_lines_without_rewriting() {
    let raw = "diff --git a/x b/x\n--- old\n+++ new\n@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file\n";
    let palette = DiffStyle {
        added: Style::default().fg(Color::Blue),
        removed: Style::default().fg(Color::Yellow),
        header: Style::default().fg(Color::Magenta),
        context: Style::default().fg(Color::Gray),
    };
    let document = DiffDocument::new(raw, palette);
    assert_eq!(
        document
            .lines()
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>(),
        raw.lines().collect::<Vec<_>>()
    );
    for (index, color) in [
        (0, Color::Gray),
        (1, Color::Gray),
        (2, Color::Gray),
        (3, Color::Magenta),
        (4, Color::Yellow),
        (5, Color::Blue),
        (6, Color::Gray),
    ] {
        assert!(document.lines()[index]
            .spans
            .iter()
            .all(|span| span.style.fg == Some(color)));
    }
    assert!(!document.is_truncated());
}

#[test]
fn diff_limits_report_clipping_and_keep_exact_prefix_lines() {
    let raw = "+line1\n+line2\n+line3\n";
    for (limit, count, truncated) in [(0, 0, true), (2, 2, true), (3, 3, false), (4, 3, false)] {
        let document =
            DiffDocument::with_limits(raw, DiffStyle::default(), DiffLimits { max_lines: limit });
        assert_eq!(document.lines().len(), count);
        assert_eq!(document.is_truncated(), truncated);
        assert_eq!(
            document
                .lines()
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>(),
            raw.lines().take(count).collect::<Vec<_>>()
        );
    }
}

#[test]
fn diff_navigation_uses_shared_reader_and_preserves_anchor_when_clamped() {
    let document = DiffDocument::new(
        "--- old\n+++ new\n@@ -1 +1 @@\n-old\n+new\n@@ -8 +8 @@\n-before\n+after",
        DiffStyle::default(),
    );
    let mut reader = document.into_reader();
    reader.handle_action(ReaderAction::NextAnchor);
    assert_eq!(reader.current_anchor(), Some(2));
    reader.handle_action(ReaderAction::NextAnchor);
    assert_eq!(reader.current_anchor(), Some(5));
    reader.layout(ratatui::layout::Rect::new(0, 0, 80, 20));
    assert_eq!(reader.vertical_offset(), 0);
    reader.handle_action(ReaderAction::PreviousAnchor);
    assert_eq!(reader.current_anchor(), Some(2));
}

#[test]
fn current_search_can_override_word_emphasis_without_changing_patch_or_color() {
    let raw = "@@ -1 +1 @@\n-value old\n+value new";
    let mut reader = DiffDocument::new(raw, DiffStyle::default()).into_reader();
    assert!(reader.lines()[2]
        .spans
        .iter()
        .any(|span| span.content.contains("new")
            && span.style.add_modifier.contains(Modifier::REVERSED)));
    reader.handle_action(ReaderAction::BeginSearch);
    reader.append_search_text("new");
    reader.handle_action(ReaderAction::ConfirmSearch);
    let line = reader.highlighted_line(2, ReaderStyle::default()).unwrap();
    let hit = line
        .spans
        .iter()
        .find(|span| span.content == "new")
        .unwrap();
    assert_eq!(hit.style.fg, Some(Color::Green));
    assert!(hit.style.add_modifier.contains(Modifier::UNDERLINED));
    assert!(hit.style.sub_modifier.contains(Modifier::REVERSED));
    assert_eq!(line.to_string(), "+value new");
    assert_eq!(
        reader
            .lines()
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>(),
        raw.lines().collect::<Vec<_>>()
    );
}

#[test]
fn incomplete_or_property_like_input_is_retained_without_inventing_changes() {
    for raw in [
        "",
        "@@ malformed\n+new",
        "Property changes on: x\n## -1 +1 ##\n-old\n+new",
        "+only add",
        "-only delete",
        "@@ -1 +1 @@\n---body text\n+++body text",
    ] {
        let document = DiffDocument::new(raw, DiffStyle::default());
        assert_eq!(
            document
                .lines()
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>(),
            raw.lines().collect::<Vec<_>>()
        );
    }
}
