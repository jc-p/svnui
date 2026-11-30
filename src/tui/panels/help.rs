//! 分组命令与帮助：只有明确确认的操作交回原状态机，说明项保持只读。

use crate::tui::{
    keymap::{Action, Context, KeyMap},
    theme,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};
use tui_textarea::{CursorMove, TextArea};

const QUERY_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelpAction {
    None,
    Close,
    Execute(Action),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Common,
    Files,
    History,
    Commit,
    Branches,
    Repository,
    Navigation,
    Guides,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Common => "常用操作",
            Self::Files => "文件操作",
            Self::History => "历史与对比",
            Self::Commit => "提交与说明",
            Self::Branches => "分支与标签",
            Self::Repository => "仓库与同步",
            Self::Navigation => "导航与其他",
            Self::Guides => "使用说明",
        }
    }

    fn for_action(action: Action, category: &str) -> Self {
        use Action::*;
        match action {
            OpenCommit | Refresh | PathHistory | RepositoryHistory | ProjectSwitch
            | PersonalOpen | Notice => Self::Common,
            WorkflowOpen | WorkflowBranch | WorkflowTag | WorkflowSwitch | WorkflowMerge
            | WorkflowPrepare => Self::Branches,
            RepositoryBrowse | Health | Update | UpdateRevision | Lock | Cleanup => {
                Self::Repository
            }
            Blame | MarkRevision | CompareRevisions | MoreHistory | RevertRevision => Self::History,
            CommitSubmit | CommitGenerate | PersonalRefresh | NoticeCopy => Self::Commit,
            _ if action.id().starts_with("browse.") => Self::Files,
            _ if matches!(category, "提交" | "提交信息历史") => Self::Commit,
            _ => Self::Navigation,
        }
    }
}

fn command_title(action: Action, description: &str) -> String {
    use Action::*;
    let title = match action {
        OpenCommit => "提交改动",
        Refresh => "刷新状态",
        PathHistory => "当前文件或目录历史",
        RepositoryHistory => "全部提交历史",
        ProjectSwitch => "切换项目",
        PersonalOpen => "查看提交信息历史",
        PersonalRefresh => "刷新提交信息历史",
        Notice => "查看通知",
        Help => "关闭命令面板",
        WorkflowOpen => "打开分支与标签面板",
        WorkflowBranch => "创建分支",
        WorkflowTag => "创建标签",
        WorkflowSwitch => "切换分支",
        WorkflowMerge => "合并预演",
        WorkflowPrepare => "准备操作并核对清单",
        CommitSubmit => "提交已选文件与说明",
        CommitGenerate => "生成提交说明",
        CommitClear => "清空提交说明（可撤销）",
        RepositoryBrowse => "浏览远端仓库",
        ToggleFiles => "切换全部文件与改动",
        Sort => "切换文件排序",
        Add => "添加当前文件或目录",
        AddAll => "批量添加文件",
        Revert => "撤销本地改动",
        Delete => "移出版控并删除文件",
        RemoveKeepLocal => "移出版控并保留文件",
        Edit => "用编辑器打开文件",
        OpenExternal => "用系统应用打开文件",
        Blame => "查看逐行归属",
        Info => "查看文件信息",
        Health => "检查工作副本",
        Update => "更新工作副本",
        UpdateRevision => "更新到指定版本",
        Lock => "管理文件锁",
        Cleanup => "清理工作副本",
        Mouse => "开启或关闭鼠标",
        PreviewToggle => "切换预览布局",
        _ => description
            .split(['；', '，', '、', '。'])
            .next()
            .unwrap_or(description),
    };
    title.to_owned()
}

fn common_order(action: Option<Action>) -> usize {
    match action {
        Some(Action::OpenCommit) => 0,
        Some(Action::Refresh) => 1,
        Some(Action::PathHistory) => 2,
        Some(Action::RepositoryHistory) => 3,
        Some(Action::ProjectSwitch) => 4,
        Some(Action::PersonalOpen) => 5,
        Some(Action::Notice) => 6,
        _ => usize::MAX,
    }
}

struct Entry {
    command: Option<Action>,
    group: Group,
    title: String,
    keys: String,
    detail: String,
    metadata: String,
    search: String,
    available: bool,
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Entry {
    fn score(&self, query: &str) -> Option<u8> {
        let query = query.trim();
        if query.is_empty() {
            return Some(4);
        }
        if !query
            .split_whitespace()
            .all(|term| self.search.contains(&normalize(term)))
        {
            return None;
        }
        if self.keys.split(" / ").any(|key| key == query) {
            Some(0)
        } else if self
            .keys
            .split(" / ")
            .any(|key| normalize(key) == normalize(query))
        {
            Some(1)
        } else if normalize(&self.title).contains(&normalize(query)) {
            Some(2)
        } else {
            Some(3)
        }
    }

    fn full_text(&self) -> String {
        if self.command.is_none() {
            format!("{}\n\n{}", self.title, self.detail)
        } else {
            format!(
                "{}\n快捷键：{}\n{}\n{}",
                self.title, self.keys, self.detail, self.metadata
            )
        }
    }

    fn preview(&self) -> String {
        if self.command.is_some() {
            format!("快捷键：{}\n{}", self.keys, self.detail)
        } else {
            self.detail.clone()
        }
    }
}

fn entries_for(bindings: &KeyMap, context: Context) -> Vec<Entry> {
    let mut entries: Vec<Entry> = bindings
        .help_entries()
        .into_iter()
        .map(|entry| {
            let command = entry.command;
            let detail = match command {
                Action::Refresh if matches!(context, Context::Browse | Context::Preview) => {
                    "重新扫描当前工作副本文件状态并刷新预览。".to_owned()
                }
                Action::Refresh if matches!(context, Context::Log | Context::LogDetails) => {
                    "重新读取当前范围的提交历史。".to_owned()
                }
                Action::PersonalOpen => {
                    "查看本机自动保存的成功提交信息；选中后复制完整原文，不改写草稿。".to_owned()
                }
                Action::WorkflowOpen => {
                    "打开分支与标签面板，可创建分支、创建标签、切换分支或预演合并。".to_owned()
                }
                Action::WorkflowBranch => "打开创建分支表单，填写后核对操作清单。".to_owned(),
                Action::WorkflowTag => "打开创建标签表单，填写后核对操作清单。".to_owned(),
                Action::WorkflowSwitch => "打开切换分支表单，执行前核对本地改动和目标。".to_owned(),
                Action::WorkflowMerge => "打开合并预演表单，先检查差异与冲突。".to_owned(),
                Action::WorkflowPrepare => "准备分支操作并核对清单，保留原有确认步骤。".to_owned(),
                _ => entry.description.to_owned(),
            };
            let available = HelpPanel::can_execute(command, context);
            let keys = if command.available_in(context) {
                bindings.label_in(entry.action, context)
            } else if context == Context::Preview && command.available_in(Context::Browse) {
                format!(
                    "文件树 {}",
                    bindings.label_in(entry.action, Context::Browse)
                )
            } else if available && command.is_branch_navigation() {
                format!("面板内 {}", entry.keys)
            } else {
                entry.keys.clone()
            };
            let title = command_title(command, &detail);
            let metadata = format!("适用：{}\n配置：{}", entry.context, entry.action);
            let group = Group::for_action(command, entry.category);
            let search = normalize(&format!(
                "{title} {} {} {detail} {} {}",
                keys.replace(" / ", " "),
                group.label(),
                entry.action,
                entry.keys
            ));
            Entry {
                command: Some(command),
                group,
                title,
                keys,
                detail,
                metadata,
                search,
                available,
            }
        })
        .collect();
    let notes: &[(&str, &[(&str, &str)])] = &[
        (
            "常用",
            &[
                ("鼠标与复制", "默认开启鼠标。点击右上角鼠标图标关闭捕获后可用终端拖选；文件树或预览中用鼠标快捷键恢复。"),
                ("双击路径历史", "单击文件行选择并预览；双击文件或目录名称查看该路径历史，等同默认 l。右上角历史等同默认 L，查询整个工作副本。复选框和目录箭头不触发双击历史。"),
                ("帮助检索", "按当前页面分组展示常用操作；搜索覆盖操作、快捷键和使用说明。方向键选择，Enter 执行操作；说明项按 Enter 阅读。Ctrl+U 清空，Esc 返回或关闭。"),
                ("Esc", "逐层返回或清空过滤；主面板停留，不退出"),
                (
                    "输入保护",
                    "文字输入中 q、?、v 等都作为正文；有修饰键的映射才执行动作",
                ),
                (
                    "动作映射",
                    "这里显示当前生效的映射；空数组可禁用键盘入口，鼠标按钮仍可使用；Esc 始终保留",
                ),
            ],
        ),
        (
            "导航",
            &[
                ("Esc", "从预览返回文件树，保留过滤及滚动位置"),
                ("阅读位置", "全文与 diff 分别保存位置；全屏返回后继续阅读"),
            ],
        ),
        ("查看", &[("Esc", "清空过滤；无过滤时停留主面板")]),
        (
            "搜索",
            &[
                ("Enter", "确认搜索并保留过滤；历史搜索会查询服务端"),
                ("Esc", "取消搜索并清除过滤；预览搜索恢复原查询和位置"),
            ],
        ),
        (
            "提交",
            &[
                ("Enter", "在提交说明中换行，不执行提交"),
                ("Ctrl+A / Ctrl+E", "跳到当前行首 / 行尾；Home / End 也可使用"),
                ("Alt+B / Alt+F", "按词向前 / 向后跳转；也可用 Ctrl+← / Ctrl+→"),
                ("Ctrl+Home / Ctrl+End", "跳到整份提交说明的开头 / 结尾"),
                ("Ctrl+U / Ctrl+K", "删除到行首 / 行尾；Ctrl+W 或 Alt+Backspace 删除前一个词"),
                ("Alt+D / Ctrl+Delete", "删除后一个词；Ctrl+Backspace 删除前一个词"),
                ("Ctrl+Y", "恢复最近删除或剪切的文本；仅使用编辑器内部缓冲"),
                ("Ctrl+Z / Ctrl+R", "撤销 / 重做，清空全部也可以撤销"),
                ("Ctrl+N / Ctrl+P", "向下 / 向上移动一行；帮助、通知点击提交框按钮"),
                ("清空按钮", "清空整份提交说明，Ctrl+Z 可恢复"),
                ("Esc", "返回文件树并保留草稿，通过提交入口继续编辑"),
                (
                    "提交范围",
                    "勾选项决定提交范围；未勾选时打开提交框会选择全部可提交改动",
                ),
            ],
        ),
        (
            "提交信息历史",
            &[
                ("记录来源", "提交框成功提交后自动保存完整信息，无需填写用户名"),
                ("Enter", "复制完整提交信息，保留多行和空行，当前草稿不变"),
                ("R", "重新读取本地历史，最新提交在前"),
                ("Esc", "返回原面板，不修改当前提交草稿"),
            ],
        ),
        (
            "改动",
            &[
                (
                    "高危删除",
                    "删除版本项及本地文件；高危，先核对清单并明确确认",
                ),
                ("中危移除", "只移出版本控制，保留本地文件；中危"),
                (
                    "刷新 / 撤销",
                    "刷新不执行还原；撤销会丢弃选中范围内的本地改动",
                ),
            ],
        ),
        (
            "子面板",
            &[
                (
                    "确认 · Y",
                    "高危操作必须明确按 Y；丢弃改动及分支操作中 Enter 是取消",
                ),
                (
                    "路径历史",
                    "历史查询保持当前路径范围，不允许回退整个工作副本",
                ),
                (
                    "确认字段 / 清单",
                    "可切换字段、开关及裁剪条目；执行前核对完整范围",
                ),
                (
                    "冲突预览",
                    "可比较并选择保留现状、我的或服务器版本；执行前确认范围",
                ),
            ],
        ),
        (
            "其他",
            &[
                ("退出入口", "退出主面板；阅读面板返回上层，输入框正常输入"),
                (
                    "svnui config",
                    "查看配置状态；--init 生成，--path 显示路径；修改映射后重启",
                ),
                ("svnui probe", "检查 SVN 路径、版本、工作副本和能力"),
                ("svnui login", "登录并缓存 SVN 凭据；auth 列出已缓存凭据"),
                ("svnui llm", "检查模型配置；--test 会实际请求模型服务"),
            ],
        ),
    ];
    for &(category, rows) in notes {
        entries.extend(rows.iter().map(|&(title, detail)| {
            let title = match (category, title) {
                ("常用", "Esc") => "返回与退出（Esc）".to_owned(),
                ("查看", "Esc") => "文件列表返回与清空过滤（Esc）".to_owned(),
                ("导航", "Esc") => "从预览返回文件树（Esc）".to_owned(),
                ("搜索", "Esc") => "取消搜索（Esc）".to_owned(),
                ("提交", "Esc") => "返回并保留草稿（Esc）".to_owned(),
                ("提交信息历史", "Esc") => "返回提交信息历史（Esc）".to_owned(),
                ("搜索", "Enter") => "确认搜索（Enter）".to_owned(),
                ("提交", "Enter") => "提交说明换行（Enter）".to_owned(),
                ("提交信息历史", "Enter") => "复制完整提交信息（Enter）".to_owned(),
                _ => title.to_owned(),
            };
            Entry {
                command: None,
                group: Group::Guides,
                keys: String::new(),
                search: normalize(&format!("{title} {category} {detail} 使用说明")),
                title,
                detail: detail.to_owned(),
                metadata: String::new(),
                available: true,
            }
        }));
    }
    entries
}

#[derive(Clone, Copy)]
enum Row {
    Header(Group),
    Entry(usize),
}

pub struct HelpPanel {
    entries: Vec<Entry>,
    visible: Vec<usize>,
    rows: Vec<Row>,
    editor: TextArea<'static>,
    selection: ListState,
    viewport: usize,
    expanded: bool,
    detail_scroll: usize,
    detail_rows: usize,
    search_area: Rect,
    list_area: Rect,
}

impl Default for HelpPanel {
    fn default() -> Self {
        Self::with_bindings(&KeyMap::default())
    }
}

impl HelpPanel {
    pub(crate) fn with_bindings(bindings: &KeyMap) -> Self {
        Self::with_context(bindings, Context::Browse)
    }

    pub(crate) fn with_context(bindings: &KeyMap, context: Context) -> Self {
        let mut panel = Self {
            entries: entries_for(bindings, context),
            visible: Vec::new(),
            rows: Vec::new(),
            editor: Self::editor(),
            selection: ListState::default(),
            viewport: 0,
            expanded: false,
            detail_scroll: 0,
            detail_rows: 0,
            search_area: Rect::default(),
            list_area: Rect::default(),
        };
        panel.filter();
        panel
    }

    pub(crate) fn can_execute(action: Action, context: Context) -> bool {
        let workspace = if context == Context::Preview {
            Context::Browse
        } else {
            context
        };
        action.available_in(context)
            || (context == Context::Preview && action.available_in(Context::Browse))
            || (action.is_branch_navigation() && Action::WorkflowOpen.available_in(workspace))
    }

    fn editor() -> TextArea<'static> {
        let mut editor = TextArea::default();
        editor.set_style(theme::Theme::panel());
        editor.set_cursor_line_style(theme::Theme::panel());
        editor.set_cursor_style(theme::Theme::selected());
        editor.set_placeholder_text("搜索操作、快捷键或使用说明…");
        editor.set_placeholder_style(theme::Theme::dim());
        editor.set_block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(theme::Theme::border()),
        );
        editor
    }

    fn query(&self) -> &str {
        self.editor.lines().first().map_or("", String::as_str)
    }

    fn filter(&mut self) {
        let empty = self.query().trim().is_empty();
        let mut scored: Vec<(Group, u8, usize, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.available)
            .filter_map(|(index, entry)| {
                entry.score(self.query()).map(|score| {
                    (
                        entry.group,
                        score,
                        if empty && entry.group == Group::Common {
                            common_order(entry.command)
                        } else {
                            index
                        },
                        index,
                    )
                })
            })
            .collect();
        scored.sort_by_key(|&(group, score, order, _)| (group, score, order));
        self.visible = scored.into_iter().map(|(_, _, _, index)| index).collect();
        self.rows.clear();
        let mut previous = None;
        for &index in &self.visible {
            let group = self.entries[index].group;
            if previous != Some(group) {
                self.rows.push(Row::Header(group));
                previous = Some(group);
            }
            self.rows.push(Row::Entry(index));
        }
        let first = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Entry(_)));
        self.selection = ListState::default().with_selected(first);
        self.expanded = false;
        self.detail_scroll = 0;
        self.detail_rows = 0;
    }

    fn selected(&self) -> Option<&Entry> {
        self.selection
            .selected()
            .and_then(|row| self.rows.get(row))
            .and_then(|row| match row {
                Row::Entry(index) => Some(&self.entries[*index]),
                Row::Header(_) => None,
            })
    }

    pub(crate) fn scroll(&mut self, delta: isize) {
        if self.expanded {
            self.detail_scroll = self
                .detail_scroll
                .saturating_add_signed(delta)
                .min(self.detail_rows.saturating_sub(self.viewport));
        } else {
            let selectable: Vec<usize> = self
                .rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| matches!(row, Row::Entry(_)).then_some(index))
                .collect();
            if selectable.is_empty() {
                return;
            }
            let current = selectable
                .iter()
                .position(|index| Some(*index) == self.selection.selected())
                .unwrap_or(0);
            let next = current
                .saturating_add_signed(delta)
                .min(selectable.len() - 1);
            self.selection.select(Some(selectable[next]));
        }
    }

    /// 输入只检索；只有 Enter 明确产生执行意图，说明项始终不生成业务动作。
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> HelpAction {
        match key.code {
            KeyCode::Esc if self.expanded => self.expanded = false,
            KeyCode::Esc | KeyCode::F(1) => return HelpAction::Close,
            KeyCode::Tab | KeyCode::BackTab => {}
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-(self.viewport.max(1) as isize)),
            KeyCode::PageDown => self.scroll(self.viewport.max(1) as isize),
            KeyCode::Home if self.expanded => self.detail_scroll = 0,
            KeyCode::End if self.expanded => {
                self.detail_scroll = self.detail_rows.saturating_sub(self.viewport)
            }
            KeyCode::Enter => match self.selected().and_then(|entry| entry.command) {
                Some(Action::Help) => return HelpAction::Close,
                Some(command) => return HelpAction::Execute(command),
                None if self.selected().is_some() => {
                    self.expanded = !self.expanded;
                    self.detail_scroll = 0;
                }
                None => {}
            },
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.editor = Self::editor();
                self.filter();
            }
            _ => {
                let printable = matches!(key.code, KeyCode::Char(ch) if !ch.is_control())
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                let editing = matches!(
                    key.code,
                    KeyCode::Backspace
                        | KeyCode::Delete
                        | KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::Home
                        | KeyCode::End
                );
                if (printable && self.query().chars().count() < QUERY_LIMIT) || editing {
                    let previous = self.query().to_owned();
                    self.editor.input(key);
                    if self.query() != previous {
                        self.filter();
                    }
                }
            }
        }
        HelpAction::None
    }

    pub(crate) fn paste(&mut self, text: &str) {
        let remaining = QUERY_LIMIT.saturating_sub(self.query().chars().count());
        let clean: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|ch| !ch.is_control())
            .take(remaining)
            .collect();
        if !clean.is_empty() {
            self.editor.insert_str(clean);
            self.filter();
        }
    }

    pub(crate) fn click(&mut self, x: u16, y: u16) {
        if self.search_area.contains((x, y).into()) {
            if let Some((row, col)) = self.editor.cursor_at_position(Position::new(x, y)) {
                self.editor.move_cursor(CursorMove::Jump(
                    row.min(u16::MAX as usize) as u16,
                    col.min(u16::MAX as usize) as u16,
                ));
            }
        } else if !self.expanded && self.list_area.contains((x, y).into()) {
            let index = self.selection.offset() + usize::from(y - self.list_area.y);
            if self
                .rows
                .get(index)
                .is_some_and(|row| matches!(row, Row::Entry(_)))
            {
                self.selection.select(Some(index));
            }
        }
    }

    pub(crate) fn popup_area(area: Rect) -> Rect {
        let mut popup = theme::centered(area, 86, 84, 30, 8);
        for (origin, size, limit) in [
            (&mut popup.x, &mut popup.width, 112),
            (&mut popup.y, &mut popup.height, 28),
        ] {
            if *size > limit {
                *origin += (*size - limit) / 2;
                *size = limit;
            }
        }
        popup
    }

    fn result_line(&self, index: usize, width: u16) -> Line<'static> {
        let entry = &self.entries[index];
        let label = if entry.command.is_none() {
            "说明"
        } else {
            &entry.keys
        };
        let key_width = theme::display_width(label).min((width as usize / 3).clamp(4, 26));
        let title_width = (width as usize).saturating_sub(key_width + 3);
        let title = theme::fit(&entry.title, title_width);
        let padding = (width as usize).saturating_sub(theme::display_width(&title) + key_width + 2);
        Line::from(vec![
            Span::raw(format!(" {title}{}", " ".repeat(padding))),
            Span::styled(
                theme::fit(label, key_width),
                if entry.command.is_none() || label == "未绑定" {
                    theme::Theme::dim()
                } else {
                    theme::Theme::props()
                },
            ),
        ])
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        theme::clear_popup(f, area);
        let execute = self.selected().is_some_and(|entry| entry.command.is_some());
        let footer = if self.expanded {
            if area.width < 64 {
                " ↑↓阅读 Esc返回 "
            } else {
                " ↑↓ / PgUp PgDn 阅读 · Esc 返回 "
            }
        } else if self.selected().is_none() {
            " Ctrl+U 清空 · Esc 关闭 "
        } else if area.width < 48 {
            if execute {
                " ↑↓选择 Enter执行 Esc关闭 "
            } else {
                " ↑↓选择 Enter阅读 Esc关闭 "
            }
        } else if execute {
            " ↑↓ 选择 · Enter 执行 · Ctrl+U 清空 · Esc 关闭 "
        } else {
            " ↑↓ 选择 · Enter 阅读 · Ctrl+U 清空 · Esc 关闭 "
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(" 命令与帮助 ")
            .title_bottom(footer)
            .border_style(theme::Theme::border_active());
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.search_area = Rect::default();
        self.list_area = Rect::default();
        if inner.width < 4 || inner.height < 4 {
            self.viewport = 0;
            return;
        }
        let content = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let detail_height = if self.query().is_empty() {
            0
        } else if content.height >= 18 {
            if execute {
                3
            } else {
                4
            }
        } else if content.height >= 11 {
            2
        } else {
            0
        };
        let sections = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(detail_height),
        ])
        .split(content);
        self.search_area = sections[0];
        f.render_widget(&self.editor, sections[0]);
        let status = if self.expanded {
            "使用说明".to_owned()
        } else if self.query().is_empty() {
            let commands = self
                .visible
                .iter()
                .filter(|&&index| self.entries[index].command.is_some())
                .count();
            format!(
                "当前可用 · {commands} 个操作 · {} 条说明",
                self.visible.len() - commands
            )
        } else {
            format!("搜索结果 · {} 项", self.visible.len())
        };
        f.render_widget(
            Paragraph::new(theme::fit(&status, sections[1].width as usize))
                .style(theme::Theme::dim()),
            sections[1],
        );
        if self.expanded {
            let body = Rect::new(
                sections[2].x,
                sections[2].y,
                sections[2].width,
                sections[2].height.saturating_add(sections[3].height),
            );
            let lines = self
                .selected()
                .map(|entry| super::notice::wrap_text(&entry.full_text(), body.width))
                .unwrap_or_default();
            self.viewport = body.height as usize;
            self.detail_rows = lines.len();
            self.detail_scroll = self
                .detail_scroll
                .min(self.detail_rows.saturating_sub(self.viewport));
            f.render_widget(
                Paragraph::new(
                    lines
                        .into_iter()
                        .skip(self.detail_scroll)
                        .take(self.viewport)
                        .map(Line::from)
                        .collect::<Vec<_>>(),
                ),
                body,
            );
        } else {
            self.list_area = sections[2];
            self.viewport = sections[2].height as usize;
            if self.visible.is_empty() {
                f.render_widget(
                    theme::empty_state(
                        "没有匹配的操作或说明",
                        &["Ctrl+U 清空关键词；操作按当前页面提供"],
                    ),
                    sections[2],
                );
            } else {
                let items: Vec<ListItem> = self
                    .rows
                    .iter()
                    .map(|row| match row {
                        Row::Header(group) => ListItem::new(Line::from(Span::styled(
                            group.label(),
                            theme::Theme::dim(),
                        ))),
                        Row::Entry(index) => {
                            ListItem::new(self.result_line(*index, sections[2].width))
                        }
                    })
                    .collect();
                f.render_stateful_widget(
                    List::new(items).highlight_style(theme::Theme::selected()),
                    sections[2],
                    &mut self.selection,
                );
            }
            if sections[3].height > 0 {
                let separator = Block::default()
                    .borders(Borders::TOP)
                    .border_style(theme::Theme::border())
                    .style(theme::Theme::panel());
                let preview = separator.inner(sections[3]);
                f.render_widget(separator, sections[3]);
                let lines = self
                    .selected()
                    .map(|entry| super::notice::wrap_text(&entry.preview(), preview.width))
                    .unwrap_or_default();
                f.render_widget(
                    Paragraph::new(
                        lines
                            .into_iter()
                            .take(preview.height as usize)
                            .map(Line::from)
                            .collect::<Vec<_>>(),
                    )
                    .style(theme::Theme::dim()),
                    preview,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn configured(text: &str) -> KeyMap {
        let value: toml::Value = toml::from_str(text).unwrap();
        let (bindings, warnings) = KeyMap::from_config(Some(&value));
        assert!(warnings.is_empty(), "合法映射不应回退：{warnings:?}");
        bindings
    }
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn draw(panel: &mut HelpPanel, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| panel.render(f, f.area()))
            .unwrap()
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect()
    }

    #[test]
    fn keymap_commands_keep_effective_and_unbound_shortcuts() {
        let bindings = configured(
            "\"global.help\" = [\"ctrl+x 1\", \"ctrl+x 2\", \"ctrl+x 3\"]\n\"global.notice\" = []",
        );
        let mut panel = HelpPanel::with_bindings(&bindings);
        for entry in bindings.help_entries() {
            assert!(panel.entries.iter().any(
                |row| row.command == Some(entry.command) && row.metadata.contains(entry.action)
            ));
        }
        panel.paste("global.help");
        assert_eq!(panel.visible.len(), 1);
        assert!(draw(&mut panel, 64, 20).contains("Ctrl+x3"));
        assert_eq!(panel.handle_key(key(KeyCode::Enter)), HelpAction::Close);
        panel = HelpPanel::with_bindings(&bindings);
        panel.paste("global.notice");
        assert_eq!(panel.selected().unwrap().keys, "未绑定");
        assert_eq!(
            panel.handle_key(key(KeyCode::Enter)),
            HelpAction::Execute(Action::Notice)
        );
    }

    #[test]
    fn default_groups_put_common_actions_first_and_branch_pages_in_their_own_group() {
        let mut panel = HelpPanel::default();
        assert_eq!(panel.selected().unwrap().command, Some(Action::OpenCommit));
        assert!(panel
            .visible
            .iter()
            .filter(|&&index| panel.entries[index].group == Group::Common)
            .all(|&index| !panel.entries[index]
                .command
                .is_some_and(Action::is_branch_navigation)));
        let text = draw(&mut panel, 110, 26);
        assert!(text.contains("常用操作") && text.contains("Enter执行"));
        assert!(
            !text.contains("Tab切换") && !text.contains("Enter全文") && !text.contains("工作流")
        );
        panel.paste("创建分支");
        assert_eq!(
            panel.selected().unwrap().command,
            Some(Action::WorkflowBranch)
        );
        assert_eq!(
            panel.handle_key(key(KeyCode::Enter)),
            HelpAction::Execute(Action::WorkflowBranch)
        );
    }

    #[test]
    fn literal_search_and_case_sensitive_keys_never_execute_before_enter() {
        let mut panel = HelpPanel::default();
        for ch in "q?jk/123".chars() {
            assert_eq!(panel.handle_key(key(KeyCode::Char(ch))), HelpAction::None);
        }
        assert_eq!(panel.query(), "q?jk/123");
        panel.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        panel.paste("l");
        assert_eq!(panel.selected().unwrap().command, Some(Action::PathHistory));
        panel.handle_key(key(KeyCode::Backspace));
        panel.paste("L");
        assert_eq!(
            panel.selected().unwrap().command,
            Some(Action::RepositoryHistory)
        );
        assert_eq!(
            panel.handle_key(key(KeyCode::Enter)),
            HelpAction::Execute(Action::RepositoryHistory)
        );
    }

    #[test]
    fn current_page_filters_actions_and_search_also_finds_guides_without_tabs() {
        let mut panel = HelpPanel::with_context(&KeyMap::default(), Context::Commit);
        assert!(!panel
            .visible
            .iter()
            .any(|&index| panel.entries[index].command == Some(Action::Revert)));
        assert!(panel
            .visible
            .iter()
            .any(|&index| panel.entries[index].command == Some(Action::CommitSubmit)));
        panel.paste("双击");
        assert_eq!(panel.visible.len(), 1);
        assert!(panel.selected().unwrap().command.is_none());
        assert_eq!(panel.handle_key(key(KeyCode::Tab)), HelpAction::None);
        assert_eq!(panel.query(), "双击");
        assert_eq!(panel.handle_key(key(KeyCode::Enter)), HelpAction::None);
        assert!(panel.expanded);
        assert!(draw(&mut panel, 64, 20).contains("路径历史"));
        assert_eq!(panel.handle_key(key(KeyCode::Esc)), HelpAction::None);
        assert!(!panel.expanded);
        assert_eq!(panel.handle_key(key(KeyCode::Esc)), HelpAction::Close);
    }

    #[test]
    fn unicode_query_and_paste_stay_editable_and_bounded() {
        let mut panel = HelpPanel::default();
        panel.paste("历史\n\t文件");
        assert_eq!(panel.query(), "历史 文件");
        panel.handle_key(key(KeyCode::Left));
        panel.handle_key(key(KeyCode::Backspace));
        assert_eq!(panel.query(), "历史 件");
        panel.handle_key(key(KeyCode::Home));
        panel.handle_key(key(KeyCode::Char('查')));
        assert_eq!(panel.query(), "查历史 件");
        panel.paste(&"中".repeat(500));
        assert_eq!(panel.query().chars().count(), QUERY_LIMIT);
    }

    #[test]
    fn navigation_and_mouse_skip_group_headings_at_multiple_sizes() {
        for (width, height) in [(30, 10), (64, 20), (110, 26), (140, 40)] {
            let mut panel = HelpPanel::default();
            draw(&mut panel, width, height);
            assert_eq!(panel.selection.selected(), Some(1));
            let header = panel.list_area;
            panel.click(header.x, header.y);
            assert_eq!(
                panel.selection.selected(),
                Some(1),
                "分组标题不能当成操作执行"
            );
            panel.handle_key(key(KeyCode::Down));
            assert!(panel.selection.selected().unwrap() > 1);
            panel.handle_key(key(KeyCode::PageDown));
            draw(&mut panel, width, height);
            assert!(panel.selected().is_some());
            for &index in &panel.visible {
                assert!(
                    panel.result_line(index, panel.list_area.width).width()
                        <= panel.list_area.width as usize
                );
            }
            panel.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            panel.paste("双击");
            panel.handle_key(key(KeyCode::Enter));
            draw(&mut panel, width, height);
            panel.handle_key(key(KeyCode::End));
            draw(&mut panel, width, height);
            assert_eq!(
                panel.detail_scroll,
                panel.detail_rows.saturating_sub(panel.viewport)
            );
        }
    }

    #[test]
    fn guide_contracts_keep_drafts_scope_and_safety_visible() {
        let panel = HelpPanel::default();
        for term in [
            "保留草稿",
            "高危",
            "中危",
            "路径范围",
            "复制完整提交信息",
            "鼠标",
            "动作映射",
        ] {
            assert!(
                panel.entries.iter().any(|entry| entry.command.is_none()
                    && (entry.title.contains(term) || entry.detail.contains(term))),
                "缺少说明：{term}"
            );
        }
    }
    #[test]
    fn keymap_panels_render_runtime_bindings_instead_of_legacy_function_keys() {
        use crate::tui::panels::{
            commit::CommitPanel, commit_history::CommitHistoryPanel, notice::NoticePanel,
            workflow::WorkflowPanel,
        };
        use ratatui::{backend::TestBackend, Terminal};

        let bindings = configured("\"workflow.branch\" = [\"ctrl+x z\"]\n\"personal.refresh\" = [\"ctrl+x 1\"]\n\"commit.submit\" = [\"ctrl+x 2\"]\n\"notice.copy\" = [\"ctrl+x y\"]");
        let mut terminal = Terminal::new(TestBackend::new(160, 32)).unwrap();
        let mut render = |draw: &mut dyn FnMut(&mut Frame)| {
            let frame = terminal.draw(|frame| draw(frame)).unwrap();
            frame
                .buffer
                .content
                .iter()
                .flat_map(|cell| cell.symbol().chars())
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        };
        let workflow = WorkflowPanel::default();
        let text =
            render(&mut |frame| workflow.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+xz"));
        assert!(!text.contains("F1分支"));
        let mut history = CommitHistoryPanel::new();
        let text =
            render(&mut |frame| history.render_with_bindings(frame, frame.area(), &bindings));
        assert!(!text.contains("SVN用户名") && !text.contains("Enter查看历史"));
        history.loaded(crate::message_history::Page::default());
        let text =
            render(&mut |frame| history.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+x1刷新"));
        assert!(!text.contains("F2修改"));
        let mut commit = CommitPanel::new(vec!["file.rs".into()], None, Vec::new());
        let text = render(&mut |frame| commit.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+x2"));
        assert!(!text.contains("F3"));
        let mut notice =
            NoticePanel::new("wide message for configured notification copy shortcut".repeat(3));
        let text = render(&mut |frame| notice.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+xy复制"));
        assert!(text.contains("Esc关闭"));
    }
}
