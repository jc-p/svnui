//! 冲突解决面板。
//!
//! ## 为什么值得单独做
//!
//! 冲突是 SVN 最痛的操作。命令行下你要：
//! 找到冲突文件 → 打开看 `<<<<<<<` 标记 → 决定留哪份 →
//! 敲 `svn resolve --accept=xxx` → 再确认。
//!
//! 参数还记不住（`mine-full` / `theirs-full` / `working` 到底哪个是哪个）。
//! 这里把三份内容并排放，选一个按数字键就完事。
//!
//! ## 三路内容从哪来
//!
//! `svn` 冲突后在工作副本里生成 `f.mine` / `f.rOLD` / `f.rNEW`，
//! 直接用它们，比 `svn cat` 再算一遍准确（见 `client::conflict_versions`）。

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Borders, List, ListItem, ListState, Paragraph},
    Frame,
};

use crate::tui::{icons, theme};

/// 正在看哪一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Mine,
    Theirs,
    Working,
}

impl Side {
    const ALL: [Self; 3] = [Self::Mine, Self::Theirs, Self::Working];

    fn index(self) -> usize {
        match self {
            Self::Mine => 0,
            Self::Theirs => 1,
            Self::Working => 2,
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Mine => "1 当前 · 本地改动",
            Self::Theirs => "2 传入 · 服务器",
            Self::Working => "3 工作文件 · 带标记",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Side::Mine => "我的（本地改动）",
            Side::Theirs => "服务器的（远端最新）",
            Side::Working => "当前文件（带冲突标记）",
        }
    }

    fn next(self) -> Self {
        match self {
            Side::Mine => Side::Theirs,
            Side::Theirs => Side::Working,
            Side::Working => Side::Mine,
        }
    }
}

/// `svn resolve --accept=` 的策略。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Strategy {
    /// `mine-full`：完全用我的，丢弃服务器的改动。
    MineFull,
    /// `theirs-full`：完全用服务器的，丢弃我的改动。
    TheirsFull,
    /// `working`：保留当前文件内容（通常是手动编辑后标记已解决）。
    Working,
}

impl Strategy {
    pub fn arg(self) -> &'static str {
        match self {
            Strategy::MineFull => "mine-full",
            Strategy::TheirsFull => "theirs-full",
            Strategy::Working => "working",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Strategy::MineFull => "用我的",
            Strategy::TheirsFull => "用服务器的",
            Strategy::Working => "保留当前文件",
        }
    }

    /// 这个策略会丢什么。确认前必须说清楚。
    pub fn warning(self) -> &'static str {
        match self {
            Strategy::MineFull => "服务器对这部分的改动将被丢弃",
            Strategy::TheirsFull => "你对这部分的本地改动将被丢弃（不可恢复）",
            Strategy::Working => "按文件当前内容标记为已解决",
        }
    }
}

/// 一条冲突。
///
/// ## 为什么带 `tree`
///
/// 树冲突（`svn status` 第 7 列的 `C`）是「这个路径该存在还是该删除」
/// 起的分歧，不是内容合并问题 —— 三路对比对它毫无意义，
/// 面板必须为它换一套界面（见 `render`）。
#[derive(Debug, Clone)]
pub struct ConflictItem {
    pub path: std::path::PathBuf,
    /// 树冲突：本地删除/移动 vs 远端修改。
    pub tree: bool,
}

/// 冲突面板。
///
/// 左侧保留文件列表；宽屏并列三份已有内容，窄屏阅读所选的一份。
pub struct ConflictPanel {
    files: Vec<ConflictItem>,
    state: ListState,
    side: Side,
    /// None 表示未加载，空字符串表示已加载但文件无内容；顺序与 Side::index 一致。
    contents: [Option<String>; 3],
    scrolls: [u16; 3],
    mouse_area: Option<Rect>,
    mouse_columns: [Rect; 2],
    mouse_panes: [Rect; 3],
    mouse_bodies: [Rect; 3],
}

impl ConflictPanel {
    pub fn new(files: Vec<ConflictItem>) -> Self {
        let mut state = ListState::default();
        if !files.is_empty() {
            state.select(Some(0));
        }
        Self {
            files,
            state,
            side: Side::Working,
            contents: std::array::from_fn(|_| None),
            scrolls: [0; 3],
            mouse_area: None,
            mouse_columns: [Rect::default(); 2],
            mouse_panes: [Rect::default(); 3],
            mouse_bodies: [Rect::default(); 3],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// 相对于工作副本根的显示名。
    fn display(path: &std::path::Path, root: &std::path::Path) -> String {
        path.strip_prefix(root)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string_lossy().to_string())
    }

    pub fn move_down(&mut self) -> bool {
        let i = match self.state.selected() {
            Some(i) if i + 1 < self.files.len() => i + 1,
            Some(i) => i,
            None if !self.files.is_empty() => 0,
            None => return false,
        };
        self.select_file(i);
        true
    }

    pub fn move_up(&mut self) -> bool {
        let i = match self.state.selected() {
            Some(i) if i > 0 => i - 1,
            Some(i) => i,
            None if !self.files.is_empty() => 0,
            None => return false,
        };
        self.select_file(i);
        true
    }

    pub fn cycle_side(&mut self) {
        self.set_side(self.side.next());
    }

    pub fn set_side(&mut self, s: Side) {
        self.side = s;
        self.scrolls[s.index()] = 0;
    }

    pub fn set_content(&mut self, c: String) {
        // 兼容旧的单份加载/错误提示；不同请求的单侧结果不能拼成一个三路快照。
        self.contents = std::array::from_fn(|_| None);
        self.contents[self.side.index()] = Some(c);
        self.scrolls[self.side.index()] = 0;
    }

    /// 接收同一文件已有的三份内容；拒绝切换文件后才返回的旧结果。
    ///
    /// 宿主应直接传递 conflict_versions 的 mine/theirs/working，不再丢弃另外两份。
    pub fn set_versions(
        &mut self,
        path: &std::path::Path,
        mine: String,
        theirs: String,
        working: String,
    ) -> bool {
        if !self.selected().is_some_and(|item| item.path == path) {
            return false;
        }
        self.contents = [Some(mine), Some(theirs), Some(working)];
        self.scrolls[self.side.index()] = 0;
        true
    }

    fn select_file(&mut self, index: usize) {
        if self.state.selected() != Some(index) {
            self.contents = std::array::from_fn(|_| None);
            self.scrolls = [0; 3];
            self.mouse_panes = [Rect::default(); 3];
            self.mouse_bodies = [Rect::default(); 3];
        }
        self.state.select(Some(index));
    }

    pub fn scroll_down(&mut self, n: u16) {
        self.scrolls[self.side.index()] = self.scrolls[self.side.index()].saturating_add(n);
    }

    pub fn scroll_up(&mut self, n: u16) {
        self.scrolls[self.side.index()] = self.scrolls[self.side.index()].saturating_sub(n);
    }

    pub fn selected(&self) -> Option<&ConflictItem> {
        self.state.selected().and_then(|i| self.files.get(i))
    }

    pub fn side(&self) -> Side {
        self.side
    }

    pub(crate) fn mouse_area(&self) -> Option<Rect> {
        self.mouse_area
    }
    pub(crate) fn mouse_columns(&self) -> [Rect; 2] {
        self.mouse_columns
    }

    /// 阅读栏（含标题）的侧别；旧 mouse_columns 仍返回文件区与整个阅读区。
    pub(crate) fn side_at(&self, x: u16, y: u16) -> Option<Side> {
        Side::ALL
            .into_iter()
            .find(|side| self.mouse_panes[side.index()].contains((x, y).into()))
    }

    /// 鼠标切换阅读侧时保留各栏位置，不触发重新加载或解决动作。
    pub(crate) fn focus_at(&mut self, x: u16, y: u16) -> bool {
        let Some(side) = self.side_at(x, y) else {
            return false;
        };
        self.side = side;
        true
    }

    /// 只滚动指针下的正文，正数向下；不改变文件选择或键盘当前侧。
    pub(crate) fn scroll_at(&mut self, x: u16, y: u16, lines: i16) -> bool {
        let Some(side) = Side::ALL
            .into_iter()
            .find(|side| self.mouse_bodies[side.index()].contains((x, y).into()))
        else {
            return false;
        };
        let scroll = &mut self.scrolls[side.index()];
        *scroll = if lines >= 0 {
            scroll.saturating_add(lines as u16)
        } else {
            scroll.saturating_sub(lines.unsigned_abs())
        };
        true
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, root: &std::path::Path) {
        let pop = theme::centered(area, 85, 85, 40, 10);
        self.mouse_area = Some(pop);
        theme::clear_popup(f, pop);

        let n = self.files.len();
        let block = theme::block()
            .borders(Borders::ALL)
            .title(Line::from(Span::styled(
                format!(" {} 解决冲突（{} 个） ", icons::WARNING, n),
                theme::Theme::danger_bold(),
            )))
            // 返回入口独占外层底边，避免被窄阅读栏的操作提示截掉。
            .title_bottom(
                Line::from(Span::styled(" Esc 返回 ", theme::Theme::dim()))
                    .alignment(Alignment::Right),
            )
            // 边框只上色不加粗：加粗会把整圈圆角线糊成一坨，
            // 危险感由标题的加粗红字承担就够了。
            .border_style(theme::Theme::danger());

        let inner = block.inner(pop);
        f.render_widget(block, pop);

        let is_tree = self.selected().is_some_and(|item| item.tree);
        // 左侧留 24 列，每份内容至少 32 列；缺少任一份时继续走原单份阅读路径。
        let three_way = !is_tree
            && inner.width >= 120
            && inner.height >= 8
            && self.contents.iter().all(Option::is_some);
        let widths = if three_way {
            [Constraint::Length(24), Constraint::Min(0)]
        } else {
            [Constraint::Percentage(32), Constraint::Percentage(68)]
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(widths)
            .split(inner);
        self.mouse_columns = [cols[0], cols[1]];
        self.mouse_panes = [Rect::default(); 3];
        self.mouse_bodies = [Rect::default(); 3];

        // ── 左：文件列表 ──
        let items: Vec<ListItem> = self
            .files
            .iter()
            .map(|it| {
                ListItem::new(Line::from(Span::raw(format!(
                    " {}",
                    theme::fit(&Self::display(&it.path, root), cols[0].width.saturating_sub(3) as usize)
                ))))
            })
            .collect();
        f.render_stateful_widget(
            List::new(items)
                .block(theme::block().borders(Borders::ALL).title(" 冲突文件 "))
                .highlight_style(theme::Theme::selected()),
            cols[0],
            &mut self.state,
        );

        // ── 右：内容区 ──
        //
        // 树冲突不显示三路对比：它不是内容分歧，三份内容对「去留」
        // 没有任何帮助，硬给反而让人以为要在这里选一份。
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1)])
            .split(cols[1]);

        if is_tree {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " 树冲突 · 无需三路对比 ",
                    theme::Theme::danger_bold(),
                ))),
                rows[0],
            );
            f.render_widget(
                Paragraph::new(tree_conflict_body()).scroll((self.scrolls[self.side.index()], 0)),
                rows[1],
            );
            self.mouse_bodies[self.side.index()] = rows[1];
        } else if three_way {
            f.render_widget(
                Paragraph::new(theme::fit(
                    " 1/2/3 或 Tab 选择阅读侧 · 三份内容只读对比",
                    rows[0].width as usize,
                ))
                .style(theme::Theme::dim()),
                rows[0],
            );
            let panes = Layout::horizontal([
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
            ])
            .split(rows[1]);
            for (side, pane) in Side::ALL.into_iter().zip(panes.iter().copied()) {
                let focused = self.side == side;
                let block = theme::block()
                    .borders(Borders::ALL)
                    .title(theme::focus_title(
                        theme::fit(side.heading(), pane.width.saturating_sub(6) as usize),
                        focused,
                    ))
                    .border_style(if focused {
                        theme::Theme::border_active()
                    } else {
                        theme::Theme::border()
                    });
                let body = block.inner(pane);
                f.render_widget(block, pane);
                self.mouse_panes[side.index()] = pane;
                self.mouse_bodies[side.index()] = body;
                f.render_widget(
                    Paragraph::new(content_lines(
                        self.contents[side.index()].as_deref(),
                        body.width,
                    ))
                    .scroll((self.scrolls[side.index()], 0)),
                    body,
                );
            }
        } else {
            // 三个页签：当前的高亮
            let tabs = ["1 我的", "2 服务器的", "3 当前文件"];
            let active = self.side.index();
            let spans: Vec<Span> = tabs
                .iter()
                .enumerate()
                .flat_map(|(i, t)| {
                    let style = if i == active {
                        theme::Theme::hotkey()
                    } else {
                        theme::Theme::dim()
                    };
                    [
                        Span::styled(format!(" {t} "), style),
                        Span::raw(" "),
                    ]
                })
                .collect();
            f.render_widget(Paragraph::new(Line::from(spans)), rows[0]);

            self.mouse_panes[active] = rows[1];
            self.mouse_bodies[active] = rows[1];
            f.render_widget(
                Paragraph::new(content_lines(self.contents[active].as_deref(), rows[1].width))
                    .scroll((self.scrolls[active], 0)),
                rows[1],
            );
        }

        let keys = if is_tree {
            Line::from(vec![
                Span::styled(" j/k ", theme::Theme::dim()),
                Span::styled("选文件  ", theme::Theme::dim()),
                Span::styled("Enter ", theme::Theme::hotkey()),
                Span::styled("保留现状（推荐）  ", theme::Theme::dim()),
                Span::styled("r ", theme::Theme::hotkey()),
                Span::styled("恢复服务器版本  ", theme::Theme::dim()),
                Span::styled("m ", theme::Theme::hotkey()),
                Span::styled("坚持我的删除  ", theme::Theme::dim()),
                Span::styled("Esc ", theme::Theme::dim()),
                Span::styled("返回", theme::Theme::dim()),
            ])
        } else {
            Line::from(vec![
                Span::styled(" j/k ", theme::Theme::dim()),
                Span::styled("选文件  ", theme::Theme::dim()),
                Span::styled("1/2/3 ", theme::Theme::dim()),
                Span::styled("仅切换预览  ", theme::Theme::dim()),
                Span::styled("m ", theme::Theme::hotkey()),
                Span::styled("用我的  ", theme::Theme::dim()),
                Span::styled("t ", theme::Theme::hotkey()),
                Span::styled("用服务器的  ", theme::Theme::dim()),
                Span::styled("Enter ", theme::Theme::hotkey()),
                Span::styled("保留当前  ", theme::Theme::dim()),
                Span::styled("Esc ", theme::Theme::dim()),
                Span::styled("返回", theme::Theme::dim()),
            ])
        };
        let keys = if keys.width() > rows[2].width as usize {
            // 窄屏先保留阅读侧切换与主要解决入口；原有键位和确认行为仍由宿主处理。
            if is_tree {
                Line::from(vec![
                    Span::styled("Enter ", theme::Theme::hotkey()),
                    Span::styled("保留现状", theme::Theme::dim()),
                ])
            } else if rows[2].width >= 25 {
                Line::from(vec![
                    Span::styled("1/2/3 预览 ", theme::Theme::dim()),
                    Span::styled("Enter ", theme::Theme::hotkey()),
                    Span::styled("保留当前", theme::Theme::dim()),
                ])
            } else {
                Line::from(vec![
                    Span::styled("1/2/3 ", theme::Theme::dim()),
                    Span::styled("Enter", theme::Theme::hotkey()),
                    Span::styled("保留", theme::Theme::dim()),
                ])
            }
        } else {
            keys
        };
        f.render_widget(Paragraph::new(keys).alignment(Alignment::Left), rows[2]);
    }
}

/// 原内容只用于读取；按显示列宽省略渲染副本，冲突标记继续按原文决定身份色。
fn content_lines(content: Option<&str>, width: u16) -> Vec<Line<'static>> {
    match content {
        None => vec![Line::from(Span::styled(
            theme::fit("（内容尚未加载）", width as usize),
            theme::Theme::dim(),
        ))],
        Some("") => vec![Line::from(Span::styled(
            theme::fit("（无内容：文件已被删除或移动，或不是文本）", width as usize),
            theme::Theme::dim(),
        ))],
        Some(text) => text
            .lines()
            .take(2000)
            .map(|text| {
                let mut line = colorize(text);
                line.spans[0].content = theme::fit(text, width as usize).into();
                line
            })
            .collect(),
    }
}

/// 树冲突的说明区。
///
/// 树冲突常见于：本地 `mv` 改名，而服务器上原文件同时被改了。
/// 它没有可合并的内容，三份对比毫无意义，所以这里直接把
///「怎么选、选了会怎样」写清楚 —— 而不是让人在三栏里瞎按。
fn tree_conflict_body() -> Vec<Line<'static>> {
    let key = theme::Theme::hotkey();
    let bold = Style::default().add_modifier(Modifier::BOLD);
    vec![
        Line::from(Span::styled(
            "这是一个树冲突（T）",
            theme::Theme::danger_bold(),
        )),
        Line::from(""),
        Line::from("你本地删除或移动了这个路径，而服务器上它同时被修改了。"),
        Line::from("SVN 无法判断该听谁的 —— 这不是内容分歧，"),
        Line::from("所以「我的 / 服务器的 / 当前文件」三路对比在这里没有意义。"),
        Line::from(""),
        Line::from(Span::styled("处理方式（三选一）：", bold)),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Enter  ", key),
            Span::raw("保留现状（推荐）：按磁盘现在的样子标记为已解决"),
        ]),
        Line::from("          改名后的新文件保留，旧名字从版本控制里去掉"),
        Line::from(vec![
            Span::styled("  r      ", key),
            Span::raw("恢复服务器版本：放弃本地的删除/移动"),
        ]),
        Line::from(vec![
            Span::styled("  m      ", key),
            Span::raw("坚持我的删除：服务器对它的改动一并丢弃"),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "⚠ 树冲突没有「合并」这回事，选完即定。",
            theme::Theme::dim(),
        )),
        Line::from(Span::styled(
            "  想保留改名历史请用 svn mv —— delete + add 会断掉历史。",
            theme::Theme::dim(),
        )),
    ]
}

/// 冲突标记着色。
///
/// 两侧用成对的 `danger_bold()` / `conflict_theirs()`：三路对比翻页后
/// 靠位置记哪边是谁很容易搞反，颜色必须自带身份。
fn colorize(l: &str) -> Line<'static> {
    let style = if l.starts_with("<<<<<<<") {
        theme::Theme::danger_bold()
    } else if l.starts_with("=======") {
        theme::Theme::hotkey()
    } else if l.starts_with(">>>>>>>") {
        theme::Theme::conflict_theirs()
    } else {
        // ⚠️ 不能借 `status_bar()`：那是"黑字青底"的顶栏样式，
        //    铺在正文上会把整块冲突内容刷成一片青。正文就用正文色。
        theme::Theme::text()
    };
    Line::from(Span::styled(l.to_string(), style))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};
    use std::path::Path;

    fn sample_panel(tree: bool) -> ConflictPanel {
        ConflictPanel::new(vec![ConflictItem {
            path: "/wc/冲突文件.rs".into(),
            tree,
        }])
    }

    fn load(panel: &mut ConflictPanel) {
        let path = panel.selected().unwrap().path.clone();
        assert!(panel.set_versions(
            &path,
            "local_only".into(),
            "incoming_only".into(),
            "working_only".into()
        ));
    }

    fn draw(panel: &mut ConflictPanel, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| panel.render(f, f.area(), Path::new("/wc")))
            .unwrap()
            .buffer
            .clone()
    }

    fn text(buffer: &Buffer, area: Rect) -> String {
        let mut text = String::new();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn wide_layout_reads_three_versions_and_identifies_each_side() {
        let mut panel = sample_panel(false);
        load(&mut panel);
        let buffer = draw(&mut panel, 180, 32);
        for (side, expected) in
            Side::ALL
                .into_iter()
                .zip(["local_only", "incoming_only", "working_only"])
        {
            let pane = panel.mouse_panes[side.index()];
            assert!(pane.width >= 32);
            assert!(text(&buffer, pane).contains(expected));
            assert_eq!(panel.side_at(pane.x, pane.y), Some(side));
            let title = text(&buffer, Rect::new(pane.x, pane.y, pane.width, 1)).replace(' ', "");
            let expected_label = match side {
                Side::Mine => "当前·本地改动",
                Side::Theirs => "传入·服务器",
                Side::Working => "工作文件·带标记",
            };
            assert!(title.contains(expected_label), "{title}");
            assert!(title.contains(if side == panel.side() { '●' } else { '○' }));
        }
        assert!(panel
            .mouse_panes
            .windows(2)
            .all(|pair| pair[0].right() <= pair[1].left()));
        assert_eq!(panel.side(), Side::Working);
        if ratatui_themekit::no_color_active() {
            assert!(buffer
                .content
                .iter()
                .all(|cell| cell.fg == ratatui::style::Color::Reset
                    && cell.bg == ratatui::style::Color::Reset));
        }
    }

    #[test]
    fn narrow_layout_keeps_single_side_switching_and_legacy_content_loading() {
        let mut panel = sample_panel(false);
        load(&mut panel);
        let buffer = draw(&mut panel, 100, 24);
        let screen = text(&buffer, buffer.area);
        assert!(screen.contains("working_only"));
        assert!(!screen.contains("local_only"));
        assert!(!screen.contains("incoming_only"));
        assert_eq!(
            panel
                .mouse_panes
                .iter()
                .filter(|pane| !pane.is_empty())
                .count(),
            1
        );
        panel.cycle_side();
        let buffer = draw(&mut panel, 100, 24);
        assert_eq!(panel.side(), Side::Mine);
        assert!(text(&buffer, buffer.area).contains("local_only"));
        panel.set_side(Side::Theirs);
        panel.set_content("legacy_incoming".into());
        let buffer = draw(&mut panel, 180, 24);
        assert!(text(&buffer, panel.mouse_bodies[Side::Theirs.index()]).contains("legacy_incoming"));

        let mut legacy = sample_panel(false);
        legacy.set_content("legacy_working".into());
        let buffer = draw(&mut legacy, 180, 24);
        assert_eq!(
            legacy
                .mouse_panes
                .iter()
                .filter(|pane| !pane.is_empty())
                .count(),
            1
        );
        assert!(text(&buffer, buffer.area).contains("legacy_working"));
    }

    #[test]
    fn pointer_scroll_is_independent_and_resize_discards_old_pane_geometry() {
        let mut panel = sample_panel(false);
        let content = |prefix| {
            (0..60)
                .map(|i| format!("{prefix}_{i:02}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(panel.set_versions(
            Path::new("/wc/冲突文件.rs"),
            content("local"),
            content("incoming"),
            content("working")
        ));
        draw(&mut panel, 180, 24);
        let mine = panel.mouse_bodies[Side::Mine.index()];
        let old_working = panel.mouse_bodies[Side::Working.index()];
        assert!(panel.scroll_at(mine.x, mine.y, 3));
        assert_eq!(panel.side(), Side::Working);
        panel.scroll_down(2);
        let buffer = draw(&mut panel, 180, 24);
        let local = text(&buffer, panel.mouse_bodies[0]);
        assert!(local.contains("local_03"));
        assert!(!local.contains("local_00"));
        assert!(text(&buffer, panel.mouse_bodies[1]).contains("incoming_00"));
        assert!(text(&buffer, panel.mouse_bodies[2]).contains("working_02"));
        assert!(panel.focus_at(mine.x, mine.y));
        assert_eq!(panel.side(), Side::Mine);
        assert_eq!(panel.scrolls, [3, 0, 2]);
        assert_eq!(panel.selected().unwrap().path, Path::new("/wc/冲突文件.rs"));
        assert!(!panel.scroll_at(panel.mouse_columns[0].x, panel.mouse_columns[0].y, 3));
        assert!(panel.scroll_at(mine.x, mine.y, -100));
        assert_eq!(panel.scrolls, [0, 0, 2]);
        draw(&mut panel, 100, 24);
        assert_eq!(panel.side_at(old_working.x, old_working.y), None);
        assert!(!panel.scroll_at(old_working.x, old_working.y, 3));
    }

    #[test]
    fn selecting_another_file_clears_previews_and_rejects_old_results() {
        let mut panel = ConflictPanel::new(vec![
            ConflictItem {
                path: "/wc/冲突文件.rs".into(),
                tree: false,
            },
            ConflictItem {
                path: "/wc/second.rs".into(),
                tree: false,
            },
        ]);
        load(&mut panel);
        draw(&mut panel, 180, 24);
        assert!(panel.move_down());
        assert!(!panel.set_versions(
            Path::new("/wc/冲突文件.rs"),
            "old".into(),
            "old".into(),
            "old".into()
        ));
        let buffer = draw(&mut panel, 180, 24);
        assert!(!text(&buffer, buffer.area).contains("local_only"));
        assert!(panel.contents.iter().all(Option::is_none));
        assert_eq!(panel.scrolls, [0; 3]);
        assert_eq!(panel.side(), Side::Working);
    }

    #[test]
    fn tree_conflict_keeps_its_dedicated_explanation_even_with_loaded_versions() {
        let mut panel = sample_panel(true);
        load(&mut panel);
        let buffer = draw(&mut panel, 180, 32);
        let screen = text(&buffer, buffer.area).replace(' ', "");
        assert!(screen.contains("树冲突·无需三路对比"));
        assert!(!screen.contains("local_only"));
        assert!(!screen.contains("working_only"));
        assert!(panel.mouse_panes.iter().all(|pane| pane.is_empty()));
        let body = panel.mouse_bodies[Side::Working.index()];
        assert!(panel.scroll_at(body.x, body.y, 2));
        assert_eq!(panel.scrolls[2], 2);
    }

    #[test]
    fn narrow_footer_keeps_return_and_core_conflict_hints_visible() {
        for width in [24, 44, 64, 100] {
            for tree in [false, true] {
                let mut panel = sample_panel(tree);
                load(&mut panel);
                let buffer = draw(&mut panel, width, 26);
                let pop = panel.mouse_area().unwrap();
                let bottom = Rect::new(pop.x, pop.bottom() - 1, pop.width, 1);
                assert!(text(&buffer, bottom).replace(' ', "").contains("Esc返回"));
                let reading = panel.mouse_columns()[1];
                let footer = Rect::new(reading.x, reading.bottom() - 1, reading.width, 1);
                let hints = text(&buffer, footer).replace(' ', "");
                assert!(hints.contains("Enter保留"), "width={width}, tree={tree}: {hints}");
                if tree {
                    assert!(hints.contains("保留现状"), "{hints}");
                } else {
                    assert!(hints.contains("1/2/3"), "{hints}");
                    if width >= 44 {
                        assert!(hints.contains("保留当前"), "{hints}");
                    }
                }
            }
        }
    }

    #[test]
    fn clipping_uses_display_columns_and_preserves_original_conflict_markers() {
        let original = format!("<<<<<<< {}", "中文内容".repeat(30));
        let lines = content_lines(Some(&original), 14);
        assert!(lines.iter().all(|line| line.width() <= 14));
        assert_eq!(lines[0].spans[0].style, theme::Theme::danger_bold());
        assert!(lines[0].spans[0].content.ends_with('…'));
        assert!(original.contains("中文内容中文内容"));
        let mut panel = ConflictPanel::new(vec![ConflictItem {
            path: format!("/wc/{}.rs", "中文文件".repeat(20)).into(),
            tree: false,
        }]);
        let path = panel.selected().unwrap().path.clone();
        panel.set_versions(&path, original.clone(), original.clone(), original.clone());
        let buffer = draw(&mut panel, 150, 24);
        assert!(text(&buffer, panel.mouse_columns[0]).contains('…'));
        assert!(Side::ALL
            .into_iter()
            .all(|side| panel.contents[side.index()].as_deref() == Some(original.as_str())));
    }

    /// 三路对比翻页后靠位置记哪边是谁会搞反，两个标记必须自带身份。
    #[test]
    fn conflict_markers_carry_which_side_they_are() {
        let style_of = |line: &str| colorize(line).spans[0].style;
        let mine = style_of("<<<<<<< .mine");
        let theirs = style_of(">>>>>>> .r10");
        assert_eq!(mine, theme::Theme::danger_bold());
        assert_eq!(theirs, theme::Theme::conflict_theirs());
        assert_ne!(mine, theirs, "无色模式也必须能区分冲突两侧");
        assert_eq!(style_of("======="), theme::Theme::hotkey());
    }

    /// 正文不能带底色：一整片青底会把内容压得读不出来。
    #[test]
    fn conflict_body_has_no_background() {
        let style = colorize("fn main() {}").spans[0].style;
        assert_eq!(style.bg, None);
        assert_eq!(style.fg, theme::Theme::text().fg);
    }
}
