//! 独立组合宿主：只协调选择、加载与状态归属，不实现树或阅读器算法。
use super::{preview_content, reader_input};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph, Scrollbar, ScrollbarOrientation},
    Frame,
};
use std::{
    collections::VecDeque,
    io,
    path::{Component, Path, PathBuf},
};
use tui_components::{
    reader::{ReaderView, ReadingState, TextReader},
    tree::{ChildEntry, Tree, TreeMode, TreeStyle, TreeView},
};

const SAVED_FILES: usize = 64;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Tree,
    Preview,
}

pub struct Browser {
    root: PathBuf,
    tree: Tree<()>,
    reader: TextReader,
    title: String,
    current: Option<PathBuf>,
    readable: bool,
    saved: VecDeque<(PathBuf, ReadingState)>,
    focus: Focus,
    query: String,
    before_query: String,
    editing_tree: bool,
    notice: String,
}
fn children(path: &Path) -> io::Result<Vec<ChildEntry<()>>> {
    std::fs::read_dir(path)?
        .map(|entry| {
            let entry = entry?;
            Ok(ChildEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: entry.file_type()?.is_dir(),
                data: (),
            })
        })
        .collect()
}
fn text_reader(text: impl Into<String>) -> TextReader {
    TextReader::new(vec![Line::raw(text.into())])
}
impl Browser {
    pub fn new(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "浏览根路径必须为目录",
            ));
        }
        let mut tree = Tree::new();
        tree.build_from_entries(&[], &root);
        tree.set_mode(TreeMode::Lazy);
        tree.load_dir("", &mut children)?;
        let mut app = Self {
            root,
            tree,
            reader: text_reader("请选择文件"),
            title: "预览".into(),
            current: None,
            readable: false,
            saved: VecDeque::new(),
            focus: Focus::Tree,
            query: String::new(),
            before_query: String::new(),
            editing_tree: false,
            notice: String::new(),
        };
        app.synchronize(true);
        Ok(app)
    }
    /// 只按需加载相对路径的父目录；禁止借初始选择跳出浏览根目录。
    pub fn select(&mut self, relative: &str) -> io::Result<()> {
        let path = Path::new(relative);
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
            || relative.is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "选择项必须是根目录内的相对路径",
            ));
        }
        let mut parent = PathBuf::new();
        if let Some(ancestors) = path.parent() {
            for part in ancestors.components() {
                parent.push(part);
                let rel = parent.to_str().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "示例要求 UTF-8 路径")
                })?;
                self.tree.load_dir(rel, &mut children)?;
                self.tree.set_expanded(rel, true);
            }
        }
        if !self.tree.select_path(relative) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "选择项不在当前目录树中",
            ));
        }
        self.synchronize(false);
        Ok(())
    }
    fn remember(&mut self) {
        if !self.readable {
            return;
        }
        if let Some(path) = &self.current {
            self.saved.retain(|(saved, _)| saved != path);
            if self.saved.len() == SAVED_FILES {
                self.saved.pop_front();
            }
            self.saved
                .push_back((path.clone(), self.reader.reading_state()));
        }
    }
    fn synchronize(&mut self, force: bool) {
        let path = self
            .tree
            .selected()
            .filter(|node| !node.is_dir)
            .map(|node| node.abs.clone());
        // None 同时表示目录与空筛选结果，不能把两种提示当成同一份内容缓存。
        if !force && path.is_some() && path == self.current {
            return;
        }
        self.remember();
        self.current = path.clone();
        self.readable = false;
        match path {
            Some(path) => match preview_content::prepare(&path) {
                Ok(preview) => {
                    self.title = preview.title(path.strip_prefix(&self.root).unwrap_or(&path));
                    self.reader = preview.reader;
                    self.readable = preview.readable;
                    if self.readable {
                        if let Some((_, state)) =
                            self.saved.iter().find(|(saved, _)| saved == &path)
                        {
                            self.reader.restore_reading_state(state);
                        }
                    }
                }
                Err(error) => {
                    self.title = format!(
                        "{} · 无法读取",
                        path.strip_prefix(&self.root).unwrap_or(&path).display()
                    );
                    self.reader = text_reader(format!("无法读取文件：{error}"));
                }
            },
            None => {
                self.title = "预览".into();
                self.reader = text_reader(if self.tree.selected().is_some() {
                    "当前选择为目录 · Enter 展开/折叠，选择文件后预览"
                } else {
                    "当前已加载范围没有匹配项"
                });
            }
        }
    }
    fn refresh(&mut self) {
        let selected = self.tree.selected().map(|node| node.rel.clone());
        let filter = self.tree.filter().cloned();
        // 此示例仅筛选已加载条目；刷新时暂移除筛选，避免树为搜索递归加载新目录。
        self.tree.set_filter(None);
        if let Some(rel) = &selected {
            self.tree.select_path(rel);
        }
        let mut error = None;
        self.tree
            .refresh_from_entries(&[], &self.root, &mut |path| {
                let result = children(path);
                if let Err(reason) = &result {
                    error = Some(reason.to_string());
                }
                result
            });
        self.tree.set_filter(filter);
        if let Some(rel) = &selected {
            self.tree.select_path(rel);
        }
        self.synchronize(true);
        self.saved.retain(|(path, _)| {
            path.strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
                .and_then(|rel| self.tree.node(rel))
                .is_some_and(|node| !node.is_dir)
        });
        self.notice = error.map_or_else(
            || "已刷新目录与当前预览".into(),
            |reason| format!("目录读取失败：{reason}"),
        );
    }
    /// 返回 true 仅表示宿主应结束终端会话。
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if self.focus == Focus::Preview && reader_input::handle_key(&mut self.reader, key) {
            return false;
        }
        if self.editing_tree {
            match key.code {
                KeyCode::Esc => {
                    self.query.clone_from(&self.before_query);
                    self.editing_tree = false;
                }
                KeyCode::Enter => self.editing_tree = false,
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.query.push(ch)
                }
                _ => {}
            }
            self.tree
                .set_filter((!self.query.is_empty()).then(|| self.query.clone()));
            self.synchronize(false);
            return false;
        }
        self.notice.clear();
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::Tree {
                    Focus::Preview
                } else {
                    Focus::Tree
                }
            }
            KeyCode::Esc => self.focus = Focus::Tree,
            KeyCode::Char('r') => self.refresh(),
            _ if self.focus == Focus::Preview => {}
            KeyCode::Down | KeyCode::Char('j') => {
                self.tree.move_down();
                self.synchronize(false);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.tree.move_up();
                self.synchronize(false);
            }
            KeyCode::Char(' ') => {
                self.tree.toggle_check();
            }
            KeyCode::Char('/') => {
                self.before_query.clone_from(&self.query);
                self.editing_tree = true;
            }
            KeyCode::Enter => {
                let directory = self.tree.selected().is_some_and(|node| node.is_dir);
                if directory {
                    if self.tree.toggle() {
                        if let Some(rel) = self.tree.selected().map(|node| node.rel.clone()) {
                            if let Err(error) = self.tree.load_dir(&rel, &mut children) {
                                self.notice = format!("目录读取失败：{error}");
                            }
                        }
                    }
                    self.synchronize(false);
                } else if self.current.is_some() {
                    self.focus = Focus::Preview;
                }
            }
            _ => {}
        }
        false
    }
    pub fn paint(&mut self, frame: &mut Frame) {
        let [body, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
        let panes = if body.width >= 80 {
            Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)])
        } else {
            Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)])
        }
        .split(body);
        let tree_block = Block::default()
            .borders(Borders::ALL)
            .border_style(focus_style(self.focus == Focus::Tree))
            .title(format!(
                " 文件 · {} ",
                self.root.file_name().unwrap_or_default().to_string_lossy()
            ))
            .title_bottom(format!(
                " 已选 {} · / 筛选已加载条目 ",
                self.tree.checked_count()
            ));
        self.tree.render(
            frame,
            panes[0],
            TreeView {
                block: tree_block,
                style: TreeStyle {
                    selected: if self.focus == Focus::Tree {
                        TreeStyle::default().selected
                    } else {
                        Style::default().bg(Color::Rgb(27, 34, 45))
                    },
                    ..TreeStyle::default()
                },
                cursor_style: if self.focus == Focus::Tree {
                    Style::default().fg(Color::Cyan)
                } else {
                    Style::default().fg(Color::DarkGray)
                },
                empty_message: "已加载范围无匹配项",
                scrollbar: Some(Scrollbar::new(ScrollbarOrientation::VerticalRight)),
                ..TreeView::default()
            },
        );
        let search = self.reader.search_status();
        let status = if search.editing {
            format!(" /{}▏ · Enter 确认 · Esc 取消 ", search.query)
        } else if search.query.is_empty() {
            " / 搜索 · n/N 跳转 · PgUp/PgDn 翻页 ".into()
        } else {
            format!(
                " /{} · {}/{} · n/N 跳转 ",
                search.query,
                search.current.map_or(0, |index| index + 1),
                search.count
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(focus_style(self.focus == Focus::Preview))
            .title(format!(" {} ", self.title))
            .title_bottom(status);
        let inner = block.inner(panes[1]);
        frame.render_widget(block, panes[1]);
        self.reader.render(frame, inner, ReaderView::default());
        let help = if self.editing_tree {
            format!("筛选已加载: {}▏ · Enter 确认 · Esc 取消", self.query)
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if body.width < 80 {
            "Tab 切换 · Enter 打开 · r 刷新 · q 退出".into()
        } else {
            "Tab 切换面板 · j/k 移动 · Enter 打开/展开 · Space 勾选 · r 刷新 · q 退出".into()
        };
        frame.render_widget(Paragraph::new(help), footer);
    }
}
fn focus_style(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::Cyan
    } else {
        Color::DarkGray
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn press(app: &mut Browser, code: KeyCode) -> bool {
        app.handle_key(key(code))
    }
    fn fixture() -> (tempfile::TempDir, Browser) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), "apple marker\n".repeat(100)).unwrap();
        std::fs::write(tmp.path().join("b.txt"), "banana marker\n".repeat(100)).unwrap();
        std::fs::create_dir(tmp.path().join("folder")).unwrap();
        std::fs::write(tmp.path().join("folder/child.txt"), "nested child").unwrap();
        let app = Browser::new(tmp.path()).unwrap();
        (tmp, app)
    }
    fn body(app: &Browser) -> String {
        app.reader
            .lines()
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn draw(app: &mut Browser, width: u16, height: u16) -> Buffer {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).unwrap_or_else(|never| match never {});
        terminal
            .draw(|frame| app.paint(frame))
            .unwrap_or_else(|never| match never {})
            .buffer
            .clone()
    }
    fn search(app: &mut Browser, query: &str) {
        press(app, KeyCode::Char('/'));
        for ch in query.chars() {
            press(app, KeyCode::Char(ch));
        }
        press(app, KeyCode::Enter);
    }
    #[test]
    fn switching_files_keeps_search_and_position_owned_by_each_file() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        press(&mut app, KeyCode::Enter);
        draw(&mut app, 110, 18);
        search(&mut app, "apple");
        app.reader.scroll_down(20);
        let a = app.reader.reading_state();
        press(&mut app, KeyCode::Tab);
        app.select("b.txt").unwrap();
        press(&mut app, KeyCode::Enter);
        draw(&mut app, 110, 18);
        assert!(app.reader.search_status().query.is_empty());
        search(&mut app, "banana");
        app.reader.scroll_down(30);
        let b = app.reader.reading_state();
        app.select("a.txt").unwrap();
        assert_eq!(app.reader.vertical_offset(), a.vertical_offset());
        assert_eq!(app.reader.search_status().query, "apple");
        assert!(!body(&app).contains("banana"));
        app.select("b.txt").unwrap();
        assert_eq!(app.reader.vertical_offset(), b.vertical_offset());
        assert_eq!(app.reader.search_status().query, "banana");
    }
    #[test]
    fn repeated_keyboard_selection_never_keeps_previous_file_body() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        for _ in 0..10 {
            press(&mut app, KeyCode::Down);
            assert!(body(&app).contains("banana"));
            assert!(!body(&app).contains("apple"));
            press(&mut app, KeyCode::Up);
            assert!(body(&app).contains("apple"));
        }
    }
    #[test]
    fn refresh_reloads_changed_content_and_clamps_restored_position() {
        let (tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        press(&mut app, KeyCode::Enter);
        draw(&mut app, 110, 18);
        search(&mut app, "apple");
        app.reader.scroll_down(30);
        std::fs::write(tmp.path().join("a.txt"), "apple replacement").unwrap();
        press(&mut app, KeyCode::Char('r'));
        draw(&mut app, 110, 18);
        assert_eq!(body(&app), "apple replacement");
        assert_eq!(app.reader.search_status().query, "apple");
        assert_eq!(app.reader.vertical_offset(), 0);
    }
    #[test]
    fn missing_then_recreated_file_shows_error_and_recovers_without_old_body() {
        let (tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        std::fs::remove_file(tmp.path().join("a.txt")).unwrap();
        app.synchronize(true);
        assert!(body(&app).contains("无法读取"));
        assert!(!body(&app).contains("apple"));
        assert!(!app.readable);
        std::fs::write(tmp.path().join("a.txt"), "recreated content").unwrap();
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(body(&app), "recreated content");
        assert!(app.readable);
    }
    #[test]
    fn directory_and_empty_filter_replace_the_previous_file_preview() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        app.select("folder").unwrap();
        assert!(app.current.is_none());
        assert!(body(&app).contains("目录"));
        assert!(!body(&app).contains("apple"));
        search(&mut app, "no-match");
        assert!(app.current.is_none());
        assert!(body(&app).contains("没有匹配项"));
    }
    #[test]
    fn tree_filter_cancel_and_refresh_only_touch_loaded_directories() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        press(&mut app, KeyCode::Char('/'));
        assert!(!press(&mut app, KeyCode::Char('q')));
        press(&mut app, KeyCode::Tab);
        assert!(app.focus == Focus::Tree);
        press(&mut app, KeyCode::Esc);
        assert!(app.query.is_empty());
        search(&mut app, "a.txt");
        press(&mut app, KeyCode::Char('r'));
        assert!(app.tree.node("folder/child.txt").is_none());
        assert_eq!(app.tree.selected().unwrap().rel, "a.txt");
        assert_eq!(app.query, "a.txt");
    }
    #[test]
    fn search_consumes_quit_focus_and_refresh_keys_until_cancelled() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('/'));
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert!(!press(&mut app, KeyCode::Tab));
        assert!(!press(&mut app, KeyCode::Char('r')));
        assert!(app.focus == Focus::Preview);
        assert_eq!(app.reader.search_status().query, "qr");
        press(&mut app, KeyCode::Esc);
        assert!(app.reader.search_status().query.is_empty());
        assert!(press(&mut app, KeyCode::Char('q')));
        press(&mut app, KeyCode::Char('/'));
        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }
    #[test]
    fn nested_selection_loads_only_ancestors_and_rejects_parent_escape() {
        let (_tmp, mut app) = fixture();
        app.select("folder/child.txt").unwrap();
        assert_eq!(body(&app), "nested child");
        assert_eq!(app.tree.selected().unwrap().rel, "folder/child.txt");
        assert_eq!(
            app.select("../outside").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            app.select("/absolute").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(body(&app), "nested child");
    }
    #[test]
    fn saved_states_are_bounded_and_refresh_prunes_deleted_files() {
        let tmp = tempfile::tempdir().unwrap();
        for index in 0..70 {
            std::fs::write(tmp.path().join(format!("{index:02}.txt")), "content").unwrap();
        }
        let mut app = Browser::new(tmp.path()).unwrap();
        for index in 0..70 {
            app.select(&format!("{index:02}.txt")).unwrap();
        }
        assert_eq!(app.saved.len(), SAVED_FILES);
        assert!(!app.saved.iter().any(|(path, _)| path.ends_with("00.txt")));
        std::fs::remove_file(tmp.path().join("68.txt")).unwrap();
        app.refresh();
        assert!(app.saved.len() <= SAVED_FILES);
        assert!(!app.saved.iter().any(|(path, _)| path.ends_with("68.txt")));
    }
    #[test]
    fn preview_composition_handles_narrow_and_tiny_viewports() {
        let (_tmp, mut app) = fixture();
        app.select("a.txt").unwrap();
        for (width, height) in [(110, 18), (50, 20), (1, 1), (0, 0)] {
            let buffer = draw(&mut app, width, height);
            assert_eq!(buffer.content.len(), width as usize * height as usize);
            if width > 1 {
                assert!(buffer
                    .content
                    .iter()
                    .any(|cell| cell.symbol().contains('a')));
            }
        }
    }
    #[test]
    fn document_feature_is_respected_through_tree_to_preview_composition() {
        let (tmp, mut app) = fixture();
        std::fs::write(
            tmp.path().join("document.docx"),
            include_bytes!("../../tests/fixtures/tiny.docx"),
        )
        .unwrap();
        app.refresh();
        app.select("document.docx").unwrap();
        #[cfg(feature = "documents")]
        {
            assert!(body(&app).contains("中文 document"));
            assert!(app.readable);
        }
        #[cfg(not(feature = "documents"))]
        {
            assert!(body(&app).contains("documents feature"));
            assert!(!app.readable);
        }
    }
}
