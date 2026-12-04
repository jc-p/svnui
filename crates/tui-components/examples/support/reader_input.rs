//! 示例按键到阅读动作的映射；不管理内容、视口或搜索状态。
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_components::reader::{ReaderAction, TextReader};

/// 搜索输入期间消耗所有按键，宿主不会把 q、Esc、Tab 同时用于退出或换焦点。
pub fn handle_key(reader: &mut TextReader, key: KeyEvent) -> bool {
    if reader.is_searching() {
        match key.code {
            KeyCode::Esc => {
                reader.handle_action(ReaderAction::CancelSearch);
            }
            KeyCode::Enter => {
                reader.handle_action(ReaderAction::ConfirmSearch);
            }
            KeyCode::Backspace => {
                reader.handle_action(ReaderAction::Backspace);
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                reader.handle_action(ReaderAction::ClearSearch);
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                reader.append_search_text(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        return true;
    }
    match key.code {
        KeyCode::Char('/') => {
            reader.handle_action(ReaderAction::BeginSearch);
        }
        KeyCode::Char(']') => {
            reader.handle_action(ReaderAction::NextAnchor);
        }
        KeyCode::Char('[') => {
            reader.handle_action(ReaderAction::PreviousAnchor);
        }
        KeyCode::Char('n') => {
            reader.handle_action(ReaderAction::NextMatch);
        }
        KeyCode::Char('N') => {
            reader.handle_action(ReaderAction::PreviousMatch);
        }
        KeyCode::Down | KeyCode::Char('j') => reader.scroll_down(1),
        KeyCode::Up | KeyCode::Char('k') => reader.scroll_up(1),
        KeyCode::PageDown => reader.scroll_down(reader.vertical_page_step()),
        KeyCode::PageUp => reader.scroll_up(reader.vertical_page_step()),
        KeyCode::Right | KeyCode::Char('l') => reader.scroll_right(4),
        KeyCode::Left | KeyCode::Char('h') => reader.scroll_left(4),
        KeyCode::Home => reader.scroll_top(),
        KeyCode::End => reader.scroll_down(reader.max_scroll_v()),
        _ => return false,
    }
    true
}
