//! 无需 SVN 的本地文件预览；复用文件分流、预览面板和终端守卫。

use std::{path::Path, sync::Arc, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    widgets::Paragraph,
};

use super::keymap::{Context, KeyMap, Resolution};
use super::{
    image_support,
    panels::{file_preview::FileContent, preview::PreviewPanel},
    TerminalGuard, TerminalState,
};
use crate::domain::Result;

pub(super) fn run(path: &Path, content: FileContent, state: Arc<TerminalState>) -> Result<()> {
    let cfg = crate::config::Config::load();
    let (mut keymap, warnings) = KeyMap::from_config(cfg.keymap.as_ref());
    for warning in warnings {
        eprintln!("{warning}");
    }
    if let Some(notice) = super::theme::initialize(&cfg.ui.theme) {
        eprintln!("{notice}");
    }
    let mut guard = TerminalGuard::enter(state)?;
    let title = path.display().to_string();
    let mut panel = match content {
        FileContent::Text(text) => PreviewPanel::file_at_path(title, &text, path),
        FileContent::Document(text) => PreviewPanel::file(title, &text),
        FileContent::Image { pixels, bytes } => {
            PreviewPanel::image(title, pixels, bytes, &image_support::detect())
        }
        FileContent::Disabled(reason) => PreviewPanel::notice(title, reason),
    };
    loop {
        guard.term.draw(|frame| {
            frame.render_widget(
                ratatui::widgets::Block::default().style(super::theme::Theme::base()),
                frame.area(),
            );
            let [body, hint] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
            panel.render_with_bindings(frame, body, &keymap, Context::Standalone);
            let keys = if let Some(pending) = keymap.pending_hint() {
                pending
            } else if panel.is_searching() {
                " 搜索 · Enter 确认 · Esc 取消 · Ctrl+C 退出".to_string()
            } else {
                format!(
                    " 本地预览 · {} 搜索 · {}/{} 命中 · {} / Esc / Ctrl+C 退出",
                    keymap.label_in("search", Context::Standalone),
                    keymap.label_in("preview.next_match", Context::Standalone),
                    keymap.label_in("preview.previous_match", Context::Standalone),
                    keymap.label_in("navigation.close", Context::Standalone)
                )
            };
            frame.render_widget(Paragraph::new(keys).style(super::theme::Theme::dim()), hint);
        })?;
        if event::poll(Duration::from_millis(120))? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if handle_bound_key(&mut panel, &mut keymap, key) {
                        break;
                    }
                }
                Event::Paste(text) => {
                    keymap.cancel_pending();
                    panel.append_search_text(&text);
                }
                // 调整窗口大小后，下一帧按新尺寸绘制；粘贴内容不作为快捷键。
                _ => {}
            }
        }
    }
    Ok(())
}

fn handle_bound_key(panel: &mut PreviewPanel, keymap: &mut KeyMap, key: KeyEvent) -> bool {
    // 搜索编辑及硬退出继续使用原语义，不让阅读绑定抢走正文和 Ctrl+C。
    if panel.is_searching()
        || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c'))
    {
        keymap.cancel_pending();
        return handle_key(panel, key);
    }
    match keymap.resolve(Context::Standalone, key, false) {
        Resolution::Action(action) => handle_key(panel, action.canonical_key(Context::Standalone)),
        Resolution::Pass => handle_key(panel, key),
        Resolution::Pending | Resolution::Consumed => false,
    }
}

/// 返回 true 表示退出；保持与主界面全屏预览一致的滚动键位。
fn handle_key(panel: &mut PreviewPanel, key: KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }
    // 搜索先处理正文和 Esc，防止关键词中的 q 被解释为退出。
    if panel.handle_reading_key(key) {
        return false;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => return true,
        KeyCode::Char('j') | KeyCode::Down => panel.scroll_down(1),
        KeyCode::Char('k') | KeyCode::Up => panel.scroll_up(1),
        KeyCode::Char('d') | KeyCode::PageDown => panel.scroll_down(10),
        KeyCode::Char('u') | KeyCode::PageUp => panel.scroll_up(10),
        KeyCode::Char('g') | KeyCode::Home => panel.scroll_top(),
        KeyCode::Char('G') | KeyCode::End => panel.scroll_down(u16::MAX),
        KeyCode::Char('h') | KeyCode::Left => panel.scroll_left(2),
        KeyCode::Char('l') | KeyCode::Right => panel.scroll_right(2),
        KeyCode::Char('>') | KeyCode::Char('.') => panel.scroll_right(panel.page_step()),
        KeyCode::Char('<') | KeyCode::Char(',') => panel.scroll_left(panel.page_step()),
        KeyCode::Char('0') => panel.scroll_home(),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn keymap_standalone_replaces_old_reading_keys_and_preserves_search_exit() {
        let raw: toml::Value = toml::from_str("\"navigation.down\" = [\"z\"]").unwrap();
        let (mut bindings, warnings) = KeyMap::from_config(Some(&raw));
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut panel = PreviewPanel::file("text", &"line\n".repeat(100));
        let before = panel.reading_state();
        assert!(!handle_bound_key(
            &mut panel,
            &mut bindings,
            key(KeyCode::Char('j'))
        ));
        assert_eq!(panel.reading_state(), before, "改绑后旧j不再滚动");
        assert!(!handle_bound_key(
            &mut panel,
            &mut bindings,
            key(KeyCode::Char('z'))
        ));
        assert_ne!(panel.reading_state(), before);
        handle_bound_key(&mut panel, &mut bindings, key(KeyCode::Char('/')));
        assert!(panel.is_searching());
        assert!(!handle_bound_key(
            &mut panel,
            &mut bindings,
            key(KeyCode::Char('q'))
        ));
        assert!(panel.is_searching());
        assert!(handle_bound_key(
            &mut panel,
            &mut bindings,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ));
    }

    #[test]
    fn search_input_consumes_quit_and_escape_before_exit() {
        let mut panel = PreviewPanel::file("text", "q? 中文");
        assert!(!handle_key(&mut panel, key(KeyCode::Char('/'))));
        assert!(panel.is_searching());
        for ch in ['q', '?', 'v', '中'] {
            assert!(!handle_key(&mut panel, key(KeyCode::Char(ch))));
            assert!(panel.is_searching());
        }
        assert!(!handle_key(&mut panel, key(KeyCode::Esc)));
        assert!(!panel.is_searching());
        assert!(handle_key(&mut panel, key(KeyCode::Esc)));
    }

    #[test]
    fn pasted_search_can_be_confirmed_without_exiting() {
        let mut panel = PreviewPanel::file("text", "中文\n中文");
        handle_key(&mut panel, key(KeyCode::Char('/')));
        panel.append_search_text("中文");
        assert!(!handle_key(&mut panel, key(KeyCode::Enter)));
        assert!(!panel.is_searching());
        assert!(!handle_key(&mut panel, key(KeyCode::Char('n'))));
        assert!(!handle_key(&mut panel, key(KeyCode::Char('N'))));
        assert!(handle_key(&mut panel, key(KeyCode::Char('q'))));
    }

    #[test]
    fn control_c_still_exits_during_search() {
        let mut panel = PreviewPanel::file("text", "text");
        handle_key(&mut panel, key(KeyCode::Char('/')));
        assert!(handle_key(
            &mut panel,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ));
    }
}
