//! 项目切换面板（`Ctrl+P`）。
//!
//! 列出这台机器上已知的工作副本，选中直接切过去 ——
//! 换项目不用再"另开终端、cd、再敲一次"。
//!
//! # 为什么必须在打开时是瞬时的
//!
//! 这个面板的存在理由是**省时间**。它一旦要跑 `svn status` 或联网，
//! 就退化成"另一个要等的东西"，用户宁可继续开新终端。
//! 所以这里展示的一切都来自内存和几个 `stat`：
//! 项目清单由 `projects::list` 从配置和缓存目录读出，
//! 守护进程状态只是看一眼 pid 文件在不在。

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};

use crate::tui::{icons, theme};
use crate::tui::search_bar::{SearchBar, SearchLayout};

/// 面板想让外层做什么。
pub enum ProjectsAction {
    /// 只重绘。
    None,
    /// 切到这个工作副本。
    Open(PathBuf),
    /// 关闭面板。
    Close,
    /// 打开检出界面（选中了"检出新工作副本"）。
    Checkout,
}

/// 列表里的一行。`None` 是末尾那条"检出新工作副本"。
type Row = Option<usize>;

pub struct ProjectsPanel {
    all: Vec<crate::projects::Project>,
    /// 当前所在的仓库。按 `Ctrl+P` 直接高亮它 ——
    /// 最常见的用法是"从这一个切到旁边那个"，每次都从头找太烦。
    current: Option<PathBuf>,
    /// 过滤后的行。
    rows: Vec<Row>,
    state: ListState,
    query: String,
    searching: bool,
    notice: Option<String>,
    mouse_list: Rect,
    search_layout: SearchLayout,
}

impl ProjectsPanel {
    pub fn new(all: Vec<crate::projects::Project>, current: Option<PathBuf>) -> Self {
        let mut p = Self {
            all,
            current,
            rows: Vec::new(),
            state: ListState::default(),
            query: String::new(),
            searching: false,
            notice: None,
            mouse_list: Rect::default(),
            search_layout: SearchLayout::default(),
        };
        p.refilter();
        // 一打开就落在当前项目上，而不是第一行。
        if let Some(c) = &p.current {
            if let Some(i) = p.all.iter().position(|x| &x.path == c) {
                if let Some(pos) = p.rows.iter().position(|r| *r == Some(i)) {
                    p.state.select(Some(pos));
                }
            }
        }
        p
    }

    /// 这是当前所在的仓库吗。
    fn is_current(&self, p: &crate::projects::Project) -> bool {
        self.current.as_deref() == Some(p.path.as_path())
    }

    pub fn set_notice(&mut self, msg: String) {
        self.notice = Some(msg);
    }

    /// 重新按当前过滤条件算可见行，并保住选中位置。
    fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        let hits: Vec<usize> = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.path.display().to_string().to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();

        // 过滤时把"检出"这一项放在最后：它是兜底动作，不该混在项目里。
        let mut rows: Vec<Row> = hits.into_iter().map(Some).collect();
        rows.push(None);

        let old = self
            .rows
            .get(self.state.selected().unwrap_or(0))
            .copied()
            .flatten();
        self.rows = rows;
        let next = match old {
            Some(idx) => self.rows.iter().position(|r| *r == Some(idx)),
            None => None,
        };
        // 原来那条 project 在新列表里没了（比如被过滤掉）就落到第一行，
        // 列表整个空了就什么都不选。
        let sel = next.or(if self.rows.is_empty() { None } else { Some(0) });
        self.state.select(sel);
    }

    /// 当前选中的项目（选中的是"检出"那条则为 `None`）。
    pub fn selected(&self) -> Option<&crate::projects::Project> {
        let i = self.state.selected()?;
        self.rows.get(i).copied().flatten().map(|k| &self.all[k])
    }

    /// 正在输入过滤词吗。App 要靠它判断 `a` / `d` 是命令还是输入字符。
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// 换一份项目清单（登记/移除之后）。保留过滤词和当前项标记。
    pub fn refresh(&mut self, all: Vec<crate::projects::Project>) {
        let selected = self.selected().map(|p| p.path.clone());
        self.all = all;
        // 新清单可能排序或删行，旧索引不能再表示原来那个项目。
        self.state.select(None);
        self.refilter();
        if let Some(path) = selected {
            if let Some(pos) = self
                .rows
                .iter()
                .position(|r| r.is_some_and(|i| self.all[i].path == path))
            {
                self.state.select(Some(pos));
            }
        }
    }

    fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.state.selected().unwrap_or(0) as isize;
        let n = self.rows.len() as isize;
        let next = (cur + delta).clamp(0, n - 1) as usize;
        self.state.select(Some(next));
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ProjectsAction {
        // 搜索中：除了回车/退出，其余都当输入。
        if self.searching {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    self.searching = false;
                    if key.code == KeyCode::Esc {
                        self.query.clear();
                        self.refilter();
                    }
                    return ProjectsAction::None;
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.refilter();
                    return ProjectsAction::None;
                }
                KeyCode::Char(c) => {
                    self.query.push(c);
                    self.refilter();
                    return ProjectsAction::None;
                }
                _ => return ProjectsAction::None,
            }
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => ProjectsAction::Close,
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_by(1);
                ProjectsAction::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_by(-1);
                ProjectsAction::None
            }
            KeyCode::Char('/') => {
                self.searching = true;
                ProjectsAction::None
            }
            KeyCode::Enter => match self.selected() {
                Some(p) => ProjectsAction::Open(p.path.clone()),
                // 最后一条不是项目，是"检出新副本"。
                None => ProjectsAction::Checkout,
            },
            _ => ProjectsAction::None,
        }
    }

    pub(crate) fn mouse_list(&self) -> Rect {
        self.mouse_list
    }

    pub(crate) fn search_layout(&self) -> SearchLayout {
        self.search_layout
    }

    pub(crate) fn clear_search(&mut self) {
        self.query.clear();
        self.searching = true;
        self.refilter();
    }

    pub(crate) fn insert_search_text(&mut self, text: &str) {
        if self.searching {
            self.query.extend(text.chars().filter(|ch| !ch.is_control()));
            self.refilter();
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        self.render_with_bindings(f, area, &crate::tui::keymap::KeyMap::default());
    }

    pub(crate) fn render_with_bindings(
        &mut self,
        f: &mut Frame,
        area: Rect,
        bindings: &crate::tui::keymap::KeyMap,
    ) {
        self.mouse_list = Rect::default();
        self.search_layout = SearchLayout::default();
        theme::clear_popup(f, area);

        let n = self.all.len();
        let count = if self.query.is_empty() {
            format!(" {n} 个 ")
        } else {
            format!(" {} / {n} 个 ", self.rows.len().saturating_sub(1))
        };
        let title = format!(" {} 项目 ", icons::PROJECTS);
        let mut block = theme::block()
            .border_style(theme::Theme::border_active())
            .borders(Borders::ALL)
            .title(theme::focus_title(title.clone(), true));
        if theme::display_width(&title) + theme::display_width(&count) + 4 <= area.width as usize {
            block = block.title_top(
                Line::from(Span::styled(count, theme::Theme::dim())).alignment(Alignment::Right),
            );
        }
        let inner = block.inner(area);
        f.render_widget(block, area);

        // 完成搜索后过滤仍然生效；过滤词必须继续可见，避免把子集误认为全量。
        let show_query = self.searching || !self.query.is_empty();
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(0),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        let list_area = if show_query {
            let count = format!("{} / {n} 项", self.rows.len().saturating_sub(1));
            self.search_layout = SearchBar {
                label: "过滤项目",
                query: &self.query,
                placeholder: "项目名称或本地路径",
                count: &count,
                scope: "本机项目 · 名称 / 路径",
                hint: if self.searching {
                    "Enter 确认 · Esc 清空"
                } else {
                    "/ 修改过滤"
                },
                editing: self.searching,
            }
            .render(f, rows[1]);
            self.search_layout.body
        } else {
            rows[1]
        };
        if n == 0 {
            self.render_empty(f, list_area, bindings);
        } else {
            self.render_list(f, list_area);
        }
        self.render_hints(f, rows[2], bindings);
    }

    /// 空状态必须说清"下一步干什么" ——
    /// 只画一个空列表，用户不知道是自己还没打开过仓库，还是工具坏了。
    fn render_empty(&self, f: &mut Frame, area: Rect, bindings: &crate::tui::keymap::KeyMap) {
        let open = bindings.label_in("navigation.open", crate::tui::keymap::Context::Projects);
        let open = open.split(" / ").next().unwrap_or("未绑定");
        let checkout = format!("按 {open} 检出新工作副本");
        f.render_widget(
            theme::empty_state(
                "还没有已知的工作副本",
                &[
                    "打开过的仓库会自动记进这个列表",
                    "也可以在这里按 a 登记当前目录",
                    &checkout,
                ],
            ),
            area,
        );
    }

    fn render_list(&mut self, f: &mut Frame, area: Rect) {
        self.mouse_list = area;
        let width = area.width as usize;
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .map(|row| match row {
                None => ListItem::new(Line::from(Span::styled(
                    "  + 检出新工作副本",
                    theme::Theme::dim(),
                ))),
                Some(i) => {
                    let p = &self.all[*i];
                    let cur = self.is_current(p);
                    let mut line = Self::row_line(p, width, cur);
                    let mut spans = Vec::new();
                    for (index, span) in line.spans.into_iter().enumerate() {
                        if index == 1 || index == 2 {
                            spans.extend(tui_components::text::highlight_case_insensitive(
                                &span.content,
                                &self.query,
                                span.style,
                                theme::Theme::caution()
                                    .add_modifier(ratatui::style::Modifier::UNDERLINED),
                            ));
                        } else {
                            spans.push(span);
                        }
                    }
                    line.spans = spans;
                    ListItem::new(line)
                }
            })
            .collect();

        let list = List::new(items)
            .highlight_style(theme::Theme::selected())
            .block(Block::default().borders(Borders::NONE));
        f.render_stateful_widget(list, area, &mut self.state);
    }

    /// 一行：`◆/◇ 名称   路径   守护   状态`；当前位置与列表选中状态独立。
    fn row_line(p: &crate::projects::Project, width: usize, current: bool) -> Line<'static> {
        let (status, status_style) = if current {
            ("当前", theme::Theme::info())
        } else {
            match p.state {
                crate::projects::State::Ready => ("", theme::Theme::dim()),
                crate::projects::State::NotWorkingCopy => ("不是副本", theme::Theme::warning()),
                crate::projects::State::Missing => ("已不在", theme::Theme::danger()),
            }
        };
        let marker = theme::fit(if current { "◆ " } else { "◇ " }, width);
        // 窄屏先保住名称和状态；只有路径至少能显示八列时才分配路径列。
        let tail_w = if width >= 20 {
            3 + theme::display_width(status)
        } else {
            0
        };
        let available = width.saturating_sub(theme::display_width(&marker) + tail_w);
        let path_w = available.saturating_sub(17);
        let (name_w, path_w) = if path_w >= 8 {
            (16, path_w)
        } else {
            (available, 0)
        };
        // Rust 的字符串格式化按字符数补空格，中文名称需要按终端列宽补齐。
        let padded = |text: &str, columns: usize| {
            let fitted = theme::fit(text, columns);
            let padding = columns.saturating_sub(theme::display_width(&fitted));
            format!("{fitted}{}", " ".repeat(padding))
        };

        let mut spans = vec![
            // 当前项目的标记放在行首，窄窗口裁掉右侧状态时仍能辨认。
            Span::styled(
                marker,
                if current {
                    theme::Theme::hotkey()
                } else {
                    theme::Theme::dim()
                },
            ),
            Span::styled(padded(&p.name, name_w), theme::Theme::body()),
        ];
        if path_w > 0 {
            spans.push(Span::styled(
                format!(" {}", padded(&crate::projects::short_path(&p.path), path_w)),
                theme::Theme::dim(),
            ));
        }
        if tail_w > 0 {
            if crate::daemon::is_running(&p.path) {
                spans.push(Span::styled(" ● ", theme::Theme::success()));
            } else {
                spans.push(Span::styled("   ", theme::Theme::dim()));
            }
            spans.push(Span::styled(status, status_style));
        }
        Line::from(spans)
    }

    /// 即时反馈优先；常规提示在窄屏缩减动作，保住当前层的退出方式。
    fn render_hints(&self, f: &mut Frame, area: Rect, bindings: &crate::tui::keymap::KeyMap) {
        let line = if self.searching {
            String::new()
        } else if let Some(n) = &self.notice {
            format!(" {n}")
        } else {
            let open = bindings.label_in("navigation.open", crate::tui::keymap::Context::Projects);
            let search = bindings.label_in("search", crate::tui::keymap::Context::Projects);
            let open = open.split(" / ").next().unwrap_or("未绑定");
            let search = search.split(" / ").next().unwrap_or("未绑定");
            [
                format!(" {open} 打开 · {search} 过滤 · a 登记 · d 移除 · Esc 返回"),
                format!(" {open} 打开 · {search} 过滤 · Esc 返回"),
                format!(" {open} 打开 · Esc 返回"),
                " Esc 返回".to_owned(),
            ]
            .into_iter()
            .find(|hint| theme::display_width(hint) <= area.width as usize)
            .unwrap_or_default()
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                theme::fit(&line, area.width as usize),
                theme::Theme::dim(),
            ))),
            area,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::{Project, Source, State};
    use ratatui::{backend::TestBackend, Terminal};

    fn proj(name: &str, path: &str) -> Project {
        Project {
            path: PathBuf::from(path),
            name: name.to_string(),
            source: Source::Registered,
            state: State::Ready,
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, crossterm::event::KeyModifiers::NONE)
    }

    /// 打开时要落在**当前所在**的项目上，而不是第一行 ——
    /// 最常见的用法是"从这一个切到旁边那个"，每次从头找太烦。
    #[test]
    fn opens_on_the_project_you_are_in() {
        let p = ProjectsPanel::new(
            vec![proj("a", "/a"), proj("b", "/b"), proj("c", "/c")],
            Some(PathBuf::from("/b")),
        );
        assert_eq!(p.selected().map(|x| x.name.as_str()), Some("b"));
    }

    /// 过滤按名字或路径都行。
    #[test]
    fn filter_matches_name_or_path() {
        let mut p = ProjectsPanel::new(
            vec![proj("alpha", "/x/alpha"), proj("beta", "/y/beta")],
            None,
        );
        p.query = "beta".into();
        p.refilter();
        assert_eq!(p.selected().map(|x| x.name.as_str()), Some("beta"));

        p.query = "/x/".into();
        p.refilter();
        assert_eq!(p.selected().map(|x| x.name.as_str()), Some("alpha"));
    }

    /// "检出新工作副本"永远在最后：它是兜底动作，不该混在项目里被误选。
    #[test]
    fn checkout_row_is_always_last() {
        let mut p = ProjectsPanel::new(vec![proj("a", "/a")], None);
        assert_eq!(p.rows.len(), 2);
        assert_eq!(p.rows.last(), Some(&None));

        // 移到最后一行按 Enter，要的是检出而不是切换
        p.move_by(1);
        assert!(p.selected().is_none(), "最后一行不是项目");
        assert!(matches!(
            p.handle_key(key(KeyCode::Enter)),
            ProjectsAction::Checkout
        ));
    }

    #[test]
    fn refresh_keeps_the_same_project_after_reordering() {
        let mut p = ProjectsPanel::new(
            vec![proj("a", "/a"), proj("b", "/b")],
            Some(PathBuf::from("/b")),
        );
        p.refresh(vec![proj("b", "/b"), proj("a", "/a")]);
        assert_eq!(p.selected().unwrap().path, PathBuf::from("/b"));
        p.refresh(vec![proj("a", "/a")]);
        assert_eq!(p.selected().unwrap().path, PathBuf::from("/a"));
    }

    #[test]
    fn enter_opens_selected_and_esc_closes() {
        let mut p = ProjectsPanel::new(vec![proj("a", "/a")], None);
        assert!(matches!(
            p.handle_key(key(KeyCode::Esc)),
            ProjectsAction::Close
        ));
        match p.handle_key(key(KeyCode::Enter)) {
            ProjectsAction::Open(path) => assert_eq!(path, PathBuf::from("/a")),
            _ => panic!("Enter 应该打开选中的项目"),
        }
    }

    /// 过滤到没有命中时，剩下的只有"检出"那条 ——
    /// 不能出现空列表（选不中任何东西会表现为"按了没反应"）。
    #[test]
    fn filtering_everything_out_still_leaves_the_checkout_row() {
        let mut p = ProjectsPanel::new(vec![proj("a", "/a")], None);
        p.query = "zzz".into();
        p.refilter();
        assert_eq!(p.rows, vec![None]);
        assert!(p.state.selected().is_some(), "必须还有得选");
    }

    #[test]
    fn rows_fit_terminal_columns_and_keep_project_state_on_narrow_screens() {
        let mut project = proj(
            "中文项目名称和很长的后缀",
            "/tmp/很长的中文路径/working-copy",
        );
        for (state, current, status) in [
            (State::Ready, true, "当前"),
            (State::Ready, false, ""),
            (State::Missing, false, "已不在"),
            (State::NotWorkingCopy, false, "不是副本"),
        ] {
            project.state = state;
            for width in [0, 1, 12, 20, 32, 60, 100] {
                let row = ProjectsPanel::row_line(&project, width, current);
                assert!(row.width() <= width, "{width} 列中的项目行不应溢出");
                let text = row.to_string();
                if width >= 20 {
                    assert!(text.ends_with(status), "{width} 列中应保留 {status}");
                }
                if current && width >= 2 {
                    assert!(text.starts_with("◆ "));
                }
            }
        }
        // 中文和 ASCII 名称后的路径从同一终端列开始。
        for name in ["中文名称", "plain-name"] {
            let row = ProjectsPanel::row_line(&proj(name, "/tmp/path"), 80, false);
            assert_eq!(row.spans[..2].iter().map(Span::width).sum::<usize>(), 18);
        }
    }

    #[test]
    fn completed_filter_remains_visible_with_count_and_real_checkout_action() {
        let mut panel = ProjectsPanel::new(vec![proj("alpha", "/tmp/alpha")], None);
        panel.handle_key(key(KeyCode::Char('/')));
        for c in "missing".chars() {
            panel.handle_key(key(KeyCode::Char(c)));
        }
        panel.handle_key(key(KeyCode::Enter));
        assert!(!panel.searching());
        for width in [32, 80] {
            let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
            let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
            let text = frame
                .buffer
                .content
                .iter()
                .flat_map(|c| c.symbol().chars())
                .filter(|c| !c.is_whitespace())
                .collect::<String>();
            assert!(text.contains("过滤项目") && text.contains("missing"));
            assert!(text.contains("0/1项"));
            assert!(text.contains("检出新工作副本"));
            assert!(text.contains("Esc返回"));
            assert_eq!(panel.mouse_list().y, panel.search_layout().body.y);
            assert!(
                panel
                    .mouse_list()
                    .intersection(panel.search_layout().input.unwrap())
                    .is_empty(),
                "输入框不能落入列表鼠标区域"
            );
        }
        assert!(matches!(
            panel.handle_key(key(KeyCode::Enter)),
            ProjectsAction::Checkout
        ));
    }

    #[test]
    fn empty_panel_describes_the_available_action_and_survives_tiny_windows() {
        let mut panel = ProjectsPanel::new(vec![proj("alpha", "/tmp/alpha")], None);
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal.draw(|f| panel.render(f, f.area())).unwrap();
        assert!(panel.mouse_list().height > 0);
        panel.refresh(Vec::new());
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .flat_map(|c| c.symbol().chars())
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        assert!(text.contains("按Enter检出新工作副本"));
        assert!(!text.contains("下面那条"));
        assert_eq!(panel.mouse_list(), Rect::default());
        assert!(matches!(
            panel.handle_key(key(KeyCode::Enter)),
            ProjectsAction::Checkout
        ));
        for width in [0, 1, 5, 12, 20] {
            for height in [0, 1, 2, 3, 7] {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| panel.render(f, f.area())).unwrap();
            }
        }
    }
}
