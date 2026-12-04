#![cfg(feature = "text")]

use ratatui::{
    backend::TestBackend,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::Paragraph,
    Terminal,
};
use tui_components::reader::{
    BarHit, ReaderAction, ReaderLimits, ReaderLine, ReaderStyle, ReaderView, TextReader,
    MAX_LAYOUT_LINES,
};

fn search(reader: &mut TextReader, query: &str) {
    assert!(reader.handle_action(ReaderAction::BeginSearch));
    assert!(reader.append_search_text(query));
    assert!(reader.handle_action(ReaderAction::ConfirmSearch));
}
fn draw(reader: &mut TextReader, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| reader.render(frame, frame.area(), ReaderView::default()))
        .unwrap()
        .buffer
        .clone()
}

#[test]
fn unicode_matches_wrap_and_use_terminal_columns() {
    let mut reader = TextReader::new(vec![Line::from("+中文 中文"), Line::from("-中文")]);
    search(&mut reader, "中文");
    assert_eq!(reader.search_status().count, 3);
    reader.handle_action(ReaderAction::NextMatch);
    assert_eq!(reader.search_status().current_hit.unwrap().column, 6);
    reader.handle_action(ReaderAction::NextMatch);
    assert_eq!(reader.vertical_offset(), 1);
    reader.handle_action(ReaderAction::NextMatch);
    assert_eq!(reader.search_status().current, Some(0));
    reader.handle_action(ReaderAction::PreviousMatch);
    assert_eq!(reader.search_status().current, Some(2));
}

#[test]
fn explicit_prefix_spans_are_not_searchable_metadata() {
    let rows = [("1 ", "alpha"), ("2 ", "1 beta")]
        .into_iter()
        .map(|(prefix, text)| {
            ReaderLine::new(Line::from(vec![Span::raw(prefix), Span::raw(text)]))
                .with_search_prefix(1)
        })
        .collect();
    let mut reader = TextReader::with_rows(rows, ReaderLimits::default());
    search(&mut reader, "1");
    let status = reader.search_status();
    assert_eq!(status.count, 1);
    assert_eq!(
        (
            status.current_hit.unwrap().line,
            status.current_hit.unwrap().start
        ),
        (1, 2)
    );
}

#[test]
fn search_highlighting_preserves_cross_span_text_and_colors() {
    let mut reader = TextReader::with_rows(
        vec![ReaderLine::new(Line::from(vec![
            Span::styled("    1 ", Style::default().fg(Color::Blue)),
            Span::styled("中", Style::default().fg(Color::Green)),
            Span::styled("文", Style::default().fg(Color::Yellow)),
        ]))
        .with_search_prefix(1)],
        ReaderLimits::default(),
    );
    search(&mut reader, "中文");
    let line = reader.highlighted_line(0, ReaderStyle::default()).unwrap();
    assert_eq!(line.to_string(), "    1 中文");
    assert_eq!(line.spans[0].style.fg, Some(Color::Blue));
    for (text, color) in [("中", Color::Green), ("文", Color::Yellow)] {
        let span = line.spans.iter().find(|span| span.content == text).unwrap();
        assert_eq!(span.style.fg, Some(color));
        assert!(span.style.add_modifier.contains(Modifier::UNDERLINED));
    }
    assert_eq!(reader.lines()[0].to_string(), line.to_string());
    assert!(reader
        .highlighted_line(100, ReaderStyle::default())
        .is_none());
}

#[test]
fn cancelling_search_restores_query_match_and_requested_scroll() {
    let mut reader = TextReader::new(vec![
        Line::from("+alpha"),
        Line::from("+beta"),
        Line::from("+alpha"),
    ]);
    search(&mut reader, "alpha");
    reader.handle_action(ReaderAction::NextMatch);
    reader.scroll_to(2, 4);
    let saved = reader.reading_state();
    reader.handle_action(ReaderAction::BeginSearch);
    reader.append_search_text("betaq");
    assert!(
        !reader.handle_action(ReaderAction::NextMatch),
        "输入模式不执行普通导航"
    );
    reader.handle_action(ReaderAction::CancelSearch);
    assert_eq!(reader.reading_state(), saved);
    assert_eq!(reader.search_status().current, Some(1));
    assert!(!reader.append_search_text("outside"));
}

#[test]
fn replacing_content_rebuilds_search_and_preserves_cancel_without_old_body() {
    let mut reader = TextReader::new(vec![Line::from("old alpha"), Line::from("old beta")]);
    reader.handle_action(ReaderAction::BeginSearch);
    reader.append_search_text("alpha");
    reader.replace_lines(vec![Line::from("new alpha"), Line::from("new alpha")]);
    assert!(reader.is_searching());
    assert_eq!(reader.search_status().count, 2);
    reader.handle_action(ReaderAction::CancelSearch);
    assert_eq!(reader.search_status().query, "");
    assert_eq!(reader.lines()[0].to_string(), "new alpha");

    search(&mut reader, "alpha");
    reader.handle_action(ReaderAction::NextMatch);
    let saved = reader.reading_state();
    drop(reader);
    let mut shorter = TextReader::new(vec![Line::from("empty")]);
    shorter.restore_reading_state(&saved);
    assert_eq!(shorter.vertical_offset(), 0);
    assert_eq!(shorter.search_status().query, "alpha");
    assert_eq!(shorter.search_status().count, 0);
    assert_eq!(shorter.lines()[0].to_string(), "empty");
}

#[test]
fn generic_anchors_remain_navigable_after_viewport_clamping() {
    let mut reader = TextReader::new(
        (0..8)
            .map(|index| Line::from(format!("section {index}")))
            .collect(),
    );
    reader.set_anchors(vec![5, 2, 2, 0, 100]);
    reader.handle_action(ReaderAction::NextAnchor);
    assert_eq!(reader.current_anchor(), Some(2));
    reader.handle_action(ReaderAction::NextAnchor);
    assert_eq!(reader.current_anchor(), Some(5));
    reader.layout(Rect::new(0, 0, 80, 20));
    assert_eq!(reader.vertical_offset(), 0);
    reader.handle_action(ReaderAction::PreviousAnchor);
    assert_eq!(reader.current_anchor(), Some(2));
    reader.scroll_down(1);
    assert_eq!(reader.current_anchor(), None);
}

#[test]
fn scrolling_tracks_do_not_cover_content_and_drag_reaches_both_ends() {
    let mut reader = TextReader::new(
        (0..30)
            .map(|index| Line::from(format!("row{index:02} {} tail{index:02}", "x".repeat(50))))
            .collect(),
    );
    draw(&mut reader, 24, 10);
    let layout = reader.layout_info();
    let (v, h) = (layout.vertical_track, layout.horizontal_track);
    assert_eq!(reader.hit_bar(v.x, v.y), Some(BarHit::Vertical));
    assert_eq!(reader.hit_bar(h.x, h.y), Some(BarHit::Horizontal));
    assert_eq!(reader.hit_bar(v.x, h.y), None);
    assert_eq!(reader.hit_bar(0, 0), None);
    reader.drag_v(v.bottom() - 1);
    reader.drag_h(h.right() - 1);
    assert_eq!(reader.vertical_offset(), reader.max_scroll_v());
    assert_eq!(reader.horizontal_offset(), reader.max_scroll_h());
    let actual = draw(&mut reader, 24, 10);
    assert_eq!(actual[(v.x, v.bottom() - 1)].symbol(), "┃");
    assert_eq!(actual[(h.right() - 1, h.y)].symbol(), "━");
    let last: String = (0..layout.content.width)
        .map(|x| actual[(x, layout.content.bottom() - 1)].symbol())
        .collect();
    assert!(last.ends_with("tail29"));

    reader.scroll_to(5, 7);
    let actual = draw(&mut reader, 24, 10);
    let content = reader.layout_info().content;
    let mut expected = Terminal::new(TestBackend::new(24, 10)).unwrap();
    let frame = expected
        .draw(|frame| {
            frame.render_widget(
                Paragraph::new(Text::from(reader.lines().to_vec())).scroll((5, 7)),
                content,
            )
        })
        .unwrap();
    for y in content.y..content.bottom() {
        for x in content.x..content.right() {
            assert_eq!(actual[(x, y)], frame.buffer[(x, y)]);
        }
    }
}

#[test]
fn limits_and_extreme_geometry_remain_bounded() {
    let rows = (0..4)
        .map(|_| ReaderLine::new(Line::from("aaaaa")))
        .collect();
    let mut reader = TextReader::with_rows(
        rows,
        ReaderLimits {
            max_lines: 2,
            max_matches: 3,
            max_query_chars: 4,
        },
    );
    assert_eq!(reader.lines().len(), 2);
    assert!(reader.content_truncated());
    search(&mut reader, "a");
    assert_eq!(reader.search_status().count, 3);
    assert!(reader.search_status().truncated);
    reader.handle_action(ReaderAction::BeginSearch);
    reader.append_search_text("中文中文中文\n\r\t");
    assert_eq!(reader.search_status().query.chars().count(), 4);
    reader.handle_action(ReaderAction::Backspace);
    assert_eq!(reader.search_status().query.chars().count(), 3);
    reader.handle_action(ReaderAction::ClearSearch);
    assert_eq!(reader.search_status().query, "");
    reader.handle_action(ReaderAction::CancelSearch);
    for width in 0..5 {
        for height in 0..5 {
            draw(&mut reader, width, height);
        }
    }
    reader.layout(Rect::new(0, 0, u16::MAX, 1));
    assert!(reader.page_step() > 40_000);
    let bounded = TextReader::with_rows(
        Vec::new(),
        ReaderLimits {
            max_lines: usize::MAX,
            ..ReaderLimits::default()
        },
    );
    assert_eq!(bounded.limits().max_lines, MAX_LAYOUT_LINES);
}
