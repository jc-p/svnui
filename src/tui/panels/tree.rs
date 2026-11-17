//! SVN 文件树适配层。
//!
//! 通用节点、导航、筛选、勾选及渲染位于 tui-components。
//! 此处只保留 SVN 状态解释、磁盘读取、主题和业务提示，并保持原调用接口。

use std::{
    io,
    ops::{Deref, DerefMut},
    path::Path,
};

use ratatui::{
    text::{Line, Span},
    widgets::{Borders, Padding, Paragraph, ScrollbarOrientation},
    Frame,
};
use tui_components::tree::TreeMode as ComponentMode;
use tui_components::tree::{
    ChildEntry, Entry, EntryData, RowDecoration, Tree, TreeStyle, TreeView,
};

use super::Item;
use crate::tui::search_bar::{SearchBar, SearchLayout};
use crate::tui::{
    icons,
    keymap::{Context, KeyMap},
    theme,
};

pub type Node = tui_components::tree::Node<SvnData>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeMode {
    Changed,
    All,
}

impl From<TreeMode> for ComponentMode {
    fn from(mode: TreeMode) -> Self {
        match mode {
            TreeMode::Changed => Self::Outline,
            TreeMode::All => Self::Lazy,
        }
    }
}

/// 提交资格与状态严重度属于 SVN；组件只调用元数据提供的通用策略。
#[derive(Clone, Debug)]
pub struct SvnData {
    pub sign: char,
    pub xy: String,
    /// 加载条目时缓存，避免每帧为每个文件重复解析扩展名。
    pub icon: &'static str,
}

impl Default for SvnData {
    fn default() -> Self {
        Self {
            sign: ' ',
            xy: String::new(),
            icon: icons::FILE,
        }
    }
}

impl EntryData for SvnData {
    fn is_selectable(&self) -> bool {
        is_committable_sign(self.sign)
    }
    fn can_compact(&self) -> bool {
        self.xy.trim().is_empty()
    }

    fn aggregate(&self, children: &[&Self]) -> Self {
        let worst = children
            .iter()
            .fold(' ', |sign, child| worse_sign(sign, child.sign));
        Self {
            sign: if self.sign != ' ' && self.sign != '?' {
                self.sign
            } else {
                worst
            },
            xy: self.xy.clone(),
            icon: self.icon,
        }
    }

    fn decoration(&self, is_dir: bool) -> RowDecoration {
        let suffix = if !is_dir
            && self
                .xy
                .chars()
                .any(|c| c != ' ' && c != '_' && c != self.sign)
        {
            vec![Span::styled(
                format!("  {}", self.xy.trim_end()),
                theme::Theme::dim(),
            )]
        } else {
            Vec::new()
        };
        RowDecoration {
            label_style: theme::Theme::text(),
            prefix: vec![
                // 徽章只强调状态字母，分隔空格沿用行底色；保留列宽和鼠标命中位置。
                Span::styled(self.sign.to_string(), theme::Theme::badge(self.sign)),
                Span::raw(" "),
                Span::styled(
                    format!("{} ", if is_dir { icons::FOLDER } else { self.icon }),
                    if is_dir {
                        theme::Theme::dir()
                    } else {
                        // 文件类型属于辅助信息，避免与勾选、SVN 状态争夺强调色。
                        theme::Theme::dim()
                    },
                ),
            ],
            suffix,
        }
    }
}

pub fn is_committable_sign(sign: char) -> bool {
    matches!(sign, 'M' | 'A' | 'D' | 'R' | 'C' | 'T' | '!')
}

pub struct TreePanel {
    inner: Tree<SvnData>,
    search_layout: SearchLayout,
}

// 保持宿主现有导航、路径和勾选接口；涉及 SVN 或 I/O 的方法在适配层覆盖。
impl Deref for TreePanel {
    type Target = Tree<SvnData>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
impl DerefMut for TreePanel {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Default for TreePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl TreePanel {
    pub fn new() -> Self {
        Self {
            inner: Tree::new(),
            search_layout: SearchLayout::default(),
        }
    }

    pub fn mode(&self) -> TreeMode {
        match self.inner.mode() {
            ComponentMode::Outline => TreeMode::Changed,
            ComponentMode::Lazy => TreeMode::All,
        }
    }
    pub fn set_mode(&mut self, mode: TreeMode) {
        self.inner.set_mode(mode.into());
    }
    pub fn switch_mode(&mut self, mode: TreeMode, items: &[Item], root: &Path) {
        self.inner
            .switch_mode(mode.into(), &entries(items), root, &mut read_children);
    }
    pub fn selected(&self) -> Option<&Node> {
        self.inner.selected()
    }

    pub fn build_from_items(&mut self, items: &[Item], root: &Path) {
        self.inner.build_from_entries(&entries(items), root);
    }
    pub fn refresh_from_items(&mut self, items: &[Item], root: &Path) {
        self.inner
            .refresh_from_entries(&entries(items), root, &mut read_children);
    }
    pub fn load_dir(&mut self, rel: &str) -> io::Result<()> {
        self.inner.load_dir(rel, &mut read_children)
    }
    pub fn ensure_loaded(&mut self, max_depth: usize, max_nodes: usize) {
        self.inner
            .ensure_loaded(max_depth, max_nodes, &mut read_children);
    }
    pub fn set_filter(&mut self, filter: Option<String>) {
        self.inner
            .set_filter_with_loader(filter, &mut read_children);
    }

    pub fn check_block_reason(&self) -> Option<&'static str> {
        let node = self.selected()?;
        if node.is_dir {
            return self
                .inner
                .selectable_descendants(&node.rel)
                .is_empty()
                .then_some("此目录在当前筛选内没有可选的文件改动；未纳管项请先按 a 添加");
        }
        if is_committable_sign(node.sign) {
            return None;
        }
        Some(match node.sign {
            ' ' => "这个文件没有改动，不需要提交",
            '?' => "未纳管：先按 a 添加当前项，或 A 批量添加，才能提交",
            'I' => "已忽略的文件（svn:ignore），不会提交",
            'X' => "外部定义（svn:externals），不属于本仓库",
            _ => "这个文件当前没有可提交的状态",
        })
    }
    pub fn check_all_committable(&mut self) -> usize {
        self.inner.check_all_selectable()
    }
    pub fn checked_changes(&self) -> Vec<(String, char)> {
        self.inner
            .checked_nodes()
            .into_iter()
            .map(|node| (node.rel.clone(), node.sign))
            .collect()
    }

    fn title(&self) -> String {
        let mode = match self.mode() {
            TreeMode::Changed => "改动",
            TreeMode::All => "全部",
        };
        format!("{} 文件 · {mode}", icons::FOLDER)
    }

    pub fn render(&mut self, f: &mut Frame, area: ratatui::layout::Rect, focused: bool) {
        self.render_with_bindings(f, area, focused, &KeyMap::default());
    }

    pub(crate) fn render_with_bindings(
        &mut self,
        f: &mut Frame,
        area: ratatui::layout::Rect,
        focused: bool,
        bindings: &KeyMap,
    ) {
        self.render_with_search(f, area, focused, bindings, None);
    }

    pub(crate) fn search_layout(&self) -> SearchLayout {
        self.search_layout
    }

    pub(crate) fn render_with_search(
        &mut self,
        f: &mut Frame,
        area: ratatui::layout::Rect,
        focused: bool,
        bindings: &KeyMap,
        editing: Option<&str>,
    ) {
        self.search_layout = SearchLayout::default();
        self.inner.set_filter_highlight(
            theme::Theme::caution().add_modifier(ratatui::style::Modifier::UNDERLINED),
        );
        let key = |action| {
            bindings
                .label_in(action, Context::Browse)
                .split(" / ")
                .next()
                .unwrap_or("未绑定")
                .to_owned()
        };
        let local_hint = match self.selected() {
            Some(node) if node.sign == '?' => format!(
                "{} 添加  {} 预览  {} 提交",
                key("browse.add"),
                key("navigation.open"),
                key("browse.commit")
            ),
            Some(node) if node.is_dir => format!(
                "{} 批选  {} {}  {} 提交",
                key("browse.select"),
                key("navigation.open"),
                if node.expanded { "折叠" } else { "展开" },
                key("browse.commit")
            ),
            Some(node) if is_committable_sign(node.sign) => format!(
                "{} 勾选  {} 预览  {} 提交",
                key("browse.select"),
                key("navigation.open"),
                key("browse.commit")
            ),
            Some(_) => format!("{} 预览  {} 切换视图", key("navigation.open"), key("browse.toggle_files")),
            None => format!(
                "{} 切换文件视图  {} 刷新",
                key("browse.toggle_files"),
                key("refresh")
            ),
        };
        let hidden = self.inner.hidden_checked_count();
        let position = self.inner.selected_index().map_or(0, |index| index + 1);
        let mut selection = format!(
            " {position}/{} · 选 {}",
            self.inner.visible_paths().len(),
            self.inner.checked_count()
        );
        if hidden > 0 {
            selection.push_str(&format!(" · 隐藏 {hidden}"));
        }
        if self.inner.filter().is_some() && self.inner.search_incomplete() {
            if area.width < 44 {
                selection = format!(" 范围受限 · 选 {}", self.inner.checked_count());
            } else {
                selection.push_str(" · 搜索范围受限");
            }
        }
        selection.push(' ');
        let message = if self.inner.filter().is_some() && self.inner.search_incomplete() {
            "已加载范围内无匹配项\n搜索范围受限，展开目标目录后重试"
        } else if self.inner.filter().is_some() {
            "无匹配项，按 / 修改过滤词，Esc 清空过滤"
        } else if self.mode() == TreeMode::Changed {
            "暂无变更，按 T 查看全部文件，R 重新扫描"
        } else {
            "目录为空，按 R 重新扫描"
        };
        let panel_hint = area.height >= 6;
        let query = editing
            .or(self.inner.filter().map(String::as_str))
            .map(str::to_owned);
        let show_search = editing.is_some() || query.as_ref().is_some_and(|q| !q.is_empty());
        let inner = ratatui::layout::Rect::new(
            area.x + u16::from(area.width > 0),
            area.y + u16::from(area.height > 0),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2 + u16::from(panel_hint)),
        );
        let search_height = if show_search {
            SearchBar::layout(inner).body.y - inner.y
        } else {
            0
        };
        let mut block = theme::block()
            .borders(Borders::ALL)
            .title(theme::focus_title(self.title(), focused))
            .title_bottom(Line::from(selection.clone()))
            .padding(Padding::new(0, 0, search_height, u16::from(panel_hint)))
            .border_style(if focused {
                theme::Theme::border_active()
            } else {
                theme::Theme::border()
            });
        let toggle = format!(" {} 切换 ", key("browse.toggle_files"));
        if theme::display_width(&selection) + theme::display_width(&toggle)
            <= area.width.saturating_sub(2) as usize
        {
            block = block.title_bottom(
                Line::from(Span::styled(toggle, theme::Theme::dim()))
                    .alignment(ratatui::layout::Alignment::Right),
            );
        }
        let style = TreeStyle {
            dim: theme::Theme::dim(),
            checked: theme::Theme::checked(),
            unchecked: theme::Theme::unchecked(),
            selected: theme::Theme::cursor_row(focused),
        };
        self.inner.render(
            f,
            area,
            TreeView {
                block,
                style,
                empty_message: message,
                scrollbar: Some(theme::scrollbar(ScrollbarOrientation::VerticalRight)),
                show_guides: true,
                cursor_style: if focused {
                    theme::Theme::dir().add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    theme::Theme::dim()
                },
            },
        );
        if show_search {
            let count = format!(
                "{} 项{}",
                self.inner.visible_paths().len(),
                if self.inner.search_incomplete() {
                    "+"
                } else {
                    ""
                }
            );
            self.search_layout = SearchBar {
                label: "过滤文件",
                query: query.as_deref().unwrap_or(""),
                placeholder: "文件名或路径",
                count: &count,
                scope: if self.inner.search_incomplete() {
                    "名称 / 路径 · 仅已加载范围"
                } else if inner.width < 48 {
                    "名称 / 路径"
                } else {
                    "当前文件列表 · 名称 / 路径"
                },
                hint: if editing.is_some() {
                    "Enter 确认 · Esc 清空"
                } else {
                    "/ 修改过滤"
                },
                editing: editing.is_some(),
            }
            .render(f, inner);
        }
        if panel_hint {
            let rect = ratatui::layout::Rect::new(
                area.x + 1,
                area.bottom() - 2,
                area.width.saturating_sub(2),
                1,
            );
            f.render_widget(
                Paragraph::new(theme::fit(
                    if editing.is_some() {
                        "过滤不改变已有勾选"
                    } else {
                        &local_hint
                    },
                    rect.width as usize,
                ))
                .style(theme::Theme::dim()),
                rect,
            );
        }
    }
}

fn entries(items: &[Item]) -> Vec<Entry<SvnData>> {
    items
        .iter()
        .map(|item| Entry {
            rel: item.rel.clone(),
            is_dir: item.is_dir,
            data: SvnData {
                sign: item.sign,
                xy: item.xy.clone(),
                icon: icons::file(&item.rel),
            },
        })
        .collect()
}

fn read_children(path: &Path) -> io::Result<Vec<ChildEntry<SvnData>>> {
    // 延续原目录读取策略：忽略单个不可读条目；工作副本元数据目录只由宿主过滤。
    Ok(std::fs::read_dir(path)?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".svn" {
                return None;
            }
            Some(ChildEntry {
                data: SvnData {
                    icon: icons::file(&name),
                    ..SvnData::default()
                },
                name,
                is_dir: entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false),
            })
        })
        .collect())
}

fn worse_sign(a: char, b: char) -> char {
    const ORDER: &[char] = &['C', 'T', '!', 'D', 'R', 'A', 'M', '?'];
    match (
        ORDER.iter().position(|sign| *sign == a),
        ORDER.iter().position(|sign| *sign == b),
    ) {
        (Some(x), Some(y)) => ORDER[x.min(y)],
        (Some(_), None) => a,
        (None, Some(_)) => b,
        (None, None) => a,
    }
}

#[cfg(test)]
mod refresh_state_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn nerd_icons_preserve_status_paths_and_selection_in_both_modes() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(tmp.path().join("说明.MD"), "# 说明\n").unwrap();
        std::fs::create_dir(tmp.path().join("src")).unwrap();
        let mut changes = vec![item("main.rs", 'M'), item("说明.MD", '?')];
        for change in &mut changes {
            change.abs = tmp.path().join(&change.rel);
        }
        for mode in [TreeMode::Changed, TreeMode::All] {
            let mut tree = TreePanel::new();
            tree.switch_mode(mode, &changes, tmp.path());
            assert!(tree.select_path("main.rs"));
            assert_eq!(tree.toggle_check(), Some(true));
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(38, 10)).unwrap();
            let frame = terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
            let rows: Vec<String> = frame
                .buffer
                .content
                .chunks(38)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect();
            let rust_row = rows.iter().find(|row| row.contains("main.rs")).unwrap();
            assert!(rust_row.contains(icons::file("main.rs")));
            assert!(rust_row.contains("[x]"));
            assert!(rust_row.contains('M'));
            // TestBackend 的宽字符续列是空白，按文字查找时忽略这些占位列。
            let markdown_row = rows
                .iter()
                .find(|row| row.replace(' ', "").contains("说明.MD"))
                .unwrap();
            assert!(markdown_row.contains(icons::file("说明.MD")));
            assert!(markdown_row.contains('?'));
            if mode == TreeMode::All {
                assert!(rows
                    .iter()
                    .any(|row| row.contains("src/") && row.contains(icons::FOLDER)));
            }
            assert_eq!(tree.selected().unwrap().rel, "main.rs");
            assert_eq!(tree.checked_abs(), vec![tmp.path().join("main.rs")]);
        }
    }

    #[test]
    fn narrow_tree_keeps_mode_position_and_selection_visible() {
        let mut tree = TreePanel::new();
        tree.build_from_items(&[item("a.txt", 'M'), item("b.txt", 'M')], Path::new("/wc"));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 8)).unwrap();
        for focused in [true, false] {
            let frame = terminal
                .draw(|f| tree.render(f, f.area(), focused))
                .unwrap();
            let row_text = |row: usize| -> String {
                frame.buffer.content[row * 30..(row + 1) * 30]
                    .iter()
                    .flat_map(|cell| cell.symbol().chars())
                    .filter(|ch| !ch.is_whitespace())
                    .collect()
            };
            assert!(row_text(0).contains("文件·改动"));
            assert!(row_text(0).contains(if focused { '●' } else { '○' }));
            assert!(row_text(7).contains("1/2·选0"));
            assert!(row_text(1).contains("›"));
        }
        assert_eq!(tree.selected().unwrap().rel, "a.txt");
    }

    fn item(rel: &str, sign: char) -> Item {
        Item {
            rel: rel.into(),
            abs: Path::new("/wc").join(rel),
            sign,
            xy: format!("{} ", sign),
            is_dir: false,
        }
    }

    fn select(tree: &mut TreePanel, rel: &str) {
        assert!(tree.select_path(rel));
    }

    #[test]
    fn limited_search_does_not_claim_the_file_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("a/b/c/d/e");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("needle.txt"), "exists").unwrap();
        let mut tree = TreePanel::new();
        tree.build_from_items(&[], tmp.path());
        tree.set_mode(TreeMode::All);
        tree.set_filter(Some("needle".into()));
        assert!(tree.selected().is_none());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 10)).unwrap();
        let frame = terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(text.contains("已加载范围内无匹配项"));
        assert!(text.contains("搜索范围受限"));

        // 用户明确加载目标目录后，同一关键词可以找到深层文件。
        tree.load_dir("a/b/c/d").unwrap();
        tree.load_dir("a/b/c/d/e").unwrap();
        tree.set_filter(Some("needle".into()));
        assert!(tree
            .visible_paths()
            .iter()
            .any(|path| path == "a/b/c/d/e/needle.txt"));
    }

    #[test]
    fn viewport_scroll_and_cached_rows_keep_selection_and_checkmarks_current() {
        let mut tree = TreePanel::new();
        let items: Vec<_> = (0..200)
            .map(|i| item(&format!("file_{i:03}.txt"), 'M'))
            .collect();
        tree.build_from_items(&items, Path::new("/wc"));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 10)).unwrap();
        terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
        select(&mut tree, "file_199.txt");
        tree.set_checked("file_199.txt", true);
        let frame = terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains(&format!("[x] M {} file_199.txt", icons::file("file_199.txt"))));
        assert!(!text.contains("file_000.txt"));
        assert!(tree.viewport_offset() > 0);

        tree.clear_check();
        select(&mut tree, "file_000.txt");
        let frame = terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains(&format!("[ ] M {} file_000.txt", icons::file("file_000.txt"))));
        assert_eq!(tree.viewport_offset(), 0);
    }

    #[test]
    fn refresh_preserves_path_fold_checks_and_viewport() {
        let mut tree = TreePanel::new();
        let root = Path::new("/wc");
        let mut items = vec![
            item("src/a.txt", 'M'),
            item("src/c.txt", 'M'),
            item("other/z.txt", 'M'),
        ];
        tree.build_from_items(&items, root);
        assert!(tree.set_expanded("other", false));
        select(&mut tree, "src/c.txt");
        tree.set_checked("src/c.txt", true);
        let offset = tree.selected_index().unwrap() - 1;
        tree.set_viewport_offset(offset);
        items.insert(1, item("src/b.txt", '?'));
        tree.refresh_from_items(&items, root);
        assert_eq!(tree.selected().unwrap().rel, "src/c.txt");
        assert_eq!(tree.selected_index().unwrap() - tree.viewport_offset(), 1);
        assert!(!tree.node("other").unwrap().expanded);
        assert!(tree.is_checked("src/c.txt"));
        assert!(!tree.is_checkable("src/b.txt"));
    }

    #[test]
    fn refresh_keeps_full_tree_filter_and_lazy_directory_state() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src/nested")).unwrap();
        std::fs::create_dir(tmp.path().join("untouched")).unwrap();
        std::fs::write(tmp.path().join("src/match.txt"), "old").unwrap();
        let mut tree = TreePanel::new();
        tree.build_from_items(&[], tmp.path());
        tree.load_dir("").unwrap();
        tree.set_mode(TreeMode::All);
        assert!(tree.set_expanded("src", true));
        tree.load_dir("src").unwrap();
        tree.set_filter(Some("match".into()));
        select(&mut tree, "src/match.txt");
        std::fs::write(tmp.path().join("src/match-new.txt"), "new").unwrap();
        tree.refresh_from_items(&[], tmp.path());
        assert_eq!(tree.mode(), TreeMode::All);
        assert_eq!(tree.filter().map(String::as_str), Some("match"));
        assert_eq!(tree.selected().unwrap().rel, "src/match.txt");
        assert!(tree
            .visible_paths()
            .iter()
            .any(|p| p == "src/match-new.txt"));
        assert!(!tree.node("src/nested").unwrap().expanded);
        assert!(!tree.node("untouched").unwrap().expanded);
        // 清空搜索后仍只展示原先展开的层级。
        tree.set_filter(None);
        assert!(tree.node("src").unwrap().expanded);
        assert!(!tree.node("src/nested").unwrap().expanded);
    }

    /// 全选受搜索约束，重复按不扩大范围；显式全量方法仍供无勾选提交使用。
    #[test]
    fn check_scope_respects_search_and_keeps_existing_picks() {
        let mut tree = TreePanel::new();
        let root = Path::new("/wc");
        tree.build_from_items(
            &[
                item("src/a.txt", 'M'),
                item("src/b.txt", 'M'),
                item("docs/c.txt", 'M'),
                item("tmp/d.tmp", '?'),
            ],
            root,
        );
        assert_eq!(
            tree.scope_selectable().len(),
            3,
            "未纳管的 tmp/d.tmp 不算可提交"
        );

        // 关键词含 `/` 才按整条路径匹配；只写 "src" 匹配的是文件名。
        tree.set_filter(Some("src/".into()));
        assert_eq!(tree.scope_selectable().len(), 2);
        assert_eq!(tree.check_scope(), 2);
        assert!(tree.is_checked("src/a.txt"));
        assert!(!tree.is_checked("docs/c.txt"), "过滤外的不该被勾上");

        // 重复全选不扩大搜索范围；提交入口仍可显式选择全部。
        assert_eq!(tree.check_scope(), 0);
        assert_eq!(tree.check_all_committable(), 1);
        assert!(tree.is_checked("docs/c.txt"));
        assert!(!tree.is_checked("tmp/d.tmp"), "未纳管永远不自动勾");

        // 重复调用不重复计数。
        assert_eq!(tree.check_all_committable(), 0);
        assert_eq!(tree.checked_count(), 3);
    }

    /// 反选遵守搜索范围，不影响搜索之外的勾选。
    #[test]
    fn invert_only_flips_the_search_range() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[item("a.txt", 'M'), item("b.txt", 'M'), item("c.txt", 'M')],
            Path::new("/wc"),
        );
        tree.set_filter(Some("a".into()));
        assert_eq!(tree.invert_scope(), 1);
        assert!(tree.is_checked("a.txt"));

        // 再反一次：a 取消，b/c 不受影响（它们不在可见范围内）。
        assert_eq!(tree.invert_scope(), 0);
        assert!(!tree.is_checked("a.txt"));
    }

    /// 已经用 Space 挑好的不该被「全选」冲掉 —— 全选只补勾。
    #[test]
    fn check_scope_adds_without_clearing_manual_picks() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[item("a.txt", 'M'), item("b.txt", 'M'), item("c.txt", 'M')],
            Path::new("/wc"),
        );
        tree.set_checked("b.txt", true);
        tree.set_filter(Some("a".into()));
        assert_eq!(tree.check_scope(), 1);
        assert!(tree.is_checked("b.txt"), "手动勾的还在");
        assert!(tree.is_checked("a.txt"));
    }

    #[test]
    fn disappearing_selection_falls_back_and_expired_checks_are_pruned() {
        let mut tree = TreePanel::new();
        let root = Path::new("/wc");
        tree.build_from_items(&[item("a.txt", 'M'), item("b.txt", 'M')], root);
        select(&mut tree, "b.txt");
        tree.set_checked("b.txt", true);
        tree.refresh_from_items(&[item("a.txt", '?')], root);
        assert_eq!(tree.selected().unwrap().rel, "a.txt");
        assert_eq!(tree.checked_count(), 0);
        tree.refresh_from_items(&[], root);
        assert!(tree.selected().is_none());
        assert_eq!(tree.viewport_offset(), 0);
    }

    #[test]
    fn directory_space_selects_folded_descendants_without_siblings_or_untracked() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[
                item("src/a.txt", 'M'),
                item("src/nested/b.txt", 'A'),
                item("src/new.txt", '?'),
                item("src/ignored.txt", 'I'),
                item("src/external.txt", 'X'),
                item("src2/c.txt", 'M'),
            ],
            Path::new("/wc"),
        );
        select(&mut tree, "src");
        tree.toggle();
        assert!(!tree.visible_paths().contains(&"src/nested/b.txt".into()));
        assert_eq!(tree.toggle_check(), Some(true));
        assert_eq!(tree.checked_count(), 2);
        assert_eq!(
            tree.checked_abs(),
            vec![
                Path::new("/wc/src/a.txt"),
                Path::new("/wc/src/nested/b.txt")
            ]
        );
        assert_eq!(
            tree.checked_changes(),
            vec![("src/a.txt".into(), 'M'), ("src/nested/b.txt".into(), 'A')]
        );
        assert_eq!(tree.hidden_checked_count(), 2);
        assert_eq!(tree.toggle_check(), Some(false));
        assert_eq!(tree.checked_count(), 0);
    }

    #[test]
    fn partial_directory_selection_and_search_do_not_expand_scope() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[
                item("src/a.sql", 'M'),
                item("src/b.sql", 'D'),
                item("src/keep.txt", 'M'),
                item("other/c.sql", 'M'),
            ],
            Path::new("/wc"),
        );
        tree.set_checked("src/a.sql", true);
        assert_eq!(tree.directory_counts()["src"], (1, 3));
        tree.set_filter(Some(".sql".into()));
        select(&mut tree, "src");
        assert_eq!(tree.toggle_check(), Some(true));
        assert_eq!(tree.directory_counts()["src"], (2, 2));
        assert!(!tree.is_checked("src/keep.txt"));
        assert!(!tree.is_checked("other/c.sql"));
        tree.set_filter(Some("keep".into()));
        assert_eq!(tree.checked_abs().len(), 2, "搜索不丢失先前的勾选");
        assert_eq!(tree.hidden_checked_count(), 2);
        assert_eq!(tree.check_scope(), 1);
        assert_eq!(tree.check_scope(), 0);
        assert_eq!(tree.invert_scope(), 2);
        assert!(tree.is_checked("src/a.sql"));
    }

    #[test]
    fn check_scope_includes_folds_and_empty_directory_cannot_be_checked() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[item("src/a.txt", 'M'), item("new/b.txt", '?')],
            Path::new("/wc"),
        );
        select(&mut tree, "src");
        tree.toggle();
        assert_eq!(tree.check_scope(), 1);
        assert_eq!(tree.invert_scope(), 0);
        select(&mut tree, "new");
        assert!(tree.check_block_reason().is_some());
        assert_eq!(tree.toggle_check(), None);
    }

    #[test]
    fn compact_tree_renders_partial_counts_and_keeps_actual_file_targets() {
        let mut tree = TreePanel::new();
        tree.build_from_items(
            &[
                item("db/mysql/omc/a.sql", 'M'),
                item("db/mysql/omc/b.sql", 'M'),
            ],
            Path::new("/wc"),
        );
        assert_eq!(
            tree.visible_paths(),
            vec!["db/mysql/omc", "db/mysql/omc/a.sql", "db/mysql/omc/b.sql"]
        );
        tree.set_checked("db/mysql/omc/a.sql", true);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 10)).unwrap();
        let frame = terminal.draw(|f| tree.render(f, f.area(), true)).unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains(&format!("[-] M {} db/mysql/omc/  1/2", icons::FOLDER)));
        select(&mut tree, "db/mysql/omc");
        assert_eq!(tree.toggle_check(), Some(true));
        assert_eq!(tree.checked_count(), 2);
        tree.toggle();
        assert_eq!(tree.checked_abs().len(), 2);
        assert!(tree.checked_abs().iter().all(|p| p.extension().is_some()));
    }

    #[test]
    fn full_tree_loads_clean_siblings_even_when_changed_children_exist() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/changed.txt"), "changed").unwrap();
        std::fs::write(tmp.path().join("src/clean.txt"), "clean").unwrap();
        std::fs::create_dir(tmp.path().join("src/subdir")).unwrap();
        let mut tree = TreePanel::new();
        let mut changed = item("src/changed.txt", 'M');
        changed.abs = tmp.path().join(&changed.rel);
        let items = [changed];
        tree.build_from_items(&items, tmp.path());
        tree.set_checked("src/changed.txt", true);
        select(&mut tree, "src/changed.txt");
        tree.switch_mode(TreeMode::All, &items, tmp.path());
        assert_eq!(tree.selected().unwrap().rel, "src/changed.txt");
        assert!(tree.visible_paths().contains(&"src/clean.txt".into()));
        assert!(!tree.is_checkable("src/clean.txt"));
        assert_eq!(tree.node("src").unwrap().children[0], "src/subdir");
        tree.set_filter(Some("changed".into()));
        tree.switch_mode(TreeMode::Changed, &items, tmp.path());
        assert_eq!(tree.selected().unwrap().rel, "src/changed.txt");
        assert_eq!(tree.filter().map(String::as_str), Some("changed"));
        assert_eq!(tree.checked_count(), 1);
        assert!(!tree.node("src/clean.txt").is_some());
    }

    #[test]
    fn full_tree_expands_unloaded_directory_with_changed_children() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/clean.txt"), "clean").unwrap();
        let mut tree = TreePanel::new();
        tree.build_from_items(&[item("src/changed.txt", 'M')], tmp.path());
        tree.set_mode(TreeMode::All);
        select(&mut tree, "src");
        assert!(!tree.toggle(), "折叠不加载");
        assert!(tree.toggle(), "展开时即使已有改动子节点也要读磁盘");
        tree.load_dir("src").unwrap();
        assert!(tree.visible_paths().contains(&"src/clean.txt".into()));
    }
}
