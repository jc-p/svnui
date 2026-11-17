//! 保留路径身份的文件树：可见行、选择、过滤、懒加载回填与 Ratatui 绘制。
//!
//! 组件不读取磁盘、不接管终端，不解释宿主的状态标记。条目数据决定
//! 选择资格、聚合与行装饰；宿主提供加载结果和带标题/边框的视图配置。

use std::{
    collections::{HashMap, HashSet},
    io,
    ops::Deref,
    path::{Component, Path, PathBuf},
};

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, HighlightSpacing, List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarState,
    },
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const SELECTION_MARKER: &str = "› ";

/// 每个条目的宿主数据；默认聚合保持目录自身数据。
pub trait EntryData: Clone + Default {
    fn is_selectable(&self) -> bool {
        true
    }
    fn can_compact(&self) -> bool {
        true
    }
    fn aggregate(&self, _children: &[&Self]) -> Self {
        self.clone()
    }
    fn decoration(&self, _is_dir: bool) -> RowDecoration {
        RowDecoration::default()
    }
}

impl EntryData for () {}

/// 宿主决定文件名样式及其前后装饰，组件负责缩进、折叠和复选框。
#[derive(Default)]
pub struct RowDecoration {
    pub label_style: Style,
    pub prefix: Vec<Span<'static>>,
    pub suffix: Vec<Span<'static>>,
}

/// 已知条目列表；rel 使用 "/" 分隔的根内相对路径。
#[derive(Clone, Debug)]
pub struct Entry<D> {
    pub rel: String,
    pub is_dir: bool,
    pub data: D,
}

/// 单次目录读取结果；name 必须是单个文件名，不能为 "." 或 ".."。
#[derive(Clone, Debug)]
pub struct ChildEntry<D> {
    pub name: String,
    pub is_dir: bool,
    pub data: D,
}

#[derive(Clone, Debug)]
pub struct Node<D> {
    pub name: String,
    pub rel: String,
    pub abs: PathBuf,
    pub is_dir: bool,
    pub data: D,
    pub depth: usize,
    pub expanded: bool,
    pub children: Vec<String>,
}

// 允许宿主通过 node.sign 等现有字段访问自己的元数据，路径字段仍属于节点。
impl<D> Deref for Node<D> {
    type Target = D;
    fn deref(&self) -> &D {
        &self.data
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeMode {
    /// 已知条目构成的目录树；允许压缩单目录链。
    Outline,
    /// 子项按需加载；保留逐级导航，不推断未加载目录的内容。
    Lazy,
}

/// 请求绑定当前树修订与目录身份；刷新后旧结果不能写回新树。
#[derive(Clone, Debug)]
pub struct LoadRequest {
    rel: String,
    path: PathBuf,
    revision: u64,
}

impl LoadRequest {
    pub fn relative_path(&self) -> &str {
        &self.rel
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeStyle {
    pub dim: Style,
    pub checked: Style,
    pub unchecked: Style,
    pub selected: Style,
}

impl Default for TreeStyle {
    fn default() -> Self {
        Self {
            dim: Style::default().add_modifier(Modifier::DIM),
            checked: Style::default().add_modifier(Modifier::BOLD),
            unchecked: Style::default(),
            // 只覆盖柔和底色，不反转宿主的状态/文件文字色。
            selected: Style::default()
                .bg(Color::Rgb(38, 50, 68))
                .remove_modifier(Modifier::REVERSED)
                .add_modifier(Modifier::BOLD),
        }
    }
}

/// 标题、状态说明、空态文案和滚动条由宿主提供。
pub struct TreeView<'a> {
    pub block: Block<'a>,
    pub style: TreeStyle,
    pub empty_message: &'a str,
    pub scrollbar: Option<Scrollbar<'a>>,
    /// 显示可见层级的引导线；关闭后使用等宽空白缩进。
    pub show_guides: bool,
    /// 当前行标记独立于行文字；宿主可注入主题色或无色样式。
    pub cursor_style: Style,
}

impl Default for TreeView<'_> {
    fn default() -> Self {
        Self {
            block: Block::default(),
            style: TreeStyle::default(),
            empty_message: "目录为空",
            scrollbar: None,
            show_guides: true,
            cursor_style: Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        }
    }
}

struct TreePresentation {
    hidden_checked: usize,
    rows: Vec<ListItem<'static>>,
    style: TreeStyle,
    width: u16,
    show_guides: bool,
    hit_columns: Vec<RowHitColumns>,
}

#[derive(Clone, Copy)]
struct RowHitColumns {
    arrow: usize,
    checkbox: usize,
    directory: bool,
    checkable: bool,
}

#[derive(Clone)]
struct RenderedTree {
    content: Rect,
    rows: Vec<(String, RowHitColumns)>,
    revision: u64,
}

/// 命中区域与生成该行的缩进、目录压缩结果共享来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeHitPart {
    Row,
    Expand,
    Check,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeHit {
    pub path: String,
    pub part: TreeHitPart,
}

pub struct Tree<D: EntryData> {
    nodes: HashMap<String, Node<D>>,
    visible: Vec<String>,
    compact_rows: HashMap<String, (String, usize)>,
    loaded_dirs: HashSet<String>,
    state: ListState,
    mode: TreeMode,
    filter: Option<String>,
    filter_highlight: Option<Style>,
    search_loaded: bool,
    search_incomplete: bool,
    presentation: Option<TreePresentation>,
    checked: HashSet<String>,
    revision: u64,
    rendered: Option<RenderedTree>,
}

impl<D: EntryData> Default for Tree<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: EntryData> Tree<D> {
    /// 可选的名称命中样式；只影响文本绘制，不改变过滤、宽度或鼠标列。
    pub fn set_filter_highlight(&mut self, style: Style) {
        if self.filter_highlight != Some(style) {
            self.filter_highlight = Some(style);
            // 行内容有绘制缓存；样式变化只使文字重绘，保留过滤和鼠标几何信息。
            self.presentation = None;
        }
    }

    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            visible: Vec::new(),
            compact_rows: HashMap::new(),
            loaded_dirs: HashSet::new(),
            state: ListState::default(),
            mode: TreeMode::Outline,
            filter: None,
            filter_highlight: None,
            checked: HashSet::new(),
            revision: 0,
            search_loaded: false,
            search_incomplete: false,
            presentation: None,
            rendered: None,
        }
    }

    pub fn mode(&self) -> TreeMode {
        self.mode
    }

    pub fn is_checkable(&self, rel: &str) -> bool {
        self.nodes
            .get(rel)
            .map(|n| !n.is_dir && n.data.is_selectable())
            .unwrap_or(false)
    }

    pub fn toggle_check(&mut self) -> Option<bool> {
        self.presentation = None;
        let rel = self.visible.get(self.state.selected()?)?.clone();
        if self.nodes.get(&rel)?.is_dir {
            let targets = self.selectable_descendants(&rel);
            if targets.is_empty() {
                return None;
            }
            let on = !targets.iter().all(|p| self.checked.contains(p));
            // 目录只作选择分组，返回结果始终是符合资格的叶节点。
            for path in targets {
                if on {
                    self.checked.insert(path);
                } else {
                    self.checked.remove(&path);
                }
            }
            return Some(on);
        }
        if !self.is_checkable(&rel) {
            return None;
        }
        if self.checked.contains(&rel) {
            self.checked.remove(&rel);
            Some(false)
        } else {
            self.checked.insert(rel);
            Some(true)
        }
    }

    pub fn is_checked(&self, rel: &str) -> bool {
        self.checked.contains(rel)
    }

    pub fn checked_count(&self) -> usize {
        self.checked.len()
    }

    pub fn selectable_descendants(&self, rel: &str) -> Vec<String> {
        let prefix = format!("{rel}/");
        self.scope_selectable()
            .into_iter()
            .filter(|p| p.starts_with(&prefix))
            .collect()
    }

    pub fn scope_selectable(&self) -> Vec<String> {
        self.nodes
            .keys()
            .filter(|p| self.is_checkable(p) && self.matches_filter(p))
            .cloned()
            .collect()
    }

    pub fn check_scope(&mut self) -> usize {
        self.presentation = None;
        let before = self.checked.len();
        let targets = self.scope_selectable();
        self.checked.extend(targets);
        self.checked.len() - before
    }

    pub fn invert_scope(&mut self) -> usize {
        self.presentation = None;
        for path in self.scope_selectable() {
            if !self.checked.remove(&path) {
                self.checked.insert(path);
            }
        }
        self.checked.len()
    }

    pub fn hidden_checked_count(&self) -> usize {
        if let Some(presentation) = &self.presentation {
            return presentation.hidden_checked;
        }
        let visible: HashSet<&String> = self.visible.iter().collect();
        self.checked.iter().filter(|p| !visible.contains(p)).count()
    }

    pub fn directory_counts(&self) -> HashMap<String, (usize, usize)> {
        let mut counts = HashMap::new();
        for path in self.scope_selectable() {
            let selected = usize::from(self.checked.contains(&path));
            let mut parent = path.as_str();
            while let Some((ancestor, _)) = parent.rsplit_once('/') {
                let count = counts.entry(ancestor.to_string()).or_insert((0, 0));
                count.0 += selected;
                count.1 += 1;
                parent = ancestor;
            }
        }
        counts
    }

    pub fn set_checked(&mut self, rel: &str, on: bool) {
        self.presentation = None;
        if !self.is_checkable(rel) {
            return;
        }
        if on {
            self.checked.insert(rel.to_string());
        } else {
            self.checked.remove(rel);
        }
    }

    pub fn clear_check(&mut self) {
        self.presentation = None;
        self.checked.clear();
    }

    pub fn check_all_selectable(&mut self) -> usize {
        self.presentation = None;
        let mut added = 0;
        let targets: Vec<String> = self
            .nodes
            .iter()
            .filter(|(_, n)| !n.is_dir && n.data.is_selectable())
            .map(|(rel, _)| rel.clone())
            .collect();
        for rel in targets {
            if self.checked.insert(rel) {
                added += 1;
            }
        }
        added
    }

    pub fn prune_checked(&mut self) {
        self.presentation = None;
        // 先收集再删，不能 retain：
        // `self.checked.retain(闭包里读 self.nodes)` 会同时可变借用
        // checked、不可变借用 nodes —— 同一个 self 上两笔借用，编译器不放行。
        let dead: Vec<String> = self
            .checked
            .iter()
            .filter(|rel| {
                !self
                    .nodes
                    .get(*rel)
                    .map(|n| !n.is_dir && n.data.is_selectable())
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        for d in dead {
            self.checked.remove(&d);
        }
    }

    pub fn set_mode(&mut self, mode: TreeMode) {
        self.mode = mode;
        self.search_loaded = false;
        self.search_incomplete = false;
        self.rebuild_visible();
    }

    /// 切换投影时，先按旧可见行保存选中路径，再刷新和恢复。
    /// 不能先调用 set_mode 重排可见行，否则同一光标下标会指向另一个节点。
    pub fn switch_mode(
        &mut self,
        mode: TreeMode,
        entries: &[Entry<D>],
        root: &Path,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) {
        self.mode = mode;
        self.refresh_from_entries(entries, root, load);
    }

    /// 有效勾选按真实相对路径排序，不受折叠和筛选影响。
    pub fn checked_nodes(&self) -> Vec<&Node<D>> {
        let mut nodes: Vec<_> = self
            .checked
            .iter()
            .filter(|rel| self.is_checkable(rel))
            .filter_map(|rel| self.nodes.get(rel))
            .collect();
        nodes.sort_by(|a, b| a.rel.cmp(&b.rel));
        nodes
    }

    pub fn checked_abs(&self) -> Vec<PathBuf> {
        self.checked_nodes()
            .into_iter()
            .map(|node| node.abs.clone())
            .collect()
    }

    pub fn refresh_from_entries(
        &mut self,
        items: &[Entry<D>],
        root: &Path,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) {
        let selected = self.selected().map(|n| n.rel.clone());
        let index = self.state.selected();
        let offset = self.state.offset();
        let mode = self.mode;
        let filter = self.filter.clone();
        let mut dirs: Vec<_> = self
            .nodes
            .values()
            .filter(|n| n.is_dir)
            .map(|n| {
                (
                    n.rel.clone(),
                    n.expanded,
                    self.loaded_dirs.contains(&n.rel),
                    n.depth,
                )
            })
            .collect();
        dirs.sort_by_key(|d| d.3);

        self.build_from_entries(items, root);
        self.mode = mode;
        if mode == TreeMode::Lazy {
            let _ = self.load_dir_raw("", load);
            for (rel, expanded, loaded, _) in &dirs {
                if *expanded || *loaded {
                    let _ = self.load_dir_raw(rel, load);
                }
            }
            // 搜索仍沿用原来的深度/节点限额，让新目录中的匹配项也可见。
            if filter.is_some() {
                self.ensure_loaded(4, 5000, load);
                self.search_loaded = true;
            }
        }
        for (rel, expanded, _, _) in dirs {
            if let Some(node) = self.nodes.get_mut(&rel) {
                node.expanded = expanded;
            }
        }
        self.filter = filter;
        self.rebuild_visible();
        let restored = selected.and_then(|rel| self.visible.iter().position(|p| p == &rel));
        self.state.select(restored.or_else(|| {
            (!self.visible.is_empty()).then(|| index.unwrap_or(0).min(self.visible.len() - 1))
        }));
        let row = index.unwrap_or(0).saturating_sub(offset);
        *self.state.offset_mut() = self.state.selected().unwrap_or(0).saturating_sub(row);
        self.prune_checked();
    }

    pub fn build_from_entries(&mut self, items: &[Entry<D>], root: &Path) {
        self.revision = self.revision.wrapping_add(1);
        self.nodes.clear();
        self.loaded_dirs.clear();
        self.search_incomplete = false;
        self.nodes.insert(
            String::new(),
            Node {
                name: String::new(),
                rel: String::new(),
                abs: root.to_path_buf(),
                is_dir: true,
                data: D::default(),
                depth: 0,
                expanded: true,
                children: Vec::new(),
            },
        );

        for item in items {
            let parts: Vec<&str> = item.rel.split('/').filter(|s| !s.is_empty()).collect();
            let mut cur = String::new();

            for (i, part) in parts.iter().enumerate() {
                let is_last = i + 1 == parts.len();
                let child_rel = if cur.is_empty() {
                    part.to_string()
                } else {
                    format!("{}/{}", cur, part)
                };

                // 保证节点存在
                if !self.nodes.contains_key(&child_rel) {
                    let node = Node {
                        name: part.to_string(),
                        rel: child_rel.clone(),
                        abs: root.join(&child_rel),
                        is_dir: !is_last || item.is_dir,
                        data: if is_last {
                            item.data.clone()
                        } else {
                            D::default()
                        },
                        depth: i,
                        // 中间目录默认全展开：条目树通常不深，展开比折叠有用
                        expanded: true,
                        children: Vec::new(),
                    };
                    self.nodes.insert(child_rel.clone(), node);
                    // 新节点只挂一次；已有路径无需线性扫描所有兄弟节点去重。
                    if let Some(parent) = self.nodes.get_mut(&cur) {
                        parent.children.push(child_rel.clone());
                    }
                }

                if !is_last {
                    // 让父目录展开（状态树默认全展开）
                    if let Some(p) = self.nodes.get_mut(&cur) {
                        p.expanded = true;
                    }
                }
                cur = child_rel;
            }
        }

        self.bubble();
        self.search_loaded = false;
        // ⚠️ 必须同步 mode：本函数是按已知条目重建的，
        //    不设的话切到全量树后再刷新（比如外部编辑器改完文件回来），
        //    树的 mode 还是 All、标题显示"文件树"，内容却已是变更列表 —— 对不上。
        self.mode = TreeMode::Outline;
        self.rebuild_visible();
    }

    fn bubble(&mut self) {
        let mut by_depth: Vec<_> = self
            .nodes
            .iter()
            .map(|(key, node)| (key.clone(), node.depth))
            .collect();
        by_depth.sort_by_key(|node| std::cmp::Reverse(node.1));
        for (rel, _) in by_depth {
            let Some(node) = self.nodes.get(&rel) else {
                continue;
            };
            if !node.is_dir || node.children.is_empty() {
                continue;
            }
            let children: Vec<_> = node
                .children
                .iter()
                .filter_map(|key| self.nodes.get(key).map(|child| &child.data))
                .collect();
            let aggregated = node.data.aggregate(&children);
            if let Some(node) = self.nodes.get_mut(&rel) {
                node.data = aggregated;
            }
        }
    }

    fn rebuild_visible(&mut self) {
        self.rendered = None;
        self.presentation = None;
        self.visible.clear();
        self.compact_rows.clear();
        // ⚠️ 先 clone 出来：直接 `match self.filter.as_deref()` 会让不可变借用
        //    一直活到 match 结束，而分支里要调 &mut self 的方法，必然冲突。
        let f = self.filter.clone();
        match f.as_deref() {
            Some(f) if !f.is_empty() => self.collect_matched(f),
            _ => self.collect_visible(String::new(), 0),
        }

        if self.visible.is_empty() {
            self.state.select(None);
        } else {
            let i = self
                .state
                .selected()
                .unwrap_or(0)
                .min(self.visible.len() - 1);
            self.state.select(Some(i));
        }
    }

    fn collect_matched(&mut self, f: &str) {
        let whole_path = f.contains('/');

        let direct: Vec<String> = self
            .nodes
            .keys()
            .filter(|k| {
                if k.is_empty() {
                    return false;
                }
                let hay = if whole_path {
                    k.to_lowercase()
                } else {
                    match k.rsplit('/').next() {
                        Some(name) => name.to_lowercase(),
                        None => return false,
                    }
                };
                hay.contains(f)
            })
            .cloned()
            .collect();

        // 命中项 + 祖先链（祖先让层级可见）
        let mut keep: std::collections::HashSet<String> = direct.iter().cloned().collect();
        for k in &direct {
            let mut cur = k.as_str();
            while let Some(pos) = cur.rfind('/') {
                cur = &cur[..pos];
                keep.insert(cur.to_string());
            }
        }

        let mut list: Vec<String> = keep.into_iter().collect();
        // 路径字典序天然让父节点排在子节点前（"a" < "a/b"），
        // 配合缩进就能看出层级，不需要真的展开。
        list.sort();
        self.visible = list;
    }

    fn collect_visible(&mut self, rel: String, depth: usize) {
        let Some(mut node) = self.nodes.get(&rel).cloned() else {
            return;
        };
        if rel.is_empty() {
            for child in node.children {
                self.collect_visible(child, depth);
            }
            return;
        }
        let mut label = node.name.clone();
        // Outline 已知完整结构，可以压缩单目录链；懒加载树保留逐级导航，
        // 避免把尚未加载的干净兄弟节点误当作不存在。
        while self.mode == TreeMode::Outline
            && node.expanded
            && node.is_dir
            && node.data.can_compact()
            && node.children.len() == 1
        {
            let Some(child) = self.nodes.get(&node.children[0]) else {
                break;
            };
            if !child.is_dir || !child.data.can_compact() {
                break;
            }
            label.push('/');
            label.push_str(&child.name);
            node = child.clone();
        }
        self.compact_rows.insert(node.rel.clone(), (label, depth));
        self.visible.push(node.rel.clone());
        if !node.expanded {
            return;
        }
        for c in node.children.clone() {
            self.collect_visible(c, depth + 1);
        }
    }

    pub fn matches_filter(&self, rel: &str) -> bool {
        let Some(f) = self.filter.as_deref().filter(|s| !s.is_empty()) else {
            return true;
        };
        let hay = if f.contains('/') {
            rel.to_lowercase()
        } else {
            rel.rsplit('/').next().unwrap_or(rel).to_lowercase()
        };
        hay.contains(f)
    }

    pub fn selected(&self) -> Option<&Node<D>> {
        self.state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|r| self.nodes.get(r))
    }

    pub fn move_up(&mut self) -> bool {
        let i = match self.state.selected() {
            Some(i) if i > 0 => i - 1,
            _ => return false,
        };
        self.state.select(Some(i));
        true
    }

    pub fn move_down(&mut self) -> bool {
        let i = match self.state.selected() {
            Some(i) if i + 1 < self.visible.len() => i + 1,
            None if !self.visible.is_empty() => 0,
            _ => return false,
        };
        self.state.select(Some(i));
        true
    }

    pub fn toggle(&mut self) -> bool {
        let Some(rel) = self
            .state
            .selected()
            .and_then(|i| self.visible.get(i))
            .cloned()
        else {
            return false;
        };
        let Some(node) = self.nodes.get(&rel) else {
            return false;
        };
        if !node.is_dir {
            return false;
        }

        let now_expanded = !node.expanded;
        if let Some(n) = self.nodes.get_mut(&rel) {
            n.expanded = now_expanded;
        }

        // 全量模式：展开时才读目录（懒加载，避免一次遍历整个仓库）
        let need_load =
            now_expanded && self.mode == TreeMode::Lazy && !self.loaded_dirs.contains(&rel);

        self.rebuild_visible();
        need_load
    }

    pub fn request_children(&self, rel: &str) -> Option<LoadRequest> {
        let node = self.nodes.get(rel).filter(|node| node.is_dir)?;
        Some(LoadRequest {
            rel: rel.into(),
            path: node.abs.clone(),
            revision: self.revision,
        })
    }

    /// 回填成功返回 true；目录已消失或请求过期返回 false，不复活旧节点。
    pub fn apply_children(
        &mut self,
        request: &LoadRequest,
        children: Vec<ChildEntry<D>>,
    ) -> io::Result<bool> {
        let applied = self.apply_children_raw(request, children)?;
        if applied {
            self.rebuild_visible();
        }
        Ok(applied)
    }

    fn apply_children_raw(
        &mut self,
        request: &LoadRequest,
        children: Vec<ChildEntry<D>>,
    ) -> io::Result<bool> {
        let Some(parent) = self.nodes.get(&request.rel) else {
            return Ok(false);
        };
        if request.revision != self.revision || parent.abs != request.path || !parent.is_dir {
            return Ok(false);
        }
        // 先验证整批结果，避免错误文件名导致部分回填或越过根目录。
        for child in &children {
            let mut parts = Path::new(&child.name).components();
            if !matches!(parts.next(), Some(Component::Normal(_)))
                || parts.next().is_some()
                || child.name.contains('/')
                || child.name.is_empty()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "子项必须是单个普通文件名",
                ));
            }
        }
        let depth = parent.depth + 1;
        let abs = parent.abs.clone();
        self.presentation = None;
        for child in children {
            let rel = if request.rel.is_empty() {
                child.name.clone()
            } else {
                format!("{}/{}", request.rel, child.name)
            };
            if !self.nodes.contains_key(&rel) {
                self.nodes.insert(
                    rel.clone(),
                    Node {
                        name: child.name.clone(),
                        rel: rel.clone(),
                        abs: abs.join(&child.name),
                        is_dir: child.is_dir,
                        data: child.data,
                        depth,
                        expanded: false,
                        children: Vec::new(),
                    },
                );
                if let Some(parent) = self.nodes.get_mut(&request.rel) {
                    parent.children.push(rel);
                }
            }
        }
        self.loaded_dirs.insert(request.rel.clone());
        let mut children = self.nodes[&request.rel].children.clone();
        children.sort_by_cached_key(|path| {
            let node = &self.nodes[path];
            (!node.is_dir, node.name.to_lowercase(), node.name.clone())
        });
        if let Some(parent) = self.nodes.get_mut(&request.rel) {
            parent.children = children;
        }
        Ok(true)
    }

    pub fn load_dir(
        &mut self,
        rel: &str,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) -> io::Result<()> {
        self.load_dir_raw(rel, load)?;
        self.rebuild_visible();
        Ok(())
    }

    fn load_dir_raw(
        &mut self,
        rel: &str,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) -> io::Result<()> {
        let Some(request) = self.request_children(rel) else {
            return Ok(());
        };
        let children = load(request.path())?;
        self.apply_children_raw(&request, children)?;
        Ok(())
    }

    pub fn ensure_loaded(
        &mut self,
        max_depth: usize,
        max_nodes: usize,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) {
        if self.mode != TreeMode::Lazy {
            return;
        }
        self.search_incomplete = false;
        let mut queue = vec![String::new()];
        while let Some(rel) = queue.pop() {
            if self.nodes.len() > max_nodes {
                self.search_incomplete = true;
                break;
            }
            let (depth, loaded, is_dir) = match self.nodes.get(&rel) {
                Some(n) => (n.depth, self.loaded_dirs.contains(&rel), n.is_dir),
                None => continue,
            };
            if !is_dir {
                continue;
            }
            if depth >= max_depth && !loaded {
                self.search_incomplete = true;
                continue;
            }
            if !loaded && self.load_dir_raw(&rel, load).is_err() {
                self.search_incomplete = true;
                continue;
            }
            if let Some(node) = self.nodes.get(&rel) {
                queue.extend(node.children.iter().cloned());
            }
        }
    }

    pub fn set_filter_with_loader(
        &mut self,
        f: Option<String>,
        load: &mut impl FnMut(&Path) -> io::Result<Vec<ChildEntry<D>>>,
    ) {
        let has = f.as_deref().map(|s| !s.is_empty()).unwrap_or(false);
        self.filter = f.map(|s| s.to_lowercase());

        if has {
            // 第一次搜索时才铺开：全量模式下未展开的目录还没加载过子节点，
            // 不加载就搜不到里面的文件。铺开一次够了，之后增量搜索不用重复。
            if !self.search_loaded {
                self.ensure_loaded(4, 5000, load);
                self.search_loaded = true;
            }
        }
        // ⚠️ 不要再全展开节点了：那会让搜索结果变成一整棵平铺的树。
        //    collect_matched 已经保证命中项及其祖先可见。
        self.rebuild_visible();
    }

    /// 只在已知节点内筛选；需要搜索未加载子项时调用 set_filter_with_loader。
    pub fn set_filter(&mut self, filter: Option<String>) {
        self.filter = filter.map(|value| value.to_lowercase());
        self.rebuild_visible();
    }

    pub fn filter(&self) -> Option<&String> {
        self.filter.as_ref()
    }

    fn render_rows(
        &self,
        palette: TreeStyle,
        width: usize,
        show_guides: bool,
    ) -> (Vec<ListItem<'static>>, Vec<RowHitColumns>) {
        let counts = self.directory_counts();
        let rows: Vec<_> = self
            .visible
            .iter()
            .filter_map(|rel| self.nodes.get(rel).map(|node| (rel, node)))
            .map(|(rel, node)| {
                let (label, depth) = self
                    .compact_rows
                    .get(rel)
                    .map(|(label, depth)| (label.as_str(), *depth))
                    // 搜索结果保留祖先链；路径深度不受磁盘加载顺序影响。
                    .unwrap_or((
                        &node.name,
                        node.rel.bytes().filter(|byte| *byte == b'/').count(),
                    ));
                (rel, node, label, depth)
            })
            .collect();
        let depths: Vec<_> = rows.iter().map(|row| row.3).collect();
        let prefixes = tree_prefixes(&depths, show_guides);
        rows.into_iter()
            .zip(prefixes)
            .map(|((rel, node, label, _), indent)| {
                let decoration = node.data.decoration(node.is_dir);
                let (mark, name) = if node.is_dir {
                    (if node.expanded { "▾ " } else { "▸ " }, format!("{label}/"))
                } else {
                    ("  ", label.to_string())
                };
                let (selected, total) = counts.get(rel).copied().unwrap_or_default();
                let checkbox = if node.is_dir && total > 0 {
                    match selected {
                        0 => Span::styled("[ ] ", palette.unchecked),
                        n if n == total => Span::styled("[x] ", palette.checked),
                        _ => Span::styled("[-] ", palette.checked),
                    }
                } else if self.is_checkable(rel) {
                    if self.checked.contains(rel) {
                        Span::styled("[x] ", palette.checked)
                    } else {
                        Span::styled("[ ] ", palette.unchecked)
                    }
                } else {
                    Span::raw("    ")
                };
                let mut suffix = Vec::new();
                if node.is_dir && total > 0 {
                    suffix.push(Span::styled(format!("  {selected}/{total}"), palette.dim));
                }
                suffix.extend(decoration.suffix);
                // 先为结构、状态及计数保留列宽，文件名独立省略，真实路径始终不变。
                let fixed = indent.width()
                    + mark.width()
                    + checkbox.width()
                    + decoration.prefix.iter().map(Span::width).sum::<usize>()
                    + suffix.iter().map(Span::width).sum::<usize>();
                let name = elide_label(&name, width.saturating_sub(fixed));
                let hit_columns = RowHitColumns {
                    arrow: SELECTION_MARKER.width() + indent.width(),
                    checkbox: SELECTION_MARKER.width() + indent.width() + mark.width(),
                    directory: node.is_dir,
                    checkable: total > 0 || self.is_checkable(rel),
                };
                let mut spans = vec![
                    Span::styled(indent, palette.dim),
                    Span::styled(mark, palette.dim),
                    checkbox,
                ];
                spans.extend(decoration.prefix);
                if let (Some(query), Some(hit)) = (&self.filter, self.filter_highlight) {
                    spans.extend(crate::text::highlight_case_insensitive(
                        &name,
                        query,
                        decoration.label_style,
                        hit,
                    ));
                } else {
                    spans.push(Span::styled(name, decoration.label_style));
                }
                spans.extend(suffix);
                (ListItem::new(Line::from(spans)), hit_columns)
            })
            .unzip()
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, view: TreeView<'_>) {
        self.rendered = None;
        let content_area = view.block.inner(area);
        let width = content_area.width;
        if self.presentation.as_ref().is_none_or(|cached| {
            cached.style != view.style
                || cached.width != width
                || cached.show_guides != view.show_guides
        }) {
            let (rows, hit_columns) = self.render_rows(
                view.style,
                usize::from(width).saturating_sub(SELECTION_MARKER.width()),
                view.show_guides,
            );
            self.presentation = Some(TreePresentation {
                hidden_checked: self.hidden_checked_count(),
                rows,
                hit_columns,
                style: view.style,
                width,
                show_guides: view.show_guides,
            });
        }
        let Some(presentation) = self.presentation.as_ref() else {
            return;
        };
        if self.visible.is_empty() {
            f.render_widget(
                Paragraph::new(view.empty_message)
                    .style(view.style.dim)
                    .block(view.block),
                area,
            );
            return;
        }
        let height = content_area.height as usize;
        let selected = self.state.selected();
        let mut offset = self
            .state
            .offset()
            .min(self.visible.len().saturating_sub(height));
        if let Some(selected) = selected {
            if selected < offset {
                offset = selected;
            } else if height > 0 && selected >= offset + height {
                offset = selected + 1 - height;
            }
        }
        *self.state.offset_mut() = offset;
        let end = (offset + height).min(presentation.rows.len());
        self.rendered = Some(RenderedTree {
            content: content_area,
            rows: self.visible[offset..end]
                .iter()
                .cloned()
                .zip(presentation.hit_columns[offset..end].iter().copied())
                .collect(),
            revision: self.revision,
        });
        let items = presentation.rows[offset..end].iter().cloned();
        let mut viewport = ListState::default();
        viewport.select(selected.map(|index| index.saturating_sub(offset)));
        let list = List::new(items)
            .highlight_symbol(Line::from(Span::styled(
                SELECTION_MARKER,
                view.cursor_style,
            )))
            .highlight_spacing(HighlightSpacing::Always)
            .block(view.block)
            .highlight_style(view.style.selected);
        f.render_stateful_widget(list, area, &mut viewport);
        if height > 0 && self.visible.len() > height {
            if let Some(scrollbar) = view.scrollbar {
                let mut state =
                    ScrollbarState::new(self.visible.len()).position(selected.unwrap_or(0));
                f.render_stateful_widget(scrollbar, area, &mut state);
            }
        }
    }

    pub fn visible_paths(&self) -> &[String] {
        &self.visible
    }

    /// 只命中最近绘制的有效投影；状态失效后等待下一帧，不能用旧行号作用于新树。
    pub fn hit_test(&self, x: u16, y: u16) -> Option<TreeHit> {
        let rendered = self.rendered.as_ref()?;
        if rendered.revision != self.revision || !rendered.content.contains((x, y).into()) {
            return None;
        }
        let (path, columns) = rendered.rows.get(usize::from(y - rendered.content.y))?;
        let x = usize::from(x - rendered.content.x);
        let part = if columns.directory && (columns.arrow..columns.arrow + 2).contains(&x) {
            TreeHitPart::Expand
        } else if columns.checkable && (columns.checkbox..columns.checkbox + 3).contains(&x) {
            TreeHitPart::Check
        } else {
            TreeHitPart::Row
        };
        Some(TreeHit {
            path: path.clone(),
            part,
        })
    }
    pub fn node(&self, rel: &str) -> Option<&Node<D>> {
        self.nodes.get(rel)
    }
    pub fn selected_index(&self) -> Option<usize> {
        self.state.selected()
    }
    pub fn viewport_offset(&self) -> usize {
        self.state.offset()
    }
    pub fn set_viewport_offset(&mut self, offset: usize) {
        *self.state.offset_mut() = offset.min(self.visible.len().saturating_sub(1));
    }
    pub fn search_incomplete(&self) -> bool {
        self.search_incomplete
    }
    pub fn select_path(&mut self, rel: &str) -> bool {
        let Some(index) = self.visible.iter().position(|path| path == rel) else {
            return false;
        };
        self.state.select(Some(index));
        true
    }
    pub fn set_expanded(&mut self, rel: &str, expanded: bool) -> bool {
        let Some(node) = self.nodes.get_mut(rel).filter(|node| node.is_dir) else {
            return false;
        };
        node.expanded = expanded;
        self.rebuild_visible();
        true
    }
}

/// 按可见投影确定同级最后一项；折叠和压缩目录不会产生指向隐藏行的连线。
fn tree_prefixes(depths: &[usize], show_guides: bool) -> Vec<String> {
    if !show_guides {
        return depths.iter().map(|depth| "  ".repeat(*depth)).collect();
    }
    let mut last = vec![true; depths.len()];
    let mut seen = Vec::new();
    for (index, &depth) in depths.iter().enumerate().rev() {
        seen.truncate(depth + 1);
        last[index] = !seen.get(depth).copied().unwrap_or(false);
        seen.resize(depth + 1, false);
        seen[depth] = true;
    }
    let mut ancestors = Vec::new();
    depths
        .iter()
        .enumerate()
        .map(|(index, &depth)| {
            ancestors.truncate(depth);
            let mut prefix = String::with_capacity(depth * 3);
            for &is_last in ancestors.iter().skip(1) {
                prefix.push_str(if is_last { "  " } else { "│ " });
            }
            if depth > 0 {
                prefix.push_str(if last[index] { "└─" } else { "├─" });
            }
            ancestors.push(last[index]);
            prefix
        })
        .collect()
}

/// 以完整字素和显示列宽做中间省略，保留尾部扩展名及目录斜杠。
fn elide_label(label: &str, width: usize) -> String {
    if label.width() <= width {
        return label.to_string();
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".into();
    }
    let graphemes: Vec<_> = label.graphemes(true).collect();
    let tail_limit = ((width - 1) / 3).max(4).min(width - 1);
    let mut tail_width = 0;
    let mut tail_count = 0;
    for part in graphemes.iter().rev() {
        let part_width = part.width();
        if tail_width + part_width > tail_limit {
            break;
        }
        tail_width += part_width;
        tail_count += 1;
    }
    let head_limit = width - 1 - tail_width;
    let mut head_width = 0;
    let mut head = String::new();
    for part in graphemes.iter().take(graphemes.len() - tail_count) {
        let part_width = part.width();
        if head_width + part_width > head_limit {
            break;
        }
        head.push_str(part);
        head_width += part_width;
    }
    head.push('…');
    for part in &graphemes[graphemes.len() - tail_count..] {
        head.push_str(part);
    }
    head
}
