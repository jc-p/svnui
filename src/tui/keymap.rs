//! 按上下文解析命名动作；对外键位与既有 handler 的内部键码分离。
//!
//! 只缓存一个待完成的双键序列。普通输入不参与快捷键匹配，失败的序列也不会
//! 把第二个键交给底层写操作。原有 Esc 返回路径始终保留。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Context {
    Browse,
    Preview,
    Commit,
    PersonalHistory,

    Log,
    LogDetails,
    Diff,
    Workflow,
    Checkout,
    Repo,
    Projects,
    ProjectSearch,
    Search,
    PreviewSearch,
    Help,
    Notice,
    Confirm,
    Conflict,
    Standalone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Help,
    Notice,
    PersonalOpen,
    CommitSubmit,
    CommitGenerate,
    CommitClear,
    WorkflowBranch,
    WorkflowTag,
    WorkflowSwitch,
    WorkflowMerge,
    WorkflowPrepare,
    Refresh,
    OpenCommit,
    ToggleFiles,
    Sort,
    Add,
    AddAll,
    Revert,
    Delete,
    RemoveKeepLocal,
    Edit,
    OpenExternal,
    PathHistory,
    RepositoryHistory,
    ProjectSwitch,
    RepositoryBrowse,
    WorkflowOpen,
    ConflictOpen,
    Select,
    SelectAll,
    InvertSelection,
    ClearSelection,
    Blame,
    Info,
    Health,
    Update,
    UpdateRevision,
    Lock,
    Cleanup,
    Mouse,
    PreviewToggle,
    Search,
    NextMatch,
    PreviousMatch,
    NextHunk,
    PreviousHunk,
    MarkRevision,
    CompareRevisions,
    MoreHistory,
    HistoryDates,
    RevertRevision,
    PersonalRefresh,
    NoticeCopy,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    PageLeft,
    PageRight,
    HorizontalHome,
    FocusNext,
    FocusPrevious,
    Open,
    Close,
    PreviewUp,
    PreviewDown,
    PreviewPageUp,
    PreviewPageDown,
    PersonalScrollUp,
    PersonalScrollDown,
}

#[derive(Clone, Debug)]
pub(crate) struct BindingHelp {
    pub category: &'static str,
    pub action: &'static str,
    pub command: Action,
    pub keys: String,
    pub description: &'static str,
    pub context: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    Action(Action),
    Pending,
    Consumed,
    Pass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    code: KeyCode,
    modifiers: KeyModifiers,
}

impl Key {
    fn new(code: KeyCode, mut modifiers: KeyModifiers) -> Self {
        let code = match code {
            KeyCode::Tab if modifiers.contains(KeyModifiers::SHIFT) => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            KeyCode::BackTab => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            KeyCode::Char(mut ch) => {
                if modifiers.contains(KeyModifiers::CONTROL) && ch.is_ascii_alphabetic() {
                    // 传统终端不能稳定区分 Ctrl+A 与 Ctrl+Shift+A。
                    ch = ch.to_ascii_lowercase();
                    modifiers.remove(KeyModifiers::SHIFT);
                } else if modifiers.contains(KeyModifiers::SHIFT) {
                    if ch.is_ascii_lowercase() {
                        ch = ch.to_ascii_uppercase();
                    }
                    modifiers.remove(KeyModifiers::SHIFT);
                }
                KeyCode::Char(ch)
            }
            other => other,
        };
        Self { code, modifiers }
    }

    #[cfg(test)]
    fn event(self) -> KeyEvent {
        KeyEvent::new(self.code, self.modifiers)
    }

    fn printable(self) -> bool {
        matches!(self.code, KeyCode::Char(_))
            && !self
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    }

    fn display(self) -> String {
        let mut result = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            result.push_str("Ctrl+");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            result.push_str("Alt+");
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            result.push_str("Shift+");
        }
        result.push_str(&match self.code {
            KeyCode::Char(' ') => "Space".into(),
            KeyCode::Char('+') => "Plus".into(),
            KeyCode::Char(ch) => ch.to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::BackTab => "Shift+Tab".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::Delete => "Delete".into(),
            KeyCode::Insert => "Insert".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::F(number) => format!("F{number}"),
            _ => "不支持的键".into(),
        });
        result
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sequence(Vec<Key>);

impl Sequence {
    fn display(&self) -> String {
        self.0
            .iter()
            .map(|key| key.display())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Clone)]
struct Binding {
    action: Action,
    contexts: Vec<Context>,
    sequence: Sequence,
}

struct Pending {
    context: Context,
    first: Key,
    text_input: bool,
}

pub(crate) struct KeyMap {
    bindings: Vec<Binding>,
    /// 默认键和历史别名只用于阻止旧 handler 在改绑之后继续识别原键。
    legacy: Vec<Binding>,
    pending: Option<Pending>,
}

struct Definition {
    action: Action,
    id: &'static str,
    category: &'static str,
    description: &'static str,
    contexts: &'static [Context],
    defaults: &'static [&'static str],
}

use Action::*;
use Context::{
    Browse, Checkout, Commit, Conflict, Diff, Help as HelpContext, Log, LogDetails,
    Notice as NoticeContext, PersonalHistory, Preview, PreviewSearch, ProjectSearch, Projects,
    Repo, Search as SearchContext, Standalone, Workflow,
};

const APP: &[Context] = &[
    Browse,
    Preview,
    Commit,
    PersonalHistory,
    Log,
    LogDetails,
    Diff,
    Workflow,
    Checkout,
    Repo,
    Projects,
    ProjectSearch,
    SearchContext,
    PreviewSearch,
    HelpContext,
    NoticeContext,
    Context::Confirm,
    Conflict,
];
const READING: &[Context] = &[
    Preview,
    Diff,
    LogDetails,
    HelpContext,
    NoticeContext,
    PersonalHistory,
    Standalone,
];
const MOVING: &[Context] = &[
    Browse,
    Preview,
    Diff,
    Log,
    LogDetails,
    HelpContext,
    NoticeContext,
    PersonalHistory,
    Repo,
    Projects,
    Standalone,
];
const HORIZONTAL: &[Context] = &[Preview, Diff, LogDetails, HelpContext, Repo, Standalone];
const FOCUSING: &[Context] = &[
    Browse,
    Preview,
    Log,
    LogDetails,
    Workflow,
    Checkout,
    HelpContext,
];

macro_rules! define {
    ($action:ident, $id:literal, $category:literal, $description:literal, $contexts:expr, [$($key:literal),* $(,)?]) => {
        Definition { action: $action, id: $id, category: $category, description: $description,
            contexts: $contexts, defaults: &[$($key),*] }
    };
}

// 同一动作可按互斥页面拥有不同默认别名；配置仍使用一个动作 ID 统一覆盖。
const DEFINITIONS: &[Definition] = &[
    define!(
        Help,
        "global.help",
        "常用",
        "查看或关闭帮助；文字输入中使用修饰组合键",
        APP,
        ["?", "ctrl+y"]
    ),
    define!(
        Notice,
        "global.notice",
        "常用",
        "查看或关闭最近通知的完整内容",
        APP,
        ["ctrl+n"]
    ),
    define!(
        PersonalOpen,
        "personal.open",
        "提交信息历史",
        "查看本机保存的成功提交信息，选择后复制完整原文",
        &[Browse, Preview, Commit],
        ["ctrl+o"]
    ),
    define!(
        CommitSubmit,
        "commit.submit",
        "提交",
        "提交已选文件与说明；普通 Enter 仍只换行",
        &[Commit],
        ["ctrl+s"]
    ),
    define!(
        CommitGenerate,
        "commit.generate",
        "提交",
        "生成或轮换提交说明候选",
        &[Commit],
        ["ctrl+g"]
    ),
    define!(
        CommitClear,
        "commit.clear",
        "提交",
        "清空全部提交说明，可用 Ctrl+Z 撤销",
        &[Commit],
        []
    ),
    define!(
        WorkflowBranch,
        "workflow.branch",
        "子面板",
        "工作流切到创建分支页",
        &[Workflow],
        ["ctrl+b"]
    ),
    define!(
        WorkflowTag,
        "workflow.tag",
        "子面板",
        "工作流切到创建标签页",
        &[Workflow],
        ["ctrl+t"]
    ),
    define!(
        WorkflowSwitch,
        "workflow.switch",
        "子面板",
        "工作流切到切换分支页",
        &[Workflow],
        ["ctrl+w"]
    ),
    define!(
        WorkflowMerge,
        "workflow.merge",
        "子面板",
        "工作流切到合并预演页",
        &[Workflow],
        ["ctrl+e"]
    ),
    define!(
        WorkflowPrepare,
        "workflow.prepare",
        "子面板",
        "准备工作流方案；写操作仍需原有确认",
        &[Workflow],
        ["ctrl+s"]
    ),
    define!(
        Refresh,
        "refresh",
        "查看",
        "刷新当前工作副本、历史或远端仓库",
        &[Browse, Log, LogDetails, Repo],
        ["R"]
    ),
    define!(
        Refresh,
        "refresh",
        "查看",
        "刷新当前工作副本、历史或远端仓库",
        &[Repo],
        ["r"]
    ),
    define!(
        OpenCommit,
        "browse.commit",
        "提交",
        "打开提交框，返回时保留草稿",
        &[Browse],
        ["C", "c"]
    ),
    define!(
        ToggleFiles,
        "browse.toggle_files",
        "查看",
        "切换改动树与全部文件，保留有效勾选",
        &[Browse],
        ["T", "t"]
    ),
    define!(
        Sort,
        "browse.sort",
        "查看",
        "切换状态、路径和文件名排序",
        &[Browse],
        ["S", "s"]
    ),
    define!(
        Add,
        "browse.add",
        "提交",
        "添加当前未纳管文件或目录",
        &[Browse],
        ["a"]
    ),
    define!(
        AddAll,
        "browse.add_all",
        "提交",
        "打开批量添加清单",
        &[Browse],
        ["A"]
    ),
    define!(
        Revert,
        "browse.revert",
        "改动",
        "撤销本地改动，仍先核对确认清单",
        &[Browse],
        ["r"]
    ),
    define!(
        Delete,
        "browse.delete",
        "改动",
        "移出版本控制并删除本地文件，仍需确认",
        &[Browse],
        ["d"]
    ),
    define!(
        RemoveKeepLocal,
        "browse.remove_keep_local",
        "改动",
        "移出版本控制但保留本地文件，仍需确认",
        &[Browse],
        ["D"]
    ),
    define!(
        Edit,
        "browse.edit",
        "查看",
        "用外部编辑器打开文件",
        &[Browse],
        ["E", "e"]
    ),
    define!(
        OpenExternal,
        "file.open_external",
        "查看",
        "用系统应用打开文件；全屏仅图片支持",
        &[Browse, Preview, Diff],
        ["o"]
    ),
    define!(
        PathHistory,
        "browse.path_history",
        "查看",
        "查看光标所在文件或目录的历史",
        &[Browse],
        ["l"]
    ),
    define!(
        RepositoryHistory,
        "browse.repository_history",
        "查看",
        "查看整个工作副本的提交历史",
        &[Browse],
        ["L"]
    ),
    define!(
        ProjectSwitch,
        "browse.projects",
        "查看",
        "切换登记的工作副本",
        &[Browse],
        ["ctrl+p"]
    ),
    define!(
        RepositoryBrowse,
        "browse.repository",
        "查看",
        "浏览远端仓库与检出目录",
        &[Browse],
        ["V", "v"]
    ),
    define!(
        WorkflowOpen,
        "browse.workflow",
        "子面板",
        "打开分支、标签、切换与合并预演",
        &[Browse],
        ["B", "b"]
    ),
    define!(
        ConflictOpen,
        "browse.conflicts",
        "子面板",
        "打开冲突处理",
        &[Browse],
        ["X", "x"]
    ),
    define!(
        Select,
        "browse.select",
        "提交",
        "勾选当前文件或批选目录内改动",
        &[Browse],
        ["space"]
    ),
    define!(
        SelectAll,
        "browse.select_all",
        "提交",
        "全选当前筛选范围内改动，含折叠项",
        &[Browse, Context::Confirm],
        ["ctrl+a"]
    ),
    define!(
        InvertSelection,
        "browse.invert_selection",
        "提交",
        "反选当前筛选范围内改动",
        &[Browse],
        ["i"]
    ),
    define!(
        ClearSelection,
        "browse.clear_selection",
        "提交",
        "清空提交勾选",
        &[Browse, Context::Confirm],
        ["ctrl+r"]
    ),
    define!(
        Blame,
        "browse.blame",
        "查看",
        "逐行追溯最后修改的作者和版本",
        &[Browse],
        ["ctrl+b"]
    ),
    define!(
        Info,
        "browse.info",
        "查看",
        "显示工作副本根、URL、版本与 UUID",
        &[Browse],
        ["I"]
    ),
    define!(
        Health,
        "browse.health",
        "查看",
        "检查工作副本冲突、锁和缺失",
        &[Browse],
        ["H", "h"]
    ),
    define!(
        Update,
        "browse.update",
        "改动",
        "更新工作副本到最新版本",
        &[Browse],
        ["u"]
    ),
    define!(
        UpdateRevision,
        "browse.update_revision",
        "改动",
        "选择目标版本后更新工作副本",
        &[Browse],
        ["U"]
    ),
    define!(
        Lock,
        "browse.lock",
        "改动",
        "核对范围后加锁或解锁",
        &[Browse],
        ["ctrl+l"]
    ),
    define!(
        Cleanup,
        "browse.cleanup",
        "改动",
        "打开工作副本清理确认",
        &[Browse],
        ["ctrl+k"]
    ),
    define!(
        Mouse,
        "browse.mouse",
        "其他",
        "切换鼠标捕获",
        &[Browse, Preview],
        ["M"]
    ),
    define!(
        PreviewToggle,
        "preview.toggle",
        "查看",
        "本地改动文本切换全文与 diff",
        &[Preview, Diff],
        ["v"]
    ),
    define!(
        Search,
        "search",
        "搜索",
        "按当前页面搜索路径、提交或预览正文",
        &[Browse, Preview, Diff, Log, LogDetails, Projects, Standalone],
        ["/"]
    ),
    define!(
        NextMatch,
        "preview.next_match",
        "搜索",
        "跳到下一处预览搜索命中",
        &[Preview, Diff, Standalone],
        ["n"]
    ),
    define!(
        PreviousMatch,
        "preview.previous_match",
        "搜索",
        "跳到上一处预览搜索命中",
        &[Preview, Diff, Standalone],
        ["N"]
    ),
    define!(
        NextHunk,
        "preview.next_hunk",
        "改动",
        "跳到下一个 diff 改动块",
        &[Preview, Diff],
        ["]"]
    ),
    define!(
        PreviousHunk,
        "preview.previous_hunk",
        "改动",
        "跳到上一个 diff 改动块",
        &[Preview, Diff],
        ["["]
    ),
    define!(
        MarkRevision,
        "history.mark",
        "查看",
        "标记或取消版本区间对比基准",
        &[Log, LogDetails],
        ["d"]
    ),
    define!(
        CompareRevisions,
        "history.compare",
        "查看",
        "查看基准与选中版本的区间 diff",
        &[Log, LogDetails],
        ["D"]
    ),
    define!(
        HistoryDates,
        "history.dates",
        "查看",
        "设置提交历史的开始、结束日期（含当天）",
        &[Log, LogDetails],
        ["t"]
    ),
    define!(
        MoreHistory,
        "history.more",
        "查看",
        "加载更早的仓库或路径历史",
        &[Log, LogDetails],
        ["N", "n"]
    ),
    define!(
        RevertRevision,
        "history.revert",
        "改动",
        "整个工作副本回退到选中版本；路径历史禁用",
        &[Log, LogDetails],
        ["r"]
    ),
    define!(
        PersonalRefresh,
        "personal.refresh",
        "提交信息历史",
        "重新读取本机保存的提交信息",
        &[PersonalHistory],
        ["R", "r"]
    ),
    define!(
        NoticeCopy,
        "notice.copy",
        "其他",
        "复制通知完整内容",
        &[NoticeContext],
        ["y", "Y"]
    ),
    define!(
        Up,
        "navigation.up",
        "导航",
        "向上选择或阅读；大写 K 仅预览区",
        MOVING,
        ["up", "k"]
    ),
    define!(
        Up,
        "navigation.up",
        "导航",
        "向上选择或阅读；大写 K 仅预览区",
        &[Preview],
        ["K"]
    ),
    define!(
        Down,
        "navigation.down",
        "导航",
        "向下选择或阅读；大写 J 仅预览区",
        MOVING,
        ["down", "j"]
    ),
    define!(
        Down,
        "navigation.down",
        "导航",
        "向下选择或阅读；大写 J 仅预览区",
        &[Preview],
        ["J"]
    ),
    define!(
        Left,
        "navigation.left",
        "导航",
        "向左阅读、切分类或返回父目录",
        HORIZONTAL,
        ["left", "h"]
    ),
    define!(
        Right,
        "navigation.right",
        "导航",
        "向右阅读、切分类或进入目录",
        HORIZONTAL,
        ["right", "l"]
    ),
    define!(
        PageUp,
        "navigation.page_up",
        "导航",
        "向上翻阅一页",
        READING,
        ["pageup", "ctrl+u"]
    ),
    define!(
        PageUp,
        "navigation.page_up",
        "导航",
        "向上翻阅一页",
        &[Diff, Standalone],
        ["u"]
    ),
    define!(
        PageDown,
        "navigation.page_down",
        "导航",
        "向下翻阅一页",
        READING,
        ["pagedown", "ctrl+d"]
    ),
    define!(
        PageDown,
        "navigation.page_down",
        "导航",
        "向下翻阅一页",
        &[Diff, Standalone],
        ["d"]
    ),
    define!(
        Home,
        "navigation.home",
        "导航",
        "跳到阅读内容开头",
        READING,
        ["home", "g"]
    ),
    define!(
        Home,
        "navigation.home",
        "导航",
        "跳到远端目录开头",
        &[Repo],
        ["home"]
    ),
    define!(
        End,
        "navigation.end",
        "导航",
        "跳到阅读内容末尾",
        READING,
        ["end", "G"]
    ),
    define!(
        End,
        "navigation.end",
        "导航",
        "跳到远端目录末尾",
        &[Repo],
        ["end"]
    ),
    define!(
        PageLeft,
        "navigation.page_left",
        "导航",
        "横向向左翻页",
        &[Preview, Diff, LogDetails, Standalone],
        ["<", ","]
    ),
    define!(
        PageRight,
        "navigation.page_right",
        "导航",
        "横向向右翻页",
        &[Preview, Diff, LogDetails, Standalone],
        [">", "."]
    ),
    define!(
        HorizontalHome,
        "navigation.horizontal_home",
        "导航",
        "回到当前行最左侧",
        &[Preview, Diff, LogDetails, Standalone],
        ["0"]
    ),
    define!(
        FocusNext,
        "navigation.focus_next",
        "导航",
        "切换到下一个面板或字段",
        FOCUSING,
        ["tab"]
    ),
    define!(
        FocusPrevious,
        "navigation.focus_previous",
        "导航",
        "切换到上一个面板或字段",
        FOCUSING,
        ["backtab"]
    ),
    define!(
        Open,
        "navigation.open",
        "导航",
        "打开或确认当前选中项",
        &[
            Browse,
            Preview,
            Log,
            LogDetails,
            Repo,
            Projects,
            PersonalHistory,
        ],
        ["enter"]
    ),
    define!(
        Close,
        "navigation.close",
        "导航",
        "按当前页面返回或退出；Esc 始终可用",
        &[
            Browse,
            Preview,
            Diff,
            Log,
            LogDetails,
            Repo,
            Projects,
            PersonalHistory,
            HelpContext,
            NoticeContext,
            Standalone
        ],
        ["q"]
    ),
    define!(
        Close,
        "navigation.close",
        "导航",
        "历史列表中关闭当前历史",
        &[Log],
        ["l", "L"]
    ),
    define!(
        Close,
        "navigation.close",
        "导航",
        "历史详情中关闭当前历史",
        &[LogDetails],
        ["L"]
    ),
    define!(
        PreviewUp,
        "browse.preview_up",
        "导航",
        "文件树焦点下向上滚动预览",
        &[Browse],
        ["K"]
    ),
    define!(
        PreviewDown,
        "browse.preview_down",
        "导航",
        "文件树焦点下向下滚动预览",
        &[Browse],
        ["J"]
    ),
    define!(
        PreviewPageUp,
        "browse.preview_page_up",
        "导航",
        "文件树焦点下向上翻阅预览",
        &[Browse],
        ["ctrl+u"]
    ),
    define!(
        PreviewPageDown,
        "browse.preview_page_down",
        "导航",
        "文件树焦点下向下翻阅预览",
        &[Browse],
        ["ctrl+d"]
    ),
    define!(
        PersonalScrollUp,
        "personal.scroll_up",
        "提交信息历史",
        "向上阅读完整提交说明",
        &[PersonalHistory],
        ["K"]
    ),
    define!(
        PersonalScrollDown,
        "personal.scroll_down",
        "提交信息历史",
        "向下阅读完整提交说明",
        &[PersonalHistory],
        ["J"]
    ),
];

impl Action {
    /// 动作所属页面来自同一份定义；未绑定快捷键不等于禁止按钮或命令入口。
    pub(crate) fn available_in(self, context: Context) -> bool {
        DEFINITIONS
            .iter()
            .any(|definition| definition.action == self && definition.contexts.contains(&context))
    }

    pub(crate) fn is_branch_navigation(self) -> bool {
        matches!(
            self,
            WorkflowBranch | WorkflowTag | WorkflowSwitch | WorkflowMerge
        )
    }

    fn short_label(self) -> &'static str {
        match self {
            Help => "帮助",
            Notice => "通知",
            PersonalOpen => "提交信息历史",
            CommitSubmit => "提交",
            CommitGenerate => "生成",
            CommitClear => "清空",
            WorkflowBranch => "分支",
            WorkflowTag => "标签",
            WorkflowSwitch => "切换",
            WorkflowMerge => "合并预演",
            WorkflowPrepare => "准备",
            Refresh => "刷新",
            _ => DEFINITIONS
                .iter()
                .find(|definition| definition.action == self)
                .map_or("操作", |definition| definition.description),
        }
    }

    pub(crate) fn id(self) -> &'static str {
        DEFINITIONS
            .iter()
            .find(|definition| definition.action == self)
            .map(|definition| definition.id)
            .expect("每个动作都有定义")
    }

    pub(crate) fn canonical_key(self, context: Context) -> KeyEvent {
        let plain = KeyModifiers::NONE;
        let control = KeyModifiers::CONTROL;
        let (code, modifiers) = match self {
            Help => (KeyCode::F(1), plain),
            Notice => (KeyCode::F(4), plain),
            PersonalOpen => (KeyCode::F(3), plain),
            CommitSubmit | WorkflowPrepare => (KeyCode::Char('s'), control),
            CommitGenerate => (KeyCode::Char('g'), control),
            CommitClear => (KeyCode::Char('k'), control | KeyModifiers::ALT),
            WorkflowBranch => (KeyCode::F(1), plain),
            WorkflowTag => (KeyCode::F(2), plain),
            WorkflowSwitch => (KeyCode::F(3), plain),
            WorkflowMerge => (KeyCode::F(4), plain),
            Refresh | PersonalRefresh => (KeyCode::Char('R'), plain),
            OpenCommit => (KeyCode::Char('C'), plain),
            ToggleFiles => (KeyCode::Char('T'), plain),
            Sort => (KeyCode::Char('S'), plain),
            Add => (KeyCode::Char('a'), plain),
            AddAll => (KeyCode::Char('A'), plain),
            Revert | RevertRevision => (KeyCode::Char('r'), plain),
            Delete | MarkRevision => (KeyCode::Char('d'), plain),
            RemoveKeepLocal | CompareRevisions => (KeyCode::Char('D'), plain),
            Edit => (KeyCode::Char('E'), plain),
            OpenExternal => (KeyCode::Char('o'), plain),
            PathHistory => (KeyCode::Char('l'), plain),
            RepositoryHistory => (KeyCode::Char('L'), plain),
            ProjectSwitch => (KeyCode::Char('p'), control),
            RepositoryBrowse => (KeyCode::Char('V'), plain),
            WorkflowOpen => (KeyCode::Char('B'), plain),
            ConflictOpen => (KeyCode::Char('X'), plain),
            Select => (KeyCode::Char(' '), plain),
            SelectAll => (KeyCode::Char('a'), control),
            InvertSelection => (KeyCode::Char('i'), plain),
            ClearSelection => (KeyCode::Char('r'), control),
            Blame => (KeyCode::Char('b'), control),
            Info => (KeyCode::Char('I'), plain),
            Health => (KeyCode::Char('H'), plain),
            Update => (KeyCode::Char('u'), plain),
            UpdateRevision => (KeyCode::Char('U'), plain),
            Lock => (KeyCode::Char('l'), control),
            Cleanup => (KeyCode::Char('k'), control),
            Mouse => (KeyCode::Char('M'), plain),
            PreviewToggle => (KeyCode::Char('v'), plain),
            Search => (KeyCode::Char('/'), plain),
            NextMatch => (KeyCode::Char('n'), plain),
            HistoryDates => (KeyCode::Char('t'), plain),
            PreviousMatch | MoreHistory => (KeyCode::Char('N'), plain),
            NextHunk => (KeyCode::Char(']'), plain),
            PreviousHunk => (KeyCode::Char('['), plain),
            NoticeCopy => (KeyCode::Char('y'), plain),
            Up => (KeyCode::Up, plain),
            Down => (KeyCode::Down, plain),
            Left => (KeyCode::Left, plain),
            Right => (KeyCode::Right, plain),
            PageUp => (KeyCode::PageUp, plain),
            PageDown => (KeyCode::PageDown, plain),
            Home if context == Diff => (KeyCode::Char('g'), plain),
            Home => (KeyCode::Home, plain),
            End => (KeyCode::End, plain),
            PageLeft => (KeyCode::Char('<'), plain),
            PageRight => (KeyCode::Char('>'), plain),
            HorizontalHome => (KeyCode::Char('0'), plain),
            FocusNext => (KeyCode::Tab, plain),
            FocusPrevious => (KeyCode::BackTab, plain),
            Open => (KeyCode::Enter, plain),
            Close => (KeyCode::Char('q'), plain),
            PreviewUp | PersonalScrollUp => (KeyCode::Char('K'), plain),
            PreviewDown | PersonalScrollDown => (KeyCode::Char('J'), plain),
            PreviewPageUp => (KeyCode::Char('u'), control),
            PreviewPageDown => (KeyCode::Char('d'), control),
        };
        KeyEvent::new(code, modifiers)
    }
}

fn exclusively_textual(action: Action) -> bool {
    matches!(
        action,
        CommitSubmit
            | CommitGenerate
            | CommitClear
            | WorkflowBranch
            | WorkflowTag
            | WorkflowSwitch
            | WorkflowMerge
            | WorkflowPrepare
    )
}

impl Default for KeyMap {
    fn default() -> Self {
        let bindings = defaults();
        let mut legacy = bindings.clone();
        // 这些历史别名不再是默认入口，仍必须阻断，不能漏到旧提交 handler。
        for source in ["ctrl+enter", "alt+enter"] {
            merge_binding(
                &mut legacy,
                CommitSubmit,
                &[Commit],
                parse_sequence(source).expect("内部别名合法"),
            );
        }
        Self {
            bindings,
            legacy,
            pending: None,
        }
    }
}

fn defaults() -> Vec<Binding> {
    let mut bindings = Vec::new();
    for definition in DEFINITIONS {
        for source in definition.defaults {
            merge_binding(
                &mut bindings,
                definition.action,
                definition.contexts,
                parse_sequence(source).expect("内部默认键合法"),
            );
        }
    }
    bindings
}

fn merge_binding(
    bindings: &mut Vec<Binding>,
    action: Action,
    contexts: &[Context],
    sequence: Sequence,
) {
    if let Some(binding) = bindings
        .iter_mut()
        .find(|binding| binding.action == action && binding.sequence == sequence)
    {
        for context in contexts {
            if !binding.contexts.contains(context) {
                binding.contexts.push(*context);
            }
        }
    } else {
        bindings.push(Binding {
            action,
            contexts: contexts.to_vec(),
            sequence,
        });
    }
}

impl KeyMap {
    pub(crate) fn from_config(raw: Option<&toml::Value>) -> (Self, Vec<String>) {
        let mut map = Self::default();
        let Some(raw) = raw else {
            return (map, Vec::new());
        };
        let Some(table) = raw.as_table() else {
            return (map, vec!["keymap 必须是动作名到按键数组的 TOML 表".into()]);
        };
        let mut errors = Vec::new();
        if table.len() > 128 {
            return (map, vec!["keymap 最多允许 128 个动作".into()]);
        }
        for (id, value) in table {
            let Some(definition) = DEFINITIONS.iter().find(|definition| definition.id == id) else {
                errors.push(format!("未知快捷键动作 {id:?}"));
                continue;
            };
            let Some(values) = value.as_array() else {
                errors.push(format!("{id}: 必须使用字符串数组，例如 [\"alt+h\"]"));
                continue;
            };
            if values.len() > 16 {
                errors.push(format!("{id}: 最多允许 16 个按键别名"));
                continue;
            }
            let mut sequences = Vec::new();
            for value in values {
                let Some(source) = value.as_str() else {
                    errors.push(format!("{id}: 每个按键必须是字符串"));
                    continue;
                };
                match parse_sequence(source) {
                    Ok(sequence)
                        if exclusively_textual(definition.action)
                            && sequence.0.len() == 1
                            && sequence.0[0].printable() =>
                    {
                        errors.push(format!(
                            "{id}: 编辑态动作需使用 Ctrl/Alt、功能键或双键序列，普通字符保留为正文"
                        ));
                    }
                    Ok(sequence)
                        if matches!(
                            definition.action,
                            CommitSubmit | CommitGenerate | CommitClear
                        ) && sequence.0.as_slice()
                            == [Key::new(KeyCode::Enter, KeyModifiers::NONE)] =>
                    {
                        errors.push(format!("{id}: 普通 Enter 保留为提交说明换行"));
                    }
                    Ok(sequence)
                        if matches!(
                            definition.action,
                            CommitSubmit | CommitGenerate | CommitClear
                        ) && sequence.0.len() == 1
                            && commit_editor_key(sequence.0[0]) =>
                    {
                        errors.push(format!("{id}: {} 保留为提交说明编辑键", sequence.display()));
                    }
                    Ok(sequence) if sequences.contains(&sequence) => {
                        errors.push(format!("{id}: 重复按键 {}", sequence.display()))
                    }
                    Ok(sequence) => sequences.push(sequence),
                    Err(error) => errors.push(format!("{id}: {error}")),
                }
            }
            map.bindings
                .retain(|binding| binding.action != definition.action);
            for row in DEFINITIONS
                .iter()
                .filter(|row| row.action == definition.action)
            {
                for sequence in &sequences {
                    merge_binding(
                        &mut map.bindings,
                        definition.action,
                        row.contexts,
                        sequence.clone(),
                    );
                }
            }
        }
        errors.extend(validate(&map.bindings));
        if errors.is_empty() {
            (map, errors)
        } else {
            (Self::default(), errors)
        }
    }

    pub(crate) fn resolve(
        &mut self,
        context: Context,
        event: KeyEvent,
        text_input: bool,
    ) -> Resolution {
        if event.kind == KeyEventKind::Release {
            return Resolution::Consumed;
        }
        if event
            .modifiers
            .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
        {
            // 不认识的修饰键不能落入只检查 Char 的旧 handler。
            self.pending = None;
            return Resolution::Consumed;
        }
        let key = Key::new(event.code, event.modifiers);
        if let Some(pending) = self.pending.take() {
            if key.code == KeyCode::Esc
                || pending.context != context
                || pending.text_input != text_input
            {
                return Resolution::Consumed;
            }
            return self
                .bindings
                .iter()
                .find(|binding| {
                    binding.contexts.contains(&context)
                        && binding.sequence.0.as_slice() == [pending.first, key]
                })
                .map_or(Resolution::Consumed, |binding| {
                    Resolution::Action(binding.action)
                });
        }
        // 编辑态的可打印字符属于正文。搜索/提交文本都采用同一保护。
        if protected_input_key(context, key, text_input) {
            return Resolution::Pass;
        }
        // Esc 不可映射；即使禁用了其他退出键，仍走已有安全返回路径。
        if key.code == KeyCode::Esc {
            return Resolution::Pass;
        }
        let mut prefix = false;
        for binding in &self.bindings {
            if !binding.contexts.contains(&context) || binding.sequence.0.first() != Some(&key) {
                continue;
            }
            if binding.sequence.0.len() == 1 {
                return Resolution::Action(binding.action);
            }
            prefix = true;
        }
        if prefix {
            self.pending = Some(Pending {
                context,
                first: key,
                text_input,
            });
            return Resolution::Pending;
        }
        if matches!(key.code, KeyCode::F(_)) {
            return Resolution::Consumed;
        }
        if self.legacy.iter().any(|binding| {
            binding.contexts.contains(&context) && binding.sequence.0.as_slice() == [key]
        }) {
            return Resolution::Consumed;
        }
        if !text_input
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && self.legacy.iter().any(|binding| {
                binding.contexts.contains(&context)
                    && binding.sequence.0.len() == 1
                    && binding.sequence.0[0].modifiers.is_empty()
                    && binding.sequence.0[0].code == key.code
            })
        {
            // 老 handler 常只匹配 Char('r') 而忽略修饰位，未知 Alt+r/Ctrl+r
            // 不得借它绕过改绑或意外进入撤销等操作。
            return Resolution::Consumed;
        }
        Resolution::Pass
    }

    pub(crate) fn pending_hint(&self) -> Option<String> {
        let pending = self.pending.as_ref()?;
        let choices = self
            .bindings
            .iter()
            .filter(|binding| {
                binding.contexts.contains(&pending.context)
                    && binding.sequence.0.len() == 2
                    && binding.sequence.0[0] == pending.first
            })
            .map(|binding| {
                format!(
                    "{} {}",
                    binding.sequence.0[1].display(),
                    binding.action.short_label()
                )
            })
            .collect::<Vec<_>>();
        Some(format!(
            "{} … Esc 取消 · {}",
            pending.first.display(),
            choices.join(" / ")
        ))
    }

    /// 粘贴和外部交互不能留下半个序列，避免后续正文完成一个旧命令。
    pub(crate) fn cancel_pending(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub(crate) fn label(&self, action: &str) -> String {
        let context = DEFINITIONS
            .iter()
            .find(|definition| definition.id == action)
            .and_then(|definition| definition.contexts.first())
            .copied();
        self.label_for_context(action, context)
    }

    /// 页面提示必须按页面取别名，例如仓库的 r 不能被展示成主界面的刷新键。
    pub(crate) fn label_in(&self, action: &str, context: Context) -> String {
        self.label_for_context(action, Some(context))
    }

    fn label_for_context(&self, action: &str, context: Option<Context>) -> String {
        let mut labels = Vec::new();
        for binding in self.bindings.iter().filter(|binding| {
            binding.action.id() == action
                && context.is_none_or(|context| binding.contexts.contains(&context))
                && !(binding.sequence.0.len() == 1
                    && context.is_some_and(|context| {
                        protected_input_key(context, binding.sequence.0[0], text_context(context))
                    }))
        }) {
            let label = binding.sequence.display();
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        if labels.is_empty() {
            "未绑定".into()
        } else {
            labels.join(" / ")
        }
    }

    pub(crate) fn help_entries(&self) -> Vec<BindingHelp> {
        let mut entries: Vec<BindingHelp> = Vec::new();
        for definition in DEFINITIONS {
            if entries.iter().any(|entry| entry.action == definition.id) {
                continue;
            }
            entries.push(BindingHelp {
                category: definition.category,
                action: definition.id,
                command: definition.action,
                keys: self.label(definition.id),
                description: definition.description,
                context: self.action_contexts(definition.action),
            });
        }
        entries
    }

    fn action_contexts(&self, action: Action) -> String {
        let mut contexts = Vec::new();
        for binding in self
            .bindings
            .iter()
            .filter(|binding| binding.action == action)
        {
            for &context in &binding.contexts {
                if binding.sequence.0.len() == 1
                    && protected_input_key(context, binding.sequence.0[0], text_context(context))
                {
                    continue;
                }
                let name = context_name(context);
                if !contexts.contains(&name) {
                    contexts.push(name);
                }
            }
        }
        if contexts.is_empty() {
            "当前未绑定".into()
        } else {
            contexts.join("、")
        }
    }
}

fn text_context(context: Context) -> bool {
    matches!(
        context,
        Context::Commit
            | Context::Workflow
            | Context::Checkout
            | Context::ProjectSearch
            | Context::Search
            | Context::PreviewSearch
            | Context::Help
    )
}

/// 解析、提示与作用域使用同一保护规则，避免显示实际不可执行的编辑态入口。
fn protected_input_key(context: Context, key: Key, text_input: bool) -> bool {
    (text_input && key.printable())
        || (context == Commit && key == Key::new(KeyCode::Enter, KeyModifiers::NONE))
        || (context == Commit && commit_editor_key(key))
        // 帮助输入框用 Ctrl+U 清空，不能继续落到阅读面板的向上翻页。
        || (context == HelpContext && key == Key::new(KeyCode::Char('u'), KeyModifiers::CONTROL))
}

/// 提交框的终端编辑键优先于全局动作；帮助和通知通过提交框按钮打开。
fn commit_editor_key(key: Key) -> bool {
    (key.modifiers == KeyModifiers::CONTROL
        && matches!(
            key.code,
            KeyCode::Char(
                'a' | 'b'
                    | 'd'
                    | 'e'
                    | 'f'
                    | 'h'
                    | 'j'
                    | 'k'
                    | 'n'
                    | 'p'
                    | 'r'
                    | 'u'
                    | 'w'
                    | 'y'
                    | 'z'
                    | '_'
            ) | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::Backspace
                | KeyCode::Delete
        ))
        || (key.modifiers == KeyModifiers::ALT
            && matches!(
                key.code,
                KeyCode::Char('b' | 'f' | 'd') | KeyCode::Backspace | KeyCode::Delete
            ))
}

fn context_name(context: Context) -> &'static str {
    match context {
        Context::Browse => "文件树",
        Context::Preview => "内嵌预览",
        Context::Commit => "提交编辑",
        Context::PersonalHistory => "提交信息历史",
        Context::Log => "历史列表",
        Context::LogDetails => "历史详情",
        Context::Diff => "全屏预览",
        Context::Workflow => "分支与标签",
        Context::Checkout => "检出",
        Context::Repo => "仓库",
        Context::Projects => "项目列表",
        Context::ProjectSearch => "项目搜索",
        Context::Search => "路径/历史搜索",
        Context::PreviewSearch => "预览搜索",
        Context::Help => "帮助",
        Context::Notice => "通知",
        Context::Confirm => "确认",
        Context::Conflict => "冲突处理",
        Context::Standalone => "独立预览",
    }
}

fn validate(bindings: &[Binding]) -> Vec<String> {
    let mut errors = Vec::new();
    for (index, left) in bindings.iter().enumerate() {
        for right in &bindings[index + 1..] {
            if !left
                .contexts
                .iter()
                .any(|context| right.contexts.contains(context))
            {
                continue;
            }
            let common = left.sequence.0.len().min(right.sequence.0.len());
            if left.sequence.0[..common] == right.sequence.0[..common] {
                errors.push(format!(
                    "快捷键冲突：{} ({}) 与 {} ({}) 在同一页面重复或形成歧义前缀",
                    left.action.id(),
                    left.sequence.display(),
                    right.action.id(),
                    right.sequence.display()
                ));
                if errors.len() == 16 {
                    return errors;
                }
            }
        }
    }
    errors
}

fn parse_sequence(source: &str) -> Result<Sequence, String> {
    if source.len() > 128 {
        return Err("按键描述不能超过 128 字节".into());
    }
    let parts = source.split_whitespace().collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 2 {
        return Err(format!("无效按键 {source:?}：应为一个键或两键序列"));
    }
    let keys = parts
        .into_iter()
        .map(parse_key)
        .collect::<Result<Vec<_>, _>>()?;
    if keys.iter().any(|key| key.code == KeyCode::Esc) {
        return Err("Esc 保留为安全返回或取消序列，不可重新映射".into());
    }
    if keys.len() == 2
        && !keys[0]
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        && !matches!(keys[0].code, KeyCode::F(_))
    {
        return Err(format!(
            "{source:?}: 序列前缀必须带 Ctrl/Alt 或使用功能键，不能吞掉普通输入"
        ));
    }
    Ok(Sequence(keys))
}

fn parse_key(source: &str) -> Result<Key, String> {
    let mut parts = source.split('+').collect::<Vec<_>>();
    if parts.iter().any(|part| part.is_empty()) {
        return Err(format!("无效按键 {source:?}：加号请写为 Plus"));
    }
    let name = parts.pop().unwrap_or_default();
    let mut modifiers = KeyModifiers::NONE;
    for modifier in parts {
        let flag = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => return Err(format!("未知修饰键 {modifier:?}")),
        };
        if modifiers.contains(flag) {
            return Err(format!("重复修饰键 {modifier:?}"));
        }
        modifiers.insert(flag);
    }
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "space" => KeyCode::Char(' '),
        "plus" => KeyCode::Char('+'),
        "backspace" => KeyCode::Backspace,
        "esc" | "escape" => KeyCode::Esc,
        "up" | "↑" => KeyCode::Up,
        "down" | "↓" => KeyCode::Down,
        "left" | "←" => KeyCode::Left,
        "right" | "→" => KeyCode::Right,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdown" | "pgdn" => KeyCode::PageDown,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        _ if lower.len() > 1
            && lower.starts_with('f')
            && lower[1..].chars().all(|ch| ch.is_ascii_digit()) =>
        {
            let number = lower[1..]
                .parse::<u8>()
                .ok()
                .filter(|number| (1..=24).contains(number))
                .ok_or_else(|| format!("无效功能键 {name:?}，仅支持 F1–F24"))?;
            KeyCode::F(number)
        }
        _ => {
            let mut chars = name.chars();
            let ch = chars
                .next()
                .filter(|ch| !ch.is_control())
                .ok_or_else(|| format!("无效按键 {name:?}"))?;
            if chars.next().is_some() {
                return Err(format!("未知按键名 {name:?}"));
            }
            if modifiers.contains(KeyModifiers::SHIFT) && ch.is_ascii_digit() {
                return Err(format!(
                    "{source:?}: 请直接填写产生的字符，例如 !，不要用 Shift+数字"
                ));
            }
            KeyCode::Char(ch)
        }
    };
    let key = Key::new(code, modifiers);
    // 这些传统控制字节会作为具名键到达，不能展示无法命中的 Ctrl 字符入口。
    // 显式使用具名键才能经过冲突检查、Esc 保留和提交编辑器的换行保护。
    if key.modifiers == KeyModifiers::CONTROL {
        let actual = match key.code {
            KeyCode::Char('i') => Some("Tab"),
            KeyCode::Char('m') => Some("Enter"),
            KeyCode::Char('[') => Some("Esc（已保留，不可改绑）"),
            _ => None,
        };
        if let Some(actual) = actual {
            return Err(format!(
                "{source:?}: 传统终端将其作为 {actual} 接收，请使用对应键名或其他组合键"
            ));
        }
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(source: &str) -> KeyEvent {
        parse_key(source).unwrap().event()
    }

    fn resolve(map: &mut KeyMap, context: Context, source: &str) -> Resolution {
        map.resolve(context, key(source), false)
    }

    fn chord(map: &mut KeyMap, context: Context, source: &str, text: bool) -> Resolution {
        let parts = source.split_whitespace().collect::<Vec<_>>();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            map.resolve(context, key(parts[0]), text),
            Resolution::Pending
        );
        map.resolve(context, key(parts[1]), text)
    }

    fn configured(source: &str) -> KeyMap {
        let raw = source.parse::<toml::Value>().unwrap();
        let (map, errors) = KeyMap::from_config(Some(&raw));
        assert!(errors.is_empty(), "有效测试配置不应报错：{errors:?}");
        map
    }

    #[test]
    fn defaults_have_no_conflicts_or_prefix_sequences() {
        let map = KeyMap::default();
        assert!(
            validate(&map.bindings).is_empty(),
            "{:?}",
            validate(&map.bindings)
        );
        assert!(map
            .bindings
            .iter()
            .all(|binding| binding.sequence.0.len() == 1));
        assert!(map
            .bindings
            .iter()
            .filter(|binding| matches!(binding.sequence.0[0].code, KeyCode::F(_)))
            .all(|binding| !matches!(binding.sequence.0[0].code, KeyCode::F(_))));
        assert!(!map.help_entries().is_empty());
        assert!(map
            .help_entries()
            .iter()
            .all(|entry| !entry.keys.is_empty()));
        for action in DEFINITIONS.iter().map(|definition| definition.action) {
            assert!(!action.id().is_empty());
            let _ = action.canonical_key(Browse);
        }
    }

    #[test]
    fn common_actions_execute_with_one_chord_without_a_prefix() {
        let mut map = KeyMap::default();
        for (context, source, action, text_input) in [
            (Browse, "ctrl+p", ProjectSwitch, false),
            (Browse, "ctrl+o", PersonalOpen, false),
            (Commit, "ctrl+o", PersonalOpen, true),
            (Browse, "ctrl+n", Notice, false),
            (Browse, "ctrl+y", Help, false),
            (Workflow, "ctrl+b", WorkflowBranch, true),
            (Workflow, "ctrl+t", WorkflowTag, true),
            (Workflow, "ctrl+w", WorkflowSwitch, true),
            (Workflow, "ctrl+e", WorkflowMerge, true),
            (Workflow, "ctrl+s", WorkflowPrepare, true),
            (Commit, "ctrl+s", CommitSubmit, true),
            (Commit, "ctrl+g", CommitGenerate, true),
        ] {
            assert_eq!(
                map.resolve(context, key(source), text_input),
                Resolution::Action(action),
                "{context:?} {source}"
            );
            assert!(map.pending_hint().is_none());
        }
    }

    #[test]
    fn default_help_never_advertises_ctrl_x_prefixes() {
        let map = KeyMap::default();
        for entry in map.help_entries() {
            assert!(!entry.keys.contains("Ctrl+x"), "{}", entry.action);
        }
        assert_eq!(map.label_in("global.help", Commit), "未绑定");
        assert_eq!(map.label_in("global.notice", Commit), "未绑定");
    }

    #[test]
    fn commit_editor_keys_take_priority_without_function_key_defaults() {
        let mut map = KeyMap::default();
        for source in [
            "ctrl+a",
            "ctrl+e",
            "ctrl+u",
            "ctrl+k",
            "ctrl+w",
            "ctrl+y",
            "ctrl+n",
            "ctrl+p",
            "ctrl+z",
            "ctrl+r",
            "alt+b",
            "alt+f",
            "alt+d",
            "ctrl+left",
            "ctrl+right",
            "ctrl+home",
            "ctrl+end",
            "ctrl+backspace",
            "ctrl+delete",
        ] {
            assert_eq!(
                map.resolve(Commit, key(source), true),
                Resolution::Pass,
                "{source}"
            );
        }
        for source in ["f1", "f4"] {
            assert_eq!(map.resolve(Commit, key(source), true), Resolution::Consumed);
        }
        assert!(!map.label_in("global.help", Commit).contains("Ctrl+y"));
        assert!(!map.label_in("global.notice", Commit).contains("Ctrl+n"));
    }

    #[test]
    fn commit_actions_cannot_override_reserved_editing_keys() {
        for action in ["commit.submit", "commit.generate", "commit.clear"] {
            let raw: toml::Value = toml::from_str(&format!("\"{action}\" = [\"ctrl+u\"]")).unwrap();
            let (mut map, warnings) = KeyMap::from_config(Some(&raw));
            assert!(!warnings.is_empty(), "{action}");
            assert_eq!(map.resolve(Commit, key("ctrl+u"), true), Resolution::Pass);
        }
    }

    #[test]
    fn printable_input_and_editor_enter_are_preserved() {
        let mut map = KeyMap::default();
        for context in [
            Commit,
            SearchContext,
            PreviewSearch,
            ProjectSearch,
            Workflow,
            Checkout,
        ] {
            for source in ["?", "q", "v", "h", "r", "d", "Y", "space"] {
                assert_eq!(
                    map.resolve(context, key(source), true),
                    Resolution::Pass,
                    "{context:?} {source}"
                );
            }
            let expected = if context == Commit {
                Resolution::Pass
            } else {
                Resolution::Action(Help)
            };
            assert_eq!(map.resolve(context, key("ctrl+y"), true), expected);
        }
        assert_eq!(map.resolve(Commit, key("enter"), true), Resolution::Pass);
        assert_eq!(
            map.resolve(Commit, key("ctrl+s"), true),
            Resolution::Action(CommitSubmit)
        );
        assert_eq!(
            map.resolve(Commit, key("ctrl+enter"), true),
            Resolution::Consumed
        );
        assert_eq!(
            map.resolve(Commit, key("alt+enter"), true),
            Resolution::Consumed
        );
    }

    #[test]
    fn custom_binding_replaces_all_old_aliases_and_keeps_case_distinctions() {
        let mut map = configured(
            r#""browse.revert" = ["z"]
            "refresh" = ["ctrl+z"]
            "browse.edit" = ["ctrl+x e"]"#,
        );
        assert_eq!(resolve(&mut map, Browse, "z"), Resolution::Action(Revert));
        for old in ["r", "R", "e", "E", "alt+r", "alt+e", "ctrl+e"] {
            assert_eq!(
                resolve(&mut map, Browse, old),
                Resolution::Consumed,
                "{old}"
            );
        }
        assert_eq!(
            resolve(&mut map, Browse, "ctrl+z"),
            Resolution::Action(Refresh)
        );
        assert_eq!(
            chord(&mut map, Browse, "ctrl+x e", false),
            Resolution::Action(Edit)
        );
        assert_eq!(Revert.canonical_key(Browse), key("r"));
        assert_eq!(Refresh.canonical_key(Browse), key("R"));
    }

    #[test]
    fn empty_array_disables_action_without_blocking_escape_or_typing() {
        let mut map = configured(
            r#""global.help" = []
            "browse.edit" = []
            "commit.submit" = []"#,
        );
        assert_eq!(resolve(&mut map, Browse, "?"), Resolution::Consumed);
        assert_eq!(resolve(&mut map, Browse, "ctrl+y"), Resolution::Consumed);
        assert_eq!(map.resolve(Commit, key("?"), true), Resolution::Pass);
        assert_eq!(resolve(&mut map, Browse, "E"), Resolution::Consumed);
        assert_eq!(
            map.resolve(Commit, key("ctrl+s"), true),
            Resolution::Consumed
        );
        assert_eq!(resolve(&mut map, Browse, "esc"), Resolution::Pass);
        assert_eq!(map.label("global.help"), "未绑定");
    }

    #[test]
    fn invalid_second_key_and_escape_never_reach_dangerous_handlers() {
        let mut map = configured(
            r#""personal.open" = ["ctrl+x h"]
"commit.submit" = ["ctrl+x s"]"#,
        );
        for second in ["d", "Y", "z", "ctrl+s", "esc"] {
            assert_eq!(resolve(&mut map, Browse, "ctrl+x"), Resolution::Pending);
            assert!(map.pending_hint().unwrap().contains("Esc 取消"));
            assert_eq!(resolve(&mut map, Browse, second), Resolution::Consumed);
            assert!(map.pending_hint().is_none());
        }
        assert_eq!(resolve(&mut map, Browse, "esc"), Resolution::Pass);
        assert_eq!(resolve(&mut map, Browse, "ctrl+x"), Resolution::Pending);
        assert!(map.cancel_pending());
        assert!(!map.cancel_pending());
        assert_eq!(resolve(&mut map, Browse, "h"), Resolution::Action(Health));
    }

    #[test]
    fn changing_context_or_edit_state_cancels_the_old_prefix() {
        let mut map = configured(
            r#""personal.open" = ["ctrl+x h"]
"commit.submit" = ["ctrl+x s"]"#,
        );
        assert_eq!(resolve(&mut map, Browse, "ctrl+x"), Resolution::Pending);
        assert_eq!(map.resolve(Commit, key("s"), true), Resolution::Consumed);
        assert_eq!(
            map.resolve(Commit, key("ctrl+x"), true),
            Resolution::Pending
        );
        assert_eq!(map.resolve(Commit, key("s"), false), Resolution::Consumed);
        assert!(map.pending_hint().is_none());
    }

    #[test]
    fn function_keys_are_disabled_unless_explicitly_configured() {
        let mut map = KeyMap::default();
        for &context in APP {
            for number in 1..=24 {
                assert_eq!(
                    map.resolve(
                        context,
                        KeyEvent::new(KeyCode::F(number), KeyModifiers::NONE),
                        true
                    ),
                    Resolution::Consumed
                );
            }
        }
        let mut map = configured(r#""global.help" = ["F1"]"#);
        assert_eq!(resolve(&mut map, Browse, "f1"), Resolution::Action(Help));
        assert_eq!(
            map.resolve(Commit, key("f1"), true),
            Resolution::Action(Help)
        );
        assert_eq!(resolve(&mut map, Browse, "?"), Resolution::Consumed);
        let mut map = configured(
            r#""workflow.branch" = ["F1"]
"global.help" = []"#,
        );
        assert_eq!(
            map.resolve(Workflow, key("f1"), true),
            Resolution::Action(WorkflowBranch)
        );
        assert_eq!(resolve(&mut map, Browse, "f1"), Resolution::Consumed);
    }

    #[test]
    fn conflicting_bindings_and_prefixes_fall_back_as_a_whole() {
        for source in [
            r#""global.help" = ["R"]"#,
            r#""global.help" = ["ctrl+x"]
"personal.open" = ["ctrl+x h"]"#,
            r#""workflow.branch" = ["F1"]
                "global.help" = ["F1"]"#,
            r#""browse.revert" = ["ctrl+x z"]
                "browse.delete" = ["ctrl+x z"]"#,
        ] {
            let raw = source.parse::<toml::Value>().unwrap();
            let (mut map, errors) = KeyMap::from_config(Some(&raw));
            assert!(!errors.is_empty(), "{source}");
            assert_eq!(resolve(&mut map, Browse, "?"), Resolution::Action(Help));
            assert_eq!(resolve(&mut map, Browse, "r"), Resolution::Action(Revert));
        }
    }

    #[test]
    fn mutually_exclusive_pages_can_reuse_a_custom_key() {
        let mut map = configured(
            r#""browse.edit" = ["z"]
            "personal.refresh" = ["z"]"#,
        );
        assert_eq!(resolve(&mut map, Browse, "z"), Resolution::Action(Edit));
        assert_eq!(
            resolve(&mut map, PersonalHistory, "z"),
            Resolution::Action(PersonalRefresh)
        );
        assert_eq!(resolve(&mut map, Browse, "e"), Resolution::Consumed);
        assert_eq!(
            resolve(&mut map, PersonalHistory, "r"),
            Resolution::Consumed
        );
    }

    #[test]
    fn parser_normalizes_printable_shift_control_letters_and_backtab() {
        assert_eq!(parse_key("shift+a").unwrap(), parse_key("A").unwrap());
        assert_eq!(
            parse_key("ctrl+shift+A").unwrap(),
            parse_key("Ctrl+a").unwrap()
        );
        assert_eq!(
            parse_key("shift+tab").unwrap(),
            parse_key("backtab").unwrap()
        );
        assert_eq!(
            parse_key("?").unwrap(),
            Key::new(KeyCode::Char('?'), KeyModifiers::SHIFT)
        );
        assert_eq!(
            parse_key("R").unwrap(),
            Key::new(KeyCode::Char('R'), KeyModifiers::SHIFT)
        );
        assert_eq!(
            parse_key("shift+left").unwrap().modifiers,
            KeyModifiers::SHIFT
        );
        assert_eq!(parse_key("f").unwrap().code, KeyCode::Char('f'));
        assert_eq!(parse_key("F").unwrap().code, KeyCode::Char('F'));
        assert_eq!(parse_key("ctrl+plus").unwrap().code, KeyCode::Char('+'));
        assert_eq!(parse_key("中").unwrap().code, KeyCode::Char('中'));
    }

    #[test]
    fn ambiguous_control_character_aliases_are_rejected_before_binding() {
        for (source, actual) in [
            ("ctrl+m", "Enter"),
            ("control+shift+M", "Enter"),
            ("ctrl+i", "Tab"),
            ("ctrl+shift+I", "Tab"),
            ("ctrl+[", "Esc"),
        ] {
            let raw: toml::Value = format!("\"navigation.close\" = [\"{source}\"]")
                .parse()
                .unwrap();
            let (mut map, warnings) = KeyMap::from_config(Some(&raw));
            assert!(
                warnings.iter().any(|warning| warning.contains(actual)),
                "{source}"
            );
            assert_eq!(
                resolve(&mut map, Standalone, "q"),
                Resolution::Action(Close)
            );
            assert_eq!(map.resolve(Commit, key("enter"), true), Resolution::Pass);
        }
        // 实际 PTY 可区分这两个字符，不应把它们一并拒绝。
        assert!(parse_key("ctrl+h").is_ok());
        assert!(parse_key("ctrl+j").is_ok());
    }

    #[test]
    fn invalid_config_types_names_and_unusable_text_bindings_are_reported() {
        for raw in [
            toml::Value::String("bad".into()),
            "unknown = [\"z\"]".parse().unwrap(),
            r#""global.help" = "ctrl+x h""#.parse().unwrap(),
            r#""global.help" = [42]"#.parse().unwrap(),
            r#""global.help" = ["NotAKey"]"#.parse().unwrap(),
            r#""global.help" = ["Ctrl+Ctrl+a"]"#.parse().unwrap(),
            r#""global.help" = ["F25"]"#.parse().unwrap(),
            r#""global.help" = ["Esc"]"#.parse().unwrap(),
            r#""global.help" = ["a b"]"#.parse().unwrap(),
            r#""global.help" = ["ctrl+x h z"]"#.parse().unwrap(),
            r#""global.help" = ["ctrl+x h", "ctrl+x h"]"#.parse().unwrap(),
            r#""commit.submit" = ["enter"]"#.parse().unwrap(),
            r#""workflow.branch" = ["b"]"#.parse().unwrap(),
            r#""global.help" = ["shift+1"]"#.parse().unwrap(),
        ] {
            let (mut map, errors) = KeyMap::from_config(Some(&raw));
            assert!(!errors.is_empty(), "{raw:?}");
            assert_eq!(resolve(&mut map, Browse, "?"), Resolution::Action(Help));
        }
    }

    #[test]
    fn release_events_do_not_execute_or_cancel_pending_commands() {
        let mut map = configured(
            r#""personal.open" = ["ctrl+x h"]
"commit.submit" = ["ctrl+x s"]"#,
        );
        assert_eq!(resolve(&mut map, Browse, "ctrl+x"), Resolution::Pending);
        let mut release = key("ctrl+x");
        release.kind = KeyEventKind::Release;
        assert_eq!(map.resolve(Browse, release, false), Resolution::Consumed);
        assert!(map.pending_hint().is_some());
        assert_eq!(
            resolve(&mut map, Browse, "h"),
            Resolution::Action(PersonalOpen)
        );
    }

    #[test]
    fn context_specific_overloads_remain_separate_and_custom_labels_are_current() {
        let mut map = KeyMap::default();
        assert_eq!(
            resolve(&mut map, Browse, "l"),
            Resolution::Action(PathHistory)
        );
        assert_eq!(resolve(&mut map, Preview, "l"), Resolution::Action(Right));
        assert_eq!(resolve(&mut map, Log, "l"), Resolution::Action(Close));
        assert_eq!(
            resolve(&mut map, LogDetails, "l"),
            Resolution::Action(Right)
        );
        assert_eq!(resolve(&mut map, Diff, "d"), Resolution::Action(PageDown));
        assert_eq!(resolve(&mut map, Browse, "d"), Resolution::Action(Delete));
        assert_eq!(
            resolve(&mut map, LogDetails, "d"),
            Resolution::Action(MarkRevision)
        );
        assert_eq!(
            resolve(&mut map, LogDetails, "N"),
            Resolution::Action(MoreHistory)
        );
        assert_eq!(
            resolve(&mut map, Preview, "N"),
            Resolution::Action(PreviousMatch)
        );
        let map = configured(r#""global.help" = ["alt+z"]"#);
        assert_eq!(map.label("global.help"), "Alt+z");
        let entry = map
            .help_entries()
            .into_iter()
            .find(|entry| entry.action == "global.help")
            .unwrap();
        assert_eq!(entry.keys, "Alt+z");
    }

    #[test]
    fn unsupported_modifier_bits_cannot_reach_plain_character_actions() {
        let mut map = KeyMap::default();
        for modifier in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META] {
            assert_eq!(
                map.resolve(Browse, KeyEvent::new(KeyCode::Char('r'), modifier), false),
                Resolution::Consumed
            );
        }
    }

    #[test]
    fn labels_never_mix_context_specific_aliases_into_a_dangerous_other_page() {
        let map = KeyMap::default();
        assert_eq!(map.label("refresh"), "R");
        assert_eq!(map.label_in("refresh", Browse), "R");
        assert_eq!(map.label_in("refresh", Repo), "R / r");
        assert_eq!(map.label("navigation.close"), "q");
        assert_eq!(map.label_in("navigation.close", Log), "q / l / L");
        assert_eq!(map.label_in("navigation.close", LogDetails), "q / L");
        assert_eq!(map.label("navigation.up"), "↑ / k");
        assert_eq!(map.label_in("navigation.up", Preview), "↑ / k / K");
    }

    #[test]
    fn a_global_custom_binding_cannot_take_the_commit_editors_plain_newline() {
        let mut map = configured(
            r#""navigation.open" = []
            "global.help" = ["enter"]"#,
        );
        assert_eq!(resolve(&mut map, Browse, "enter"), Resolution::Action(Help));
        assert_eq!(map.resolve(Commit, key("enter"), true), Resolution::Pass);
    }

    #[test]
    fn aliases_of_the_same_action_cannot_form_an_ambiguous_prefix() {
        let raw = r#""browse.revert" = ["ctrl+z", "ctrl+z r"]"#.parse::<toml::Value>().unwrap();
        let (mut map, errors) = KeyMap::from_config(Some(&raw));
        assert!(!errors.is_empty());
        assert_eq!(resolve(&mut map, Browse, "r"), Resolution::Action(Revert));
        assert_ne!(
            resolve(&mut map, Browse, "ctrl+z"),
            Resolution::Action(Revert)
        );
    }
}
