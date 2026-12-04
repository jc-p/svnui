//! 应用状态机。
//!
//! ## 布局
//!
//! ```text
//! ┌────────────────────────────────────────────┐
//! │ SVN trunk@r4521   C1 M3 A2 ?1   ⟳ 扫描…    │  顶栏
//! ├──────────────────┬─────────────────────────┤
//! │ ▾ src/           │ b.txt                   │
//! │   M main.rs      │ -let old = 1;           │
//! │   ? new.rs       │ +let new = 2;           │  左40% / 右60%
//! │ ▾ docs/          │                         │
//! │   M guide.md     │                         │
//! ├──────────────────┴─────────────────────────┤
//! │ ↑↓ 选择  Enter 看改动  C 提交  / 搜索  ? 帮助 │
//! └────────────────────────────────────────────┘
//! ```
//!
//! 文件树与 diff 共用原有焦点与键位。160 列起增加侧栏和只读提交摘要；
//! 80–159 列保留文件树与预览；更窄时用 Tab 在两页之间切换。
//!
//! ## 为什么所有 svn 调用都走后台线程
//!
//! 早期版本把 `self.svn.update(...)` 直接写在事件循环里。大仓库上
//! `svn update` 要几十秒，这期间**事件循环完全不转** —— 界面冻住、
//! 按键无响应，看起来就是"卡死"。

mod history;
mod commit_history;
mod workflow;
mod background;
mod preview;
mod keybindings;
mod shell;
mod mouse;
mod search;
#[cfg(test)]
mod modal_tests;
#[cfg(test)]
mod mouse_tests;

use background::{background_error, spawn_background};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Borders, Paragraph};
use ratatui::Frame;
use crate::tui::image_support::ImageSupport;
use super::preview_worker::PreviewWorker;

use crate::svn::{StatusOpts, Svn};
use crate::tui::panels::checkout::CheckoutPanel;
use crate::tui::panels::loading;
use crate::tui::panels::commit::CommitPanel;
use crate::tui::panels::commit_history::CommitHistoryPanel;
use crate::tui::panels::commit_gen::Change;
use crate::tui::panels::preview::{BarHit, Kind as PreviewKind, PreviewPanel};
use crate::tui::panels::file_preview::{self, FileContent};
use crate::tui::panels::help::HelpPanel;
use crate::tui::panels::log::LogPanel;
use crate::tui::panels::notice::{Action as NoticeAction, Level as NoticeLevel, Notice, NoticePanel};
use crate::policy::Op;
use crate::tui::panels::confirm::{ConfirmAction, ConfirmPanel, Field, Toggle};
use crate::policy::Danger;
use crate::tui::panels::conflict::{ConflictItem, ConflictPanel, Side, Strategy};
use crate::tui::panels::tree::{TreeMode, TreePanel};
use crate::tui::panels::repo::{RepoAction, RepoPanel};
use crate::tui::theme;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// 主视图（左树 + 右预览）。
    Browse,
    /// 提交面板。
    Commit,
    /// 查阅本人曾经使用的 SVN 提交说明，返回时继续编辑草稿。
    CommitHistory,
    /// diff 全屏。
    Diff,
    /// 提交历史。
    Log,
    /// 二次确认（revert / update 预警）。
    Confirm,
    /// 冲突解决。
    Conflict,
    /// 检出新工作副本（不在工作副本里启动时进这个）。
    Checkout,
    /// 远端仓库浏览（`svn list --xml`，可逐层下钻）。
    Repo,
    /// 分支/标签创建、工作副本切换与只读合并预演。
    Workflow,
    /// 项目切换（`Ctrl+P`）：选一个工作副本切过去。
    Projects,
}

/// 把路径压成相对工作副本根的显示名；不在 root 下就原样返回。
///
/// 用于通知和确认面板 —— 绝对路径太长，占满一行还看不出重点。
fn short_rel(p: &str, root: &std::path::Path) -> String {
    pretty_path(p, root, 80)
}

/// 变更列表的排序方式（`S` 键循环）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SortMode {
    /// 按状态严重度：冲突 → 缺失 → 删除 → 替换 → 新增 → 修改 → 未版本化。
    Status,
    /// 按相对路径字典序。
    Path,
    /// 按文件名（忽略目录）。
    Name,
}

impl SortMode {
    fn next(self) -> Self {
        match self {
            SortMode::Status => SortMode::Path,
            SortMode::Path => SortMode::Name,
            SortMode::Name => SortMode::Status,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortMode::Status => "状态",
            SortMode::Path => "路径",
            SortMode::Name => "文件名",
        }
    }

    /// 按配置里的名字取排序方式。认不出的名字退回 `Status` ——
    /// 配置文件是手写的，拼错一个字母不该让界面起不来。
    fn from_config(name: &str) -> Self {
        match name.trim().to_lowercase().as_str() {
            "path" => SortMode::Path,
            "name" | "filename" => SortMode::Name,
            _ => SortMode::Status,
        }
    }
}

/// 搜索输入用在哪。
/// 正在拖拽哪个面板的哪根滚动条。
///
/// 历史、预览和全屏 diff 可以同时保留状态；拖拽只更新当前可见的面板。
#[derive(Debug, Clone, Copy, PartialEq)]
enum DragBar {
    Preview(BarHit),
    Diff(BarHit),
    History(crate::tui::panels::log::ScrollDrag),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SearchFor {
    /// 过滤文件树
    Tree,
    /// 在提交历史里搜
    Log,
}

enum BgDone {
    HistoryLoaded(u64, crate::domain::Result<history::Loaded>),
    WorkflowPrepared(crate::domain::Result<crate::svn::workflow::WorkflowPlan>),
    WorkflowFinished(crate::svn::workflow::WorkflowOperation, crate::domain::Result<String>),
    /// (变更条目, 工作副本根)
    Status(bool, crate::domain::Result<(Vec<crate::tui::panels::Item>, PathBuf, String)>),
    Msg(crate::domain::Result<String>),
    /// (查询代次, 版本号, 该提交的全部改动路径)。
    LogDetail(u64, u64, crate::domain::Result<Vec<crate::domain::LogPath>>),
    /// 检出的**中间进度**：(已落盘条目数, 最后一项)。
    ///
    /// 只在检出过程中发，由调用方节流（约 10 次/秒）。
    /// 大仓库几万行，不节流会把 channel 打满。
    CheckoutProgress(usize, String),
    /// 检出完成，携带实际目标路径供主线程切换工作副本。
    Checkout(crate::domain::Result<PathBuf>),
    /// 提交信息候选项（模型候选在前，规则候选在后）。
    ///
    /// 规则候选一起带回来是为了兜底：模型没配、超时、返回怪东西时，
    /// 按 Ctrl+G 还能轮换到规则给的版本，不会变成"按了没反应"。
    CommitSug(Vec<String>, String),
    CommitHistory(u64, std::io::Result<crate::message_history::Page>),
    /// 本地状态检查：(用户选择的范围, 固定的操作路径, 最新状态)。
    RevertCheck(
        String,
        Vec<PathBuf>,
        crate::domain::Result<Vec<crate::domain::StatusEntry>>,
    ),
    /// 回退干跑：(目标版本, 当前 HEAD, 将被撤销的提交摘要, 受影响文件)。
    ///
    /// 带"被撤销的提交"是因为：光看文件列表不知道自己回到了哪，
    /// 看到"这几个提交会被撤销"才敢按 Y —— 这是回退确认里最关键的一屏。
    RevDry(u64, u64, Vec<String>, Vec<String>),
    /// update 前的远端检查：(远端有更新的文件, 本地改动的相对路径)。
    OutdatedCheck(crate::domain::Result<(Vec<(PathBuf, u64)>, Vec<String>)>),
    /// 远端目录列表：(请求的 URL, 结果)。
    ///
    /// 带 URL 是因为结果可能**迟到** —— 用户已经退到上级了，
    /// 这时候拿旧 URL 的结果覆盖当前目录，界面会显示错层的内容。
    RepoList(String, crate::domain::Result<Vec<crate::svn::parser::DirEntry>>),
    /// 冲突文件列表加载完成。
    Conflicts(crate::domain::Result<Vec<ConflictItem>>),
    /// 历史 diff：(查询代次, 版本号, 单项路径或当前查询范围, 结果)。
    RevDiff(u64, u64, Option<String>, crate::domain::Result<String>),
    /// 冲突三路内容加载完成。
    ConflictContent(u64, PathBuf, crate::domain::Result<crate::svn::client::ConflictVersions>),
    /// `svn blame` 结果（展示名, 输出）。
    Blame(String, crate::domain::Result<String>),
    /// `svn info` 结果（工作副本信息，只读展示）。
    Info(crate::domain::Result<crate::domain::RepoInfo>),
    /// 两个版本之间的 diff（查询代次, 基准版本, 目标版本, 结果）。
    RangeDiff(u64, u64, u64, crate::domain::Result<String>),
}

pub struct App {
    svn: Svn,
    mode: Mode,

    tree: TreePanel,
    commit: Option<CommitPanel>,
    commit_history: Option<CommitHistoryPanel>,
    commit_history_gen: u64,
    commit_history_from_commit: bool,
    diff: Option<PreviewPanel>,
    /// 右栏内嵌预览。
    preview: Option<PreviewPanel>,
    /// 最近一帧是否展示内嵌预览，避免缩窗后命中旧滚动条坐标。
    preview_visible: bool,
    /// 窄屏复用整块正文，Tab 可在文件树和预览之间切页。
    compact_preview: bool,
    /// 内嵌预览取得键盘焦点时，导航键不再移动文件树。
    preview_focused: bool,
    image_picker: ImageSupport,
    logpanel: Option<LogPanel>,
    log_dates: Option<crate::tui::panels::log_dates::LogDatePanel>,
    log_period: crate::history_dates::DateRange,
    /// 打开历史时锁定；None 表示整个工作副本，不受树上勾选影响。
    log_path: Option<PathBuf>,
    /// 丢弃退出、换范围或刷新之前发出的历史查询结果。
    log_generation: u64,
    log_details: history::DetailRequests,
    log_archive: Option<std::sync::Arc<crate::history_cache::Archive>>,
    log_cancel: Option<crate::svn::command::CancelToken>,
    log_view_limit: usize,
    /// 只在历史读取拥有 busy 时释放它，避免退出历史时解除其他任务的保护。
    log_read_pending: bool,
    checkout: Option<CheckoutPanel>,
    workflow: Option<crate::tui::panels::workflow::WorkflowPanel>,
    workflow_preparing: bool,
    confirm: Option<ConfirmPanel>,
    conflict: Option<ConflictPanel>,
    /// 文件切换、关闭重开后的旧三路读取结果不能覆盖当前面板。
    conflict_generation: u64,
    /// 远端仓库浏览面板（`V` 打开）。
    repo: Option<RepoPanel>,
    /// 项目切换面板（`Ctrl+P` 打开）。
    projects: Option<crate::tui::panels::projects::ProjectsPanel>,
    /// 从 CLI URL 直接启动时，关闭仓库面板即退出程序。
    standalone_repo: bool,
    /// 提交范围（打开提交面板时锁定，避免弹框期间勾选变化导致不一致）。
    commit_paths: Vec<PathBuf>,
    /// 是否有一个 svn commit 在后台跑。
    ///
    /// `spawn_busy` 的成功/失败回调是所有操作共用的（Msg(Ok) / Msg(Err)），
    /// 光看回调分不清"这次成功的是提交还是 revert"，
    /// 而只有提交成功才该清掉草稿和勾选 —— 所以要单独记一笔。
    commit_inflight: bool,
    /// 提交信息草稿，**按工作副本分别存**。
    ///
    /// 退出提交框时把内容存在这里，下次按 C 打开**自动恢复**。
    /// 这是"不弹二次确认框"的前提 —— 不存档就必须问一句"确定放弃吗"，
    /// 而那个框会让"我只想退出去改点东西"变成出不来。
    ///
    /// 按副本分开是切换项目逼出来的：草稿跟着项目走，切走再切回来还在；
    /// 混在一个格子里则会串到另一个仓库，那比丢掉更糟。
    ///
    /// 提交成功才清空；提交失败时保留，方便改完直接重试。
    commit_drafts: HashMap<PathBuf, String>,
    /// 日志读取失败的原因（人话摘要 + 建议）。
    ///
    /// 单独存而不只弹 notice：
    /// notice 只有一行且在底部容易被忽略，而"连不上服务器"这种错误
    /// 用户需要看到**下一步该干什么**，值得占一整个面板。
    log_error: Option<(String, String)>,
    show_help: bool,
    help_panel: HelpPanel,
    /// 鼠标滚轮是否接管（对应 crossterm 的 EnableMouseCapture）。
    mouse_on: bool,
    /// 待生效的鼠标捕获开关。
    ///
    /// App 拿不到终端 backend，改不了捕获状态，所以只记一笔"想改成什么"，
    /// 由事件循环取走后真正 enable/disable —— 和 `editor_req` 一个套路。
    mouse_pending: Option<bool>,
    /// 正在拖拽的滚动条（按下左键命中后记住，拖动时跟随，松开清空）。
    drag: Option<DragBar>,
    mouse: mouse::MouseFrame,

    /// 搜索状态。
    searching: Option<SearchFor>,
    query: String,

    preview_session: Option<preview::PreviewSession>,
    local_preview_fullscreen: bool,
    preview_refresh_pending: bool,
    preview_gen: u64,
    preview_worker: PreviewWorker,
    tx: Sender<BgDone>,
    rx: Receiver<BgDone>,
    busy: Option<String>,
    refresh_watch: Option<super::refresh::RefreshWatch>,
    watch_error: Option<String>,
    last_refresh: Option<Instant>,
    scan_failed: bool,
    /// busy 的起始时刻。所有设 `busy` 的地方都只赋字符串，计时统一在这里补 ——
    /// 否则要改十几个调用点，漏一处就是"这个操作的时间不走"。
    busy_start: Option<Instant>,
    /// 检出的实时进度：(已落盘条目数, 最后一项)。只有 checkout 会填。
    busy_prog: Option<(usize, String)>,

    notice: Option<Notice>,
    notice_panel: Option<NoticePanel>,
    show_notice: bool,
    title: String,
    sort: SortMode,
    /// 启动时读一次的配置。
    ///
    /// 之前只在读 `ui.mouse` 时 load 一次，其余字段（`ui.sort`、
    /// `log.page_size`、`preview.context_lines`）定义了却没人读 ——
    /// 配置文件里改了没反应，比没有这个配置项更骗人。
    cfg: crate::config::Config,
    keymap: super::keymap::KeyMap,
    /// 待打开的外部编辑器请求（路径）。由 `mod.rs` 拿到后让出终端。
    editor_req: Option<(String, PathBuf)>,
    /// 编辑返回时若有扫描在途，结束后再扫描一次，避免应用编辑前快照。
    editor_refresh_pending: bool,
    editor_refresh_loading: bool,
    /// 工作副本根，建树要用。
    root: PathBuf,
    /// 扁平的变更列表（提交面板用）。
    items: Vec<crate::tui::panels::Item>,
    should_quit: bool,
}

impl App {
    pub fn new(svn: Svn) -> crate::domain::Result<Self> {
        Self::with_image_picker(svn, ImageSupport::halfblocks())
    }

    /// 实际终端根据终端标识选择图片协议；非交互调用和测试使用兼容色块。
    pub(super) fn with_image_picker(svn: Svn, image_picker: ImageSupport) -> crate::domain::Result<Self> {
        Self::with_start_url(svn, image_picker, None)
    }

    pub(super) fn with_start_url(
        svn: Svn,
        image_picker: ImageSupport,
        repo_url: Option<&str>,
    ) -> crate::domain::Result<Self> {
        let (tx, rx) = channel();
        let cfg = crate::config::Config::load();
        let (keymap, keymap_warnings) = super::keymap::KeyMap::from_config(cfg.keymap.as_ref());
        let theme_notice = theme::initialize(&cfg.ui.theme);
        // ⚠️ 必须在构造 Self 之前取：svn 马上要 move 进去，之后借不到了
        // 配置文件里的 `trust_cert` 与命令行 `--trust-cert` 是同一个开关的
        // 两个入口：内网自签名证书每次都要敲 `--trust-cert` 太烦，配一次就好。
        let self_trust = svn.trust_cert || cfg.svn.trust_cert;

        // ⚠️ 必须在构造 Self 之前取：下面 `svn` 会 move 进去，之后就借不到了
        let start_cwd = svn.cwd.clone();
        let timeout = svn.timeout();

        let mut app = Self {
            svn,
            mode: Mode::Browse,
            tree: TreePanel::new(),
            commit: None,
            commit_history: None,
            commit_history_gen: 0,
            commit_history_from_commit: false,
            diff: None,
            preview: None,
            preview_visible: false,
            compact_preview: false,
            preview_focused: false,
            image_picker,
            logpanel: None,
            log_dates: None,
            log_period: crate::history_dates::DateRange::default(),
            log_path: None,
            log_generation: 0,
            log_details: history::DetailRequests::default(),
            log_archive: None,
            log_cancel: None,
            log_view_limit: 0,
            log_read_pending: false,
            checkout: None,
            workflow: None,
            workflow_preparing: false,
            confirm: None,
            conflict: None,
            conflict_generation: 0,
            repo: None,
            projects: None,
            standalone_repo: repo_url.is_some(),
            commit_paths: Vec::new(),
            commit_drafts: HashMap::new(),
            commit_inflight: false,
            log_error: None,
            show_help: false,
            help_panel: HelpPanel::with_bindings(&keymap),
            // 终端守卫先建立恢复保障，再在第一帧前同步配置中的鼠标初值。
            mouse_on: cfg.ui.mouse,
            mouse_pending: cfg.ui.mouse.then_some(true),
            drag: None,
            mouse: mouse::MouseFrame::default(),
            searching: None,
            query: String::new(),
            preview_session: None,
            local_preview_fullscreen: false,
            preview_refresh_pending: false,
            preview_gen: 0,
            preview_worker: PreviewWorker::new()?,
            tx,
            rx,
            busy: None,
            refresh_watch: None,
            watch_error: None,
            last_refresh: None,
            scan_failed: false,
            busy_start: None,
            busy_prog: None,
            notice: None,
            notice_panel: None,
            show_notice: false,
            sort: SortMode::from_config(&cfg.ui.sort),
            editor_req: None,
            editor_refresh_pending: false,
            editor_refresh_loading: false,
            keymap,
            cfg,
            title: "SVN".to_string(),
            root: PathBuf::new(),
            items: Vec::new(),
            should_quit: false,
        };

        let mut startup_notices: Vec<String> = theme_notice.into_iter().collect();
        startup_notices.extend(keymap_warnings);
        if !startup_notices.is_empty() {
            app.set_notice(startup_notices.join("\n"));
        }
        if let Some(url) = repo_url {
            // 以调用者提供的目录为浏览边界，避免访问无权限的仓库祖先。
            // RepoPanel 保留已有 percent-encoding，不对传入 URL 二次编码。
            app.root = start_cwd;
            app.title = format!("SVN · {url}");
            app.repo = Some(RepoPanel::new(url.to_string()));
            app.mode = Mode::Repo;
            let url = app.repo.as_ref().unwrap().current_url();
            app.spawn_repo_list(&url);
            return Ok(app);
        }

        // 传进来的 svn 可能是 discover_bare 得到的（root 不是真工作副本根）。
        // 这里再试一次真正的 discover，失败就进检出界面。
        // 继承 trust_cert：cli 已经处理过环境变量/命令行开关，
        // 这里不能写死 false，否则 TUI 会丢失信任配置。
        let real = crate::svn::Svn::discover(&start_cwd, timeout, self_trust);

        match real {
            Ok(real_svn) => {
                app.svn = real_svn;
                // 先监听再初次扫描，避免启动扫描期间丢失外部修改。
                match super::refresh::RefreshWatch::new(app.svn.root.as_path()) {
                    Ok(watch) => app.refresh_watch = Some(watch),
                    Err(e) => app.watch_error = Some(e.to_string()),
                }
                // 首帧必须有内容，所以第一次同步做。
                app.reload_sync()?;
                app.title = Self::fetch_title(&app.svn);
                if app.tree.selected().is_some() {
                    app.spawn_preview();
                }
            }
            Err(_) => {
                // 不在工作副本里。
                //
                // 有已知项目时先给项目面板：**"我要打开哪个项目"比"我要检出"
                // 更常是此刻真正想做的事** —— 这正是"每次都要另开终端 cd 过去"
                // 的痛点。一个项目都还没有时才直接进检出，保持原来的行为。
                let known = crate::projects::list(&app.cfg);
                if known.is_empty() {
                    app.checkout = Some(CheckoutPanel::new(
                        start_cwd.to_string_lossy().to_string(),
                    ));
                    app.mode = Mode::Checkout;
                } else {
                    app.projects = Some(crate::tui::panels::projects::ProjectsPanel::new(
                        known, None,
                    ));
                    app.mode = Mode::Projects;
                }
            }
        }
        Ok(app)
    }

    /// 打开项目切换面板（`Ctrl+P`）。
    fn open_projects(&mut self) {
        // 有后台任务时不让切：切换要重新全量扫描，跟正在跑的那个叠在一起
        // 结果会互相覆盖，用户看到的会是错的状态。
        if self.busy.is_some() {
            self.set_notice("有操作正在跑，等它结束再切换".to_string());
            return;
        }
        let mut all = crate::projects::list(&self.cfg);
        // 当前仓库可能既没登记也没留下缓存（刚检出、缓存被清过），
        // 但"我现在在哪儿"必须出现在列表里 —— 否则切走就回不来了。
        crate::projects::ensure_current(&mut all, &self.svn.root);
        let current = Some(self.svn.root.clone());
        self.projects =
            Some(crate::tui::panels::projects::ProjectsPanel::new(all, current));
        self.mode = Mode::Projects;
    }

    /// 项目面板的按键。
    ///
    /// 导航和过滤交给面板自己；登记/移除要动配置文件和 App 状态，留在这里。
    fn handle_projects_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        // 搜索时 `a` / `d` 只是输入字符，不能被当成命令。
        let searching = self.projects.as_ref().map(|p| p.searching()).unwrap_or(false);
        if !searching {
            match (key.code, key.modifiers) {
                (KeyCode::Char('a'), KeyModifiers::NONE) => return self.register_current(),
                (KeyCode::Char('d'), KeyModifiers::NONE) => return self.remove_selected_project(),
                _ => {}
            }
        }

        let Some(panel) = self.projects.as_mut() else {
            self.mode = Mode::Browse;
            return Ok(());
        };
        match panel.handle_key(key) {
            crate::tui::panels::projects::ProjectsAction::None => Ok(()),
            crate::tui::panels::projects::ProjectsAction::Close => {
                self.projects = None;
                self.mode = Mode::Browse;
                Ok(())
            }
            crate::tui::panels::projects::ProjectsAction::Open(path) => {
                // 失效的登记或扫描错误只影响本次打开，不能退出整个 TUI。
                match self.switch_to(path) {
                    Ok(()) => self.projects = None,
                    Err(e) => {
                        if let Some(p) = self.projects.as_mut() {
                            p.set_notice(format!("打开失败：{}", crate::cli::hint::human_hint(&e)));
                        }
                    }
                }
                Ok(())
            }
            crate::tui::panels::projects::ProjectsAction::Checkout => {
                self.projects = None;
                self.checkout =
                    Some(CheckoutPanel::new(self.svn.cwd.to_string_lossy().to_string()));
                self.mode = Mode::Checkout;
                Ok(())
            }
        }
    }

    /// 写入配置后只同步项目清单，保留本次运行的其他设置和当前副本。
    fn refresh_project_list(&mut self) -> Result<(), String> {
        self.cfg.projects = crate::config::Config::load_checked()?.projects;
        let mut all = crate::projects::list(&self.cfg);
        crate::projects::ensure_current(&mut all, &self.svn.root);
        if let Some(p) = self.projects.as_mut() {
            p.refresh(all);
        }
        Ok(())
    }

    /// 把当前工作副本登记进项目清单。
    fn register_current(&mut self) -> crate::domain::Result<()> {
        match crate::projects::add(&self.svn.root, None) {
            Ok(msg) => {
                let notice = match self.refresh_project_list() {
                    Ok(()) => msg.lines().next().unwrap_or("已登记").to_string(),
                    Err(e) => format!("登记已写入，但列表刷新失败：{e}"),
                };
                if let Some(p) = self.projects.as_mut() {
                    // add 的输出有好几行，面板底部只放得下一句。
                    p.set_notice(notice);
                }
            }
            Err(e) => {
                if let Some(p) = self.projects.as_mut() {
                    p.set_notice(e);
                }
            }
        }
        Ok(())
    }

    /// 从清单里移除选中的项目。
    fn remove_selected_project(&mut self) -> crate::domain::Result<()> {
        let Some(path) = self
            .projects
            .as_ref()
            .and_then(|p| p.selected())
            .map(|x| x.path.clone())
        else {
            return Ok(());
        };
        // 正在用的那个不让删：它明明还在磁盘上，删了反而找不回来，
        // 而"我当前在这儿"本身就是最重要的上下文。
        if path == self.svn.root {
            if let Some(p) = self.projects.as_mut() {
                p.set_notice("当前正在用的副本不能移除".to_string());
            }
            return Ok(());
        }
        let name = dir_name_of(&path);
        match crate::projects::remove(&path) {
            Ok(_) => {
                let notice = match self.refresh_project_list() {
                    Ok(()) => format!("已移除 {name}"),
                    Err(e) => format!("移除已写入，但列表刷新失败：{e}"),
                };
                if let Some(p) = self.projects.as_mut() {
                    p.set_notice(notice);
                }
            }
            Err(e) => {
                if let Some(p) = self.projects.as_mut() {
                    p.set_notice(e);
                }
            }
        }
        Ok(())
    }

    /// 切到另一个工作副本。
    ///
    /// 先准备新副本的监听和首帧数据，成功后再替换当前状态。
    fn switch_to(&mut self, root: PathBuf) -> crate::domain::Result<()> {
        // 超时和 trust_cert 都从当前 Svn 继承：不继承的话切过去的仓库
        // 会悄悄用上默认超时、丢掉证书信任配置。
        let svn = crate::svn::Svn::discover(&root, self.svn.timeout(), self.svn.trust_cert)?;
        // 只有 .svn 目录不代表有效副本，status 对空 .svn 也可能返回成功。
        let title = Self::info_title(&svn.info()?);
        // 先监听再扫描；任何准备失败都保留旧副本、文件树和面板。
        let watch = super::refresh::RefreshWatch::new(svn.root.as_path());
        let (items, root) = Self::fetch(&svn, self.sort)?;
        self.svn = svn;
        let (watch, error) = match watch {
            Ok(w) => (Some(w), None),
            Err(e) => (None, Some(e.to_string())),
        };
        self.refresh_watch = watch;
        self.watch_error = error;

        // 清掉一切绑定旧仓库的状态。这份清单是"切换"最容易埋 bug 的地方 ——
        // 漏掉任何一个，都会表现为"切过去了但屏幕上还留着上一个项目"。
        self.tree.clear_check();
        self.tree.set_filter(None);
        self.commit = None;
        self.diff = None;
        self.preview = None;
        self.preview_session = None;
        self.local_preview_fullscreen = false;
        self.preview_refresh_pending = false;
        self.logpanel = None;
        self.log_dates = None;
        self.log_period = crate::history_dates::DateRange::default();
        self.log_path = None;
        self.log_generation = self.log_generation.wrapping_add(1);
        self.log_details.reset(true);
        self.cancel_log_read();
        self.log_archive = None;
        self.log_read_pending = false;
        self.conflict = None;
        self.repo = None;
        self.workflow = None;
        self.confirm = None;
        self.commit_paths.clear();
        self.commit_inflight = false;
        self.log_error = None;
        self.searching = None;
        self.query.clear();
        self.mode = Mode::Browse;

        self.items = items;
        self.root = root;
        self.rebuild_tree_keep_mode();
        self.last_refresh = Some(Instant::now());
        self.scan_failed = false;
        self.title = title;
        // 空项目也必须使旧预览失效，不能等到有选中项才取消旧请求。
        self.spawn_preview();
        self.set_notice(format!("已切换到 {}", dir_name_of(&self.svn.root)));
        Ok(())
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    fn fetch_title(svn: &Svn) -> String {
        svn.info().map(|info| Self::info_title(&info)).unwrap_or_else(|_| "SVN".to_string())
    }

    fn info_title(info: &crate::domain::RepoInfo) -> String {
        let mut t = "SVN".to_string();
        if let Some(rel) = info.relative_url.as_deref() {
            // SVN URL 保持编码以供请求使用；标题在截断之前解码，避免拆开中文编码。
            t.push_str(&format!(" {}", percent_decode(rel.trim_start_matches("^/"))));
        }
        t.push_str(&format!("@r{}", info.revision));
        t
    }

    // ── 扫描 ──────────────────────────────────────────────

    fn sort_items(items: &mut [crate::tui::panels::Item], mode: SortMode) {
        match mode {
            SortMode::Status => items.sort_by_key(|i| match i.sign {
                'C' | 'T' => 0,
                '!' | 'D' => 1,
                'R' => 2,
                'A' => 3,
                'M' => 4,
                '?' => 5,
                _ => 6,
            }),
            SortMode::Path => items.sort_by(|a, b| a.rel.cmp(&b.rel)),
            SortMode::Name => items.sort_by(|a, b| {
                let na = a.rel.rsplit('/').next().unwrap_or(&a.rel);
                let nb = b.rel.rsplit('/').next().unwrap_or(&b.rel);
                na.cmp(nb)
            }),
        }
    }

    fn fetch(svn: &Svn, sort: SortMode) -> crate::domain::Result<(Vec<crate::tui::panels::Item>, PathBuf)> {
        let snap = match crate::cache::Cache::open(svn.root.as_path()) {
            Some(cache) => cache.refresh(|| svn.snapshot(&StatusOpts::default()))?,
            None => svn.snapshot(&StatusOpts::default())?,
        };

        // 顺手写一份状态缓存。两个用处：
        // 1. 下次 `svnui status` 能命中，省一次联网级的 svn status
        // 2. **让"这台机器上打开过哪些仓库"有据可查** —— 项目列表的
        //    "历史发现"就是从缓存文件反推的，TUI 不留痕迹的话，
        //    TUI 用户（主形态）打开过的仓库一个都记不住。
        //
        // 刻意**只写不读**：读取仍走 snapshot，缓存语义不进主流程。
        // 写失败无所谓（缓存只是优化），所以吞掉错误。
        // `Cache::open` 在 SVN 1.6（没有 wc.db）下返回 None，那种仓库
        // 记不住 —— 可接受，1.6 的校验模型本来就不成立。
        let root = PathBuf::from(snap.root.as_str());
        // 浏览列表也要展示未版本化文件，用户才能按 A 加入 SVN；
        // 能否勾选提交仍由 Item / TreePanel 的提交资格规则控制。
        let mut items: Vec<crate::tui::panels::Item> = snap
            .entries
            .values()
            .filter(|e| e.is_changed() || e.text == crate::domain::StatusKind::Unversioned)
            .map(|e| crate::tui::panels::Item::from_entry(e, &root))
            .collect();
        Self::sort_items(&mut items, sort);
        Ok((items, root))
    }

    fn rebuild_tree_keep_mode(&mut self) {
        self.tree.refresh_from_items(&self.items, &self.root);
    }

    fn reload_sync(&mut self) -> crate::domain::Result<()> {
        let (items, root) = Self::fetch(&self.svn, self.sort)?;
        self.items = items;
        self.root = root;
        self.rebuild_tree_keep_mode();
        // 状态变了，之前勾的可能已经不能提交（比如刚 revert 掉）。
        // 不清理会留下"UI 上看不见、集合里还在"的幽灵勾选。
        self.tree.prune_checked();
        self.last_refresh = Some(Instant::now());
        self.scan_failed = false;
        Ok(())
    }

    fn spawn_reload(&mut self) {
        self.spawn_status(false);
    }

    fn spawn_status(&mut self, automatic: bool) {
        // 扫描与写操作共享 busy；避免旧扫描完成后清掉另一个任务的 busy。
        if self.busy.is_some() {
            return;
        }
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let sort = self.sort;
        self.busy = Some(if automatic { "自动扫描" } else { "扫描" }.into());
        spawn_background(tx.clone(), BgDone::Status(automatic, Err(background_error())), move || {
            let result = Self::fetch(&svn, sort).map(|(items, root)| {
                // info 同样可能超时；不能在 UI 线程更新标题时阻塞按键。
                (items, root, Self::fetch_title(&svn))
            });
            let _ = tx.send(BgDone::Status(automatic, result));
        });
    }

    // ── diff 预览 ─────────────────────────────────────────

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.notice = Some(Notice::new(msg));
        self.sync_notice();
    }

    /// 已打开的详情保存快照，避免后台状态刷新覆盖用户正在读的错误。
    fn sync_notice(&mut self) {
        // 提示类通知到期即清；用户正在读的完整详情不动。
        if !self.show_notice && self.notice.as_ref().is_some_and(Notice::expired) {
            self.notice = None;
            self.notice_panel = None;
        }
        if self.show_notice { return; }
        if self.notice.as_ref().map(|n| n.text.as_str())
            == self.notice_panel.as_ref().map(NoticePanel::message)
        {
            return;
        }
        self.notice_panel = self
            .notice
            .as_ref()
            .map(|n| NoticePanel::with_level(n.text.clone(), n.level));
        self.show_notice = self.notice_panel.as_ref().is_some_and(|p| p.level == NoticeLevel::Error);
    }

    fn notify_error(&mut self, context: &str, error: &crate::domain::Error) {
        let message = format!("{context}：{}", crate::cli::hint::human_hint(error));
        self.notice = Some(Notice::error(message.clone()));
        self.notice_panel = Some(NoticePanel::with_level(message, NoticeLevel::Error));
        self.show_notice = true;
    }

    /// 外部编辑器返回后调用：重新拉一次预览。
    ///
    /// 文件可能已经被改了，缓存的 diff / 内容就过期了。
    pub fn refresh_preview_after_edit(&mut self) {
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.preview_worker.cancel();
        self.preview = Some(PreviewPanel::notice("预览", "编辑已返回，正在重新扫描…"));
        self.editor_refresh_pending = true;
        self.editor_refresh_loading = true;
        if self.busy.is_none() {
            self.editor_refresh_pending = false;
            self.spawn_reload();
        }
    }

    /// 取出"请用外部编辑器打开这个文件"的请求。
    ///
    /// ⚠️ 为什么不在 App 里直接 spawn 编辑器：TUI 占着 raw mode 和
    ///    alternate screen，vim 在里面会拿不到正常的终端行为（方向键、
    ///    退格、Ctrl-C 全乱）。必须由 `mod.rs` 先让出终端再启动。
    ///    所以这里只是"声明"，真正的让渡在事件循环里做。
    pub fn take_editor_request(&mut self) -> Option<(String, PathBuf)> {
        self.editor_req.take()
    }

    /// 编辑器默认值：`$VISUAL` → `$EDITOR` → `vim` → `vi`。
    ///
    /// 尊重用户自己的配置比硬编码 vim 重要 —— 有人用 nvim / code / emacs。
    pub fn default_editor() -> String {
        // ⚠️ Result 不是 Iterator，不能链式 .filter()。
        //    而且这里要的是"取第一个非空值"：VISUAL 设了但为空串时
        //    应该继续看 EDITOR，而不是直接返回空串。
        for var in ["VISUAL", "EDITOR"] {
            if let Ok(v) = std::env::var(var) {
                if !v.trim().is_empty() {
                    return v;
                }
            }
        }
        "vim".to_string()
    }

    /// 滚动右栏预览。正数向下，负数向上。
    /// 纵向滚动。正数向下，负数向上。
    ///
    /// 全屏模式下滚 diff，否则滚右栏预览 —— **不两个都滚**：
    /// 全屏时背景预览根本看不见，跟着滚没意义，
    /// 退出全屏后位置却变了，反而莫名其妙。
    ///（鼠标滚轮也走这里，所以这一步是"全屏里滚轮能用"的前提。）
    fn scroll_preview(&mut self, delta: i32) {
        if let Some(p) = self.diff.as_mut() {
            if delta > 0 {
                p.scroll_down(delta as u16);
            } else {
                p.scroll_up((-delta) as u16);
            }
            return;
        }
        if let Some(p) = self.preview.as_mut() {
            if delta > 0 {
                p.scroll_down(delta as u16);
            } else {
                p.scroll_up((-delta) as u16);
            }
        }
    }

    /// 横向滚动右栏预览。正数向右，负数向左。
    ///
    /// 同 `scroll_preview`：全屏时只滚 diff，不连带滚背景。
    fn scroll_preview_h(&mut self, delta: i32) {
        if let Some(p) = self.diff.as_mut() {
            if delta > 0 {
                p.scroll_right(delta as u16);
            } else {
                p.scroll_left((-delta) as u16);
            }
            return;
        }
        if let Some(p) = self.preview.as_mut() {
            if delta > 0 {
                p.scroll_right(delta as u16);
            } else {
                p.scroll_left((-delta) as u16);
            }
        }
    }

    /// 横向翻页。dir > 0 向右，< 0 向左。
    ///
    /// 步长取当前预览的 3/4 屏宽（见 `PreviewPanel::page_step`）：
    /// 两块面板宽度通常不同，各自按自己的算才对得上。
    fn page_preview_h(&mut self, dir: i32) {
        if let Some(p) = self.diff.as_mut() {
            let step = p.page_step();
            if dir > 0 {
                p.scroll_right(step);
            } else {
                p.scroll_left(step);
            }
            return;
        }
        if let Some(p) = self.preview.as_mut() {
            let step = p.page_step();
            if dir > 0 {
                p.scroll_right(step);
            } else {
                p.scroll_left(step);
            }
        }
    }

    /// 回到最左（列 0）。
    fn preview_home(&mut self) {
        if let Some(p) = self.preview.as_mut() {
            p.scroll_home();
        }
        if let Some(p) = self.diff.as_mut() {
            p.scroll_home();
        }
    }

    /// 切换鼠标滚轮接管。
    fn toggle_mouse(&mut self) {
        self.clear_tree_click();
        self.mouse_on = !self.mouse_on;
        self.drag = None;
        self.mouse_pending = Some(self.mouse_on);
        self.notice = Some(Notice::new(if self.mouse_on {
            "鼠标已开启：点击、勾选、滚轮与滚动条拖拽可用；右上角鼠标图标可关闭捕获后复制文本"
        } else {
            "鼠标已关闭：可使用终端拖选复制；返回文件树或预览后用鼠标快捷键重新开启"
        }));
    }

    /// 取走待生效的鼠标开关（由事件循环执行真正的 enable/disable）。
    pub fn take_mouse_toggle(&mut self) -> Option<bool> {
        self.mouse_pending.take()
    }

    pub fn mouse_on(&self) -> bool {
        self.mouse_on
    }

    /// 是否有后台任务在跑。事件循环用它把轮询间隔调密（动画更顺）。
    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// 鼠标事件只命中当前可见帧；错误沿用通知入口，不静默丢弃。
    pub fn handle_mouse(&mut self, event: MouseEvent) {
        if !self.mouse_on {
            return;
        }
        if let Err(error) = self.handle_pointer(event) {
            self.notice = Some(Notice::new(format!("鼠标操作失败：{error}")));
        }
    }

    /// 坐标命中了哪块面板的滚动条。
    ///
    /// 全屏 diff 优先：它盖在右栏预览上面，用户看得见的是它。
    fn hit_bar(&self, x: u16, y: u16) -> Option<DragBar> {
        if self.mode == Mode::Diff {
            return self
                .diff
                .as_ref()
                .and_then(|panel| panel.hit_bar(x, y))
                .map(DragBar::Diff);
        }
        if self.preview_visible {
            if let Some(p) = self.preview.as_ref() {
                return p.hit_bar(x, y).map(DragBar::Preview);
            }
        }
        None
    }

    /// 跟着鼠标更新滚动位置。
    fn drag_to(&mut self, bar: DragBar, x: u16, y: u16) {
        if let DragBar::History(drag) = bar {
            if self.mode != Mode::Log || self.show_help || self.show_notice || self.log_dates.is_some() {
                self.drag = None;
                return;
            }
            if let Some(panel) = self.logpanel.as_mut() { panel.scroll_drag_to(drag, x, y); }
            self.spawn_log_detail();
            return;
        }
        let target = match bar {
            DragBar::Diff(_) => self.diff.as_mut(),
            DragBar::Preview(_) => self.preview.as_mut(),
            DragBar::History(_) => None,
        };
        if let Some(p) = target {
            match bar {
                DragBar::Diff(BarHit::Vertical) | DragBar::Preview(BarHit::Vertical) => {
                    p.drag_v(y)
                }
                DragBar::Diff(BarHit::Horizontal) | DragBar::Preview(BarHit::Horizontal) => {
                    p.drag_h(x)
                }
                DragBar::History(_) => {}
            }
        }
    }

    pub fn tick(&mut self) {
        if let Some((generation, panel)) = self.preview_worker.take_result() {
            self.apply_preview(generation, panel);
        }
        if let Some(watch) = self.refresh_watch.as_mut() {
            watch.observe(Instant::now());
        }
        // busy 的计时起点在这里统一补：设 busy 的调用点有十几个，
        // 让它们各自记时间必然会漏。动画的帧号也由这个 elapsed 推出来。
        if self.busy.is_some() {
            if self.busy_start.is_none() {
                self.busy_start = Some(Instant::now());
            }
        } else {
            self.busy_start = None;
            self.busy_prog = None;
        }

        while let Ok(done) = self.rx.try_recv() {
            match done {
                BgDone::Status(automatic, Ok((items, root, title))) => {
                    self.editor_refresh_loading = false;
                    let n = items.len();
                    self.items = items;
                    self.root = root;
                    self.rebuild_tree_keep_mode();
                    // 后台刷新同样要清幽灵勾选：
                    // 比如勾了 M 文件、又在别处 revert 了，状态变了但勾选还在。
                    self.tree.prune_checked();
                    self.busy = None;
                    self.last_refresh = Some(Instant::now());
                    self.scan_failed = false;
                    if !automatic {
                        self.notice = Some(Notice::new(format!("已刷新：{} 项状态（含未纳管）", n)));
                    }
                    // 顶栏的 @rNNN 只在启动时读过一次，提交/更新后不重读
                    // 就会一直停在启动那一刻的版本号。
                    self.title = title;
                    self.spawn_preview();
                }
                BgDone::Status(_, Err(e)) => {
                    self.busy = None;
                    self.scan_failed = true;
                    self.notify_error("扫描失败", &e);
                    if self.editor_refresh_loading {
                        self.preview = Some(PreviewPanel::notice("预览", format!("扫描失败：{e} · 按 R 重试")));
                        self.editor_refresh_loading = false;
                    }
                }
                BgDone::WorkflowPrepared(result) => self.finish_workflow_prepare(result),
                BgDone::WorkflowFinished(operation, result) => self.finish_workflow(operation, result),
                BgDone::Msg(Ok(msg)) => {
                    self.busy = None;
                    // 提交成功才清草稿 + 清勾选。
                    // 失败时**必须都留着**：改一句就能重试，
                    // 清掉的话用户得重新写信息、重新勾一遍文件。
                    if self.commit_inflight {
                        self.commit_inflight = false;
                        self.commit_drafts.remove(&self.svn.root);
                        self.commit_paths.clear();
                        self.tree.clear_check();
                    }
                    // 提交完历史里要能立刻看到这一版：svn log 默认从工作副本
                    // revision 往回列，混合 revision 下会漏掉刚提交的条目。
                    if self.mode == Mode::Log {
                        self.spawn_log_load(None, self.log_page(), false);
                    }
                    self.notice = Some(Notice::new(msg));
                    self.spawn_reload();
                }
                BgDone::Msg(Err(e)) => {
                    self.busy = None;
                    // 提交失败：草稿和勾选保留，提示里说清楚怎么重试
                    if self.commit_inflight {
                        self.commit_inflight = false;
                        // 勾选取的是"打开提交框那一刻"的快照，失败后要还原回树上，
                        // 否则用户按 C 会发现"我勾的文件都没了"。
                        for p in self.commit_paths.iter() {
                            if let Ok(r) = p.strip_prefix(&self.root) {
                                self.tree.set_checked(&r.to_string_lossy(), true);
                            }
                        }
                        self.notify_error("提交失败（信息已保留，关闭后按 C 重试）", &e);
                    } else {
                        self.notify_error("操作失败", &e);
                    }
                }
                BgDone::HistoryLoaded(generation, _) if generation != self.log_generation || self.mode != Mode::Log => {}
                BgDone::HistoryLoaded(_, Ok(loaded)) => self.apply_history_loaded(loaded),
                BgDone::HistoryLoaded(_, Err(error)) => {
                    self.log_read_pending = false;
                    self.busy = None;
                    if let Some(panel) = self.logpanel.as_mut() {
                        panel.history_read_failed();
                        self.notify_error("历史读取失败，已保留当前范围；按 N 继续或 R 重查", &error);
                    } else {
                        self.log_error = Some(humanize_error(&error));
                    }
                }
                BgDone::RevertCheck(scope, paths, result) => {
                    self.busy = None;
                    match result {
                        Err(e) => self.notify_error("检查撤销范围失败", &e),
                        Ok(entries) => {
                            // 普通目录按清单精确撤销；复制/替换/删除/缺失目录需整体恢复。
                            // SVN 执行层先检查剔除项，拒绝把未确认的子项递归带入。
                            let mut item_paths: Vec<PathBuf> = Vec::new();
                            let items: Vec<String> = entries
                                .iter()
                                .filter_map(|entry| {
                                    let path = self.root.join(entry.path.as_std_path());
                                    if !paths.iter().any(|target| path.starts_with(target)) {
                                        return None;
                                    }
                                    let consequence = match entry.sign() {
                                        'A' if !entry.copied => "取消添加，保留本地文件",
                                        'A' => "整体取消复制/移动，目录内文件可能删除；请先备份",
                                        'D' | '!' => "恢复到工作副本基线版本（目录包含子项）",
                                        'M' => "丢弃内容及属性改动",
                                        'R' => "整体撤销替换，目录内新增内容可能删除；请先备份",
                                        'C' | 'T' => "丢弃本地改动并清除冲突状态",
                                        '~' => "尝试还原版本状态；阻碍项可能导致失败",
                                        _ => return None,
                                    };
                                    item_paths.push(path.clone());
                                    Some(format!(
                                        "{} {}\n  {}",
                                        if entry.sign() == 'A' && entry.copied { "A+".into() } else { entry.sign().to_string() },
                                        path.strip_prefix(&self.root).unwrap_or(&path).display(),
                                        consequence
                                    ))
                                })
                                .collect();
                            if items.is_empty() {
                                self.notice =
                                    Some(Notice::new("所选范围没有可撤销的版本改动；未纳管文件会保留"));
                            } else {
                                self.confirm = Some(
                                    ConfirmPanel::new(
                                        format!("丢弃本地改动：{} 项", items.len()),
                                        format!(
                                            "范围：{scope}\nj/k 移动、Space 剔除不想丢弃的；复制/替换/删除/缺失目录需整体恢复。\n丢弃的内容无法恢复；不影响仓库历史。"
                                        ),
                                        items,
                                        Op::Revert,
                                        ConfirmAction::Revert(item_paths),
                                    )
                                    .with_pick(),
                                );
                                self.mode = Mode::Confirm;
                            }
                        }
                    }
                }

                BgDone::RevDry(rev, head, commits, files) => {
                    self.busy = None;
                    let mut items: Vec<String> = Vec::new();
                    items.push(format!("将被撤销的提交（r{} 之后到 r{}）：", rev, head));
                    for c in &commits {
                        items.push(format!("  {}", c));
                    }
                    if commits.is_empty() {
                        items.push("  （无）".to_string());
                    }
                    items.push(String::new());
                    items.push(format!("受影响文件（{}）：", files.len()));
                    if files.is_empty() {
                        items.push("  （无）".to_string());
                    } else {
                        for f in &files {
                            items.push(format!("  {}", f));
                        }
                    }
                    let n = commits.len();
                    self.confirm = Some(ConfirmPanel::new(
                        format!("确认回到 r{}", rev),
                        format!(
                            "将撤销 r{} 之后的 {} 个提交。执行后工作副本回到 r{} 的状态，\n仍需再提交一次才会写进仓库。本地未提交的改动会与回退结果合并，有冲突会标出来。",
                            rev, n, rev
                        ),
                        items,
                        Op::Revert,
                        ConfirmAction::RevertToRev(rev),
                    ));
                    self.mode = Mode::Confirm;
                }

                BgDone::OutdatedCheck(Ok((remote, local))) => {
                    self.busy = None;
                    if remote.is_empty() {
                        // 远端没更新，直接 update 不会撞冲突。
                        // tick 返回 ()，这里不能 return Ok(()) —— 用完 continue 跳过剩余逻辑。
                        self.do_update_confirmed(None);
                        continue;
                    }
                    // 重叠 = 远端有更新 && 本地也改了 → 大概率冲突
                    let local_set: std::collections::HashSet<&str> =
                        local.iter().map(|s| s.as_str()).collect();
                    let overlaps: Vec<String> = remote
                        .iter()
                        .filter(|(p, _)| {
                            p.strip_prefix(&self.root)
                                .ok()
                                .and_then(|r| r.to_str())
                                .map(|r| local_set.contains(r))
                                .unwrap_or(false)
                        })
                        .map(|(p, rev)| {
                            format!(
                                "{}（远端 r{}）",
                                short_rel(&p.to_string_lossy(), &self.root),
                                rev
                            )
                        })
                        .collect();

                    if overlaps.is_empty() {
                        // 远端有更新但和本地改动不重叠，安全
                        self.do_update_confirmed(None);
                        continue;
                    }

                    let n = remote.len();
                    // 版本号输入框：CLI 的 `update -r REV` 在 TUI 里原本无处可填，
                    // 恒为 None 导致「更新到某个旧版本」只能退出去用命令行。
                    self.confirm = Some(
                        ConfirmPanel::new(
                            "更新前预警",
                            format!(
                                "远端有 {} 项更新，其中 {} 项你本地也改了，更新后可能产生冲突：",
                                n,
                                overlaps.len()
                            ),
                            overlaps,
                            Op::Update,
                            ConfirmAction::Update,
                        )
                        .with_field(Field {
                            label: "更新到版本".to_string(),
                            value: String::new(),
                        }),
                    );
                    self.mode = Mode::Confirm;
                }

                BgDone::OutdatedCheck(Err(e)) | BgDone::Conflicts(Err(e)) => {
                    self.busy = None;
                    self.notify_error("操作失败", &e);
                }

                BgDone::Conflicts(Ok(files)) => {
                    self.busy = None;
                    if files.is_empty() {
                        self.notice = Some(Notice::new("没有冲突"));
                    } else {
                        let n = files.len();
                        self.conflict = Some(ConflictPanel::new(files));
                        self.mode = Mode::Conflict;
                        self.load_conflict_content();
                        self.notice = Some(Notice::new(format!("{} 处冲突", n)));
                    }
                }

                BgDone::RevDiff(generation, _, _, _) if generation != self.log_generation => {}
                BgDone::RevDiff(_, rev, path, res) => {
                    self.log_read_pending = false;
                    self.busy = None;
                    match res {
                        Ok(text) => {
                            if text.trim().is_empty() {
                                self.notice = Some(Notice::new(format!("r{} 没有内容改动（可能只改了属性）", rev)));
                            } else {
                                let scope = path.unwrap_or_else(|| self.log_scope_label());
                                let title = format!("{scope} · r{rev} 的改动");
                                self.diff = Some(PreviewPanel::diff(title, &text));
                                self.mode = Mode::Diff;
                            }
                        }
                        Err(e) => {
                            let (s, _d) = humanize_error(&e);
                            self.notice = Some(Notice::new(format!("读取 r{} 失败：{}", rev, s)));
                        }
                    }
                }

                BgDone::Blame(name, Ok(out)) => {
                    self.busy = None;
                    if out.trim().is_empty() {
                        self.notice = Some(Notice::new(format!("{name} 没有可追溯的内容（未纳入版本控制？）")));
                    } else {
                        // 全屏看：blame 一屏放不下，右栏太窄。
                        self.diff = Some(PreviewPanel::blame(name, &out));
                        self.mode = Mode::Diff;
                    }
                }
                BgDone::Blame(_, Err(e)) => {
                    self.busy = None;
                    self.notify_error("svn blame 失败", &e);
                }
                BgDone::Info(Ok(info)) => {
                    self.busy = None;
                    // 只读展示，不做任何推断：字段没有就写「（无）」，
                    // 硬凑一个看起来合理的分支名反而误导。
                    let mut text = String::new();
                    let mut push = |k: &str, v: &str| {
                        text.push_str(&format!("{k}：{}\n", if v.is_empty() { "（无）" } else { v }));
                    };
                    push("工作副本根", info.root.as_str());
                    push("URL", &info.url);
                    push("相对 URL", info.relative_url.as_deref().unwrap_or(""));
                    push("版本", &format!("r{}", info.revision));
                    push("仓库根", info.repository_root.as_deref().unwrap_or(""));
                    push("仓库 UUID", info.uuid.as_deref().unwrap_or(""));
                    if let Some(b) = info.branch_name() {
                        push("分支", &b);
                    }
                    self.diff = Some(PreviewPanel::with_lines(
                        crate::tui::panels::preview::Kind::Notice,
                        "仓库信息",
                        text.lines()
                            .map(|l| ratatui::text::Line::raw(l.to_string()))
                            .collect(),
                        Some("svn info · Esc 返回".to_string()),
                    ));
                    self.mode = Mode::Diff;
                }
                BgDone::RangeDiff(generation, _, _, _) if generation != self.log_generation => {}
                BgDone::RangeDiff(_, from, to, Ok(out)) => {
                    self.log_read_pending = false;
                    self.busy = None;
                    if out.trim().is_empty() {
                        self.notice = Some(Notice::new(format!("r{from} 到 r{to} 之间没有改动")));
                    } else {
                        let name = format!("{} · r{from} → r{to}", self.log_scope_label());
                        self.diff = Some(PreviewPanel::diff_with_limits(
                            name,
                            &shorten_paths(&out, &self.root.to_string_lossy()),
                            false,
                            false,
                        ));
                        self.mode = Mode::Diff;
                    }
                }
                BgDone::RangeDiff(_, _, _, Err(e)) => {
                    self.log_read_pending = false;
                    self.busy = None;
                    self.notify_error("读取版本区间改动失败", &e);
                }
                BgDone::Info(Err(e)) => {
                    self.busy = None;
                    self.notify_error("读取仓库信息失败", &e);
                }
                BgDone::ConflictContent(generation, path, res) => {
                    if generation != self.conflict_generation { continue; }
                    if let Some(panel) = self.conflict.as_mut().filter(|panel| {
                        panel.selected().is_some_and(|item| item.path == path)
                    }) {
                        match res {
                            Ok(versions) => {
                                panel.set_versions(&path, versions.mine, versions.theirs, versions.working);
                            }
                            Err(error) => panel.set_content(format!("读取冲突内容失败：{error}")),
                        }
                    }
                }

                BgDone::CheckoutProgress(n, last) => {
                    // 只更新显示，不动 busy —— 检出还没结束。
                    self.busy_prog = Some((n, last));
                }
                BgDone::Checkout(Ok(path)) => {
                    self.busy = None;
                    self.busy_prog = None;
                    // 复用手动切换：更新监听、文件树和历史缓存，切走后仍能找到新副本。
                    match self.switch_to(path.clone()) {
                        Ok(()) => self.set_notice(format!("已检出并切换到 {}", path.display())),
                        Err(e) => self.notify_error(
                            &format!("已检出到 {}，但自动打开失败", path.display()),
                            &e,
                        ),
                    }
                }
                BgDone::Checkout(Err(e)) => {
                    self.busy = None;
                    self.busy_prog = None;
                    self.checkout = Some(CheckoutPanel::new(
                        self.root.to_string_lossy().to_string(),
                    ));
                    self.mode = Mode::Checkout;
                    if let Some(p) = self.checkout.as_mut() {
                        p.set_hint(format!("检出失败：{}", e));
                    }
                }
                BgDone::LogDetail(generation, rev, result) => {
                    let accepted = self.log_details.finish(generation, rev);
                    if !accepted || generation != self.log_generation { continue; }
                    // Arc 与当前面板共享路径，命中缓存不再复制整个大提交。
                    let result = result.map(std::sync::Arc::new);
                    if let Ok(paths) = &result {
                        self.log_details.remember(rev, std::sync::Arc::clone(paths));
                    }
                    if let Some(p) = self.logpanel.as_mut() {
                        match result {
                            Ok(paths) => p.set_shared_detail(rev, paths),
                            Err(error) => p.set_detail_error(rev, error.to_string()),
                        }
                    }
                }
                BgDone::CommitHistory(generation, result) => {
                    if generation == self.commit_history_gen {
                        if let Some(panel) = self.commit_history.as_mut() {
                            match result {
                                Ok(page) => panel.loaded(page),
                                Err(error) => panel.failed(error.to_string()),
                            }
                        }
                    }
                }
                BgDone::CommitSug(cands, source) => {
                    self.busy = None;
                    if let Some(panel) = self.commit.as_mut() {
                        if cands.is_empty() {
                            panel.set_notice("没能生成候选".to_string());
                        } else {
                            panel.set_candidates(cands);
                            let msg = panel.next_suggestion();
                            panel.set_notice(format!("{source} · {msg}"));
                        }
                    }
                }
                BgDone::RepoList(url, res) => {
                    self.busy = None;
                    if let Some(p) = self.repo.as_mut() {
                        match res {
                            Ok(entries) => p.set_entries(&url, entries),
                            Err(e) => {
                                // 导航失败（进目录 / 退上级）时面板会自己退回上一层，
                                // 并返回"需要重新拉的 URL" —— 这时不能占屏报错：
                                // 用户还在面板里，位置已经退回去了，占屏反而把
                                // 上一层的内容盖掉了。
                                //
                                // 只有首屏 / 刷新失败才占整屏，因为那时确实
                                // 没有别的内容可显示（和 log 面板一个套路）。
                                let retry = p.set_error(
                                    e.to_string(),
                                    crate::cli::hint::human_hint(&e),
                                );
                                if let Some(u) = retry {
                                    self.spawn_repo_list(&u);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.flush_log_detail();
        if self.preview_refresh_pending && !self.local_preview_searching() && !self.should_quit {
            self.spawn_preview();
        }
        if self.editor_refresh_pending && self.busy.is_none() && !self.should_quit {
            self.editor_refresh_pending = false;
            self.editor_refresh_loading = true;
            self.spawn_reload();
        }
        // 输入提交信息、确认危险操作、搜索时只积累事件，回到空闲主界面再刷新。
        if self.mode == Mode::Browse && self.busy.is_none()
            && self.searching.is_none() && !self.local_preview_searching() && !self.show_help && !self.show_notice
        {
            if self.refresh_watch.as_mut().is_some_and(|w| w.take_due(Instant::now())) {
                self.spawn_status(true);
            }
        }
    }

    // ── 输入 ──────────────────────────────────────────────

    /// 粘贴整段文本。
    ///
    /// 走 `Event::Paste`（需要终端开启 bracketed paste），
    /// **不**逐字符模拟按键 —— 那样粘贴内容里的 `q` / `Esc` / `/`
    /// 会被当成快捷键触发，界面直接被点掉。
    pub fn handle_paste(&mut self, text: String) {
        // 粘贴是独立输入，不能和此前未完成的快捷键前缀拼成提交等动作。
        self.keymap.cancel_pending();
        if self.show_help {
            self.help_panel.paste(&text);
            return;
        }
        if self.show_notice {
            return;
        }
        if text.is_empty() {
            return;
        }
        if let Some(panel) = self.log_dates.as_mut().filter(|_| self.mode == Mode::Log) {
            panel.paste(&text);
            return;
        }
        if self.local_preview_searching() {
            let panel = if self.mode == Mode::Diff {
                self.diff.as_mut()
            } else {
                self.preview.as_mut()
            };
            if let Some(panel) = panel {
                panel.append_search_text(&text);
            }
            return;
        }
        // 搜索输入中：粘贴进搜索框
        if let Some(target) = self.searching {
            self.query.push_str(&text);
            let q = self.query.clone();
            self.apply_query(&q, target);
            return;
        }
        match self.mode {
            Mode::Projects => {
                if let Some(panel) = self.projects.as_mut() {
                    panel.insert_search_text(&text);
                }
            }
            Mode::CommitHistory => {}
            // 提交框：插到光标处。TextArea 自己会处理多行粘贴。
            Mode::Commit => {
                if let Some(p) = self.commit.as_mut() {
                    p.insert_str(&text);
                    // 之前可能挂着"提交信息不能为空"，粘完就过期了
                    p.clear_hint();
                }
            }
            // 检出面板：插到当前字段。
            //
            // 这个必须接 —— 仓库 URL 长且难敲，没人手打，
            // 全靠 Cmd+V。之前落进下面的 `_ => {}` 被静默忽略，
            // 表现为"粘贴没反应"，看着就像输入框是坏的。
            Mode::Checkout => {
                if let Some(p) = self.checkout.as_mut() {
                    p.push_str(&text);
                }
            }
            Mode::Workflow if self.busy.is_none() => {
                if let Some(panel) = self.workflow.as_mut() {
                    panel.insert(&text);
                }
            }
            // 其余模式没有输入框，粘贴没有落点。
            // 静默忽略比报错好 —— 用户只是按错了地方。
            _ => {}
        }
    }

    fn handle_key_inner(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        self.sync_notice();
        if self.show_notice {
            self.drag = None;
            let action = self.notice_panel.as_mut().map(|p| p.handle_key(key));
            match action {
                Some(NoticeAction::Close) => self.show_notice = false,
                Some(NoticeAction::Copy) => {
                    let text = self.notice_panel.as_ref().unwrap().message().to_string();
                    let feedback = match copy_to_clipboard(&text) {
                        Ok(()) => (NoticeLevel::Success, "已复制完整提示".to_string()),
                        Err(e) => (NoticeLevel::Error, format!("复制失败：{e}")),
                    };
                    self.notice_panel.as_mut().unwrap().feedback(feedback.0, feedback.1);
                }
                _ => {}
            }
            return Ok(());
        }
        if self.show_help {
            self.drag = None;
            return self.handle_help_key(key);
        }
        // 工作流保留 F4 合并预演，Shift+F4 仍能查看通知。
        if key.code == KeyCode::F(4)
            && (self.mode != Mode::Workflow || key.modifiers.contains(KeyModifiers::SHIFT)) {
            self.show_notice = self.notice_panel.is_some();
            return Ok(());
        }
        // 输入时 ? 是正文；F1 仍可查帮助，工作流的 F1 保留给分支页签。
        let text_input = self.local_preview_searching() || self.searching.is_some()
            || matches!(self.mode, Mode::Commit | Mode::Checkout)

            || (self.mode == Mode::Projects
                && self.projects.as_ref().is_some_and(|p| p.searching()));
        let help_key = key.code == KeyCode::F(1)
            || (!text_input && key.code == KeyCode::Char('?'));
        if self.mode != Mode::Workflow && help_key {
            self.help_panel = HelpPanel::with_context(&self.keymap, self.panel_key_context());
            self.show_help = true;
            return Ok(());
        }

        if self.local_preview_searching() {
            let panel = if self.mode == Mode::Diff { self.diff.as_mut() } else { self.preview.as_mut() };
            if let Some(panel) = panel { panel.handle_reading_key(key); }
            return Ok(());
        }

        // 搜索输入中：只处理 Enter（确认）/ Esc（取消）/ 退格 / 字符
        if let Some(target) = self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.searching = None;
                    self.query.clear();
                    self.tree.set_filter(None);
                    if let Some(p) = self.logpanel.as_mut() {
                        p.set_filter(None);
                    }
                    return Ok(());
                }
                KeyCode::Enter => {
                    self.searching = None;
                    // Enter 匹配已缓存摘要，并按需再检查一批更早记录；N 可继续。
                    if target == SearchFor::Log && !self.query.trim().is_empty() {
                        let kw = self.query.clone();
                        self.spawn_log_load(Some(kw), self.log_search_page(), false);
                    }
                    return Ok(());
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    let q = self.query.clone();
                    self.apply_query(&q, target);
                    return Ok(());
                }
                KeyCode::Char(c) => {
                    self.query.push(c);
                    let q = self.query.clone();
                    self.apply_query(&q, target);
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }

        let result = match self.mode {
            Mode::Browse => self.handle_browse_key(key),
            Mode::Commit => self.handle_commit_key(key),
            Mode::CommitHistory => self.handle_commit_history_key(key),
            Mode::Diff => self.handle_diff_key(key),
            Mode::Log => self.handle_log_key(key),
            Mode::Confirm => self.handle_confirm_key(key),
            Mode::Conflict => self.handle_conflict_key(key),
            Mode::Checkout => self.handle_checkout_key(key),
            Mode::Repo => self.handle_repo_key(key),
            Mode::Workflow => self.handle_workflow_key(key),
            Mode::Projects => self.handle_projects_key(key),
        };
        if self.should_quit {
            self.preview_worker.cancel();
            self.cancel_log_read();
        }
        result
    }

    /// 把查询词应用到对应目标（实时过滤）。
    fn apply_query(&mut self, q: &str, target: SearchFor) {
        let f = if q.is_empty() { None } else { Some(q.to_string()) };
        match target {
            SearchFor::Tree => self.tree.set_filter(f),
            SearchFor::Log => {
                if let Some(p) = self.logpanel.as_mut() {
                    p.set_filter(f);
                }
            }
        }
    }

    fn handle_browse_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        if key.code == KeyCode::F(3) {
            if self.busy.is_none() {
                self.open_commit_history();
            } else {
                self.notice = Some(Notice::new("后台任务进行中，请稍候再查看提交信息历史"));
            }
            return Ok(());
        }
        if key.code == KeyCode::Char('o') {
            self.request_open();
            return Ok(());
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            if self.preview_focused {
                self.preview_focused = false;
            } else if (self.preview_visible || self.compact_preview) && self.preview.is_some() {
                self.preview_focused = true;
                self.notice = None;
            } else {
                self.notice = Some(Notice::new("预览暂不可用；选中文件后按 Enter 全屏查看"));
            }
            return Ok(());
        }
        // 焦点内只接受阅读操作，避免翻页或按错键时对左侧文件执行写操作。
        if self.preview_focused {
            if key.code == KeyCode::Char('v') && key.modifiers.is_empty() {
                self.toggle_local_preview();
                return Ok(());
            }
            if self.preview.as_mut().is_some_and(|p| p.handle_reading_key(key)) {
                return Ok(());
            }
            if key.code == KeyCode::Esc {
                self.preview_focused = false;
                return Ok(());
            }
            if key.code == KeyCode::Char('q') && key.modifiers.is_empty() {
                self.should_quit = true;
                return Ok(());
            }
            if key.code == KeyCode::Enter {
                if let Some(panel) = self.preview.take() {
                    self.diff = Some(panel);
                    self.local_preview_fullscreen = true;
                    self.mode = Mode::Diff;
                    self.preview_focused = false;
                }
                return Ok(());
            }
            if let Some(panel) = self.preview.as_mut() {
                match key.code {
                    KeyCode::Down | KeyCode::Char('j' | 'J') => panel.scroll_down(1),
                    KeyCode::Up | KeyCode::Char('k' | 'K')
                        if !key.modifiers.contains(KeyModifiers::CONTROL) => panel.scroll_up(1),
                    KeyCode::PageDown => panel.scroll_down(panel.vertical_page_step()),
                    KeyCode::PageUp => panel.scroll_up(panel.vertical_page_step()),
                    KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        panel.scroll_down(panel.vertical_page_step());
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        panel.scroll_up(panel.vertical_page_step());
                    }
                    KeyCode::Home | KeyCode::Char('g') => panel.scroll_top(),
                    KeyCode::End | KeyCode::Char('G') => panel.scroll_down(panel.max_scroll_v()),
                    KeyCode::Left | KeyCode::Char('h') => panel.scroll_left(2),
                    KeyCode::Right | KeyCode::Char('l') => panel.scroll_right(2),
                    KeyCode::Char('<' | ',') => panel.scroll_left(panel.page_step()),
                    KeyCode::Char('>' | '.') => panel.scroll_right(panel.page_step()),
                    KeyCode::Char('0') => panel.scroll_home(),
                    _ => {}
                }
            }
            return Ok(());
        }
        // Ctrl+P 放在后台任务检查**之前**：切换面板自己会判断 busy 并给出
        // 更贴切的提示（"等它结束再切换"比通用的"后台任务进行中"更说明问题）。
        if matches!((key.code, key.modifiers), (KeyCode::Char('p'), KeyModifiers::CONTROL)) {
            self.open_projects();
            return Ok(());
        }
        // 后台工作时仍可浏览和退出；写操作及打开其他后台面板等待当前任务结束。
        let navigation = !key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code,
            KeyCode::Char('q' | 'j' | 'k' | 'J' | 'K' | 'M' | '<' | '>' | ',' | '.' | '0' | ' ')
            | KeyCode::Esc | KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right);
        if self.busy.is_some() && !navigation {
            self.notice = Some(Notice::new("后台任务进行中，请稍候再操作"));
            return Ok(());
        }
        match key.code {
            // Esc 只逐层取消；回到主面板后继续按也不会退出。
            KeyCode::Esc => {
                if self.tree.filter().is_some() {
                    self.tree.set_filter(None);
                    self.query.clear();
                    self.spawn_preview();
                }
            }
            KeyCode::Char('q') if key.modifiers.is_empty() => self.should_quit = true,

            KeyCode::Char('j') | KeyCode::Down => {
                if self.tree.move_down() {
                    self.spawn_preview();
                }
            }
            KeyCode::Char('k') | KeyCode::Up if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.tree.move_up() {
                    self.spawn_preview();
                }
            }

            // 右栏预览滚动：j/k 被树占用了，所以大写 J/K 给预览。
            // Ctrl+d / Ctrl+u 翻页（和 vim 一致）。
            KeyCode::Char('J') => self.scroll_preview(1),
            KeyCode::Char('K') => self.scroll_preview(-1),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_preview(10)
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_preview(-10)
            }

            // 横向滚动：长行超出右边界时用。
            //
            // 只留两套：← → 慢移（2 列，看长行末尾时精调），
            // < > 翻页（约 3/4 屏宽，跨大段时一步到位）。
            //
            // 之前还有 Shift+←/→ 一套，砍掉了 —— 三套按键做同一件事，
            // 而且 Shift+方向键在很多终端里根本投不进来（被终端自己吃掉），
            // 结果就是"按了没反应"，比没有更让人困惑。
            KeyCode::Left => self.scroll_preview_h(-2),
            KeyCode::Right => self.scroll_preview_h(2),
            KeyCode::Char('>') | KeyCode::Char('.') => self.page_preview_h(1),
            KeyCode::Char('<') | KeyCode::Char(',') => self.page_preview_h(-1),
            KeyCode::Char('0') => self.preview_home(),

            // M 切换鼠标滚轮。开了鼠标捕获后**终端的文本选中复制会失效**
            // （所有鼠标事件都被本程序接管），所以要能随时关掉。
            KeyCode::Char('M') => self.toggle_mouse(),

            // S 切换排序
            KeyCode::Char('s') | KeyCode::Char('S') => {
                let next = self.sort.next();
                self.sort = next;
                Self::sort_items(&mut self.items, next);
                if self.tree.mode() == TreeMode::Changed {
                    self.rebuild_tree_keep_mode();
                }
                self.notice = Some(Notice::new(format!("排序：{}", next.label())));
            }

            // 展开/折叠。全量模式下展开会触发懒加载。
            //
            // ⚠️ 必须放在 `KeyCode::Char(' ')` 和 'e' 之前：match 按顺序匹配，
            //    放后面会被前面的分支截走。
            // Enter = "打开"：目录展开/折叠，文件进全屏预览。
            // 不用为全屏单独记一个键 —— 和 lazygit 一致，新人不用学两套。
            //
            // ⚠️ Space 从这里拆出去了：它现在是"勾选提交范围"，
            //    两个动作语义不同，混在一个分支里会让 Space 在
            //    目录上变成展开、在文件上变成全屏 —— 无法勾选。
            KeyCode::Enter => {
                let is_dir = self.tree.selected().map(|n| n.is_dir).unwrap_or(false);
                if is_dir {
                    let need_load = self.tree.toggle();
                    if need_load {
                        if let Some(rel) = self.tree.selected().map(|n| n.rel.clone()) {
                            let _ = self.tree.load_dir(&rel);
                        }
                    }
                    self.spawn_preview();
                } else if let Some(p) = self.preview.take().filter(|p| !p.is_empty()) {
                    self.diff = Some(p);
                    self.local_preview_fullscreen = true;
                    self.mode = Mode::Diff;
                }
            }

            // Space：勾选/取消当前文件（提交范围选择）
            //
            // 勾选放在文件树而不是提交弹框里：
            // 用户要"边看 diff 边挑"，弹框会挡住预览区，反复进出很累。
            // 这是 lazygit 的习惯，也是用户明确要求的交互。
            KeyCode::Char(' ') => match self.tree.toggle_check() {
                Some(true) => {
                    let n = self.tree.checked_count();
                    self.notice = Some(Notice::new(format!("已勾选 {} 项（按 C 提交）", n)));
                }
                Some(false) => {
                    let n = self.tree.checked_count();
                    self.notice = Some(Notice::new(if n == 0 {
                        "已取消勾选".to_string()
                    } else {
                        format!("已取消，当前 {} 项", n)
                    }));
                }
                None => {
                    // 目录无可选后代、干净或未纳管文件分别给出实际原因。
                    self.notice = Some(Notice::new(
                        self.tree
                            .check_block_reason()
                            .unwrap_or("请先选择要提交的文件")
                            .to_string(),
                    ))
                }
            },

            // 批选遵守搜索范围，包含折叠项；重复全选不扩大到搜索之外。
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let added = self.tree.check_scope();
                self.notice = Some(Notice::new(format!(
                    "已全选当前筛选内的文件改动（含折叠项，新增 {} 项，共 {} 项）",
                    added, self.tree.checked_count()
                )));
            }
            // i：反选当前搜索范围，折叠不影响选择。
            // 「勾 3 个」和「除了这 3 个都要」是两种心情，后者原本只能
            // 先 Ctrl+A 再挨个取消。
            KeyCode::Char('i') => {
                let n = self.tree.invert_scope();
                self.notice = Some(Notice::new(format!("已反选当前筛选内的文件改动（含折叠项），共 {} 项", n)));
            }
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.tree.clear_check();
                self.notice = Some(Notice::new("已清空勾选"));
            }

            // Ctrl+B = svn blame：这一行最后是谁改的、在哪一版改的。
            //
            // svn 层早就实现了，TUI 一直没入口，想看只能退出去敲命令行。
            // blame 是联网操作（要问服务器），所以走后台，不卡界面。
            KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.do_blame();
            }
            // I = svn info：当前工作副本到底连着哪个仓库、哪个分支。
            //
            // 顶栏那一行只放得下「分支@版本号」，URL / 仓库根 / UUID
            // 都看不到 —— 连错仓库时最容易犯的错就是没地方核对。
            KeyCode::Char('I') => self.do_info(),

            // Ctrl+L = svn lock / unlock：锁住文件防止别人同时改。
            //
            // 加锁会**影响别人**（别人提交会被拒），所以走确认框。
            // 加/解用一个开关切换而不是两个快捷键：Ctrl+Shift+L 在多数
            // 终端里送不出独立的键码，硬分两个键会有一个永远按不到。
            KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.confirm_lock();
            }

            // Ctrl+K：默认只解锁；确认框可明确选择删除或丢弃本地状态后重新拉取。
            KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.confirm_cleanup();
            }

            // E = 用外部编辑器打开（$VISUAL / $EDITOR / vim）
            KeyCode::Char('e') | KeyCode::Char('E') => self.request_editor(),

            // T：变更树 ↔ 全量文件树
            KeyCode::Char('t') | KeyCode::Char('T') => {
                let next = match self.tree.mode() {
                    TreeMode::Changed => TreeMode::All,
                    TreeMode::All => TreeMode::Changed,
                };
                self.tree.switch_mode(next, &self.items, &self.root);
                self.spawn_preview();
                self.notice = Some(Notice::new(match next {
                    TreeMode::Changed => "已切换到变更视图",
                    TreeMode::All => "已切换到全量文件树",
                }));
            }

            // X：冲突解决面板
            //
            // ⚠️ 原来是 V，但 V 的认知度更像"查看/浏览"，让给远端仓库面板了。
            //    resolve 这个词在 svn 里就是 `svn resolve`，取首字母 X 也不算生造
            //    （C 已给 commit、R 给 revert，能用的单字母本来就不多）。
            KeyCode::Char('x') | KeyCode::Char('X') => self.open_conflict(),

            // D = svn delete（大写，和小写 d 的 vim 翻页习惯区分开）
            // d：连本地文件一起删（svn rm 的默认语义）。
            // D：只移出版本控制，本地文件留着。
            //
            // 原来 d/D 完全等价 —— 用户按大写期待"范围更大"（像 a/A、u/U
            // 那样），结果什么都没变。这种假重载比干脆不绑大写更糟：
            // 它让人以为大写另有含义，反而不敢按。
            KeyCode::Char('d') => self.do_delete(false),
            KeyCode::Char('D') => self.do_delete(true),

            // /：搜索文件名
            KeyCode::Char('/') => {
                self.searching = Some(SearchFor::Tree);
                self.query.clear();
            }

            KeyCode::Char('c') | KeyCode::Char('C') => self.open_commit(),
            KeyCode::Char('a') => self.add_current(),
            KeyCode::Char('A') => self.confirm_add_all(),
            // 小写 r 还原，大写 R 刷新；不能合并大小写匹配，否则刷新会误入还原。
            KeyCode::Char('r') => self.do_revert(),
            // V = 远端仓库浏览（view）：不用切网页就能翻目录、复制路径、直接检出。
            // 原来挂在 R 上，但 R 和小写 r（revert）只差一个 Shift，
            // 而 revert 是破坏性操作 —— 手滑按成大写的代价太大。
            KeyCode::Char('v') | KeyCode::Char('V') => self.open_repo(),
            KeyCode::Char('b') | KeyCode::Char('B') => self.open_workflow(),
            KeyCode::Char('R') | KeyCode::F(5) => self.spawn_reload(),
            // 小写 u 更新到最新；大写 U 弹框填版本号（对应 CLI 的 update -r）。
            KeyCode::Char('u') => self.do_update(),
            KeyCode::Char('U') => self.do_update_to_rev(),
            KeyCode::Char('h') | KeyCode::Char('H') => self.do_doctor(),
            KeyCode::Char('l') => self.open_path_log(),
            KeyCode::Char('L') => self.open_log(),
            _ => {}
        }
        Ok(())
    }

    fn handle_commit_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        if self.commit.is_none() {
            self.mode = Mode::Browse;
            return Ok(());
        }
        if key.code == KeyCode::F(3) {
            self.open_commit_history();
            return Ok(());
        }

        // ⚠️ Enter 是**换行**，不是提交。
        //
        // 之前把 Enter 让给提交，理由是"提交信息通常单行"。
        // 但这是个多行编辑器，Enter=换行是所有编辑器的肌肉记忆，
        // 按下去发现变成提交了，正在写的东西直接飞走 —— 太危险。
        //
        // 提交用 Ctrl+S（和"写完了保存"一个语义）。
        //
        // F2 / Ctrl+Enter / Alt+Enter 看着像"同一个动作四个入口"，
        // 但它们不是界面上的装饰，是**兼容性兜底**：
        // - Ctrl+S 会被开了 IXON（软件流控）的终端吞掉，按了没反应；
        // - Alt+Enter 只有部分终端投递修饰位，收不到也不影响别的；
        // - F2 是给人最直观的"确认"键。
        // 全部都留着 —— 少留任何一个，都会有人在某个终端上按了没反应。
        let wants_commit = matches!(
            (key.code, key.modifiers),
            (KeyCode::Char('s'), KeyModifiers::CONTROL)
                | (KeyCode::F(2), _)
                | (KeyCode::Enter, KeyModifiers::CONTROL)
                | (KeyCode::Enter, KeyModifiers::ALT)
        );

        if wants_commit {
            return self.do_commit();
        }

        // Ctrl+G：生成提交信息。
        //
        // 走后台线程，因为可能要联网问模型 —— 在主线程发请求会冻住界面。
        // 规则候选始终一并算出来兜底：模型没配 / 超时 / 返回怪东西，都还有得用。
        if matches!(
            (key.code, key.modifiers),
            (KeyCode::Char('g'), KeyModifiers::CONTROL)
        ) {
            // 先在 mut 借 commit 之前收清单，否则借用冲突。
            let changes: Vec<Change> = self
                .tree
                .checked_changes()
                .into_iter()
                .map(|(rel, sign)| Change::new(rel, sign))
                .collect();

            if let Some(panel) = self.commit.as_mut() {
                // 已有候选就就地轮换，不重复联网。
                if panel.has_candidates() {
                    let msg = panel.next_suggestion();
                    panel.set_notice(msg);
                    return Ok(());
                }
                if self.busy.is_some() {
                    panel.set_notice("正在生成，请稍候".to_string());
                    return Ok(());
                }

                let tx = self.tx.clone();
                let svn = self.svn.clone();
                let paths = self.commit_paths.clone();
                self.busy = Some("生成提交信息".to_string());
                panel.set_notice("正在生成提交说明；完成后可提交，Esc 返回不会取消生成");
                spawn_background(tx.clone(), BgDone::Msg(Err(background_error())), move || {
                    let items: Vec<(String, char)> = changes
                        .iter()
                        .map(|c| (c.rel.clone(), c.sign))
                        .collect();
                    // 配置错误与请求失败都保留原因；本地规则继续可用，不丢弃草稿。
                    let (mut out, source) = match crate::config::Config::load_checked() {
                        Ok(cfg) if !cfg.llm.enabled => (Vec::new(), "本地规则 · AI 未启用".into()),
                        Ok(cfg) => {
                            // `send_diff` 是隐私开关，打开才读 diff 正文。
                            // 以前这里恒传 None —— 开关开了也不发，
                            // 等于配置里写着一件事、代码做着另一件。
                            let diff = if cfg.llm.send_diff && !paths.is_empty() {
                                svn.diff(&paths, None, false)
                                    .ok()
                                    .map(|o| o.stdout)
                                    .filter(|s| !s.trim().is_empty())
                            } else {
                                None
                            };
                            match crate::llm::suggest(&items, diff.as_deref(), &cfg.llm) {
                                Ok(cands) => (cands, format!("AI · {}", cfg.llm.model_name())),
                                Err(e) => (Vec::new(), format!("已回退本地规则：{e}")),
                            }
                        }
                        Err(e) => (Vec::new(), format!("已回退本地规则：{e}")),
                    };
                    out.extend(crate::tui::panels::commit_gen::suggest(&changes));
                    let _ = tx.send(BgDone::CommitSug(out, source));
                });
            }
            return Ok(());
        }

        // Esc：直接退出，**不弹二次确认**。
        //
        // 之前有内容时会弹"确定放弃吗"，结果用户按 N 想退出却被送回提交框，
        // 再按 Esc 又弹 —— 出不去。根因是"退出"和"不放弃"共用一个键。
        //
        // 现在改成：Esc 永远能走，内容按副本存进 commit_drafts，
        // 下次按 C 打开自动恢复。既然不会丢，就没必要再问一句。
        if matches!(key.code, KeyCode::Esc) {
            self.close_commit();
            return Ok(());
        }

        // 提交框提供 Readline 覆盖；普通移动不清掉仍然有效的反馈。
        if let Some(panel) = self.commit.as_mut() {
            if panel.input(key) {
                panel.clear_hint();
            }
        }
        Ok(())
    }

    fn handle_diff_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        if self.local_preview_fullscreen && key.code == KeyCode::Char('v') && key.modifiers.is_empty() {
            self.toggle_local_preview();
            return Ok(());
        }
        if self.diff.as_mut().is_some_and(|p| p.handle_reading_key(key)) {
            return Ok(());
        }
        let Some(panel) = self.diff.as_mut() else {
            self.mode = Mode::Browse;
            return Ok(());
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.local_preview_fullscreen {
                    self.preview = self.diff.take();
                    self.local_preview_fullscreen = false;
                    self.mode = Mode::Browse;
                } else {
                    self.diff = None;
                    self.mode = if self.logpanel.is_some() { Mode::Log } else { Mode::Browse };
                    self.spawn_preview();
                }
                self.preview_focused = false;
            }
            KeyCode::Char('o') if panel.kind() == PreviewKind::Image => self.request_open(),
            KeyCode::Char('j') | KeyCode::Down => panel.scroll_down(1),
            KeyCode::Char('k') | KeyCode::Up => panel.scroll_up(1),
            KeyCode::Char('d') | KeyCode::PageDown => panel.scroll_down(10),
            KeyCode::Char('u') | KeyCode::PageUp => panel.scroll_up(10),
            KeyCode::Char('g') | KeyCode::Home => panel.scroll_top(),
            KeyCode::Char('G') | KeyCode::End => panel.scroll_down(u16::MAX),
            // 和主界面保持一致：h/l 与 ←/→ 慢移，< > 翻页。
            // 这里 h/l 是从 less/vim 沿用的，比方向键顺手，所以两套都留。
            KeyCode::Char('h') | KeyCode::Left => panel.scroll_left(2),
            KeyCode::Char('l') | KeyCode::Right => panel.scroll_right(2),
            // ⚠️ 这里不能调 self.page_preview_h()：
            // `panel` 还借着 self.diff，再借一次会冲突。
            // 直接在本面板上取步长再滚，效果一样。
            KeyCode::Char('>') | KeyCode::Char('.') => {
                let step = panel.page_step();
                panel.scroll_right(step);
            }
            KeyCode::Char('<') | KeyCode::Char(',') => {
                let step = panel.page_step();
                panel.scroll_left(step);
            }
            KeyCode::Char('0') => panel.scroll_home(),
            _ => {}
        }
        Ok(())
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        let Some(panel) = self.confirm.as_ref() else {
            self.mode = Mode::Browse;
            return Ok(());
        };
        // 丢弃本地改动必须明确按 Y；Enter 保持保守默认，直接取消。
        let workflow = matches!(panel.action(), ConfirmAction::Workflow(_));
        let recovery = matches!(panel.action(), ConfirmAction::Cleanup) && panel.toggle_on(2);
        if key.code == KeyCode::Enter && (workflow || recovery || matches!(panel.action(), ConfirmAction::Revert(_))) {
            self.confirm = None;
            self.mode = if workflow { Mode::Workflow } else { Mode::Browse };
            self.notice = Some(Notice::new(if workflow { "已取消分支操作" } else { "已取消丢弃本地改动" }));
            return Ok(());
        }
        // 进 match 前先把动作 clone 出来：
        // arm 里再借用 panel 会和 `self.confirm = None` 打架。
        //
        // 提交已经不走确认框了（Enter 改换行后不会误触），
        // 这里剩下的都是不可逆的动作：revert / delete / resolve / update。
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.confirm = None;
                self.mode = if workflow { Mode::Workflow } else { Mode::Browse };
                self.notice = Some(Notice::new("已取消"));
            }
            // Tab 在 开关 → 输入框 → 列表 之间循环。
            KeyCode::Tab => {
                if let Some(p) = self.confirm.as_mut() {
                    p.focus_next();
                }
            }
            // Space：有裁剪清单时切换光标项，否则切换聚焦的开关。
            // （Enter 是确认，不能用它切。）
            KeyCode::Char(' ') => {
                if let Some(p) = self.confirm.as_mut() {
                    p.toggle_at_cursor();
                }
            }
            // Ctrl+A / Ctrl+R：全选 / 清空裁剪清单。
            // 与文件树上的同一组键保持一致 —— 同一个动作别记两套键。
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(p) = self.confirm.as_mut() {
                    p.set_all_picks(true);
                }
            }
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(p) = self.confirm.as_mut() {
                    p.set_all_picks(false);
                }
            }
            KeyCode::Backspace => {
                if let Some(p) = self.confirm.as_mut() {
                    p.field_pop();
                }
            }
            // 版本号字符集：只吞掉这几个字符，其余按键行为不变
            // （否则输入框聚焦时按 y/N/q 会被吃掉，用户就出不去了）。
            KeyCode::Char(c) if c.is_ascii_digit() || matches!(c, '.' | ':' | '-') => {
                if let Some(p) = self.confirm.as_mut() {
                    p.field_push(c);
                }
            }
            KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                // 先 clone 出动作再关面板：确认过程中可能又要 spawn，
                // 借着 panel 不放手会在下面 self.spawn_busy 时冲突。
                let action = panel.action().clone();
                // 开关与输入框的值也要在关面板前取出来 —— 面板里的
                // keep_local / 版本号是用户刚刚在框里改过的，不是构造时的常量。
                let toggles: Vec<bool> = panel.toggles().iter().map(|t| t.on).collect();
                let keep_local = toggles.first().copied().unwrap_or(false);
                let rev_input = panel
                    .field_value()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                // 裁剪结果也要在关面板前取出来：清单里剔掉哪几项是
                // 用户刚刚在框里改过的，不是构造时的那份全量。
                let picked = panel.picked_indexes();
                self.confirm = None;
                self.mode = Mode::Browse;
                match action {
                    ConfirmAction::Workflow(plan) => self.execute_workflow(plan),
                    ConfirmAction::Add(paths) => {
                        let paths = pick_by(&paths, picked.as_deref());
                        self.spawn_add(paths);
                    }
                    ConfirmAction::Revert(paths) => {
                        let paths = pick_by(&paths, picked.as_deref());
                        if paths.is_empty() {
                            self.notice = Some(Notice::new("没有要撤销的项目"));
                        } else {
                            self.do_revert_confirmed(paths);
                        }
                    }
                    ConfirmAction::RevertToRev(rev) => self.do_revert_to_rev_confirmed(rev),
                    ConfirmAction::Update => self.do_update_confirmed(rev_input),
                    ConfirmAction::Resolve(path, strategy) => {
                        self.do_resolve_confirmed(path, strategy)
                    }
                    ConfirmAction::RestoreFromRepo(path) => {
                        self.do_restore_from_repo_confirmed(path)
                    }
                    // keep_local 以开关为准，构造时传的那个 false 只是占位。
                    ConfirmAction::Delete(paths, _) => {
                        if paths.is_empty() {
                            self.notice = Some(Notice::new("没有要删除的项"));
                        } else {
                            self.do_delete_confirmed(paths, keep_local);
                        }
                    }
                    // unlock 以开关为准：默认加锁，打开开关才解锁。
                    ConfirmAction::Lock(paths, _) => {
                        let paths = pick_by(&paths, picked.as_deref());
                        let unlock = toggles.first().copied().unwrap_or(false);
                        if paths.is_empty() {
                            self.notice = Some(Notice::new("没有要加锁/解锁的项"));
                        } else {
                            self.do_lock_confirmed(paths, unlock);
                        }
                    }
                    ConfirmAction::Cleanup => {
                        let remove_unversioned = toggles.first().copied().unwrap_or(false);
                        let remove_ignored = toggles.get(1).copied().unwrap_or(false);
                        let recover = toggles.get(2).copied().unwrap_or(false);
                        self.do_cleanup_confirmed(remove_unversioned, remove_ignored, recover);
                    }
                }
            }
            // j/k：清单可裁剪时在条目间移动光标（滚动由面板自动跟随），
            // 不可裁剪时才是翻清单。一个键两种含义不冲突 ——
            // 用户此刻要么在挑条目，要么在看清单，不会同时需要两者。
            KeyCode::Char('j') | KeyCode::Down => {
                if let Some(p) = self.confirm.as_mut() {
                    if p.has_picks() {
                        p.pick_move(1);
                    } else {
                        p.scroll_down(1);
                    }
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Some(p) = self.confirm.as_mut() {
                    if p.has_picks() {
                        p.pick_move(-1);
                    } else {
                        p.scroll_up(1);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_conflict_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.conflict = None;
                self.mode = Mode::Browse;
                self.spawn_preview();
                return Ok(());
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if let Some(p) = self.conflict.as_mut() {
                    if p.move_down() {
                        self.load_conflict_content();
                    }
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Some(p) = self.conflict.as_mut() {
                    if p.move_up() {
                        self.load_conflict_content();
                    }
                }
            }
            KeyCode::Char('1') => {
                if let Some(p) = self.conflict.as_mut() {
                    p.set_side(Side::Mine);
                }
                self.load_conflict_content();
            }
            KeyCode::Char('2') => {
                if let Some(p) = self.conflict.as_mut() {
                    p.set_side(Side::Theirs);
                }
                self.load_conflict_content();
            }
            KeyCode::Char('3') => {
                if let Some(p) = self.conflict.as_mut() {
                    p.set_side(Side::Working);
                }
                self.load_conflict_content();
            }
            KeyCode::Tab => {
                if let Some(p) = self.conflict.as_mut() {
                    p.cycle_side();
                }
                self.load_conflict_content();
            }
            // m = 用我的，t = 用服务器的，Enter = 保留当前文件
            // 树冲突的「恢复服务器版本」。
            //
            // ⚠ 树冲突**只能** resolve 到 working，mine-full / theirs-full
            //   会被 svn 拒绝（E155027），按了没反应就是这么来的。
            //   所以树冲突下 r 不走 resolve，改走 revert + update。
            //   普通冲突仍用 theirs-full（t 键同义）。
            KeyCode::Char('r') => {
                if self.conflict_tree_selected() {
                    self.do_restore_from_repo();
                } else {
                    self.do_resolve(Strategy::TheirsFull);
                }
            }
            // 树冲突的「坚持我的删除」== 磁盘现状，只能表达成 working。
            KeyCode::Char('m') | KeyCode::Char('M') => {
                if self.conflict_tree_selected() {
                    self.do_resolve(Strategy::Working);
                } else {
                    self.do_resolve(Strategy::MineFull);
                }
            }
            KeyCode::Char('t') | KeyCode::Char('T') => self.do_resolve(Strategy::TheirsFull),
            KeyCode::Enter => self.do_resolve(Strategy::Working),
            KeyCode::Char('d') | KeyCode::PageDown => {
                if let Some(p) = self.conflict.as_mut() {
                    p.scroll_down(10)
                }
            }
            KeyCode::Char('u') | KeyCode::PageUp => {
                if let Some(p) = self.conflict.as_mut() {
                    p.scroll_up(10)
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_log_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        if key.code == KeyCode::Char('t') {
            self.open_log_dates();
            return Ok(());
        }
        // 详情阅读不发起 SVN 请求，后台加载时也应能切换焦点和滚动。
        if self.logpanel.as_mut().is_some_and(|panel| panel.handle_reading_key(key)) {
            return Ok(());
        }
        if self.busy.is_some() && !matches!(key.code,
            KeyCode::Esc | KeyCode::Char('q' | 'l' | 'L' | 'j' | 'k') | KeyCode::Up | KeyCode::Down) {
            self.notice = Some(Notice::new("后台任务进行中，请稍候再操作"));
            return Ok(());
        }
        // 日志没读出来时（比如连不上服务器），也要能操作：
        // 否则面板上写着"按 R 重试"，按了却没反应。
        if self.logpanel.is_none() {
            match key.code {
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.log_error = None;
                    self.reload_log();
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('l') | KeyCode::Char('L') => {
                    self.log_error = None;
                    self.close_log();
                }
                _ => {}
            }
            return Ok(());
        }

        let Some(panel) = self.logpanel.as_mut() else {
            self.mode = Mode::Browse;
            return Ok(());
        };
        match key.code {
            // Enter：看这个版本改了什么（完整 diff）
            KeyCode::Enter => {
                if panel.detail_focused() {
                    if let Some((rev, path)) = panel.selected_rev().zip(panel.selected_path().cloned()) {
                        self.open_rev_path_diff(rev, path);
                    } else {
                        self.notice = Some(Notice::new("请用 ↑/↓ 选中改动文件后按 Enter 查看 diff"));
                    }
                } else if let Some(rev) = panel.selected_rev() {
                    self.open_rev_diff(rev);
                }
                return Ok(());
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('l') | KeyCode::Char('L') => {
                self.close_log();
                return Ok(());
            }
            // /：在历史里搜
            KeyCode::Char('/') => {
                self.searching = Some(SearchFor::Log);
                self.query.clear();
                return Ok(());
            }
            // N：再加载一页更早的历史。
            //
            // 普通浏览默认每页 50 条；搜索沿用较大的单页额度。
            // 搜索按未过滤摘要推进游标，空结果同样可以继续更早。
            KeyCode::Char('n') | KeyCode::Char('N') => {
                let search = panel.server_search().or_else(|| panel.filter()).cloned();
                let limit = if search.is_some() { self.log_search_page() } else { self.log_page() };
                self.spawn_log_load(search, limit, true);
                return Ok(());
            }
            // R：反向合并回到选中版本。
            //
            // 放在历史面板里而不是主界面，是因为"回退到哪一版"这个决定
            // 只能看着历史做 —— 在主界面按 R 得先记住版本号再输一遍，
            // 链路断了，功能等于没有。
            // d：把当前版本标为对比基准；D：与基准做区间 diff。
            //
            // 单版本 diff（Enter）只回答"这一版改了什么"；
            // "这两个版本之间累计动了多少"要两个版本才能问出来。
            // 用 d/D 而不是两个对称的键，是因为基准只有一个方向：
            // svn 的 -r A:B 会自己排序，反着选也能用。
            KeyCode::Char('d') => {
                if let Some(rev) = panel.selected_rev() {
                    if panel.toggle_mark(rev) {
                        self.notice = Some(Notice::new(format!(
                            "已把 r{rev} 设为对比基准，移到另一版本按 D 对比"
                        )));
                    } else {
                        self.notice = Some(Notice::new("已取消对比基准"));
                    }
                }
            }
            KeyCode::Char('D') => {
                let rev = panel.selected_rev();
                let mark = panel.mark();
                match (mark, rev) {
                    (None, _) => {
                        self.notice = Some(Notice::new("先按 d 标记一个版本作为对比基准"))
                    }
                    (Some(m), Some(r)) if m == r => {
                        self.notice = Some(Notice::new("基准和当前是同一个版本，先移到另一个版本"))
                    }
                    (Some(m), Some(r)) => {
                        self.spawn_range_diff(m, r);
                        return Ok(());
                    }
                    _ => {}
                }
            }
            // 回退到选中版本 —— **只绑小写 r**。
            //
            // 主界面里 R 是"刷新"：同一个键在两个面板里一个无害、
            // 一个不可逆，只差一个 Shift。跟着主界面的手感按 R 想刷新，
            // 弹出来的却是"回退到这一版"，代价太大。
            // r 在主界面本来就是 revert，语义也接得上。
            KeyCode::Char('r') => return self.do_revert_to_rev(),
            // R 在任何界面都是刷新：历史面板里就是重拉一遍提交记录。
            KeyCode::Char('R') => {
                self.reload_log();
                // 直接返回：重拉后没必要再取一次选中版本的 diff。
                return Ok(());
            }
            KeyCode::Char('j') | KeyCode::Down => panel.move_down(),
            KeyCode::Char('k') | KeyCode::Up => panel.move_up(),
            _ => {}
        }
        self.spawn_log_detail();
        Ok(())
    }

    fn handle_checkout_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        let Some(panel) = self.checkout.as_mut() else {
            return Ok(());
        };

        match key.code {
            KeyCode::Esc => self.should_quit = true,
            KeyCode::Tab => panel.next_field(),
            KeyCode::BackTab => panel.prev_field(),
            KeyCode::Backspace => panel.pop_char(),
            KeyCode::Up => panel.prev_field(),
            KeyCode::Down => panel.next_field(),
            // Ctrl+U 清空当前字段：粘错一长串 URL 时逐字符退格太慢。
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                panel.clear_field()
            }
            KeyCode::Char(c) => panel.push_char(c),
            KeyCode::Enter => {
                let at_last = panel.focus() == 3;
                if at_last {
                    return self.do_checkout();
                }
                panel.next_field();
            }
            _ => {}
        }
        Ok(())
    }

    // ── 远端仓库浏览 ───────────────────────────────────────

    /// 打开 Repo 面板。
    ///
    /// 仓库根 URL 来自 `svn info` 的 repository root —— **同步**拿，
    /// 因为它是纯本地读取（不加 `-u` 不联网），一次几毫秒，
    /// 没必要为此多一套异步状态。真正的目录列表才走后台。
    fn open_repo(&mut self) {
        // 起点用**工作副本当前目录的 URL**，不用 repository root。
        //
        // 很多 SVN 是「按子树授权」的：账号只对 /trunk/A8_Patch/... 这一支有权限，
        // 拿 repository root（/JR/KAMP）去 svn list 会被拒 ——
        // svn 报 E170013（连不上）+ E175013（forbidden），
        // 而 170013 是结果、175013 才是原因，看起来像"服务器挂了"，
        // 实际是"这个账号看不了仓库根"。
        //
        // 从工作副本 URL 起步，能一路向上退到还有权限的那一层；
        // 需要更上层就找管理员开通，而不是让人去查 VPN。
        let (root_url, start_url) = match self.svn.info() {
            Ok(info) => {
                let root = info
                    .repository_root
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default()
                    .trim_end_matches('/')
                    .to_string();
                let wc = info.url.trim_end_matches('/').to_string();
                // repository root 拿不到（少见）就退化成"从工作副本起步"，
                // 代价是退不上去，但至少面板能开。
                if root.is_empty() {
                    (wc.clone(), wc)
                } else {
                    (root, wc)
                }
            }
            Err(e) => {
                self.notify_error("读取仓库信息失败", &e);
                return;
            }
        };

        // root 归 root、起点靠 trail —— 直接把工作副本 URL 当 root 的话
        // trail 恒为空，← 一步都退不上去。见 RepoPanel::new_at。
        self.repo = Some(RepoPanel::new_at(root_url, start_url));
        self.mode = Mode::Repo;
        let url = self.repo.as_ref().unwrap().current_url();
        self.spawn_repo_list(&url);
    }

    fn spawn_repo_list(&mut self, url: &str) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let url = url.to_string();
        // 远端 list 是联网操作，别用默认的 30s —— 大目录 + 慢服务器很容易超。
        self.busy = Some("读取仓库目录".to_string());
        spawn_background(tx.clone(), BgDone::RepoList(url.clone(), Err(background_error())), move || {
            let _ = tx.send(BgDone::RepoList(url.clone(), svn.list(&url)));
        });
    }

    fn handle_repo_key(&mut self, key: KeyEvent) -> crate::domain::Result<()> {
        // 先把 action 取成 owned 再动 self：
        // 下面几个分支都要 &mut self（spawn / 开检出框），
        // 如果让 `panel` 这个 &mut 借用活到 match 里，就会撞上借用检查。
        let action = match self.repo.as_mut() {
            Some(p) => p.handle_key(key),
            None => {
                self.mode = Mode::Browse;
                return Ok(());
            }
        };

        match action {
            RepoAction::None => {}
            RepoAction::Load(url) => self.spawn_repo_list(&url),
            RepoAction::Close => {
                self.repo = None;
                self.mode = Mode::Browse;
                self.should_quit = self.standalone_repo;
            }
            RepoAction::Copy(text) => match copy_to_clipboard(&text) {
                Ok(()) => self.notice = Some(Notice::new(format!("已复制：{}", text))),
                Err(e) => {
                    // 复制失败别静默：用户以为复制了，粘出来还是旧内容。
                    // 兜底把 URL 直接显示出来，至少能手动选中。
                    self.notify_error("复制失败", &e);
                }
            },
            RepoAction::Checkout(url) => {
                // 直接复用检出面板并预填 URL —— 别自己再写一套检出逻辑
                self.repo = None;
                self.mode = Mode::Browse;
                self.open_checkout_with(Some(url));
            }
        }
        Ok(())
    }

    /// 打开检出面板，`url` 非空时预填。
    fn open_checkout_with(&mut self, url: Option<String>) {
        let mut p = CheckoutPanel::new(self.root.to_string_lossy().to_string());
        if let Some(u) = url {
            p.set_field(0, &u);
            p.set_hint("URL 已从仓库面板带入；本地路径确认后按 Enter 开始检出");
        }
        self.checkout = Some(p);
        self.mode = Mode::Checkout;
    }

    fn do_checkout(&mut self) -> crate::domain::Result<()> {
        let Some(panel) = self.checkout.as_ref() else {
            return Ok(());
        };

        let url = panel.url().trim().to_string();
        if url.is_empty() {
            if let Some(p) = self.checkout.as_mut() {
                p.set_hint("仓库 URL 不能为空");
            }
            return Ok(());
        }

        let path = std::path::PathBuf::from(panel.path().trim());
        let username = panel.username().map(|s| s.to_string());
        let password = panel.password().map(|s| s.to_string());
        let url2 = url.clone();

        self.checkout = None;
        self.busy = Some("检出".into());

        let svn = self.svn.clone();
        let tx = self.tx.clone();
        spawn_background(tx.clone(), BgDone::Checkout(Err(background_error())), move || {
            let auth = crate::svn::client::AuthOpts {
                username,
                password,
                no_auth_cache: false,
            };
            // 进度回传：svn 每落一个文件打一行，这里数行数、留最后一项。
            // 节流到 ~8 次/秒 —— 大仓库几万行，不节流 channel 会被打满，
            // UI 光收消息就够忙了。
            let tx_p = tx.clone();
            let mut n = 0usize;
            let mut last = String::new();
            let mut sent = Instant::now();

            let r = svn
                .checkout_progress(&url2, &path, &auth, "infinity", move |line| {
                    let t = line.trim();
                    if t.is_empty() {
                        return;
                    }
                    n += 1;
                    // "A    trunk/foo.c" —— 跳过状态列，只留路径
                    if let Some(p) = t.split_whitespace().nth(1) {
                        last = p.to_string();
                    }
                    if sent.elapsed() >= Duration::from_millis(120) {
                        sent = Instant::now();
                        let _ = tx_p.send(BgDone::CheckoutProgress(n, last.clone()));
                    }
                })
                .map(|_| path);
            let _ = tx.send(BgDone::Checkout(r));
        });

        // 检出期间显示进度，完成后由主线程切换副本。
        self.mode = Mode::Browse;
        Ok(())
    }

    /// 请求用外部编辑器打开选中文件。
    fn request_editor(&mut self) {
        self.request_external(Self::default_editor());
    }

    /// 复用外部编辑器的终端让出/恢复流程；只在用户明确按 o 时启动默认查看器。
    fn request_open(&mut self) {
        if self.busy.is_some() {
            self.notice = Some(Notice::new("后台任务进行中，请稍候再打开文件"));
            return;
        }
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(target_os = "windows") {
            "explorer"
        } else {
            "xdg-open"
        };
        self.request_external(program.into());
    }

    fn request_external(&mut self, program: String) {
        let Some(node) = self.tree.selected().cloned() else {
            return;
        };
        if node.is_dir {
            self.notice = Some(Notice::new("请先选择要打开的文件".to_string()));
            return;
        }
        if !node.abs.exists() {
            self.notice = Some(Notice::new("文件不存在（可能是已删除）".to_string()));
            return;
        }
        self.editor_req = Some((program, node.abs.clone()));
    }

    // ── 动作 ──────────────────────────────────────────────

    fn spawn_busy<F>(&mut self, label: &str, f: F)
    where
        F: FnOnce(Svn) -> crate::domain::Result<String> + Send + 'static,
    {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.busy = Some(label.to_string());
        spawn_background(tx.clone(), BgDone::Msg(Err(background_error())), move || {
            let _ = tx.send(BgDone::Msg(f(svn)));
        });
    }

    /// 打开提交面板。
    ///
    /// ## 勾选来源
    ///
    /// - 用户已在文件树上 Space 勾选过 → 用勾选的
    /// - 一个都没勾 → **默认全选可提交项**（`?` 未版本化除外）
    ///
    /// 第二种是便利：多数时候就是"全提交"，不该强制一个个勾。
    /// 但 `?` 永远不自动进 —— 那需要先 `svn add`。
    fn open_commit(&mut self) {
        if self.items.is_empty() {
            self.notice = Some(Notice::new("没有可提交的变更"));
            return;
        }

        // 一个都没勾就默认全选可提交的（提交要的是完整范围，
        // 不能只勾当前看得见的 —— 那会漏掉折叠起来的改动）
        if self.tree.checked_count() == 0 {
            self.tree.check_all_committable();
        }

        let paths = self.tree.checked_abs();
        if paths.is_empty() {
            self.notice = Some(Notice::new("没有可提交的文件（未纳管项请先按 a 或 A 加入）"));
            return;
        }

        // 展示名：美化路径（去根前缀 + percent 解码）
        let files: Vec<String> = paths
            .iter()
            .map(|p| pretty_path(&p.to_string_lossy(), &self.root, 70))
            .collect();

        // 提交信息生成用的改动清单（相对路径 + 状态符号）。
        // 和 paths 同序（按路径排序，包含折叠和过滤外的已有勾选）。
        let changes: Vec<Change> = self
            .tree
            .checked_changes()
            .into_iter()
            .map(|(rel, sign)| Change::new(rel, sign))
            .collect();

        // 草稿在这里生效：上次按 Esc 退出时存的内容自动回来。
        // 用 take() 而不是 clone —— 恢复之后草稿就归提交框管了，
        // 留一份副本会在"提交成功"和"再次 Esc"之间产生两份不一致的状态。
        self.commit = Some(CommitPanel::new(files, self.commit_drafts.remove(&self.svn.root), changes));
        self.commit_paths = paths;
        self.mode = Mode::Commit;
    }

    /// 关闭提交框：内容存草稿，下次打开自动恢复。
    ///
    /// 不弹"确定放弃吗" —— 内容不丢，问那一句就是纯打扰。
    fn close_commit(&mut self) {
        let mut saved = false;
        if let Some(p) = self.commit.take() {
            let msg = p.message();
            if msg.is_empty() {
                self.commit_drafts.remove(&self.svn.root);
            } else {
                self.commit_drafts.insert(self.svn.root.clone(), msg);
                saved = true;
            }
        }
        self.mode = Mode::Browse;
        // 没写东西就别提"已保留" —— 会让人以为有什么东西在等他
        self.notice = Some(Notice::new(
            if self.busy.as_deref() == Some("生成提交信息") {
                if saved {
                    "已退出提交，草稿已保留；生成仍在后台进行，结束后按 C 继续"
                } else {
                    "已退出提交；生成仍在后台进行，结束后按 C 继续"
                }
            } else if saved {
                "已退出提交（内容已保留，按 C 可继续）"
            } else {
                "已取消提交"
            }
            ,
        ));
    }

    fn add_current(&mut self) {
        let Some(selected) = self.tree.selected() else {
            self.notice = Some(Notice::new("请先选中要添加的文件或目录"));
            return;
        };
        // 文本 status 的 kind 可能为 Unknown；添加前确认真实类型，目录不能绕过确认。
        let is_dir = match std::fs::symlink_metadata(&selected.abs) {
            Ok(metadata) => metadata.file_type().is_dir(),
            Err(e) => {
                self.notice = Some(Notice::new(format!("无法读取所选项类型：{}", e)));
                return;
            }
        };
        let rel = selected.rel.clone();
        // 目录状态可能由子项冒泡而来：只添加真实未纳管项，不能对已纳管父目录重复 add。
        let targets: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|item| {
                item.sign == '?'
                    && (item.rel == rel
                        || (is_dir && std::path::Path::new(&item.rel).starts_with(&rel)))
            })
            .map(|item| self.root.join(&item.rel))
            .collect();
        if targets.is_empty() {
            self.notice = Some(Notice::new("当前项没有可添加的未纳管内容，按 A 可查看全部新增项"));
        } else if is_dir {
            // 目录里未必每一样都要进库（构建产物、临时文件混在里面很常见），
            // 所以目录也走可裁剪清单，而不是一句「递归添加」了事。
            self.confirm_add(targets, format!("当前目录：{}/", rel), None);
        } else {
            self.spawn_add(targets);
        }
    }

    /// `A`：批量添加的清单。
    ///
    /// 过去只能「全加」：几十个未纳管文件里混着 build 产物也得一起进去。
    /// 现在默认预选**当前搜索匹配到**的那些 —— 搜 `src/` 再按 A，
    /// 得到的就是 src 下那批，不必在清单里再剔一遍。
    fn confirm_add_all(&mut self) {
        let has_filter = self.tree.filter().is_some();
        let mut targets: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|item| item.sign == '?')
            .map(|item| self.root.join(&item.rel))
            .collect();
        targets.sort();
        targets.dedup();
        // 预选规则直接问 tree，不在外面另写一份 contains：
        // 搜索匹配有「含 / 按路径、否则按文件名」两套语义，写重样
        // 就会出现「树上显示 3 条、框里预选 5 条」。
        let preset = has_filter.then(|| {
            targets
                .iter()
                .map(|p| {
                    let rel = p
                        .strip_prefix(&self.root)
                        .unwrap_or(p)
                        .to_string_lossy()
                        .into_owned();
                    self.tree.matches_filter(&rel)
                })
                .collect::<Vec<bool>>()
        });
        let preselected = preset.as_ref().map(|v| v.iter().filter(|b| **b).count());
        let scope = match (self.tree.filter(), preselected) {
            (Some(f), Some(n)) => format!(
                "全部未纳管项 {} 个，已按当前搜索「{f}」预选 {n} 个",
                targets.len()
            ),
            _ => format!("全部未纳管项（包含搜索过滤外的项目）共 {} 个", targets.len()),
        };
        self.confirm_add(targets, scope, preset);
    }

    /// `preset` 为 `Some` 时按它预选条目，`None` 表示全部预选。
    fn confirm_add(&mut self, mut targets: Vec<PathBuf>, scope: String, preset: Option<Vec<bool>>) {
        if targets.is_empty() {
            self.notice = Some(Notice::new("没有可添加的未纳管项"));
            return;
        }
        // 冻结显式目标；目标目录的子项仍由 svn add 执行时按递归规则发现。
        targets.sort();
        targets.dedup();
        let entries = targets
            .iter()
            .map(|p| {
                p.strip_prefix(&self.root)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let panel = ConfirmPanel::new(
            format!("确认加入 SVN：{} 个目标", targets.len()),
            format!(
                "范围：{scope}\n目录递归添加未忽略子项。\n仅加入 SVN，尚未提交。\n\
                 清单可裁剪：j/k 移动、Space 剔除、Ctrl+A 全选、Ctrl+R 清空。"
            ),
            entries,
            Op::Add,
            ConfirmAction::Add(targets),
        );
        self.confirm = Some(match preset {
            Some(selected) => panel.with_pick_selected(selected),
            None => panel.with_pick(),
        });
        self.mode = Mode::Confirm;
    }

    fn spawn_add(&mut self, targets: Vec<PathBuf>) {
        if targets.is_empty() {
            return;
        }
        let n = targets.len();
        self.spawn_busy("svn add", move |svn| {
            svn.add(&targets)?;
            Ok(format!("已加入 SVN：{} 个目标（尚未提交）", n))
        });
    }

    /// SVN revert 没有干跑能力，先读取最新本地状态，再显示范围和后果。
    fn do_revert(&mut self) {
        let (scope, mut paths) = if self.tree.checked_count() > 0 {
            // 勾选集合独立于可见树；过滤或折叠不能悄悄缩小操作范围。
            let paths: Vec<PathBuf> = self
                .items
                .iter()
                .filter(|item| self.tree.is_checked(&item.rel))
                .map(|item| self.root.join(&item.rel))
                .collect();
            (
                format!("已勾选 {} 项（含过滤/折叠隐藏项）", paths.len()),
                paths,
            )
        } else if let Some(node) = self.tree.selected() {
            (format!("当前项 {}", node.rel), vec![node.abs.clone()])
        } else {
            self.notice = Some(Notice::new("请先选中文件、目录或勾选要撤销的项目"));
            return;
        };
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            self.notice = Some(Notice::new("勾选范围已失效，请刷新后重新选择"));
            return;
        }
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.busy = Some("检查本地改动".into());
        spawn_background(tx.clone(), BgDone::RevertCheck(scope.clone(), paths.clone(), Err(background_error())), move || {
            let result = svn.status_paths(&paths);
            let _ = tx.send(BgDone::RevertCheck(scope, paths, result));
        });
    }

    /// 历史面板按 R：反向合并回到选中版本（先干跑）。
    ///
    /// 干跑除了列出"会动哪些文件"，还会把**将被撤销的那几个提交**列出来。
    /// 这是刻意的：回退的风险不在"改了哪些文件"，而在"我到底退到了哪"，
    /// 后者只有看到被撤销的提交列表才能确认。
    fn do_revert_to_rev(&mut self) -> crate::domain::Result<()> {
        // 原有反向合并作用于整个工作副本，路径历史仅提供只读查询。
        if self.log_path.is_some() {
            self.notice = Some(Notice::new("当前是文件或目录历史；如需回退整个工作副本，请返回后按 L"));
            return Ok(());
        }
        let rev = match self.logpanel.as_ref().and_then(|p| p.selected_rev()) {
            Some(r) => r,
            None => {
                self.notice = Some(Notice::new("请先用 ↑↓ 选中一个版本"));
                return Ok(());
            }
        };
        let root = self.root.clone();
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.busy = Some(format!("检查回到 r{} 的影响", rev));
        spawn_background(tx.clone(), BgDone::Msg(Err(background_error())), move || {
            let head = match svn.info() {
                Ok(i) => i.revision,
                Err(e) => {
                    let _ = tx.send(BgDone::Msg(Err(e)));
                    return;
                }
            };
            if rev >= head {
                let _ = tx.send(BgDone::Msg(Err(crate::domain::Error::Explained {
                    summary: format!("r{} 不早于当前版本 r{}", rev, head),
                    detail: "回退只能回到更早的版本。".into(),
                })));
                return;
            }
            // 将被撤销的提交：rev+1 .. HEAD（log 默认倒序，翻转成正序更好读）
            let commits: Vec<String> = match svn.log_rev(&format!("{}:{}", rev + 1, head), false) {
                Ok(es) => es
                    .iter()
                    .rev()
                    .map(|e| {
                        format!(
                            "r{}  {}  {}",
                            e.revision,
                            e.date.get(..10).unwrap_or(&e.date),
                            e.author
                        )
                    })
                    .collect(),
                Err(_) => Vec::new(),
            };
            let files = match svn.merge_to(rev, true) {
                Ok(out) => out
                    .stdout
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty() && !l.starts_with("---"))
                    .filter_map(|l| l.split_whitespace().nth(1))
                    .filter(|p| *p != ".")
                    .map(|p| short_rel(p, &root))
                    .collect::<Vec<_>>(),
                Err(e) => {
                    let _ = tx.send(BgDone::Msg(Err(e)));
                    return;
                }
            };
            let _ = tx.send(BgDone::RevDry(rev, head, commits, files));
        });
        Ok(())
    }

    /// 真正执行回退（确认面板里按 Y 之后）。
    fn do_revert_to_rev_confirmed(&mut self, rev: u64) {
        self.spawn_busy(&format!("回退到 r{}", rev), move |svn| {
            svn.merge_to(rev, false)?;
            Ok(format!("已回退到 r{}，改动在工作副本里 —— 还需提交一次才会写进仓库", rev))
        });
    }

    /// 真正执行 revert（仅在确认面板里明确按 Y 之后）。
    fn do_revert_confirmed(&mut self, paths: Vec<PathBuf>) {
        let n = paths.len();
        self.spawn_busy("svn revert", move |svn| {
            svn.revert_exact(&paths)?;
            Ok(format!("已撤销 {} 个目标的本地改动", n))
        });
    }

    /// `D`：两个版本之间的累计改动（`svn diff -r A:B`）。
    fn spawn_range_diff(&mut self, from: u64, to: u64) {
        self.cancel_log_read();
        self.log_generation = self.log_generation.wrapping_add(1);
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        let paths = self.log_paths();
        self.log_read_pending = true;
        self.busy = Some(format!("对比 r{from} → r{to}"));
        self.busy_start = Some(Instant::now());
        spawn_background(tx.clone(), BgDone::RangeDiff(generation, from, to, Err(background_error())), move || {
            let res = svn.rev_range_diff_paths(from, to, &paths).map(|o| o.stdout);
            let _ = tx.send(BgDone::RangeDiff(generation, from, to, res));
        });
    }

    /// `Ctrl+B`：`svn blame`。
    ///
    /// 对未纳管文件无意义（服务器根本不知道它存在），直接挡掉，
    /// 免得等一次网络往返只换来一句报错。
    fn do_blame(&mut self) {
        let Some(node) = self.tree.selected().cloned() else {
            self.notice = Some(Notice::new("请先选中要追溯的文件"));
            return;
        };
        if node.is_dir {
            self.notice = Some(Notice::new("目录不能逐行追溯，请把光标移到文件上"));
            return;
        }
        if matches!(node.sign, '?' | 'I' | 'X') {
            self.notice = Some(Notice::new(
                "这个文件还没纳入版本控制，服务器不知道它是谁写的（先按 a 添加）",
            ));
            return;
        }
        let name = pretty_path(&node.rel, &self.root, 60);
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let abs = node.abs.clone();
        self.busy = Some(format!("追溯 {name}"));
        self.busy_start = Some(Instant::now());
        spawn_background(tx.clone(), BgDone::Blame(name.clone(), Err(background_error())), move || {
            let res = svn.blame(&abs);
            let _ = tx.send(BgDone::Blame(name, res));
        });
    }

    /// `I`：`svn info` 只读视图。
    fn do_info(&mut self) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.busy = Some("读取仓库信息".to_string());
        self.busy_start = Some(Instant::now());
        spawn_background(tx.clone(), BgDone::Info(Err(background_error())), move || {
            let res = svn.info();
            let _ = tx.send(BgDone::Info(res));
        });
    }

    /// `Ctrl+L` 加锁 / 解锁（开关切换）。
    ///
    /// 范围沿用勾选集合，没有勾选就用当前项 —— 和其他破坏性操作一致，
    /// 免得每加一个操作就多一套选目标的规矩。
    fn confirm_lock(&mut self) {
        let (scope, mut paths) = if self.tree.checked_count() > 0 {
            let paths: Vec<PathBuf> = self
                .items
                .iter()
                .filter(|item| self.tree.is_checked(&item.rel))
                .map(|item| self.root.join(&item.rel))
                .collect();
            (
                format!("已勾选 {} 项", paths.len()),
                paths,
            )
        } else if let Some(node) = self.tree.selected() {
            (
                format!("当前项 {}", node.rel),
                vec![node.abs.clone()],
            )
        } else {
            self.notice = Some(Notice::new("请先选中文件或勾选要加锁的项"));
            return;
        };
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            self.notice = Some(Notice::new("没有可加锁的项"));
            return;
        }
        let entries = paths
            .iter()
            .map(|p| {
                p.strip_prefix(&self.root)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        self.confirm = Some(
            ConfirmPanel::new(
                format!("确认加锁/解锁：{} 项", paths.len()),
                format!(
                    "范围：{scope}\n\
                     默认**加锁**：期间别人提交这些文件会被拒绝，改完记得来解锁。\n\
                     打开下面开关则改为解锁。"
                ),
                entries,
                Op::Lock,
                ConfirmAction::Lock(paths, false),
            )
            .with_toggles(vec![Toggle::with_danger(
                "解锁（而不是加锁）",
                false,
                Danger::Low,
                Danger::Medium,
            )])
            .with_pick(),
        );
        self.mode = Mode::Confirm;
    }

    fn do_lock_confirmed(&mut self, paths: Vec<PathBuf>, unlock: bool) {
        let n = paths.len();
        let verb = if unlock { "解锁" } else { "加锁" };
        self.spawn_busy(format!("svn {} {}", if unlock { "unlock" } else { "lock" }, "").trim(), move |svn| {
            svn.lock(&paths, unlock)?;
            Ok(format!("已{} {} 项", verb, n))
        });
    }

    /// `Ctrl+K`：先确认再 cleanup。
    ///
    /// 默认只解锁；删除和彻底恢复均需明确勾选，危险级随开关更新。
    fn confirm_cleanup(&mut self) {
        self.confirm = Some(
            ConfirmPanel::new(
                "清理工作副本",
                "默认仅解锁，不撤销改动或冲突。\n\
                 状态混乱/冲突时，勾选「彻底恢复并重新拉取」：\n\
                 解锁 → 撤销全部本地改动和冲突 → 删除未纳管/忽略文件 → 更新到最新版本。\n\
                 彻底恢复包含前两个删除选项，丢弃内容无法找回；请勿同时运行其他 SVN 客户端。",
                vec![format!("工作副本：{}", self.root.display())],
                Op::Cleanup,
                ConfirmAction::Cleanup,
            )
            .with_toggles(vec![
                Toggle::with_danger(
                    "同时删除未纳管文件（含刚写好还没 add 的新文件）",
                    false,
                    Danger::High,
                    Danger::Low,
                ),
                Toggle::with_danger("同时删除被忽略的文件", false, Danger::High, Danger::Low),
                Toggle::with_danger(
                    "彻底恢复并重新拉取（丢弃全部本地改动，含未纳管/忽略文件）",
                    false,
                    Danger::High,
                    Danger::Low,
                ),
            ]),
        );
        self.mode = Mode::Confirm;
    }

    /// `U`：更新到指定版本。
    ///
    /// CLI 有 `update -r REV`，TUI 里原本恒为 `None`，想回到某个旧版本
    /// 只能退出去敲命令行。这里复用确认面板当输入框，不新增模式。
    fn do_update_to_rev(&mut self) {
        self.confirm = Some(
            ConfirmPanel::new(
                "更新到指定版本",
                "填入版本号后执行 svn update -r <版本>（可填 1234 或 1200:1234）。\n\
                 留空确认等同于更新到最新版本。\n\
                 往旧版本更新后再提交，会丢掉这中间的改动 —— 先想清楚。",
                vec![format!("工作副本：{}", self.root.display())],
                Op::Update,
                ConfirmAction::Update,
            )
            .with_field(Field {
                label: "版本".to_string(),
                value: String::new(),
            }),
        );
        self.mode = Mode::Confirm;
    }

    /// update 第一阶段：先查远端有没有更新（`svn status -u`）。
    ///
    /// 为什么多这一步：`svn update` 撞上别人改过的文件时会产生冲突，
    /// 事后救火比重事前看一眼贵得多。有重叠就先预警。
    ///
    /// ⚠️ `-u` 要连服务器，可能几秒到几十秒，所以走后台线程。
    fn do_update(&mut self) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let local: Vec<String> = self
            .items
            .iter()
            .filter(|i| i.sign != ' ' && i.sign != '?')
            .map(|i| i.rel.clone())
            .collect();
        self.busy = Some("检查远端更新".into());
        spawn_background(tx.clone(), BgDone::OutdatedCheck(Err(background_error())), move || {
            let res = svn.outdated().map(|v| (v, local));
            let _ = tx.send(BgDone::OutdatedCheck(res));
        });
    }

    /// `rev` 为 `None` 表示更新到最新版本（HEAD）。
    fn do_update_confirmed(&mut self, rev: Option<String>) {
        self.spawn_busy("svn update", move |svn| {
            let out = svn.update(rev.as_deref(), &[])?;
            Ok(out
                .stdout
                .lines()
                .last()
                .unwrap_or("已更新")
                .trim()
                .to_string())
        });
    }

    /// 打开冲突解决面板。
    fn open_conflict(&mut self) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.busy = Some("扫描冲突".into());
        spawn_background(tx.clone(), BgDone::Conflicts(Err(background_error())), move || {
            let res = svn.conflicts().map(|v| {
                v.into_iter()
                    .map(|e| ConflictItem {
                        // 第 7 列的 `C`：树冲突。三路对比对它没意义，
                        // 面板据此换一套界面。
                        tree: e.tree_conflict,
                        path: {
                            let path = e.path.into_std_path_buf();
                            // status 返回相对路径；--cwd 从其他目录启动时也要读取正确的三份文件。
                            if path.is_absolute() { path } else { svn.root.join(path) }
                        },
                    })
                    .collect::<Vec<_>>()
            });
            let _ = tx.send(BgDone::Conflicts(res));
        });
    }

    /// 冲突面板里切换文件后，重新加载对应那一侧的内容。
    fn load_conflict_content(&mut self) {
        let Some(panel) = self.conflict.as_ref() else {
            return;
        };
        let Some(path) = panel.selected().map(|it| it.path.clone()) else {
            return;
        };
        self.conflict_generation = self.conflict_generation.wrapping_add(1);
        let generation = self.conflict_generation;
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let panic = BgDone::ConflictContent(generation, path.clone(), Err(background_error()));
        spawn_background(tx.clone(), panic, move || {
            let res = svn.conflict_versions(&path);
            let _ = tx.send(BgDone::ConflictContent(generation, path, res));
        });
    }

    /// 执行冲突解决。不可逆，所以走确认面板。
    fn do_resolve(&mut self, strategy: Strategy) {
        let Some(panel) = self.conflict.as_ref() else {
            return;
        };
        let Some(item) = panel.selected().cloned() else {
            return;
        };
        let path = item.path.clone();
        let rel = short_rel(&path.to_string_lossy(), &self.root);
        let mut body =
            format!("对 {} 执行「{}」。\n{}", rel, strategy.label(), strategy.warning());
        if item.tree {
            body.push_str("\n\n这是树冲突：没有可合并的内容，选完即定。");
        }
        self.confirm = Some(ConfirmPanel::new(
            format!("确认：{}", strategy.label()),
            body,
            vec![rel],
            Op::Resolve,
            ConfirmAction::Resolve(path, strategy),
        ));
        self.mode = Mode::Confirm;
    }

    /// 真的调 svn resolve。
    fn do_resolve_confirmed(&mut self, path: PathBuf, strategy: Strategy) {
        let arg = strategy.arg().to_string();
        self.spawn_busy("svn resolve", move |svn| {
            svn.resolve(&[path], &arg)?;
            Ok("已标记为已解决".to_string())
        });
    }

    /// 当前选中的冲突项是不是树冲突。
    ///
    /// 树冲突的解决路径和普通冲突完全不同（只能 working），
    /// 所以每个执行键都得先问一句。
    fn conflict_tree_selected(&self) -> bool {
        self.conflict
            .as_ref()
            .and_then(|p| p.selected())
            .map(|it| it.tree)
            .unwrap_or(false)
    }

    /// 树冲突的「恢复服务器版本」。
    ///
    /// 不走 `svn resolve` —— 树冲突只能 resolve 到 working，
    /// 想拿服务器版本只能 revert 掉本地的删除/改名再 update。
    fn do_restore_from_repo(&mut self) {
        let Some(path) = self
            .conflict
            .as_ref()
            .and_then(|p| p.selected())
            .map(|it| it.path.clone())
        else {
            return;
        };
        let rel = short_rel(&path.to_string_lossy(), &self.root);
        self.confirm = Some(ConfirmPanel::new(
            "确认：恢复服务器版本（树冲突）",
            format!(
                "放弃你对 {rel} 的本地删除/改名，从服务器重新拉取。\n\
                 执行：svn revert -R 然后 svn update。\n\n\
                 ⚠ 你 mv 改名生成的新文件不受影响，但旧路径会恢复；\n\
                   改名历史无法保留（要保留请用 svn mv）。"
            ),
            vec![rel],
            // 树冲突恢复 = revert -R + update，丢本地改动，按 revert 定级。
            Op::Revert,
            ConfirmAction::RestoreFromRepo(path),
        ));
        self.mode = Mode::Confirm;
    }

    /// 真的执行 revert + update。
    fn do_restore_from_repo_confirmed(&mut self, path: PathBuf) {
        self.spawn_busy("恢复服务器版本", move |svn| {
            let ps = vec![path];
            svn.revert(&ps, false)?;
            svn.update(None, &ps)?;
            Ok("已恢复为服务器版本（本地删除/改名已撤销）".to_string())
        });
    }

    /// `svn delete`：把光标下的文件/目录从版本控制里删除。
    ///
    /// ## 几个必须挡住的坑
    ///
    /// 1. **未版本化文件不能 svn delete** —— 它压根不在版本控制里，
    ///    `svn rm` 会报 E200009。这种文件直接系统删除即可。
    /// 2. **目录是递归删除** —— `svn rm docs/` 会把整个子树都删掉，
    ///    确认文案里必须说清楚，不能只写"删除 docs/"。
    /// 3. **默认同时删本地文件**（`svn rm` 的语义）。
    ///    这是不可逆的，所以走确认面板。
    ///
    /// `keep_local`：`D`（只移出版本控制）传 true，`d`（连本地一起删）传 false。
    fn do_delete(&mut self, keep_local: bool) {
        // ⚠️ 先在不可变借用里取值再断开：
        //    下面要给 self.notice / self.confirm 赋值（可变借用），
        //    持有 tree 的不可变借用会冲突。
        if self.tree.selected().is_none() {
            self.notice = Some(Notice::new("请先把光标移到要删除的项上"));
            return;
        }
        let (is_dir, sign, rel, abs) = {
            let n = match self.tree.selected() {
                Some(n) => n,
                None => return,
            };
            (n.is_dir, n.sign, n.rel.clone(), n.abs.clone())
        };

        if sign == '?' {
            self.notice = Some(Notice::new(format!("{} 未纳入版本控制，直接删除文件即可（不需要 svn）", rel)));
            return;
        }
        if sign == 'I' || sign == 'X' {
            self.notice = Some(Notice::new(format!("{} 是忽略/外部项，不需要删除", rel)));
            return;
        }
        if sign == 'D' {
            self.notice = Some(Notice::new(format!("{} 已经标记为删除了（提交后生效）", rel)));
            return;
        }

        // 显示名：解掉 percent 编码、去掉根前缀（svn 输出的路径可能带编码）
        let show = pretty_path(&rel, &self.root, 70);
        // 后果写在开关上而不是正文里：开关一动，危险级和 Y 键文案跟着变，
        // 不会出现「正文说会删本地文件，但用户已经打开了保留开关」的错位。
        // 用 D 进来时开关已经打开，正文就不能再说"默认连本地一起删" ——
        // 正文和开关各说一套，用户会以为准的是正文。
        let message = if is_dir {
            format!("将递归删除目录 {} 及其下所有文件：\n{}", show, delete_consequence(keep_local))
        } else {
            format!("将从版本控制删除 {}：\n{}", show, delete_consequence(keep_local))
        };

        self.confirm = Some(ConfirmPanel::new(
            "确认删除",
            message,
            vec![if is_dir {
                format!("{}/（整个目录）", show)
            } else {
                show
            }],
            Op::Remove,
            // CLI 的 `remove --keep-local` 在 TUI 里原本恒为 false。
            // 开关默认关闭（= svn rm 的默认语义，连本地文件一起删），
            // 危险级随之从 中危 升到 高危 —— 边框会先变红。
            ConfirmAction::Delete(vec![abs], keep_local),
        )
        .with_toggles(vec![Toggle::with_danger(
            "保留本地文件（只移出版本控制）",
            keep_local,
            Danger::Medium,
            Danger::High,
        )]));
        self.mode = Mode::Confirm;
    }

    /// 真正执行 svn delete。
    fn do_delete_confirmed(&mut self, paths: Vec<PathBuf>, keep_local: bool) {
        let n = paths.len();
        self.spawn_busy("svn delete", move |svn| {
            svn.remove(&paths, keep_local)?;
            Ok(if keep_local {
                format!("已从版本控制移除 {} 项（本地文件保留）", n)
            } else {
                format!("已删除 {} 项", n)
            })
        });
    }

    /// 真正执行 cleanup。`--vacuum-pristines` 不开放给 TUI：
    /// 它只是省磁盘，风险收益不划算。
    fn do_cleanup_confirmed(
        &mut self,
        remove_unversioned: bool,
        remove_ignored: bool,
        recover: bool,
    ) {
        let title = if recover {
            "清理并重新拉取"
        } else {
            "svn cleanup"
        };
        self.spawn_busy(title, move |svn| {
            if recover {
                svn.cleanup_and_update()?;
                return Ok("已清理本地改动和冲突，并重新拉取到最新版本".into());
            }
            svn.cleanup(remove_unversioned, remove_ignored, false)?;
            Ok(if remove_unversioned || remove_ignored {
                "已清理工作副本，并删除了未纳管/被忽略的文件".to_string()
            } else {
                "已清理工作副本（解锁 + 清除中断的操作）".to_string()
            })
        });
    }

    /// 后台任务已跑的毫秒数；没有任务时给 0（等待框仍要能画出来）。
    fn busy_ms(&self) -> u128 {
        self.busy_start.map(|t| t.elapsed().as_millis()).unwrap_or(0)
    }

    fn do_doctor(&mut self) {
        self.spawn_busy("体检", |svn| match svn.conflicts() {
            Ok(c) if c.is_empty() => Ok("✓ 无冲突，工作副本健康".into()),
            Ok(c) => Ok(format!("⚠ {} 处冲突，需要处理", c.len())),
            Err(e) => Err(e),
        });
    }

    fn do_commit(&mut self) -> crate::domain::Result<()> {
        let Some(panel) = self.commit.as_ref() else {
            return Ok(());
        };

        // 边界①：提交进行中再按提交键 —— 直接忽略。
        // 连按两下 Ctrl+S 会起两个 svn commit，第二次必然失败
        // （文件已提交），报错还会吓一跳。busy 就是天然的互斥锁。
        if self.busy.is_some() {
            if let Some(panel) = self.commit.as_mut() {
                panel.set_hint("后台任务进行中，尚未提交；请等待任务结束后再次提交");
            }
            return Ok(());
        }

        let msg = panel.message();
        // 范围来自文件树上的勾选（open_commit 时存下来的），
        // 不在这里重新读 tree —— 用户可能在弹框打开期间改了勾选，
        // 但提交范围必须锁定为"打开弹框那一刻看到的那些"，
        // 否则会出现"我看到的清单和实际提交的不一致"。
        let paths = self.commit_paths.clone();

        if msg.is_empty() {
            if let Some(p) = self.commit.as_mut() {
                p.set_hint("提交信息不能为空");
            }
            return Ok(());
        }
        if paths.is_empty() {
            if let Some(p) = self.commit.as_mut() {
                p.set_hint("没有勾选任何文件");
            }
            return Ok(());
        }

        // 边界②：超长提交信息。
        // 走的是 stdin（`-F -`），没有命令行长度限制，
        // 但服务端 pre-commit hook 或日志系统可能有自己的上限，
        // 与其让它报错后不知道为什么，不如提前说一句。
        if msg.chars().count() > 20_000 {
            if let Some(p) = self.commit.as_mut() {
                p.set_hint(
                    "提交信息超过 20000 字，可能触发服务端限制",
                );
            }
            return Ok(());
        }

        // 直接提交，不再弹"确认提交"框。
        //
        // 文件清单在提交框顶部本来就列着（"提交（N 个文件）"+ 列表），
        // 写信息时一直能看到，不需要再确认一次。
        //
        // 弹框本来是为了防手滑，但 Enter 已经改成换行了，
        // 提交必须用 Ctrl+S —— 会是手滑吗？不会，那是明确的动作。
        // 多一层的代价是每次提交都要多按一次键、多看一屏，
        // 而它拦住的那种误触已经不存在了。
        //
        // 提交失败时草稿和勾选都保留（见 BgDone::Msg(Err)），
        // 那才是真正需要兜底的地方。
        self.do_commit_confirmed(msg, paths);
        Ok(())
    }

    /// 真正执行提交。
    fn do_commit_confirmed(&mut self, msg: String, paths: Vec<std::path::PathBuf>) {
        let n = paths.len();
        self.commit = None;
        self.mode = Mode::Browse;

        // 提交前先把信息存成草稿：
        // 失败时（比如网络断了、hook 拒了）用户改一句就想重试，
        // 信息没了得整个重打一遍。存下来，失败后按 C 直接回到这里。
        //
        // 成功时由 BgDone::Msg(Ok) 那侧清掉 —— 那里才知道到底成没成。
        self.commit_drafts.insert(self.svn.root.clone(), msg.clone());
        self.commit_paths = paths.clone();
        self.commit_inflight = true;

        self.spawn_busy("svn commit", move |svn| {
            // 缺失项（!）svn commit 会静默跳过 —— 先 svn rm 调度删除，
            // 否则表现为"提示已提交、仓库没变"。
            let selected: Vec<String> = paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            let missing: Vec<std::path::PathBuf> = svn
                .changed(&Default::default())?
                .into_iter()
                .filter(|e| e.text == crate::domain::StatusKind::Missing)
                .filter(|e| selected.iter().any(|s| s == e.path.as_str()))
                .map(|e| std::path::PathBuf::from(e.path.as_str()))
                .collect();
            if !missing.is_empty() {
                svn.remove(&missing, true)?;
            }

            let out = svn.commit(&msg, &paths)?;
            let committed = out
                .stdout
                .lines()
                .find(|l| l.trim_start().starts_with("Committed revision "));
            let tail = committed
                .unwrap_or("完成")
                .trim()
                .to_string();

            // 实际提交数以 svn 输出为准，不用勾选数 —— 勾选了不代表真提交了。
            let actual = out
                .stdout
                .lines()
                .filter(|l| {
                    let t = l.trim_start();
                    t.starts_with("Sending")
                        || t.starts_with("Adding")
                        || t.starts_with("Deleting")
                        || t.starts_with("Replacing")
                })
                .count();

            if actual == 0 {
                // 有新版本回执时不能提示重试，避免把已完成的提交当成未提交。
                if committed.is_some() {
                    return Ok(commit_history::record_success(&svn.root, &msg, format!("提交完成 — {tail}")));
                }
                return Err(crate::domain::Error::Explained {
                    summary: "没有提交任何改动（草稿已保留）".into(),
                    detail: format!(
                        "勾选 {n} 项，但 svn 实际提交了 0 项。请刷新状态，核对改动是否已被外部恢复；\n\
                         未版本化的新文件需先 svn add，再重新选择改动提交。"
                    ),
                });
            }
            Ok(commit_history::record_success(&svn.root, &msg, format!("已提交 {actual} 项 — {tail}")))
        });
    }

    // ── 渲染 ──────────────────────────────────────────────

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        f.render_widget(ratatui::widgets::Block::default().style(theme::Theme::base()), area);
        self.sync_notice();
        self.mouse.begin(self.key_context(), area);
        // 矮到一定程度时任何布局都会把某一块压成 0 行，画出半个界面
        // 比明说"窗口太小"更让人困惑（表现为"按了没反应"）。
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            render_too_small(f, area);
            return;
        }
        // 正常窗口让操作提示归属各面板；极矮窗口保留原紧凑键盘退路。
        let normal = area.height >= 12;
        let footer_height = if normal { 0 } else { 3 };
        let status_height = u16::from(normal);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(3),
                Constraint::Length(footer_height),
                Constraint::Length(status_height),
            ])
            .split(area);
        self.render_top(f, chunks[0]);
        if status_height > 0 {
            self.render_status(f, chunks[3]);
        }
        self.render_body(f, chunks[1]);
        if footer_height > 0 {
            let (_, keys) = self.footer_hint();
            let keys = self.bound_hint(keys);
            let (row, truncated) = fit_hints(&keys, area.width.saturating_sub(4) as usize);
            self.render_bottom(f, chunks[2], vec![row], truncated);
        }
        let top_overlay = self.show_help || (self.show_notice && self.notice_panel.is_some());
        if self.mode != Mode::Browse && !top_overlay {
            // 最上层弹框统一处理背景，避免帮助/通知让底板重复变暗。
            theme::modal_mask(f, area);
        }

        if let (Mode::Commit, Some(panel)) = (self.mode, self.commit.as_mut()) {
            panel.render_with_bindings(f, area, &self.keymap);
            self.mouse.dialog = Some(panel.mouse_layout().panel);
        }
        if let (Mode::Diff, Some(panel)) = (self.mode, self.diff.as_mut()) {
            if panel.kind() != PreviewKind::Image
                || (!self.show_help && !self.show_notice && self.notice.is_none())
            {
                let rect = super::dialog::Size::Browser.area(area);
                panel.render_with_bindings(f, rect, &self.keymap, super::keymap::Context::Diff);
                self.mouse.dialog = Some(rect);
            }
        }
        if let (Mode::Log, Some(panel)) = (self.mode, self.logpanel.as_mut()) {
            let rect = super::dialog::Size::Browser.area(area);
            let editing = (self.searching == Some(SearchFor::Log)).then_some(self.query.as_str());
            panel.render_with_search(f, rect, &self.keymap, editing, self.log_read_pending);
            self.mouse.dialog = Some(rect);
        }
        if let (Mode::Projects, Some(panel)) = (self.mode, self.projects.as_mut()) {
            let rect = super::dialog::Size::Browser.area(area);
            panel.render_with_bindings(f, rect, &self.keymap);
            self.mouse.dialog = Some(rect);
        }

        // 日志：加载中 / 失败 / 正常，三种状态都要有明确画面
        if self.mode == Mode::Log && self.logpanel.is_none() {
            let rect = if self.log_error.is_some() {
                super::dialog::Size::Compact { width: 80, height: 12 }.area(area)
            } else {
                loading::Loading::popup_area(area)
            };
            self.mouse.dialog = Some(rect);
            theme::clear_popup(f, rect);

            // 失败优先于"加载中"：错误已经有了，别再转圈
            if let Some((summary, detail)) = &self.log_error {
                let mut lines = vec![
                    Line::from(Span::styled(
                        format!(" {}", summary),
                        theme::Theme::danger(),
                    )),
                    Line::from(""),
                ];
                for l in detail.lines() {
                    lines.push(Line::from(Span::styled(
                        format!(" {}", l),
                        theme::Theme::dim(),
                    )));
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!(" R 重试    {} 时间范围    Esc 返回", self.keymap.label_in("history.dates", super::keymap::Context::Log)),
                    theme::Theme::title(),
                )));
                f.render_widget(
                    Paragraph::new(lines).block(
                        super::dialog::Dialog::new("读取提交历史失败")
                            .context(self.log_scope_label())
                            .accent(theme::Theme::danger())
                            .block(rect),
                    ),
                    rect,
                );
            } else {
                // 与顶栏共用同一份帧计算：别处转起来了，这里必然同步转。
                let scope = self.log_scope_label();
                let detail = format!("正在向服务器取提交记录 · {} · {} 时间范围", self.log_period.label(), self.keymap.label_in("history.dates", super::keymap::Context::Log));
                loading::Loading::new("读取提交历史", self.busy_ms())
                    .context(&scope)
                    .detail(Some(&detail))
                    .render(f, rect);
            }
        }

        if let (Mode::Confirm, Some(panel)) = (self.mode, self.confirm.as_mut()) {
            panel.render(f, area);
            self.mouse.dialog = panel.mouse_area();
        }
        // 冲突面板自己按 area 算居中，不套 centered_rect
        if let (Mode::Conflict, Some(panel)) = (self.mode, self.conflict.as_mut()) {
            let root = self.root.clone();
            panel.render(f, area, &root);
            self.mouse.dialog = panel.mouse_area();
        }
        if self.mode == Mode::Conflict && self.conflict.is_none() {
            let rect = loading::Loading::popup_area(area);
            self.mouse.dialog = Some(rect);
            theme::clear_popup(f, rect);
            loading::Loading::new("扫描冲突", self.busy_ms())
                .detail(Some("正在检查工作副本的冲突标记"))
                .render(f, rect);
        }

        if let (Mode::Checkout, Some(panel)) = (self.mode, self.checkout.as_ref()) {
            // 16 行是硬下限：外框 2 + 4 个字段 ×3 + 凭证 1 + 提示 1。
            // 终端太矮时按百分比算出的高度会把字段压没（内容区归零，
            // 表现为"输入了却看不见"，极容易误判成键盘坏了）。
            let rect = super::dialog::Size::Form { min_height: 16 }.area(area);
            panel.render_with_bindings(f, rect, &self.keymap);
            self.mouse.dialog = Some(rect);
        }

        if self.mode == Mode::Workflow {
            if let Some(panel) = self.workflow.as_ref() {
                let rect = super::dialog::Size::Form { min_height: 18 }.area(area);
                panel.render_with_bindings(f, rect, &self.keymap);
                self.mouse.dialog = Some(rect);
            }
        }

        // 仓库浏览：整屏浮层（要显示层级和详情，弹出框尺寸不够）
        if self.mode == Mode::Repo {
            match self.repo.as_mut() {
                Some(p) => {
                    let rect = super::dialog::Size::Browser.area(area);
                    p.render_with_bindings(f, rect, &self.keymap);
                    self.mouse.dialog = Some(rect);
                }
                None => {
                    // panel 还没建好（理论上不会），至少别黑屏
                    let rect = loading::Loading::popup_area(area);
                    self.mouse.dialog = Some(rect);
                    theme::clear_popup(f, rect);
                    loading::Loading::new("连接仓库", self.busy_ms())
                        .detail(Some("正在读取远端目录"))
                        .render(f, rect);
                }
            }
        }

        if self.mode == Mode::CommitHistory {
            if let Some(panel) = self.commit_history.as_mut() {
                let rect = super::dialog::Size::Browser.area(area);
                panel.render_with_bindings(f, rect, &self.keymap);
                self.mouse.dialog = Some(rect);
            }
        }
        if self.mode == Mode::Log {
            if let Some(panel) = self.log_dates.as_mut() {
                if !self.show_help && !self.show_notice { theme::modal_mask(f, area); }
                self.mouse.dialog = Some(panel.render(f, area));
            }
        }
        if self.show_help {
            theme::modal_mask(f, area);
            let help_area = HelpPanel::popup_area(area);
            self.help_panel.render(f, help_area);
            self.mouse.dialog = Some(help_area);
        }
        if self.show_notice {
            if let Some(panel) = self.notice_panel.as_mut() {
                theme::modal_mask(f, area);
                panel.render_with_bindings(f, area, &self.keymap);
                self.mouse.dialog = panel.mouse_area();
            }
        } else if !self.show_help {
            let context = self.key_context();
            let toast_area = if self.mode == Mode::Commit {
                super::panels::commit::toast_area(area)
            } else {
                super::panels::notice::toast_area(area, self.mouse.dialog)
            };
            if let Some(panel) = self.notice_panel.as_mut() {
                let key = self.keymap.label_in("global.notice", context);
                if let Some(toast_area) = toast_area {
                    panel.render_toast(f, toast_area, &key);
                }
            }
        }
        self.render_key_sequence(f, area);
        self.render_mouse_overlay(f);
    }

    /// 项目与工具固定在顶栏两端；剩余区域按仓库标识、任务态、计数的优先级压缩。
    fn render_top(&mut self, f: &mut Frame, area: Rect) {
        f.render_widget(
            ratatui::widgets::Block::default().style(theme::Theme::panel()),
            area,
        );
        let area = self.render_workbench_tools(f, area);
        let title = Span::styled(
            format!(" {} ", tail_of(&self.title, 40)),
            theme::Theme::title(),
        );

        // 右段：任务态优先（正在做什么比"多久前刷新的"重要）。
        let right: Vec<Span> = if let Some(busy) = &self.busy {
            let ms = self
                .busy_start
                .map(|t| t.elapsed().as_millis())
                .unwrap_or(0);
            let detail = self.busy_prog.as_ref().map(|(n, last)| {
                if last.is_empty() {
                    format!("{} 项", n)
                } else {
                    format!("{} 项 …{}", n, tail_of(last, 24))
                }
            });
            loading::Loading::new(busy.as_str(), ms)
                .detail(detail.as_deref())
                .spans()
        } else {
            let watch = if self.refresh_watch.is_some() {
                "自动刷新"
            } else {
                "手动刷新"
            };
            let age = self
                .last_refresh
                .map(|t| format!(" · {}秒前", t.elapsed().as_secs()))
                .unwrap_or_default();
            vec![Span::styled(format!(" {}{} ", watch, age), theme::Theme::dim())]
        };

        // 中段：状态计数 → 已勾选 → 过滤 → 排序。
        let mut mid: Vec<Span> = Vec::new();
        if self.scan_failed {
            mid.push(Span::styled(" 扫描失败 · R 重试 ", theme::for_sign('C')));
        }
        if let Some(error) = self.watch_error.as_ref() {
            mid.push(Span::styled(
                format!(" 监听不可用：{} ", tail_of(error, 24)),
                theme::for_sign('!'),
            ));
        }
        let mut counts: Vec<(char, usize)> = Vec::new();
        for sign in ['C', 'T', '!', 'D', 'R', 'A', 'M', '?'] {
            let n = self.items.iter().filter(|i| i.sign == sign).count();
            if n > 0 {
                counts.push((sign, n));
            }
        }
        if counts.is_empty() {
            mid.push(Span::styled(
                if self.scan_failed {
                    " 上次扫描无变更 "
                } else {
                    " 工作副本干净 "
                },
                theme::Theme::clean(),
            ));
        } else {
            for (sign, n) in counts {
                mid.push(Span::styled(
                    format!(
                        " {}{} ",
                        match sign {
                            'C' => "冲突",
                            'T' => "树冲突",
                            '!' => "缺失",
                            'D' => "删除",
                            'R' => "替换",
                            'A' => "新增",
                            'M' => "修改",
                            '?' => "未纳管",
                            _ => "其他",
                        },
                        n
                    ),
                    theme::for_sign(sign),
                ));
            }
        }
        mid.push(Span::styled(
            format!(" 已勾选{} ", self.tree.checked_count()),
            theme::Theme::checked(),
        ));
        if let Some(filter) = self.tree.filter() {
            if !filter.is_empty() {
                mid.push(Span::styled(
                    format!(" 过滤：{} ", filter),
                    theme::Theme::props(),
                ));
            }
        }
        mid.push(Span::styled(
            format!(" 排序：{} ", self.sort.label()),
            theme::Theme::dim(),
        ));

        // 宽度分配：左段先拿，右段次之，剩下的全给中段。
        let total = area.width as usize;
        let title_w = theme::display_width(title.content.as_ref()).min(total);
        let right_w = spans_width(&right).min(total.saturating_sub(title_w));
        let mid_w = total.saturating_sub(title_w).saturating_sub(right_w);

        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(title_w as u16),
                Constraint::Length(mid_w as u16),
                Constraint::Length(right_w as u16),
            ])
            .split(area);

        f.render_widget(Paragraph::new(Line::from(title)), chunks[0]);
        f.render_widget(Paragraph::new(Line::from(truncate_spans(&mid, mid_w))), chunks[1]);
        f.render_widget(
            Paragraph::new(Line::from(truncate_spans(&right, right_w))),
            chunks[2],
        );
    }

    fn render_body(&mut self, f: &mut Frame, area: Rect) {
        // 分栏间隙与面板同底色，避免露出深色画布形成贯穿工作台的黑条。
        f.render_widget(ratatui::widgets::Block::default().style(theme::Theme::panel()), area);
        let workbench = shell::Workbench::new(area);
        let (tree_area, preview_area) = (workbench.tree, workbench.preview);
        self.compact_preview = workbench.compact;
        // 缩窗隐藏预览或刷新后没有选中项时，不能把焦点留在不可操作的面板。
        if preview_area.is_none() || self.preview.is_none() {
            self.preview_focused = false;
        }
        self.preview_visible =
            preview_area.is_some() && (!workbench.compact || self.preview_focused);
        if !workbench.compact || !self.preview_focused {
            let editing = (self.searching == Some(SearchFor::Tree)).then_some(self.query.as_str());
            self.tree.render_with_search(f, tree_area, !self.preview_focused, &self.keymap, editing);
            self.main_hit(tree_area, mouse::Target::Tree);
        }
        if !self.preview_visible {
            self.drag = None;
            return;
        }
        let Some(preview_area) = preview_area else {
            if matches!(self.drag, Some(DragBar::Preview(_))) {
                self.drag = None;
            }
            return;
        };
        self.main_hit(preview_area, mouse::Target::Preview);

        match self.preview.as_mut() {
            Some(p) if p.kind() != PreviewKind::Image
                || (self.mode == Mode::Browse && !self.show_help && !self.show_notice
                    && self.notice.is_none() && self.searching.is_none()) => {
                p.render_pane_with_bindings(f, preview_area, self.preview_focused, &self.keymap)
            }
            _ => {
                let block = theme::block()
                    .borders(Borders::ALL)
                    .title(" 预览 ")
                    .border_style(theme::Theme::border());
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        if self.preview.is_some() { " 图片预览暂缓，返回后恢复" } else { " 选中文件查看内容或改动" },
                        theme::Theme::dim(),
                    )))
                    .block(block),
                    preview_area,
                );
            }
        }
        if workbench.compact {
            // 单栏阅读时提供局部返回按钮，移除全局导航后鼠标仍可返回文件树。
            let label = " 返回文件 ";
            let width = theme::display_width(label).min(preview_area.width.saturating_sub(2) as usize) as u16;
            let back = Rect::new(preview_area.right() - 1 - width, preview_area.y, width, 1);
            f.render_widget(Paragraph::new(label).style(theme::Theme::keycap()), back);
            self.main_hit(back, mouse::Target::FocusTree);
        }
    }

    /// 按选中项给出操作提示；底栏在渲染时按宽度换行。
    fn browse_hint(&self) -> &'static str {
        if self.searching.is_some() {
            return "输入过滤词   Enter 确认   Esc 清空   自动刷新暂缓";
        }
        if self.preview_focused {
            if self.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Image) {
                return "图片 · 自动适应窗口   Enter 全屏   o 系统打开   Tab 切焦点   Esc 返回   ? 帮助   q 退出";
            }
            return "预览 · v 全文/改动   / 搜索   n/N 匹配   [/] 改动块   ↑↓ 滚动   Tab 切焦点   Esc 返回   ? 帮助   q 退出";
        }
        if self.busy.is_some() {
            return "后台任务中   ↑↓ 选择   Space 勾选   q 退出   其他操作请稍候";
        }
        match self.tree.selected() {
            Some(n) if n.sign == '?' => {
                "a 添加当前   F3 提交信息历史   A 批量添加   Enter 打开   R 刷新   ? 帮助   q 退出"
            }
            Some(n) if n.is_dir => {
                "Space 批选目录改动   F3 提交信息历史   Enter 展开/折叠   Ctrl+A 全选   T 切换视图   a 添加新增   ? 帮助   q 退出"
            }
            Some(n) if matches!(n.sign, 'C' | 'T') => {
                "冲突 · X 处理冲突   F3 提交信息历史   Space 勾选   Enter 查看   R 刷新   ? 帮助   q 退出"
            }
            Some(n) if crate::tui::panels::tree::is_committable_sign(n.sign) => {
                "Space 勾选   C 提交   F3 提交信息历史   r 撤销改动   Enter 改动   E 编辑   R 刷新   ? 帮助   q 退出"
            }
            Some(_) => "Enter 查看   F3 提交信息历史   E 编辑   T 变更视图   R 刷新   / 搜索   ? 帮助   q 退出",
            None if self.tree.filter().is_some() => {
                "F3 提交信息历史   无匹配项 · / 修改过滤词   Esc 清空过滤   R 刷新   ? 帮助   q 退出"
            }
            None => "F3 提交信息历史   暂无变更 · T 全部文件   R 刷新   V 浏览仓库   ? 帮助   q 退出",
        }
    }

    fn footer_hint(&self) -> (&'static str, &'static str) {
        match self.mode {
            Mode::Projects => (
                " 项目 ",
                "↑↓ 选择   Enter 打开   a 登记当前   d 移除   / 过滤   Esc 返回",
            ),
            Mode::Browse => (" 操作 ", self.browse_hint()),
            Mode::Repo if self.standalone_repo => (
                " 仓库预览 ",
                "↑↓ 选择   Enter 进入   ←/退格 返回   o 检出   Y 复制路径   R 刷新   q/Esc 退出",
            ),
            Mode::Repo => (
                " 仓库 ",
                "↑↓ 选择   Enter 进入   ←/退格 返回   o 检出   Y 复制路径   R 刷新   Esc 返回",
            ),
            Mode::Commit => (
                " 提交 ",
                "Ctrl+S/F2 提交   F3 提交信息历史   Ctrl+G 生成   Esc 返回   F1 帮助",
            ),
            Mode::CommitHistory => (" 提交信息历史 ", "Enter 复制全文   ↑↓ 选择   R 刷新   Esc 返回"),
            Mode::Diff => {
                if self.diff.as_ref().is_some_and(|p| p.kind() == PreviewKind::Image) {
                    return (" 图片 ", "自动适应窗口   o 系统打开   Esc 返回文件树");
                }
                let what = match self.diff.as_ref().map(|p| p.kind()) {
                    Some(PreviewKind::File) => " 内容 ",
                    _ => " 改动 ",
                };
                (what, "v 全文/改动（本地）   / 搜索   n/N 匹配   [/] 改动块   ↑↓ 滚动   ←→ 左右   Esc 返回")
            }
            Mode::Log => (" 历史 ", "↑↓ 选版本   r 回退到此版本   R 刷新   / 搜索   Esc 返回"),
            // 必须和确认面板内部的 Y/N 一致。
            // 之前这里写"Enter 确认 Esc 取消"，跟面板里的"Y/N"是两套说法，
            // 用户按 Esc 以为能退出，实际被送回上一层 —— 两边矛盾最害人。
            Mode::Confirm
                if self.confirm.as_ref().is_some_and(|panel| {
                    matches!(panel.action(), ConfirmAction::Workflow(_))
                }) =>
            {
                (" 分支确认 ", "Y 执行   Enter/N/Esc 取消   j/k 滚动")
            }
            Mode::Confirm
                if self.confirm.as_ref().is_some_and(|panel| {
                    matches!(panel.action(), ConfirmAction::Revert(_))
                }) =>
            {
                (" 丢弃本地改动 ", "Y 丢弃   Enter/N/Esc 取消   j/k 滚动")
            }
            Mode::Confirm => (" 确认 ", "Y 确认   N 取消（Esc）   j/k 滚动"),
            Mode::Conflict => (
                " 解决冲突 ",
                "j/k 选文件   1/2/3 切版本   M 用我的   T 用服务器的   Enter 保留当前   Esc 返回",
            ),
            Mode::Checkout => (" 检出 ", "Tab 切换   Enter 确认   Ctrl+U 清空   Esc 退出"),
            Mode::Workflow if self.busy.is_some() && !self.workflow_preparing => (
                " 分支工作流 ", "SVN 正在执行，请等待结果；Esc 不会撤销已发出的操作",
            ),
            Mode::Workflow => (" 分支工作流 ", "F1 分支   F2 标签   F3 切换   F4 合并预演   Tab 切字段   Ctrl+S 准备   Esc 返回"),
        }
    }

    fn render_bottom(
        &mut self,
        f: &mut Frame,
        area: Rect,
        rows: Vec<String>,
        truncated: bool,
    ) {
        let (title, _) = self.footer_hint();
        // 底栏只有一行：内容放不下时不再增高，改用标题提示"还有更多键位"。
        let title = if truncated {
            format!("{} · 更多键位按 ? ", title.trim_end())
        } else {
            title.to_string()
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(title)
            .border_style(theme::Theme::border());

        f.render_widget(
            Paragraph::new(
                rows.into_iter()
                    .take(area.height.saturating_sub(2) as usize)
                    .map(Line::from)
                    .collect::<Vec<_>>(),
            )
            .style(theme::Theme::dim())
            .block(block),
            area,
        );
    }
}

/// 宽窗口保持左右布局；窄窗口上下排列，空间不足时保留完整文件树。
/// 主体分栏。判据是**最小可用尺寸**，不是单纯的宽度。
///
/// 旧规则有两个错配：
/// - `width >= 100 && height >= 6` → 100 列宽但只有 6 行高时也横排，两块各 6 行，横向布局毫无意义
/// - `40 <= width < 100` → 99 列 × 40 行这种宽窗口被迫上下堆叠，白白浪费横向空间
/// - 比例恒定 40/60，不随宽度变化：140 列时左栏 56 列，路径照样要截断
fn body_regions(area: Rect) -> (Rect, Option<Rect>) {
    // 左右分栏：文件树固定 40 列（再宽也只是让路径少截几个字），
    // 剩下的全给预览 —— 预览才是越宽越有用的那一块。
    if area.width >= 80 && area.height >= 8 {
        let left = (area.width * 45 / 100).clamp(28, 40);
        let regions = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left), Constraint::Min(20)])
            .split(area);
        return (regions[0], Some(regions[1]));
    }
    // 上下分栏：上栏（文件树）6~12 行，矮窗口优先保证下面还能看见预览。
    if area.width >= 40 && area.height >= 14 {
        let top = (area.height * 45 / 100).clamp(6, 12);
        let regions = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(top), Constraint::Min(4)])
            .split(area);
        return (regions[0], Some(regions[1]));
    }
    (area, None)
}

/// 终端再小就没有可用的界面了：顶栏 1 + 主体 3 + 底栏 3。
const MIN_HEIGHT: u16 = 7;
/// 窄于这个宽度连一个文件路径都显示不全。
const MIN_WIDTH: u16 = 24;

/// 按确认框的裁剪结果保留选中条目。
///
/// `picked` 为 `None` 表示这个框不可裁剪（清单即范围），原样返回。
fn pick_by<T: Clone>(all: &[T], picked: Option<&[usize]>) -> Vec<T> {
    match picked {
        Some(indexes) => indexes.iter().filter_map(|i| all.get(*i).cloned()).collect(),
        None => all.to_vec(),
    }
}

fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| s.width()).sum()
}

/// 把一组 Span 截断到不超过 `width` 列。放不下的整段丢掉，不折行。
fn truncate_spans<'a>(spans: &[Span<'a>], width: usize) -> Vec<Span<'a>> {
    let mut out: Vec<Span> = Vec::new();
    let mut used = 0;
    for sp in spans {
        let w = sp.width();
        if used + w <= width {
            out.push(sp.clone());
            used += w;
        } else {
            let rest = width.saturating_sub(used);
            let cut = theme::fit(&sp.content, rest);
            if !cut.is_empty() {
                out.push(Span::styled(cut, sp.style));
            }
            break;
        }
    }
    out
}

/// 底栏一行放得下哪些按键；第二个返回值表示有没有被裁掉。
///
/// 规则：**逃生键优先**。帮助、返回和退出优先保留 ——
/// 放不下的中间项可以按 ? 查，但"怎么退出"不能靠猜。
/// 裁掉了就在底栏标题上标一句，否则用户以为这就是全部键位。
fn fit_hints(keys: &str, width: usize) -> (String, bool) {
    let mut groups: Vec<&str> = keys.split("   ").filter(|g| !g.is_empty()).collect();
    if groups.is_empty() || width == 0 {
        return (String::new(), false);
    }
    // 尾部的逃生键预留出来，先不参与填充。
    let mut tail: Vec<&str> = Vec::new();
    while let Some(last) = groups.last() {
        if [" 帮助", " 退出", " 返回"].iter().any(|suffix| last.trim().ends_with(suffix)) {
            tail.insert(0, groups.pop().unwrap());
        } else {
            break;
        }
    }
    let tail_text = tail.join("   ");
    let reserved = if tail_text.is_empty() {
        0
    } else {
        theme::display_width(&tail_text) + 3
    };
    let total_groups = groups.len();
    let mut out: Vec<String> = Vec::new();
    let mut used = 0;
    for g in groups {
        let w = theme::display_width(g);
        let need = if out.is_empty() { w } else { w + 3 };
        // 给尾部逃生键留位置。
        if used + need + reserved > width {
            break;
        }
        out.push(g.to_string());
        used += need;
    }
    let shown = out.len();
    out.extend(tail.iter().map(|t| t.to_string()));
    (out.join("   "), shown < total_groups)
}

/// 窗口过小：说清楚要多少空间，而不是画一个被压成 0 行的界面。
fn render_too_small(f: &mut Frame, area: Rect) {
    let msg = format!(" 窗口太小（{}×{}），至少需要 {}×{}  ", area.width, area.height, MIN_WIDTH, MIN_HEIGHT);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            theme::fit(&msg, area.width as usize),
            theme::Theme::title(),
        ))),
        area,
    );
}


/// 把 svn 输出里的绝对路径前缀去掉，让 diff 更好读。
///
/// 我们给 svn 传的是绝对路径（保证一定能找到文件），但 svn 会把它原样写进
/// `Index:` / `---` / `+++` 行，于是一屏 diff 全是长路径。这里换成相对路径。
///
/// macOS 上要多处理一种：工作副本根可能是 `/private/var/...`（canonicalize 后），
/// 而 svn 输出用 `/var/...`。两种前缀都替换。
/// 截尾：只留最后 `n` 个字符（`pretty_path` 相反，那个留头）。
///
/// ⚠️ 必须按 `char` 切：路径里常有中文，`&s[s.len()-n..]` 会切在 UTF-8
///    字符中间，**直接 panic**。这是顶栏每帧都跑的代码，panic 就是界面崩掉。
fn tail_of(s: &str, n: usize) -> String {
    let v: Vec<char> = s.chars().collect();
    if v.len() <= n {
        return s.to_string();
    }
    v[v.len() - n..].iter().collect()
}

fn shorten_paths(text: &str, root: &str) -> String {
    if root.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(&format!("{}/", root), "");

    // macOS：/private/var → /var
    if let Some(stripped) = root.strip_prefix("/private") {
        out = out.replace(&format!("{}/", stripped), "");
    }
    out
}

/// 把任意错误转成（摘要, 建议）两行。
///
/// `Error::Explained` 已经是翻译过的（svn 层接了 `with_explanation`），
/// 直接用；其他类型在这里补一句"该干什么"。
/// 关键是**每条都给下一步动作** —— 只说"失败了"没有任何帮助。
fn humanize_error(e: &crate::domain::Error) -> (String, String) {
    use crate::domain::Error;
    match e {
        Error::Explained { summary, detail } => (summary.clone(), detail.clone()),
        Error::NotWorkingCopy(p) => (
            "这里不是 SVN 工作副本".into(),
            format!("{} 及其上级都没有 .svn。cd 到工作副本里再试。", p.display()),
        ),
        Error::Locked(_) => (
            "工作副本被锁".into(),
            "上次操作异常中断留下了锁。退出后跑 svn cleanup，再重新打开。".into(),
        ),
        Error::Timeout(n) => (
            format!("操作超时（{} 秒）", n),
            "检查网络或缩小查询范围。若刚执行提交、更新等写操作，请先核验仓库和工作副本结果，再决定是否重试。".into(),
        ),
        Error::OutputLimit { stream, limit } => (
            "SVN 输出超过安全上限".into(),
            format!("{} 超过 {} 字节，未使用不完整的查询结果。请缩小查询范围后重试。", stream, limit),
        ),
        Error::SvnNotFound => (
            "找不到 svn 命令".into(),
            "没装 Subversion 命令行工具，或不在 PATH 里。\n用 SVNR_SVN=/path/to/svn 指定。".into(),
        ),
        Error::SvnFailed { code, stderr } => {
            // 兜底：svn 层没识别出来的错误码，这里再试一次
            match crate::domain::explain(stderr) {
                Some((summary, detail)) => (summary, detail),
                None => (
                    format!("svn 失败（退出码 {}）", code),
                    if stderr.trim().is_empty() {
                        "没有错误输出。".to_string()
                    } else {
                        stderr.trim().to_string()
                    },
                ),
            }
        }
        other => (other.to_string(), "".to_string()),
    }
}

/// `svn rm` 的后果说明。
///
/// 开关开着和关着是两种完全不同的代价（中危 / 高危），正文必须跟着开关走：
/// 正文说"会删本地文件"而开关已经是"保留"，用户会不知道该信哪个。
fn delete_consequence(keep_local: bool) -> &'static str {
    if keep_local {
        "只移出版本控制，本地文件保留（提交后生效）。"
    } else {
        "连本地文件一起删除 —— 不可撤销；打开下面开关可只移出版本控制。"
    }
}

/// 路径最后一段。用于"已切换到 X"这类提示 —— 整条路径太长，占满一行还看不出重点。
fn dir_name_of(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string())
}

/// 把路径整理成"人看的形态"。
///
/// 处理三件事，顺序有讲究：
///
/// 1. **percent-decode** —— svn 对非 ASCII 路径会输出百分号编码
///    （`%E4%B8%AD%E6%96%87.txt`），必须先解回来，否则后面的
///    前缀匹配和省略都会作用在乱码上。
/// 2. **去掉工作副本根前缀** —— `/Users/me/proj/src/a.rs` → `src/a.rs`。
///    macOS 上 svn 会把 `/var` 规范成 `/private/var`，两种写法都要认。
/// 3. **中段省略** —— 剩下的还是太长就压中间，保留头尾。
///    头尾比中间有用：头部是目录（知道在哪），尾部是文件名（知道是什么）。
pub fn pretty_path(p: &str, root: &std::path::Path, max: usize) -> String {
    // ① percent-decode
    let mut s = percent_decode(p);

    // ② 去根前缀
    let root_s = root.to_string_lossy().to_string();
    if !root_s.is_empty() {
        let mut cands = vec![format!("{}/", root_s)];
        // macOS：svn canonicalize 过，可能是 /private 开头
        if let Some(stripped) = root_s.strip_prefix("/private") {
            cands.push(format!("{}/", stripped));
        } else {
            cands.push(format!("/private{}/", root_s));
        }
        for c in cands {
            if let Some(rest) = s.strip_prefix(&c) {
                s = rest.to_string();
                break;
            }
        }
        // 完全等于 root 本身
        if s == root_s {
            s = ".".to_string();
        }
    }

    // ③ 中段省略
    if s.chars().count() <= max {
        return s;
    }
    let cs: Vec<char> = s.chars().collect();
    let head = max / 3;
    let tail = max.saturating_sub(head + 3); // 3 = "…" 的显示宽度（这里按 1 字符算）
    let tail = tail.max(1);
    if head + tail >= cs.len() {
        return s;
    }
    let h: String = cs[..head].iter().collect();
    let t: String = cs[cs.len() - tail..].iter().collect();
    format!("{}…{}", h, t)
}

/// 最小 percent-decode：`%XX` → 字节，再按 UTF-8 拼回来。
///
/// 不引 percent-encoding crate —— 只需要这一种转换，手写 30 行
/// 比多一个依赖划算。解码失败（非法序列）就保留原样，
/// 宁可显示得难看也不能丢信息。
fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 写进系统剪贴板。
///
/// macOS 有 `pbcopy`；Linux 按优先级试 `wl-copy` / `xclip` / `xsel`，
/// 都没有就返回错误 —— 交给调用方决定怎么提示，别静默失败
/// （用户以为复制了，粘出来还是旧内容，比直接说失败更糟）。
fn copy_to_clipboard(text: &str) -> crate::domain::Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };

    let mut last: Option<String> = None;
    for (prog, args) in candidates {
        let mut child = match Command::new(prog)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => continue,
        };
        let ok = child
            .stdin
            .as_mut()
            .map(|s| s.write_all(text.as_bytes()).is_ok())
            .unwrap_or(false);
        if ok && child.wait().map(|s| s.success()).unwrap_or(false) {
            return Ok(());
        }
        last = Some(format!("{} 执行失败", prog));
    }
    Err(crate::domain::Error::Explained {
        summary: "复制失败：系统里没有可用的剪贴板工具".to_string(),
        detail: format!(
            "试过：{}{}。\nmacOS 自带 pbcopy；Linux 请装 wl-copy 或 xclip。\n要复制的内容是：\n{}",
            candidates.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(" / "),
            last.map(|s| format!("（{}）", s)).unwrap_or_default(),
            text,
        ),
    })
}



#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn repository_title_displays_decoded_chinese_without_changing_the_url() {
        let relative = "^/A8%E5%8D%87%E7%BA%A7%E5%8C%85/%E8%BF%90%E8%90%A5";
        let info = crate::domain::RepoInfo {
            root: "/workspace/wc".into(),
            url: format!("https://svn.example.invalid/{}", &relative[2..]),
            relative_url: Some(relative.into()),
            revision: 144056,
            repository_root: Some("https://svn.example.invalid".into()),
            uuid: None,
        };
        let original = info.clone();
        assert_eq!(App::info_title(&info), "SVN A8升级包/运营@r144056");
        assert_eq!(info, original, "解码只能影响显示，不能修改实际仓库 URL");
    }

    #[test]
    fn repository_title_decodes_once_and_preserves_literal_plus_and_bad_encoding() {
        let mut info = crate::domain::RepoInfo {
            root: "/workspace/wc".into(),
            url: "https://svn.example.invalid".into(),
            relative_url: None,
            revision: 7,
            repository_root: None,
            uuid: None,
        };
        assert_eq!(App::info_title(&info), "SVN@r7");
        for (url, title) in [
            ("^/a%20b/A+B/100%25/%2520", "SVN a b/A+B/100%/%20@r7"),
            ("^/a%ZZb", "SVN a%ZZb@r7"),
            ("^/a%FFb", "SVN a%FFb@r7"),
        ] {
            info.relative_url = Some(url.into());
            assert_eq!(App::info_title(&info), title);
        }
    }

    #[test]
    fn decodes_percent_encoding() {
        // svn 对非 ASCII 路径会输出百分号编码
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87.txt"), "中文.txt");
        assert_eq!(percent_decode("a%20b.txt"), "a b.txt");
    }

    #[test]
    fn decode_keeps_invalid_sequences() {
        // 非法序列不能丢信息，保留原样
        assert_eq!(percent_decode("a%ZZb"), "a%ZZb");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn strips_root_prefix() {
        let root = std::path::Path::new("/Users/me/proj");
        assert_eq!(
            pretty_path("/Users/me/proj/src/a.rs", root, 80),
            "src/a.rs"
        );
    }

    #[test]
    fn handles_macos_private_prefix() {
        // svn canonicalize 后是 /private/var，输入可能是 /var
        let root = std::path::Path::new("/private/var/wc");
        assert_eq!(pretty_path("/var/wc/a.txt", root, 80), "a.txt");
    }

    #[test]
    fn elides_middle_when_too_long() {
        let root = std::path::Path::new("/wc");
        let long = "/wc/aaaa/bbbb/cccc/dddd/eeee/ffff/gggg/hhhh.txt";
        let out = pretty_path(long, root, 20);
        assert!(out.chars().count() <= 20, "超长了: {}", out);
        assert!(out.contains('…'), "应该有省略号: {}", out);
        assert!(out.ends_with("hhhh.txt"), "尾部文件名要保留: {}", out);
        assert!(out.starts_with("aaaa"), "头部目录要保留: {}", out);
    }

    #[test]
    fn short_path_is_untouched() {
        let root = std::path::Path::new("/wc");
        assert_eq!(pretty_path("/wc/a.txt", root, 80), "a.txt");
    }

    #[test]
    fn root_itself_becomes_dot() {
        let root = std::path::Path::new("/wc");
        assert_eq!(pretty_path("/wc", root, 80), ".");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn wide_windows_use_columns_and_narrow_windows_use_rows() {
        let (tree, preview) = body_regions(Rect::new(5, 3, 140, 24));
        let preview = preview.unwrap();
        assert_eq!(tree.y, preview.y);
        assert_eq!(tree.right(), preview.x);
        assert!(tree.width >= 40);
        let (tree, preview) = body_regions(Rect::new(5, 3, 79, 16));
        let preview = preview.unwrap();
        assert_eq!(tree.width, 79);
        assert_eq!(preview.width, 79);
        assert_eq!(tree.bottom(), preview.y);
        for area in [Rect::new(0, 0, 140, 5), Rect::new(0, 0, 30, 20)] {
            assert_eq!(body_regions(area), (area, None));
        }
    }

    #[test]
    fn regions_stay_inside_the_terminal_through_resizes() {
        for width in [1, 20, 39, 40, 80, 99, 100, 140] {
            for height in [1, 5, 6, 11, 12, 24] {
                let area = Rect::new(2, 3, width, height);
                let (tree, preview) = body_regions(area);
                for region in std::iter::once(tree).chain(preview) {
                    assert!(region.x >= area.x && region.y >= area.y);
                    assert!(region.right() <= area.right() && region.bottom() <= area.bottom());
                }
            }
        }
    }

    /// 99 列 × 40 行是旧规则的盲区：宽度够横排，却因为 < 100 被塞成上下堆叠。
    #[test]
    fn near_full_width_windows_split_into_columns() {
        let (tree, preview) = body_regions(Rect::new(0, 0, 99, 40));
        let preview = preview.expect("99 列应当左右分栏");
        assert_eq!(tree.y, preview.y, "同高同起 = 左右分栏");
        assert_eq!(tree.right(), preview.x);
    }

    /// 宽但极矮：横向分栏会把两块都压成几行，不如只留文件树。
    #[test]
    fn short_windows_do_not_split_horizontally() {
        let (_, preview) = body_regions(Rect::new(0, 0, 140, 7));
        assert!(preview.is_none(), "140×7 不该分栏");
    }

    /// 文件树宽度不随终端无限膨胀：再宽也只是让路径少截几个字，
    /// 多出来的列给预览更有用。
    #[test]
    fn tree_column_stops_growing_past_its_useful_width() {
        let (narrow, _) = body_regions(Rect::new(0, 0, 90, 30));
        let (wide, _) = body_regions(Rect::new(0, 0, 200, 30));
        assert_eq!(narrow.width, wide.width);
    }

    #[test]
    fn footer_keeps_escape_keys_when_space_runs_out() {
        let keys = "Space 勾选   C 提交   r 撤销改动   Enter 改动   E 编辑   R 刷新   ? 帮助   q 退出";
        for width in [12, 20, 34, 60, 200] {
            let (row, _truncated) = fit_hints(keys, width);
            assert!(
                Line::from(row.as_str()).width() <= width.max(theme::display_width("? 帮助   q 退出")),
                "宽度 {width} 放不下：{row}"
            );
            // 逃生键在任何宽度下都不能被挤掉。
            assert!(row.contains("? 帮助"), "宽度 {width} 丢了帮助键：{row}");
            assert!(row.contains("q 退出"), "宽度 {width} 丢了退出键：{row}");
        }
        // 窄=确实裁掉了（提示才有意义），宽=完整保留。
        let (_, narrow_truncated) = fit_hints(keys, 20);
        let (_, wide_truncated) = fit_hints(keys, 200);
        assert!(narrow_truncated);
        assert!(!wide_truncated);
    }

    #[test]
    fn fit_truncates_by_display_width_not_char_count() {
        assert_eq!(theme::fit("abc", 10), "abc");
        // 4 列里留 1 列给省略号，中文按 2 列算 → 只放得下一个"未"。
        assert_eq!(theme::fit("未纳管文件", 4), "未…");
        assert_eq!(theme::fit("未纳管文件", 5), "未纳…");
        // 一列都放不下时整段丢弃，不留半个字符。
        assert_eq!(theme::fit("未纳管", 1), "");
    }

    #[test]
    fn spans_are_truncated_as_a_whole_not_wrapped() {
        let spans = vec![
            Span::raw("冲突1"),
            Span::raw("修改3"),
            Span::raw("未纳管1"),
        ];
        let out = truncate_spans(&spans, 8);
        assert!(spans_width(&out) <= 8);
        assert_eq!(out.len(), 2);
    }

}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    use ratatui::style::Color;
    use std::path::Path;
    use std::process::Command;

    #[test]
    #[ignore = "需要 svn + svnadmin；后台 panic 保留草稿并允许再次扫描"]
    fn panicked_commit_worker_releases_busy_without_losing_draft() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("a.txt"), "changed\n").unwrap();
        app.reload_sync().unwrap();
        app.tree.set_checked("a.txt", true);
        app.commit_drafts.insert(app.svn.root.clone(), "待重试草稿".into());
        app.commit_paths = vec![app.root.join("a.txt")];
        app.commit_inflight = true;
        app.spawn_busy("测试提交", |_| panic!("injected worker panic"));
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.is_busy() && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.is_busy(), "后台 panic 不能让 busy 永久保留");
        assert!(!app.commit_inflight);
        assert_eq!(app.commit_drafts.get(&app.svn.root).map(String::as_str), Some("待重试草稿"));
        assert!(app.tree.is_checked("a.txt"));
        assert_eq!(app.notice.as_ref().unwrap().level, NoticeLevel::Error);
        app.spawn_status(false);
        assert!(app.is_busy(), "异常后仍能发起下一次扫描");
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.is_busy() && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.is_busy());
        assert!(!app.scan_failed);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；独立详情失败与检出进度不能释放检出 busy"]
    fn readonly_worker_panic_and_checkout_progress_do_not_release_busy() {
        let (_tmp, mut app) = temporary_app();
        app.busy = Some("检出".into());
        spawn_background(
            app.tx.clone(),
            BgDone::LogDetail(app.log_generation, 7, Err(background_error())),
            || panic!("injected readonly panic"),
        );
        let failure = app.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        app.tx.send(BgDone::CheckoutProgress(3, "a.txt".into())).unwrap();
        app.tx.send(failure).unwrap();
        app.tick();
        assert_eq!(app.busy.as_deref(), Some("检出"));
        assert_eq!(app.busy_prog.as_ref().map(|p| p.0), Some(3));
        app.tx.send(BgDone::Checkout(Err(background_error()))).unwrap();
        app.tick();
        assert!(!app.is_busy());
        assert_eq!(app.mode, Mode::Checkout);
        assert!(app.checkout.is_some(), "检出异常后应恢复输入面板");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；零项提交不能清除待用草稿"]
    fn zero_item_commit_preserves_draft_for_retry() {
        let (_tmp, mut app) = temporary_app();
        // 模拟打开提交面板后，选中改动已被外部恢复：提交目标仍在，但没有新版本。
        let target = app.root.join("a.txt");
        app.do_commit_confirmed("零项提交草稿".into(), vec![target]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.is_busy() && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.is_busy());
        assert_eq!(app.svn.log_rev("HEAD", false).unwrap()[0].revision, 1, "零项提交不能产生新版本");
        assert_eq!(app.commit_drafts.get(&app.svn.root).map(String::as_str), Some("零项提交草稿"));
        assert!(!app.commit_inflight);
        assert_eq!(app.commit_paths, vec![app.root.join("a.txt")]);
        assert_eq!(app.notice.as_ref().unwrap().level, NoticeLevel::Error);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；真正提交后清除草稿与勾选"]
    fn successful_commit_clears_draft_and_selection() {
        let (_tmp, mut app) = temporary_app();
        let target = app.root.join("a.txt");
        std::fs::write(&target, "changed\n").unwrap();
        app.reload_sync().unwrap();
        app.tree.set_checked("a.txt", true);
        app.do_commit_confirmed("正常提交草稿".into(), vec![target]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.is_busy() && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.is_busy());
        assert_eq!(app.svn.log_rev("HEAD", false).unwrap()[0].revision, 2);
        assert!(!app.commit_inflight);
        assert!(!app.commit_drafts.contains_key(&app.svn.root));
        assert!(app.commit_paths.is_empty());
        assert!(!app.tree.is_checked("a.txt"));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证生成中提交有反馈，退出保留草稿"]
    fn commit_generation_busy_submit_explains_wait_and_preserves_draft() {
        let (_tmp, mut app) = temporary_app();
        app.commit = Some(CommitPanel::new(
            vec!["a.txt".into()], Some("人工草稿".into()), vec![Change::new("a.txt", 'M')],
        ));
        app.commit_paths = vec![app.root.join("a.txt")];
        app.mode = Mode::Commit;
        app.busy = Some("生成提交信息".into());
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)).unwrap();
        assert!(!app.commit_inflight);
        let mut terminal = ratatui::Terminal::new(
            ratatui::backend::TestBackend::new(140, 40),
        ).unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let text: String = frame.buffer.content.iter().map(|c| c.symbol()).collect();
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(text.contains("尚未提交"));
        assert_eq!(app.commit.as_ref().unwrap().message(), "人工草稿");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.commit_drafts.get(&app.svn.root).map(String::as_str), Some("人工草稿"));
        assert!(app.notice.as_ref().unwrap().text.contains("生成仍在后台进行"));
    }



    #[test]
    fn keyboard_narrow_footer_keeps_return_and_help() {
        for (keys, help) in [
            (
                "Ctrl+S/F2 提交   Ctrl+G 生成   Esc 返回   F1 帮助",
                "F1 帮助",
            ),
            (
                "↑↓ 滚动   Tab 切焦点   Esc 返回   ? 帮助   q 退出",
                "? 帮助",
            ),
        ] {
            for width in [26, 36, 76] {
                let (row, _) = fit_hints(keys, width);
                assert!(theme::display_width(&row) <= width);
                assert!(row.contains("Esc 返回"));
                assert!(row.contains(help));
            }
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证主面板退出与逐层返回"]
    fn keyboard_escape_never_quits_browse() {
        let (_tmp, mut app) = temporary_app();
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.tree.set_filter(Some("a.txt".into()));
        app.query = "a.txt".into();
        app.preview_focused = true;
        app.handle_key(esc).unwrap();
        assert!(!app.preview_focused);
        assert!(app.tree.filter().is_some(), "第一次 Esc 只退预览焦点");
        app.handle_key(esc).unwrap();
        assert!(app.tree.filter().is_none());
        assert!(app.query.is_empty());
        for _ in 0..3 {
            app.handle_key(esc).unwrap();
        }
        assert!(!app.should_quit());
        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
        ] {
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), modifiers))
                .unwrap();
            assert!(!app.should_quit(), "带修饰键的 q 不能退出");
        }
        app.busy = Some("测试后台任务".into());
        app.handle_key(esc).unwrap();
        assert!(!app.should_quit());
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(app.should_quit());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证关闭阅读面板后连续 Esc 不退出"]
    fn keyboard_escape_after_diff_stays_in_browse() {
        let (_tmp, mut app) = temporary_app();
        app.diff = Some(PreviewPanel::file("a.txt", "内容"));
        app.mode = Mode::Diff;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Browse);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!app.should_quit());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证帮助消费按键、粘贴及鼠标"]
    fn keyboard_help_search_is_modal_and_q_stays_in_query() {
        let (_tmp, mut app) = temporary_app();
        app.mode = Mode::Commit;
        app.commit = Some(CommitPanel::new(vec![], Some("草稿".into()), vec![]));
        press_shortcut(&mut app, '?');
        assert!(app.show_help);
        for code in [
            KeyCode::Char('C'),
            KeyCode::F(4),
            KeyCode::Tab,
            KeyCode::Right,
            KeyCode::Left,
            KeyCode::Char('5'),
            KeyCode::PageDown,
        ] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
                .unwrap();
            assert!(app.show_help, "非关闭键不能关帮助或触发底层操作");
        }
        app.handle_paste("不可穿透".into());
        app.handle_mouse(MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.commit.as_ref().unwrap().message(), "草稿");
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(app.show_help, "搜索中的 q 属于查询，不能关闭帮助或退出背景");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 36)).unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let text: String = frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(text.contains("不可穿透q"), "粘贴与 q 都应进入帮助查询");
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL))
            .unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let cleared: String = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            !cleared.contains("不可穿透"),
            "Ctrl+U 必须清空帮助搜索而非翻页"
        );
        assert_eq!(app.commit.as_ref().unwrap().message(), "草稿");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!app.show_help);
        assert!(!app.should_quit());
        assert_eq!(app.mode, Mode::Commit);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证输入正文和返回草稿"]
    fn keyboard_text_input_keeps_question_mark_and_q() {
        let (_tmp, mut app) = temporary_app();
        app.mode = Mode::Commit;
        app.commit = Some(CommitPanel::new(vec![], None, vec![]));
        for code in [
            KeyCode::Char('?'),
            KeyCode::Char('q'),
            KeyCode::Enter,
            KeyCode::Char('x'),
        ] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
                .unwrap();
        }
        assert!(!app.show_help);
        assert!(!app.should_quit());
        assert_eq!(app.commit.as_ref().unwrap().message(), "?q\nx");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(
            app.commit_drafts.get(&app.root).map(String::as_str),
            Some("?q\nx")
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!app.should_quit());

        app.mode = Mode::Checkout;
        app.checkout = Some(CheckoutPanel::new(String::new()));
        for c in ['?', 'q'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
                .unwrap();
        }
        assert_eq!(app.checkout.as_ref().unwrap().url(), "?q");
        assert!(!app.show_help);
        assert!(!app.should_quit());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证文件和项目搜索中输入及帮助恢复"]
    fn keyboard_search_keeps_input_and_f1_restores_search() {
        let (_tmp, mut app) = temporary_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        for c in ['?', 'q'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
                .unwrap();
        }
        assert_eq!(app.query, "?q");
        assert!(!app.show_help);
        press_shortcut(&mut app, '?');
        assert!(app.show_help);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(app.searching.is_some());
        assert_eq!(app.query, "?q");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!app.should_quit());

        app.open_projects();
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        for c in ['?', 'q'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
                .unwrap();
        }
        assert!(app.projects.as_ref().unwrap().searching());
        assert!(!app.show_help);
        assert_eq!(app.mode, Mode::Projects);
    }

    fn run(exe: &str, args: &[&str], cwd: &Path) {
        let out = Command::new(exe).args(args).current_dir(cwd).output().unwrap();
        assert!(out.status.success(), "{exe}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn wait_for_scan(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.is_busy() {
            assert!(Instant::now() < deadline, "扫描未在期限内结束");
            app.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn standalone_repo_browses_encoded_url_without_working_copy() {
        let tmp = tempfile::tempdir().unwrap();
        run("svnadmin", &["create", "repo"], tmp.path());
        // 已编码中文及尾部斜线均按 CLI 输入保留。
        let url = format!("file://{}/repo/%E8%BF%90%E8%90%A5/", tmp.path().display());
        let child = format!("{}child", url);
        run("svn", &["mkdir", "--parents", &child, "-m", "fixture"], tmp.path());
        let svn = Svn::discover_bare(tmp.path(), Duration::from_secs(5), false).unwrap();
        let mut app = App::with_start_url(svn, ImageSupport::halfblocks(), Some(&url)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.mode, Mode::Repo);
        assert!(app.checkout.is_none());
        assert!(app.refresh_watch.is_none());
        assert_eq!(app.repo.as_ref().unwrap().current_url(), url.trim_end_matches('/'));
        assert_eq!(app.repo.as_ref().unwrap().selected().unwrap().name, "child");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.repo.as_ref().unwrap().current_url(), child);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.repo.as_ref().unwrap().current_url(), url.trim_end_matches('/'));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(app.should_quit());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证生成回退提示与人工草稿保护"]
    fn commit_generation_shows_source_without_overwriting_existing_draft() {
        let (_tmp, mut app) = temporary_app();
        app.mode = Mode::Commit;
        for draft in [None, Some("人工填写的提交信息".to_string())] {
            app.commit = Some(CommitPanel::new(
                vec!["a.txt".into()], draft.clone(), vec![Change::new("a.txt", 'M')],
            ));
            app.busy = Some("生成提交信息".into());
            app.tx.send(BgDone::CommitSug(
                vec!["fix: 完善配置".into()], "已回退本地规则：测试限流".into(),
            )).unwrap();
            app.tick();
            assert!(!app.is_busy());
            assert_eq!(app.commit.as_ref().unwrap().message(), draft.unwrap_or_else(|| "fix: 完善配置".into()));
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
            terminal.draw(|f| { let area = f.area(); app.render(f, area); }).unwrap();
            let text: String = terminal.backend().buffer().content.iter().map(|cell| cell.symbol()).collect();
            let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(text.contains("已回退本地规则：测试限流"));
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn unversioned_files_are_visible_before_add_and_committable_after_add() {
        let tmp = tempfile::tempdir().unwrap();
        run("svnadmin", &["create", "repo"], tmp.path());
        let url = format!("file://{}/repo", tmp.path().display());
        run("svn", &["checkout", "--non-interactive", &url, "wc"], tmp.path());
        let wc = tmp.path().join("wc");
        let plugin = wc.join("hardware-plugin");
        std::fs::create_dir(&plugin).unwrap();
        run("svn", &["add", "hardware-plugin"], &wc);
        run("svn", &["commit", "--non-interactive", "-m", "init"], &wc);

        std::fs::write(plugin.join("kingdom.ico"), b"test icon").unwrap();
        let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
        let mut app = App::new(svn).unwrap();
        assert_eq!(app.items.len(), 1, "启动时必须显示未版本化的新文件");
        assert_eq!(app.items[0].sign, '?');

        std::fs::write(plugin.join("升级说明.md"), "新增说明\n").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.items.len(), 2, "刷新必须显示运行期间新增的文件");
        for item in &app.items {
            assert_eq!(item.sign, '?');
            assert!(!item.committable());
            assert!(!app.tree.is_checkable(&item.rel));
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::NONE)).unwrap();
        assert_eq!(app.mode, Mode::Browse, "未版本化文件不能直接进入提交面板");
        assert_eq!(app.tree.checked_count(), 0);

        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE)).unwrap();
        assert_eq!(app.mode, Mode::Confirm);
        assert!(!app.is_busy(), "确认前不能执行 svn add");
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.items.len(), 2);
        for item in &app.items {
            assert_eq!(item.sign, 'A', "加入 SVN 后必须更新为 A");
            assert!(app.tree.is_checkable(&item.rel));
        }
        assert_eq!(std::fs::read_to_string(plugin.join("升级说明.md")).unwrap(), "新增说明\n");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn refresh_keys_detect_external_edits_and_clear_restored_files() {
        let tmp = tempfile::tempdir().unwrap();
        run("svnadmin", &["create", "repo"], tmp.path());
        let url = format!("file://{}/repo", tmp.path().display());
        run("svn", &["checkout", "--non-interactive", &url, "wc"], tmp.path());
        let wc = tmp.path().join("wc");
        let file = wc.join("a.txt");
        std::fs::write(&file, "original\n").unwrap();
        run("svn", &["add", "a.txt"], &wc);
        run("svn", &["commit", "--non-interactive", "-m", "init"], &wc);
        let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
        let mut app = App::new(svn).unwrap();
        assert!(app.items.is_empty());

        // 走真实按键分发和后台扫描，防止文档有快捷键、实际分支却未绑定。
        let key = "R";
        std::fs::write(&file, "changed externally\n").unwrap();
        press_shortcut(&mut app, 'r');
        assert!(app.is_busy(), "{key:?} 必须启动状态扫描");
        wait_for_scan(&mut app);
        assert_eq!(app.items.len(), 1, "{key:?} 必须显示外部改动");
        assert_eq!(app.items[0].rel, "a.txt");
        assert_eq!(app.items[0].sign, 'M');
        assert_eq!(app.mode, Mode::Browse, "刷新不能触发还原面板");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed externally\n");
        app.tree.set_checked("a.txt", true);

        std::fs::write(&file, "original\n").unwrap();
        press_shortcut(&mut app, 'r');
        wait_for_scan(&mut app);
        assert!(app.items.is_empty(), "恢复原内容后必须清除 M 状态");
        assert_eq!(app.tree.checked_count(), 0, "清除过期提交勾选");
    }

    fn preview_reading_fixture() -> (tempfile::TempDir, App) {
        let (tmp, mut app) = temporary_app();
        app.refresh_watch = None;
        let text = (0..100).map(|n| format!("marker{n:04}\n")).collect::<String>();
        std::fs::write(app.root.join("a.txt"), text).unwrap();
        app.reload_sync().unwrap();
        app.spawn_preview();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Diff));
        app.preview_focused = true;
        (tmp, app)
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证全文/diff各自保存阅读位置和全屏返回"]
    fn preview_reading_switch_keeps_each_view_and_fullscreen_position() {
        let (_tmp, mut app) = preview_reading_fixture();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.preview.as_mut().unwrap().scroll_down(12);
        let diff_state = format!("{:?}", app.preview.as_ref().unwrap().reading_state());
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::File));
        app.preview.as_mut().unwrap().scroll_down(35);
        let file_state = format!("{:?}", app.preview.as_ref().unwrap().reading_state());
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Diff));
        assert_eq!(format!("{:?}", app.preview.as_ref().unwrap().reading_state()), diff_state);
        app.handle_key(key(KeyCode::Enter)).unwrap();
        assert!(app.local_preview_fullscreen);
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        wait_until(&mut app, |a| a.diff.as_ref().is_some_and(|p| p.kind() == PreviewKind::File));
        assert_eq!(format!("{:?}", app.diff.as_ref().unwrap().reading_state()), file_state);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
        assert_eq!(format!("{:?}", app.preview.as_ref().unwrap().reading_state()), file_state);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证预览搜索按键与粘贴不穿透全局动作"]
    fn preview_reading_search_input_isolated_from_global_keys_and_refresh() {
        let (_tmp, mut app) = preview_reading_fixture();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Enter)).unwrap();
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        for ch in "q?ov".chars() { app.handle_key(key(KeyCode::Char(ch))).unwrap(); }
        app.handle_paste("粘贴\n内容".into());
        assert!(!app.should_quit && !app.show_help);
        assert_eq!(app.mode, Mode::Diff);
        assert!(app.diff.as_ref().unwrap().is_searching());
        let generation = app.preview_gen;
        app.spawn_preview();
        assert_eq!(app.preview_gen, generation, "搜索期间应延后加载");
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Diff, "Esc只取消搜索输入");
        assert!(!app.diff.as_ref().unwrap().is_searching());
        app.tick();
        assert!(app.preview_gen > generation);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证同状态内容更新与其他文件刷新不重载预览"]
    fn preview_reading_refresh_reuses_unchanged_file_and_restores_changed_file() {
        let (_tmp, mut app) = preview_reading_fixture();
        app.preview.as_mut().unwrap().scroll_down(20);
        let state = format!("{:?}", app.preview.as_ref().unwrap().reading_state());
        let generation = app.preview_gen;
        std::fs::write(app.root.join("other.txt"), "unrelated change\n").unwrap();
        app.reload_sync().unwrap();
        app.spawn_preview();
        assert_eq!(app.preview_gen, generation, "其他文件变化不应重载当前预览");
        assert_eq!(format!("{:?}", app.preview.as_ref().unwrap().reading_state()), state);
        std::fs::write(app.root.join("a.txt"), (0..100).map(|n| format!("updated{n:04}\n")).collect::<String>()).unwrap();
        app.reload_sync().unwrap();
        app.spawn_preview();
        assert!(app.preview_gen > generation, "保持M状态的正文变化仍须重载");
        app.preview.as_mut().unwrap().scroll_down(3);
        let state = format!("{:?}", app.preview.as_ref().unwrap().reading_state());
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.lines_text().iter().any(|l| l.contains("updated"))));
        assert_eq!(format!("{:?}", app.preview.as_ref().unwrap().reading_state()), state);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；删除项仍可读diff且全文模式明确缺失"]
    fn preview_reading_deleted_file_can_return_from_missing_content() {
        let (_tmp, mut app) = preview_reading_fixture();
        run("svn", &["delete", "--force", "a.txt"], &app.root);
        app.reload_sync().unwrap();
        app.spawn_preview();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| {
            p.kind() == PreviewKind::Diff && p.lines_text().iter().all(|line| !line.starts_with("+marker"))
        }));
        let key = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE);
        app.handle_key(key).unwrap();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Notice));
        assert!(app.preview.as_ref().unwrap().lines_text().join("\n").contains("已无此文件"));
        app.handle_key(key).unwrap();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Diff));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；等价延迟结果不能覆盖加载期间的新阅读状态"]
    fn preview_reading_refresh_completion_keeps_latest_scroll_and_search() {
        let (_tmp, mut app) = preview_reading_fixture();
        let raw = app.preview.as_ref().unwrap().lines_text().join("\n");
        app.preview.as_mut().unwrap().scroll_down(10);
        app.preview_refresh_pending = true;
        app.spawn_preview();
        let generation = app.preview_gen;
        app.preview.as_mut().unwrap().scroll_down(30);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        app.handle_paste("marker0050".into());
        app.handle_key(key(KeyCode::Enter)).unwrap();
        let latest = app.preview.as_ref().unwrap().reading_state();
        // 在用户完成新一轮阅读后才应用结果，确定性地覆盖异步等待窗口。
        app.apply_preview(generation, PreviewPanel::diff("updated", &raw));
        assert_eq!(app.preview.as_ref().unwrap().reading_state(), latest);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；切换期间旧画面的搜索只属于原视图"]
    fn preview_reading_switch_loading_keeps_search_with_displayed_view() {
        let (_tmp, mut app) = preview_reading_fixture();
        let raw = app.preview.as_ref().unwrap().lines_text().join("\n");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        app.handle_paste("marker0050".into());
        let generation = app.preview_gen;
        // 结果到达时搜索仍在输入，必须延后替换当前画面。
        app.apply_preview(generation, PreviewPanel::file("file", "marker0050"));
        assert!(app.preview.as_ref().unwrap().is_searching());
        app.handle_key(key(KeyCode::Enter)).unwrap();
        let diff_state = app.preview.as_ref().unwrap().reading_state();
        app.spawn_preview();
        let full = PreviewPanel::file("file", "marker0050\nmarker0051");
        let full_state = full.reading_state();
        app.apply_preview(app.preview_gen, full);
        assert_eq!(app.preview.as_ref().unwrap().reading_state(), full_state);
        app.handle_key(key(KeyCode::Char('v'))).unwrap();
        app.apply_preview(app.preview_gen, PreviewPanel::diff("diff", &raw));
        assert_eq!(app.preview.as_ref().unwrap().reading_state(), diff_state);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；历史详情在后台加载时仍可切焦点并滚动，不发起额外查询"]
    fn history_detail_reading_keys_work_while_busy_without_loading_another_revision() {
        let (_tmp, mut app) = temporary_app();
        let mut panel = LogPanel::new(vec![crate::domain::LogEntry {
            revision: 7, author: "reader".into(), date: "2026-11-07".into(),
            msg: "提交说明".into(), paths: vec![],
        }]);
        panel.set_detail(7, (0..155).map(|i| crate::domain::LogPath::new('A', format!("/path/{i:03}_ENDMARK"))).collect());
        app.logpanel = Some(panel);
        app.mode = Mode::Log;
        app.busy = Some("读取提交详情".into());
        app.log_read_pending = true;
        app.notice = None;
        app.notice_panel = None;
        let generation = app.log_generation;
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        app.handle_key(key(KeyCode::Tab)).unwrap();
        app.handle_key(key(KeyCode::End)).unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let text = frame.buffer.content.iter().map(|cell| cell.symbol()).collect::<String>();
        assert!(text.contains("154_ENDMARK"), "必须能读到第155条路径：{text}");
        app.handle_key(key(KeyCode::Char('l'))).unwrap();
        assert_eq!(app.mode, Mode::Log, "详情中的l横移，不能关闭历史");
        assert_eq!(app.logpanel.as_ref().unwrap().selected_rev(), Some(7));
        assert_eq!(app.log_generation, generation, "只读滚动不应重新查询历史");
        assert!(app.notice.is_none(), "后台忙碌不能阻止详情阅读");
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Log, "第一次Esc先返回版本列表");
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
    }

    fn press_shortcut(app: &mut App, ch: char) {
        let (code, modifiers) = match ch {
            'h' => (KeyCode::Char('o'), KeyModifiers::CONTROL),
            '?' if app.mode == Mode::Commit && !app.show_help => {
                app.dispatch_action(crate::tui::keymap::Action::Help).unwrap();
                return;
            }
            '?' => (KeyCode::Char('y'), KeyModifiers::CONTROL),
            'n' => (KeyCode::Char('n'), KeyModifiers::CONTROL),
            'r' => (KeyCode::Char('R'), KeyModifiers::NONE),
            _ => panic!("unknown test shortcut: {ch}"),
        };
        app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
    }

    pub(super) fn temporary_app() -> (tempfile::TempDir, App) {
        let tmp = tempfile::tempdir().unwrap();
        run("svnadmin", &["create", "repo"], tmp.path());
        let url = format!("file://{}/repo", tmp.path().display());
        run(
            "svn",
            &["checkout", "--non-interactive", &url, "wc"],
            tmp.path(),
        );
        let wc = tmp.path().join("wc");
        std::fs::write(wc.join("a.txt"), "original\n").unwrap();
        run("svn", &["add", "a.txt"], &wc);
        run("svn", &["commit", "--non-interactive", "-m", "init"], &wc);
        let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
        let mut app = App::new(svn).unwrap();
        app.keymap = super::super::keymap::KeyMap::default();
        assert!(app.refresh_watch.is_some(), "临时工作副本必须成功启动监听");
        (tmp, app)
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；路径历史只读流程，仅操作临时本地仓库"]
    fn path_history_keys_keep_scope_through_search_refresh_and_diff() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::write(root.join("b.txt"), "unrelated\n").unwrap();
        run("svn", &["add", "b.txt"], &root);
        run("svn", &["commit", "-m", "unrelated"], &root);
        std::fs::write(root.join("a.txt"), "shared change\n").unwrap();
        std::fs::write(root.join("b.txt"), "shared outside\n").unwrap();
        run("svn", &["commit", "-m", "shared"], &root);
        std::fs::write(root.join("a.txt"), "local change\n").unwrap();
        app.reload_sync().unwrap();
        assert_eq!(app.tree.selected().unwrap().rel, "a.txt");
        app.tree.set_checked("b.txt", true);
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.mode, Mode::Log);
        assert_eq!(app.log_path, Some(root.join("a.txt")));
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 2);

        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)).unwrap();
        for c in "shared".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)).unwrap();
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.logpanel.as_ref().unwrap().server_search().map(String::as_str), Some("shared"));
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.log_path, Some(root.join("a.txt")));
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 2);

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.mode, Mode::Diff);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.mode, Mode::Log, "关闭 diff 应返回同一路径历史");
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert_eq!(app.mode, Mode::Diff);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.log_path, Some(root.join("a.txt")));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        assert!(!app.is_busy(), "路径历史不能启动整个工作副本回退");
        assert!(app.confirm.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT)).unwrap();
        wait_until(&mut app, |a| !a.log_read_pending && !a.is_busy());
        assert!(app.log_path.is_none());
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 3);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；搜索空批次只推进临时本地仓库的实际扫描游标"]
    fn history_empty_search_batches_continue_to_the_real_older_match() {
        let (_tmp, mut app) = temporary_app();
        app.refresh_watch = None;
        for revision in 2..=5 {
            std::fs::write(app.root.join("a.txt"), format!("revision {revision}\n")).unwrap();
            run("svn", &["commit", "-m", "other"], &app.root);
        }
        app.mode = Mode::Log;
        for (index, oldest) in [4, 2, 1].into_iter().enumerate() {
            app.spawn_log_load(Some("init".into()), 2, index > 0);
            wait_until(&mut app, |a| !a.log_read_pending);
            assert_eq!(app.log_archive.as_ref().unwrap().oldest(), Some(oldest));
            let panel = app.logpanel.as_ref().unwrap();
            assert_eq!(panel.server_search().map(String::as_str), Some("init"));
            assert_eq!(panel.len(), usize::from(index == 2));
        }
        assert_eq!(app.logpanel.as_ref().unwrap().selected_rev(), Some(1));
        app.close_log();
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；详情缓存、失败重试及从 diff 返回，仅操作临时本地仓库"]
    fn history_navigation_reuses_details_and_resumes_after_diff_or_failure() {
        let (_tmp, mut app) = temporary_app();
        app.refresh_watch = None;
        std::fs::write(app.root.join("a.txt"), "second\n").unwrap();
        run("svn", &["commit", "-m", "second"], &app.root);
        app.open_log();
        wait_until(&mut app, |a| a.logpanel.as_ref().is_some_and(|p| p.need_detail().is_none()));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_log_key(key(KeyCode::Down)).unwrap();
        assert_eq!(app.logpanel.as_ref().unwrap().need_detail(), Some(1));
        // 加载详情前打开 diff，返回历史后无需额外移动即可恢复当前详情。
        app.mode = Mode::Diff;
        app.tick();
        app.mode = Mode::Log;
        wait_until(&mut app, |a| a.logpanel.as_ref().unwrap().need_detail().is_none());
        app.handle_log_key(key(KeyCode::Up)).unwrap();
        assert_eq!(app.logpanel.as_ref().unwrap().selected_rev(), Some(2));
        assert!(app.logpanel.as_ref().unwrap().need_detail().is_none(), "返回已看版本应立即命中缓存");
        app.log_details.reset(true);
        app.handle_log_key(key(KeyCode::Down)).unwrap();
        // 注入一次受调度器管理的失败；错误不进入成功缓存。
        let (generation, rev, _) = app.log_details.take_due(Instant::now() + Duration::from_secs(1)).unwrap();
        app.tx.send(BgDone::LogDetail(generation, rev, Err(background_error()))).unwrap();
        app.tick();
        app.handle_log_key(key(KeyCode::Up)).unwrap();
        app.handle_log_key(key(KeyCode::Down)).unwrap();
        assert_eq!(app.logpanel.as_ref().unwrap().need_detail(), Some(1));
        wait_until(&mut app, |a| a.logpanel.as_ref().unwrap().need_detail().is_none());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 28)).unwrap();
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        app.logpanel.as_mut().unwrap().handle_reading_key(key(KeyCode::Tab));
        assert_eq!(app.logpanel.as_ref().unwrap().selected_path().unwrap().path.as_str(), "/a.txt", "重试后应显示真实详情而非失败状态");
        app.close_log();
        assert!(app.log_details.cached(1).is_none());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；历史详情选择文件、查看 diff 和返回，仅操作临时本地仓库"]
    fn history_file_diff_opens_selected_path_and_returns_to_same_selection() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("b.txt"), "b original\n").unwrap();
        run("svn", &["add", "b.txt"], &app.root);
        run("svn", &["commit", "-m", "add b"], &app.root);
        std::fs::write(app.root.join("a.txt"), "a committed\n").unwrap();
        std::fs::write(app.root.join("b.txt"), "b committed\n").unwrap();
        run("svn", &["commit", "-m", "shared change"], &app.root);
        std::fs::write(app.root.join("a.txt"), "a uncommitted\n").unwrap();
        app.reload_sync().unwrap();
        app.open_path_log();
        wait_until(&mut app, |a| a.logpanel.as_ref().is_some_and(|p| p.need_detail().is_none()));
        assert_eq!(app.log_path, Some(app.root.join("a.txt")));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 28)).unwrap();
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        app.handle_key(key(KeyCode::Tab)).unwrap();
        assert_eq!(app.logpanel.as_ref().unwrap().selected_path().unwrap().path.as_str(), "/a.txt");
        app.handle_key(key(KeyCode::Down)).unwrap();
        assert_eq!(app.logpanel.as_ref().unwrap().selected_path().unwrap().path.as_str(), "/b.txt");
        app.handle_key(key(KeyCode::Enter)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.mode, Mode::Diff);
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let text: String = frame.buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("/b.txt") && text.contains("r3"), "{text}");
        assert!(text.contains("-b original") && text.contains("+b committed"), "{text}");
        assert!(!text.contains("+a committed") && !text.contains("a uncommitted"));
        app.handle_key(key(KeyCode::Char('/'))).unwrap();
        for ch in "b committed".chars() {
            app.handle_key(key(KeyCode::Char(ch))).unwrap();
        }
        app.handle_key(key(KeyCode::Enter)).unwrap();
        app.handle_key(key(KeyCode::Char(']'))).unwrap();
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Log);
        let panel = app.logpanel.as_ref().unwrap();
        assert_eq!(panel.selected_rev(), Some(3));
        assert_eq!(panel.selected_path().unwrap().path.as_str(), "/b.txt");
        assert_eq!(app.log_path, Some(app.root.join("a.txt")));
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Log);
        app.handle_key(key(KeyCode::Esc)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
        assert_eq!(std::fs::read_to_string(app.root.join("a.txt")).unwrap(), "a uncommitted\n");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；目录、空选择及未纳管文件入口，仅操作临时本地仓库"]
    fn path_history_directory_and_unversioned_entries() {
        let (_tmp, mut app) = temporary_app();
        app.open_path_log();
        assert_eq!(app.mode, Mode::Browse, "空选择应提示而不是打开整个工作副本历史");
        std::fs::create_dir(app.root.join("tracked")).unwrap();
        std::fs::write(app.root.join("tracked/child.txt"), "child\n").unwrap();
        run("svn", &["add", "tracked"], &app.root);
        run("svn", &["commit", "-m", "directory"], &app.root);
        std::fs::write(app.root.join("tracked/new.txt"), "untracked\n").unwrap();
        app.reload_sync().unwrap();
        assert_eq!(app.tree.selected().unwrap().rel, "tracked");
        assert_eq!(app.tree.selected().unwrap().sign, '?', "目录状态来自未纳管子项");
        app.open_path_log();
        wait_for_scan(&mut app);
        assert_eq!(app.log_path, Some(app.root.join("tracked")));
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 1);
        app.close_log();
        if !app.tree.selected().unwrap().expanded {
            app.tree.toggle();
        }
        app.tree.move_down();
        assert_eq!(app.tree.selected().unwrap().rel, "tracked/new.txt");
        app.open_path_log();
        assert_eq!(app.mode, Mode::Browse);
        assert!(!app.is_busy());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；迟到历史查询不能覆盖新的范围或清除新任务状态"]
    fn path_history_discards_closed_requests_and_retries_same_path() {
        let (_tmp, mut app) = temporary_app();
        app.mode = Mode::Log;
        app.log_path = Some(app.root.join("a.txt"));
        app.log_error = Some(("失败".into(), "测试错误".into()));
        app.handle_log_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE)).unwrap();
        let old_generation = app.log_generation;
        assert_eq!(app.log_path, Some(app.root.join("a.txt")));
        app.close_log();
        app.open_log();
        wait_for_scan(&mut app);
        app.busy = Some("新的后台任务".into());
        app.tx.send(BgDone::HistoryLoaded(old_generation, Err(background_error()))).unwrap();
        app.tx.send(BgDone::RevDiff(old_generation, 1, None, Ok("stale diff".into()))).unwrap();
        app.tx.send(BgDone::RangeDiff(old_generation, 0, 1, Ok("stale range".into()))).unwrap();
        app.tick();
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 1);
        assert!(app.log_path.is_none());
        assert_eq!(app.mode, Mode::Log);
        assert_eq!(app.busy.as_deref(), Some("新的后台任务"));
        app.close_log();
        assert_eq!(app.busy.as_deref(), Some("新的后台任务"), "退出历史不能释放其他任务的 busy");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证网页复制的编码 URL 只在标题显示时解码"]
    fn encoded_checkout_url_renders_a_readable_repository_title() {
        let (tmp, mut app) = temporary_app();
        let url = format!("file://{}/repo/A8升级包/运营", tmp.path().display());
        run("svn", &["mkdir", "--parents", "--non-interactive", &url, "-m", "中文目录"], tmp.path());
        let encoded = format!("file://{}/repo/A8%E5%8D%87%E7%BA%A7%E5%8C%85/%E8%BF%90%E8%90%A5", tmp.path().display());
        run("svn", &["checkout", "--non-interactive", &encoded, "wc-chinese"], tmp.path());
        app.switch_to(tmp.path().join("wc-chinese")).unwrap();
        let info = app.svn.info().unwrap();
        assert!(info.relative_url.as_deref().unwrap().contains("%E5"));
        assert!(app.title.contains("A8升级包/运营"));
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 28)).unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        let title: String = frame.buffer.content[..110].iter().flat_map(|c| c.symbol().chars())
            .filter(|c| !c.is_whitespace()).collect();
        assert!(title.contains("A8升级包/运营"), "顶部实际显示：{title}");
        assert!(!title.contains("%E5"));
    }

    /// `Ctrl+P` 要真的画出项目面板，而且**当前所在的副本必须在列表里** ——
    /// 它可能既没登记、也没留下缓存，但"我现在在哪儿"是面板必须能回答的。
    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn ctrl_p_shows_the_project_panel_including_where_i_am() {
        let (_tmp, mut app) = temporary_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)).unwrap();
        assert_eq!(app.mode, Mode::Projects, "Ctrl+P 必须进项目面板");

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| {
            let area = f.area();
            app.render(f, area);
        }).unwrap();
        let text: String =
            terminal.backend().buffer().content.iter().map(|cell| cell.symbol()).collect();
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();

        assert!(text.contains("项目"), "面板标题要出现，实际：{text}");
        assert!(text.contains("wc"), "当前副本要在列表里，实际：{text}");
        assert!(text.contains("当前"), "当前副本要有标记，实际：{text}");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn project_switch_failure_preserves_the_current_project_and_panel() {
        let (tmp, mut app) = temporary_app();
        let old_root = app.svn.root.clone();
        let old_title = app.title.clone();
        app.query = "原项目过滤词".into();
        let corrupt = tmp.path().join("corrupt");
        std::fs::create_dir_all(corrupt.join(".svn")).unwrap();

        // 分别覆盖 discover 失败和 discover 成功、工作副本校验失败。
        for path in [tmp.path().join("missing"), corrupt] {
            app.projects = Some(crate::tui::panels::projects::ProjectsPanel::new(
                vec![crate::projects::Project {
                    path,
                    name: "失效项目".into(),
                    source: crate::projects::Source::Registered,
                    state: crate::projects::State::Missing,
                }],
                Some(old_root.clone()),
            ));
            app.mode = Mode::Projects;
            let result = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(result.is_ok(), "切换失败应在面板内提示，不能退出 TUI：{result:?}");
            assert_eq!(app.svn.root, old_root);
            assert_eq!(app.root, old_root);
            assert_eq!(app.title, old_title);
            assert_eq!(app.query, "原项目过滤词");
            assert_eq!(app.mode, Mode::Projects);
            assert!(app.projects.is_some());
            assert!(!app.should_quit());
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；子进程隔离临时配置、缓存和当前目录"]
    fn checkout_success_switches_and_remembers_working_copies() {
        const TEST: &str = "tui::app::refresh_tests::checkout_success_switches_and_remembers_working_copies";
        if std::env::var("SVNUI_PROJECTS_TEST_CHILD").ok().as_deref() != Some(TEST) {
            let tmp = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--ignored", "--nocapture"])
                .env("SVNUI_PROJECTS_TEST_CHILD", TEST)
                .env("SVNUI_CONFIG", tmp.path().join("config.toml"))
                .env("SVNR_CACHE_DIR", tmp.path().join("cache"))
                .output().unwrap();
            assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }

        for bare in [false, true] {
            let (tmp, mut app) = temporary_app();
            let old_root = app.root.clone();
            let url = format!("file://{}/repo", tmp.path().display());
            if bare {
                let svn = Svn::discover_bare(tmp.path(), Duration::from_secs(5), false).unwrap();
                app = App::new(svn).unwrap();
            }
            // 相对路径按进程当前目录解析，与实际 svn checkout 的规则一致。
            std::env::set_current_dir(tmp.path()).unwrap();
            let target = tmp.path().join("new-copy");
            app.open_checkout_with(Some(url));
            app.checkout.as_mut().unwrap().set_field(1, if bare {
                target.to_str().unwrap()
            } else {
                "new-copy"
            });
            app.do_checkout().unwrap();
            wait_for_scan(&mut app);
            assert!(!app.is_busy(), "检出应在期限内完成");
            assert!(target.join(".svn").is_dir(), "真实检出必须成功");
            let target = target.canonicalize().unwrap();
            assert_eq!(app.svn.root, target, "检出成功应自动切换副本");
            assert_eq!(app.root, target);
            assert_eq!(app.mode, Mode::Browse);
            assert!(app.checkout.is_none());
            assert!(app.busy_prog.is_none(), "完成后清除进度");
            assert!(app.refresh_watch.is_some());
            app.open_projects();
            assert_eq!(app.projects.as_ref().unwrap().selected().unwrap().path, target);
            app.switch_to(old_root.clone()).unwrap();
            let known = crate::projects::list(&crate::config::Config::load());
            assert!(known.iter().any(|p| p.path == target), "切走后新副本仍应留在项目历史中");

            // 检出失败不能切走；已检出但打开失败也必须保住原副本并明确提示。
            let old_title = app.title.clone();
            app.open_checkout_with(Some(format!("file://{}/missing-repo", tmp.path().display())));
            app.checkout.as_mut().unwrap().set_field(1, "failed-copy");
            app.do_checkout().unwrap();
            wait_for_scan(&mut app);
            assert!(!app.is_busy());
            assert_eq!(app.svn.root, old_root);
            assert_eq!(app.root, old_root);
            assert_eq!(app.title, old_title);
            assert_eq!(app.mode, Mode::Checkout);
            assert!(app.checkout.is_some());
            assert!(app.busy_prog.is_none());

            app.checkout = None;
            app.mode = Mode::Browse;
            app.busy = Some("检出".into());
            app.tx.send(BgDone::Checkout(Ok(tmp.path().join("missing-copy")))).unwrap();
            app.tick();
            assert!(!app.is_busy());
            assert_eq!(app.svn.root, old_root);
            assert_eq!(app.root, old_root);
            assert_eq!(app.title, old_title);
            assert_eq!(app.mode, Mode::Browse);
            assert_eq!(app.notice.as_ref().unwrap().level, NoticeLevel::Error);
            assert!(!app.should_quit());
            // 当前目录不能留在即将删除的临时工作副本内。
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；子进程隔离临时配置和缓存"]
    fn project_registration_and_removal_refresh_the_live_list() {
        const TEST: &str = "tui::app::refresh_tests::project_registration_and_removal_refresh_the_live_list";
        // 不修改测试进程的全局环境，避免影响并行运行的其他配置测试。
        if std::env::var("SVNUI_PROJECTS_TEST_CHILD").ok().as_deref() != Some(TEST) {
            let tmp = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--ignored", "--nocapture"])
                .env("SVNUI_PROJECTS_TEST_CHILD", TEST)
                .env("SVNUI_CONFIG", tmp.path().join("config.toml"))
                .env("SVNR_CACHE_DIR", tmp.path().join("cache"))
                .output().unwrap();
            assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }

        let other = tempfile::tempdir().unwrap();
        let other_root = other.path().canonicalize().unwrap();
        crate::projects::add(&other_root, Some("另一个项目")).unwrap();
        let (_tmp, mut app) = temporary_app();
        app.open_projects();
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)).unwrap();
        let panel = app.projects.as_ref().unwrap();
        assert_eq!(panel.selected().unwrap().source, crate::projects::Source::Registered);
        assert!(app.cfg.projects.iter().any(|p| p.path == crate::projects::short_path(&app.svn.root)));

        let project = crate::projects::list(&app.cfg).into_iter()
            .find(|p| p.path == other_root).unwrap();
        app.projects = Some(crate::tui::panels::projects::ProjectsPanel::new(
            vec![project], Some(app.svn.root.clone()),
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)).unwrap();
        assert!(!app.cfg.projects.iter().any(|p| p.path == crate::projects::short_path(&other_root)));
        assert_eq!(app.projects.as_ref().unwrap().selected().unwrap().path, app.svn.root);
        app.open_projects();
        assert!(!crate::projects::list(&app.cfg).iter().any(|p| p.path == other_root));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)).unwrap();
        assert!(app.cfg.projects.iter().any(|p| p.path == crate::projects::short_path(&app.svn.root)), "当前副本仍不能移除");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn project_switch_to_clean_copy_rejects_old_preview() {
        let (tmp, mut app) = temporary_app();
        let url = format!("file://{}/repo", tmp.path().display());
        run("svn", &["checkout", "--non-interactive", &url, "clean"], tmp.path());
        let generation = app.preview_gen;
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        app.preview_worker.submit(generation, move |cancel| {
            started_tx.send(cancel.clone()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            Some(PreviewPanel::file("旧项目", "迟到的结果"))
        });
        let token = started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        app.switch_to(tmp.path().join("clean")).unwrap();
        release_tx.send(()).unwrap();
        assert!(app.tree.selected().is_none());
        assert!(token.is_cancelled(), "切换必须取消旧项目的预览任务");
        app.apply_preview(generation, PreviewPanel::file("旧项目", "迟到的结果"));
        assert!(app.preview.is_none(), "空项目不能接收旧项目的预览");
    }

    /// 切换要把所有绑定旧仓库的状态清掉 ——
    /// 漏掉任何一个，都会表现为"切过去了但屏幕上还留着上一个项目"。
    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn switching_projects_leaves_nothing_of_the_previous_one() {
        let (tmp, mut app) = temporary_app();
        let url = format!("file://{}/repo", tmp.path().display());
        run("svn", &["checkout", "--non-interactive", &url, "wc2"], tmp.path());
        let wc2 = tmp.path().join("wc2");
        std::fs::write(wc2.join("b.txt"), "second\n").unwrap();
        run("svn", &["add", "b.txt"], &wc2);
        run("svn", &["commit", "--non-interactive", "-m", "init"], &wc2);

        // 先在旧仓库上留点状态：过滤词、搜索态、提交草稿
        app.query = "a.txt".into();
        app.searching = Some(SearchFor::Tree);
        app.commit_drafts.insert(app.svn.root.clone(), "给上一个项目的说明".into());

        app.switch_to(wc2.clone()).unwrap();

        assert!(app.svn.root.ends_with("wc2"), "必须切到新副本：{:?}", app.svn.root);
        assert_eq!(app.mode, Mode::Browse);
        assert!(app.query.is_empty(), "过滤词不能带过去");
        assert!(app.searching.is_none(), "搜索状态不能带过去");
        assert!(app.commit.is_none(), "提交框不能带过去");
        assert!(app.preview.is_none(), "预览不能带过去");
        // 草稿按副本存：新的没有，旧的还在
        assert!(!app.commit_drafts.contains_key(&app.svn.root));
        assert_eq!(app.commit_drafts.len(), 1, "上个项目的草稿要留着");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn notice_toast_keeps_main_layout_and_keyboard_focus() {
        let (_tmp, mut app) = temporary_app();
        app.notice = None;
        app.notice_panel = None;
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        let before = terminal.draw(|f| app.render(f, f.area())).unwrap().buffer.clone();
        app.set_notice("已切换到 A8_V26.1.12.4_ZZJR");
        assert!(!app.show_notice, "成功提示不能抢焦点");
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        for y in 0..24 {
            for x in 0..30 {
                assert_eq!(frame.buffer[(x, y)], before[(x, y)], "主界面不能因通知挤掉一行");
            }
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)).unwrap();
        assert!(app.searching.is_some(), "通知显示时仍可操作文件树");
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL)).unwrap();
        assert!(app.show_notice);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(!app.show_notice);
        assert!(app.searching.is_some(), "关闭详情应返回原操作");
        app.mode = Mode::Workflow;
        press_shortcut(&mut app, 'n');
        assert!(app.show_notice, "工作流内也必须能打开提示详情");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn notice_error_details_keep_raw_diagnostic_and_block_background_keys() {
        let (_tmp, mut app) = temporary_app();
        app.commit_drafts.insert(app.svn.root.clone(), "人工提交说明".to_string());
        app.commit_inflight = true;
        let error = crate::domain::with_explanation(1,
            "svn: E170013: Commit failed\nsvn: E230001: SSL certificate failed\nTAIL_DIAGNOSTIC".to_string());
        app.tx.send(BgDone::Msg(Err(error))).unwrap();
        app.tick();
        assert!(app.show_notice, "提交失败必须自动打开完整详情");
        let message = app.notice_panel.as_ref().unwrap().message().to_string();
        assert!(message.contains("SSL 证书校验失败"));
        assert!(message.contains("SVN 原始错误"));
        assert!(message.contains("TAIL_DIAGNOSTIC"));
        assert_eq!(
            app.commit_drafts.get(&app.svn.root).map(String::as_str),
            Some("人工提交说明")
        );

        for key in [KeyEvent::new(KeyCode::Char('C'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)] {
            app.handle_key(key).unwrap();
            assert_eq!(app.mode, Mode::Browse);
            assert!(!app.commit_inflight, "详情中的按键不能再次触发提交");
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(!app.show_notice);
        assert!(!app.should_quit);
        press_shortcut(&mut app, 'n');
        assert!(app.show_notice);
        assert_eq!(app.notice_panel.as_ref().unwrap().message(), message);
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)).unwrap();
        assert!(!app.show_notice);
        assert!(!app.should_quit, "q 只关闭详情，不退出应用");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；仅操作临时本地仓库"]
    fn notice_open_error_survives_refresh_and_paste_preserves_commit_input() {
        let (_tmp, mut app) = temporary_app();
        app.notify_error("提交失败", &crate::domain::Error::Parse("\nORIGINAL_ERROR_TAIL".into()));
        let original = app.notice_panel.as_ref().unwrap().message().to_string();
        app.set_notice("已刷新：3 项状态");
        assert_eq!(app.notice_panel.as_ref().unwrap().message(), original);
        app.mode = Mode::Commit;
        app.commit = Some(CommitPanel::new(Vec::new(), Some("人工草稿".into()), Vec::new()));
        app.handle_paste("不能进入背后输入框".into());
        assert_eq!(app.commit.as_ref().unwrap().message(), "人工草稿");
        for (width, height) in [(100, 24), (30, 10)] {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
            let text = frame.buffer.content.iter().flat_map(|c| c.symbol().chars())
                .filter(|c| !c.is_whitespace()).collect::<String>();
            assert!(text.contains("ORIGINAL_ERROR_TAIL"), "窗口 {width}×{height} 必须显示保留的错误：{text}");
        }
    }

    fn wait_until(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.tick();
            if done(app) {
                return;
            }
            assert!(Instant::now() < deadline, "自动刷新未在期限内完成");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn tick_for(app: &mut App, duration: Duration) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；编辑返回扫描在后台执行且不丢失在途后的刷新"]
    fn editor_return_scans_asynchronously_and_defers_while_busy() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("a.txt"), "edited\n").unwrap();
        app.refresh_preview_after_edit();
        assert!(app.is_busy());
        assert!(app.items.is_empty(), "调用时不能同步应用扫描结果");
        wait_for_scan(&mut app);
        assert!(app.items.iter().any(|i| i.rel == "a.txt"));

        app.busy = Some("已有任务".into());
        std::fs::write(app.root.join("new.txt"), "new\n").unwrap();
        app.refresh_preview_after_edit();
        assert!(app.editor_refresh_pending);
        assert_eq!(app.busy.as_deref(), Some("已有任务"));
        app.busy = None;
        app.tick();
        assert!(app.is_busy());
        assert!(!app.editor_refresh_pending);
        wait_for_scan(&mut app);
        assert!(app.items.iter().any(|i| i.rel == "new.txt"));

        // 缺失 cwd 确定触发命令失败；移走 .svn 时 SVN 可能仅警告并以 0 退出。
        app.refresh_watch = None;
        let wc = app.root.clone();
        let hidden = wc.with_file_name("wc-hidden-for-test");
        std::fs::rename(&wc, &hidden).unwrap();
        app.refresh_preview_after_edit();
        wait_for_scan(&mut app);
        std::fs::rename(&hidden, &wc).unwrap();
        assert!(app.scan_failed);
        assert!(!app.editor_refresh_loading);
        assert!(app.notice.as_ref().unwrap().text.contains("扫描失败"));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证真实文件事件，仅操作临时仓库"]
    fn automatic_refresh_detects_edits_new_files_and_external_svn_add() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::write(root.join("a.txt"), "changed externally\n").unwrap();
        wait_until(&mut app, |a| {
            a.items.iter().any(|i| i.rel == "a.txt" && i.sign == 'M')
        });
        app.tree.set_checked("a.txt", true);
        std::fs::write(root.join("新增说明.txt"), "new\n").unwrap();
        wait_until(&mut app, |a| {
            a.items
                .iter()
                .any(|i| i.rel == "新增说明.txt" && i.sign == '?')
        });
        assert_eq!(app.tree.selected().unwrap().rel, "a.txt");
        assert!(app.tree.is_checked("a.txt"));
        assert_eq!(
            app.browse_hint(),
            "Space 勾选   C 提交   F3 提交信息历史   r 撤销改动   Enter 改动   E 编辑   R 刷新   ? 帮助   q 退出"
        );
        run("svn", &["add", "新增说明.txt"], &root);
        wait_until(&mut app, |a| {
            a.items
                .iter()
                .any(|i| i.rel == "新增说明.txt" && i.sign == 'A')
        });
        assert!(app.tree.is_checkable("新增说明.txt"));
        std::fs::write(root.join("a.txt"), "original\n").unwrap();
        wait_until(&mut app, |a| !a.items.iter().any(|i| i.rel == "a.txt"));
        assert_eq!(app.tree.checked_count(), 0);
        // 扫描和预览的读访问不应形成自动刷新循环。
        tick_for(&mut app, Duration::from_millis(1200));
        let scanned = app.last_refresh;
        tick_for(&mut app, Duration::from_millis(800));
        assert_eq!(app.last_refresh, scanned, "空闲时不应不断重扫");
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证提交范围冻结及后台操作互斥"]
    fn automatic_refresh_waits_for_commit_and_busy_operations() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::write(root.join("a.txt"), "changed\n").unwrap();
        wait_until(&mut app, |a| !a.items.is_empty());
        app.tree.set_checked("a.txt", true);
        app.handle_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Commit);
        let paths = app.commit_paths.clone();
        std::fs::write(root.join("new.txt"), "new\n").unwrap();
        tick_for(&mut app, Duration::from_millis(800));
        assert!(!app.items.iter().any(|i| i.rel == "new.txt"));
        assert_eq!(app.commit_paths, paths);
        assert!(!app.is_busy());

        app.mode = Mode::Browse;
        app.busy = Some("svn update".into());
        tick_for(&mut app, Duration::from_millis(500));
        for code in [KeyCode::Char('A'), KeyCode::Char('C'), KeyCode::Char('R')] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
                .unwrap();
        }
        assert_eq!(app.mode, Mode::Browse);
        assert_eq!(app.busy.as_deref(), Some("svn update"));
        assert!(!app.items.iter().any(|i| i.rel == "new.txt"));
        app.busy = None;
        wait_until(&mut app, |a| a.items.iter().any(|i| i.rel == "new.txt"));
        assert_eq!(app.commit_paths, paths);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证搜索延后刷新和终端渲染"]
    fn search_defers_refresh_and_narrow_terminals_render() {
        let (_tmp, mut app) = temporary_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        app.handle_paste("new".into());
        std::fs::write(app.root.join("new.txt"), "new").unwrap();
        tick_for(&mut app, Duration::from_millis(800));
        assert!(app.items.is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        wait_until(&mut app, |a| !a.items.is_empty());
        assert_eq!(app.tree.filter().map(String::as_str), Some("new"));
        assert!(app.browse_hint().contains("a 添加当前"));
        app.notice = None;
        for (width, height) in [(140, 24), (100, 20), (80, 24), (40, 20), (30, 10)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f, f.area())).unwrap();
            // 宽字符的续格在 TestBackend 中是空格，去掉空白后检查可见文本。
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .flat_map(|c| c.symbol().chars())
                .filter(|c| !c.is_whitespace())
                .collect();
            assert!(text.contains("new.txt"), "{width}×{height} 必须能看到文件");
            // 40 列时顶栏优先保留工具，完整刷新文字不保证容纳。
            if width >= 80 {
                assert!(text.contains("自动刷新"), "{width}×{height} 缺少刷新状态");
            }
            if width >= 40 {
                assert!(text.contains("a添加"));
                let help = app.mouse.target_rect(mouse::Target::Command(crate::tui::keymap::Action::Help))
                    .expect("顶栏必须保留帮助工具入口");
                assert_eq!(help.y, 0);
                assert!(text.contains("q退出"));
            }
            // 常用操作归入当前项提示；顶栏空间足够时继续展示未纳管计数。
            if width >= 80 {
                // 顶栏也按宽度裁剪；窄窗优先保留项目名和刷新状态。
                assert!(text.contains("未纳管1"));
            }
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(app.tree.filter().is_none());
        assert!(!app.should_quit());
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(app.should_quit());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证缩窗后的鼠标与全屏预览"]
    fn hidden_preview_does_not_capture_mouse_and_remains_openable() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("new.txt"), "new").unwrap();
        wait_until(&mut app, |a| !a.items.is_empty() && a.preview.is_some());
        // 用足够多的行保证旧布局中确实存在可命中的滚动条。
        app.preview = Some(PreviewPanel::file("new.txt", &"preview line\n".repeat(100)));
        app.notice = None;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 24)).unwrap();
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        assert!(app.preview_visible);
        let old_hit = (0..24)
            .find_map(|y| {
                (0..140).find_map(|x| {
                    matches!(app.hit_bar(x, y), Some(DragBar::Preview(_))).then_some((x, y))
                })
            })
            .expect("宽窗口应有预览滚动条");
        app.drag = Some(DragBar::Preview(BarHit::Vertical));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 10)).unwrap();
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        assert!(!app.preview_visible);
        assert!(app.drag.is_none());
        assert!(app.hit_bar(old_hit.0, old_hit.1).is_none());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Diff);
        terminal.draw(|f| app.render(f, f.area())).unwrap();
    }


    #[test]
    #[ignore = "需要 svn + svnadmin；验证纯键盘预览焦点与实际渲染滚动"]
    fn preview_keyboard_focus_scrolls_rendered_content() {
        let (_tmp, mut app) = temporary_app();
        app.tree.load_dir("").unwrap();
        app.tree.set_mode(TreeMode::All);
        select_path(&mut app, "a.txt");
        let content = (0..100).map(|i| format!("marker{i:04}\n")).collect::<String>();
        app.preview = Some(PreviewPanel::file("a.txt", &content));
        let selected = app.tree.selected().unwrap().rel.clone();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        let draw = |app: &mut App, terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
            let frame = terminal.draw(|f| app.render_body(f, f.area())).unwrap();
            frame.buffer.content.iter().map(|cell| cell.symbol()).collect::<String>()
        };
        assert!(draw(&mut app, &mut terminal).contains("marker0000"));
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)).unwrap();
        let text = draw(&mut app, &mut terminal);
        assert!(!text.contains("marker0000"), "激活预览后 Down 应滚动右栏");
        assert!(text.contains("marker0001"));
        assert_eq!(app.tree.selected().unwrap().rel, selected);
        assert!(app.preview_focused);
        // TestBackend 为中文宽字符保留空白占位格。
        assert!(text.replace(' ', "").contains("预览操作"));

        app.busy = Some("svn status".into());
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)).unwrap();
        let text = draw(&mut app, &mut terminal);
        assert!(!text.contains("marker0001"));
        assert!(text.contains("marker0018"));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)).unwrap();
        assert!(draw(&mut app, &mut terminal).contains("marker0001"));
        app.busy = None;
        app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)).unwrap();
        assert!(draw(&mut app, &mut terminal).contains("marker0099"));
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)).unwrap();
        assert!(draw(&mut app, &mut terminal).contains("marker0000"));
        // 焦点内的文件操作键不会作用到左侧选中项。
        for code in [KeyCode::Char('r'), KeyCode::Char('a'), KeyCode::Char('C'), KeyCode::Char(' ')] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE)).unwrap();
            assert_eq!(app.mode, Mode::Browse);
            assert_eq!(app.tree.checked_count(), 0);
            assert!(app.busy.is_none());
        }
        app.tree.set_filter(Some("a.txt".into()));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(!app.preview_focused);
        assert!(app.tree.filter().is_some());
        assert!(!app.should_quit());
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)).unwrap();
        assert!(app.preview_focused);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        assert!(!app.preview_focused);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        let mut narrow =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 20)).unwrap();
        draw(&mut app, &mut narrow);
        assert!(app.preview_focused, "窄屏单栏应保留当前预览页与阅读位置");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
            .unwrap();
        assert!(!app.preview_focused);
        draw(&mut app, &mut terminal);
        app.preview = None;
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        assert!(!app.preview_focused);

        app.preview = Some(PreviewPanel::file("long.txt", &format!("left-anchor{}right-anchor", "x".repeat(160))));
        assert!(draw(&mut app, &mut terminal).contains("left-anchor"));
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        for _ in 0..3 {
            app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE)).unwrap();
        }
        let text = draw(&mut app, &mut terminal);
        assert!(text.contains("right-anchor"));
        assert!(!text.contains("left-anchor"));
        app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)).unwrap();
        let text = draw(&mut app, &mut terminal);
        assert!(text.contains("left-anchor"));
        assert!(!text.contains("right-anchor"));
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证图片、大小限制与归档预览在真实工作副本中的分流"]
    fn image_preview_and_disabled_files_follow_policy() {
        let (_tmp, mut app) = temporary_app();
        let path = app.root.join("picture.png");
        let pixels = image::RgbImage::from_pixel(64, 32, image::Rgb([210, 40, 70]));
        pixels.save(&path).unwrap();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Image));
        assert!(!app.preview.as_ref().unwrap().is_empty());
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 24)).unwrap();
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        assert!(frame.buffer.content.iter().any(|cell| cell.fg == Color::Rgb(210, 40, 70) || cell.bg == Color::Rgb(210, 40, 70)), "兼容模式应绘制图片色块");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        assert!(app.browse_hint().contains("图片"));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)).unwrap();
        let (_, requested_path) = app.take_editor_request().expect("应排队系统打开请求");
        assert_eq!(requested_path, path);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.mode, Mode::Diff);
        assert_eq!(app.diff.as_ref().unwrap().kind(), PreviewKind::Image);
        assert!(!app.preview_focused);
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)).unwrap();
        assert_eq!(app.take_editor_request().unwrap().1, path);
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        for (width, height) in [(80, 24), (30, 10), (1, 1)] {
            let mut resized = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            resized.draw(|f| app.render(f, f.area())).unwrap();
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(!app.preview_focused);
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Image));

        run("svn", &["add", "picture.png"], &app.root);
        run("svn", &["commit", "--non-interactive", "-m", "image"], &app.root);
        image::RgbImage::from_pixel(64, 32, image::Rgb([30, 150, 90])).save(&path).unwrap();
        wait_until(&mut app, |a| a.items.iter().any(|i| i.rel == "picture.png" && i.sign == 'M'));
        app.preview = None;
        app.spawn_preview();
        wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Image));
        app.show_help = true;
        let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
        assert!(!frame.buffer.content.iter().any(|cell| cell.fg == Color::Rgb(30, 150, 90) || cell.bg == Color::Rgb(30, 150, 90)), "帮助弹层显示时暂停图片绘制");
        app.show_help = false;

        std::fs::File::create(app.root.join("large.png")).unwrap().set_len(file_preview::MAX_BYTES + 1).unwrap();
        std::fs::write(app.root.join("archive.zip"), b"PK\x03\x04archive").unwrap();
        run("svn", &["add", "large.png", "archive.zip"], &app.root);
        wait_until(&mut app, |a| a.items.iter().any(|i| i.rel == "archive.zip"));
        for (rel, reason) in [("large.png", "大文件预览已关闭"), ("archive.zip", "压缩包预览已关闭")] {
            select_path(&mut app, rel);
            app.preview = None;
            app.spawn_preview();
            wait_until(&mut app, |a| a.preview.as_ref().is_some_and(|p| p.kind() == PreviewKind::Notice));
            let frame = terminal.draw(|f| app.render(f, f.area())).unwrap();
            let text = frame.buffer.content.iter().map(|cell| cell.symbol()).collect::<String>().replace(' ', "");
            assert!(text.contains(reason), "应显示禁用提示：{rel}");
        }
        // 取消选中后，即使旧的图片请求迟到也不能重新覆盖预览。
        let old_gen = app.preview_gen;
        app.tree.set_filter(Some("no-matching-file".into()));
        app.spawn_preview();
        app.apply_preview(old_gen, PreviewPanel::image("old", image::DynamicImage::new_rgb8(8, 8), 0, &ImageSupport::halfblocks()));
        app.tick();
        assert!(app.preview.is_none());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；验证目录、空选择和退出取消后台预览"]
    fn preview_invalidations_cancel_running_and_pending_requests() {
        let (_tmp, mut app) = temporary_app();
        std::fs::create_dir(app.root.join("folder")).unwrap();
        app.tree.load_dir("").unwrap();
        app.tree.set_mode(TreeMode::All);
        for target in ["empty", "directory", "quit"] {
            let generation = app.preview_gen;
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            app.preview_worker.submit(generation, move |cancel| {
                started_tx.send(cancel.clone()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                Some(PreviewPanel::file("stale", "stale result"))
            });
            let token = started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            app.preview_worker.submit(generation, |_| panic!("pending request must be removed"));
            match target {
                "empty" => {
                    app.tree.set_filter(Some("no-matching-file".into()));
                    app.spawn_preview();
                    assert!(app.preview.is_none());
                    app.tree.set_filter(None);
                }
                "directory" => {
                    select_path(&mut app, "folder");
                    app.spawn_preview();
                    assert_eq!(app.preview.as_ref().unwrap().kind(), PreviewKind::Notice);
                }
                "quit" => {
                    app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)).unwrap();
                    assert!(app.should_quit());
                }
                _ => unreachable!(),
            }
            assert!(token.is_cancelled(), "{target} must cancel in-flight preview");
            release_tx.send(()).unwrap();
            app.apply_preview(generation, PreviewPanel::file("stale", "stale result"));
            assert_ne!(app.preview.as_ref().map(PreviewPanel::kind), Some(PreviewKind::File));
        }
    }

    fn select_path(app: &mut App, rel: &str) {
        while app.tree.move_up() {}
        loop {
            if app.tree.selected().is_some_and(|n| n.rel == rel) {
                return;
            }
            assert!(app.tree.move_down(), "找不到可见目标：{rel}");
        }
    }

    fn fresh_sign(app: &App, rel: &str) -> char {
        App::fetch(&app.svn, app.sort)
            .unwrap()
            .0
            .into_iter()
            .find(|i| i.rel == rel)
            .unwrap_or_else(|| panic!("找不到状态：{rel}"))
            .sign
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；只添加当前文件，不添加其他新增项"]
    fn lowercase_add_only_adds_the_selected_unversioned_file() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("first.txt"), "first").unwrap();
        std::fs::write(app.root.join("second.txt"), "second").unwrap();
        app.reload_sync().unwrap();
        app.tree.set_filter(Some("first".into()));
        select_path(&mut app, "first.txt");
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Browse);
        assert!(app.is_busy());
        wait_for_scan(&mut app);
        assert_eq!(fresh_sign(&app, "first.txt"), 'A');
        assert_eq!(fresh_sign(&app, "second.txt"), '?');
        assert_eq!(app.tree.filter().map(String::as_str), Some("first"));
        // 已加入的文件再次按 a，不应把别的新增项一起添加。
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
            .unwrap();
        assert!(!app.is_busy());
        assert_eq!(fresh_sign(&app, "second.txt"), '?');
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；批量取消不写入，确认只执行冻结的显式目标"]
    fn uppercase_add_confirms_all_scanned_targets_even_outside_filter() {
        let (_tmp, mut app) = temporary_app();
        std::fs::write(app.root.join("first.txt"), "first").unwrap();
        std::fs::write(app.root.join("second.txt"), "second").unwrap();
        app.reload_sync().unwrap();
        app.tree.set_filter(Some("first".into()));
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Confirm);
        let expected = vec![app.root.join("first.txt"), app.root.join("second.txt")];
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Add(paths) => assert_eq!(paths, &expected),
            _ => panic!("应为添加确认"),
        }
        assert_eq!(app.confirm.as_ref().unwrap().picked_count(), Some((1, 2)),
            "搜索范围外的新增项列入清单，但不能默认选中");
        assert!(!app.is_busy());
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(fresh_sign(&app, "first.txt"), '?');
        assert_eq!(fresh_sign(&app, "second.txt"), '?');

        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE))
            .unwrap();
        std::fs::write(app.root.join("late.txt"), "late").unwrap();
        tick_for(&mut app, Duration::from_millis(500));
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Add(paths) => assert_eq!(paths, &expected),
            _ => panic!("确认期间不能替换添加目标"),
        }
        // 搜索外的项必须由用户在确认框里显式选中；后来出现的文件不在冻结清单中。
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(app.confirm.as_ref().unwrap().picked_count(), Some((2, 2)));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(app.confirm.as_ref().unwrap().picked_count(), Some((0, 2)));
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(app.confirm.as_ref().unwrap().picked_count(), Some((2, 2)));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        assert_eq!(fresh_sign(&app, "first.txt"), 'A');
        assert_eq!(fresh_sign(&app, "second.txt"), 'A');
        assert_eq!(fresh_sign(&app, "late.txt"), '?');
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；已纳管父目录只添加范围内新增项"]
    fn directory_add_confirms_descendants_without_adding_sibling_prefixes() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::create_dir_all(root.join("group/inner")).unwrap();
        run("svn", &["add", "group"], &root);
        run(
            "svn",
            &["commit", "--non-interactive", "-m", "directories"],
            &root,
        );
        for rel in ["group/one.txt", "group/inner/说明.md", "group2.txt"] {
            std::fs::write(root.join(rel), "new").unwrap();
        }
        app.reload_sync().unwrap();
        select_path(&mut app, "group");
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Confirm);
        let mut expected = vec![root.join("group/one.txt"), root.join("group/inner/说明.md")];
        expected.sort();
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Add(paths) => assert_eq!(paths, &expected),
            _ => panic!("应确认目录内新增项"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(fresh_sign(&app, "group/one.txt"), '?');
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        assert_eq!(fresh_sign(&app, "group/one.txt"), 'A');
        assert_eq!(fresh_sign(&app, "group/inner/说明.md"), 'A');
        assert_eq!(fresh_sign(&app, "group2.txt"), '?');
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；未纳管目录必须确认，确认后递归添加"]
    fn unversioned_directory_is_detected_and_confirmed_before_recursive_add() {
        let (_tmp, mut app) = temporary_app();
        std::fs::create_dir_all(app.root.join("bundle/nested")).unwrap();
        std::fs::write(app.root.join("bundle/nested/new.txt"), "new").unwrap();
        app.reload_sync().unwrap();
        select_path(&mut app, "bundle");
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Confirm, "未知 kind 的目录不能直接执行添加");
        assert_eq!(fresh_sign(&app, "bundle"), '?');
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Add(paths) => assert_eq!(paths, &vec![app.root.join("bundle")]),
            _ => panic!("应为目录添加确认"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        assert_eq!(fresh_sign(&app, "bundle/nested/new.txt"), 'A');
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；只操作临时仓库，验证新鲜状态、取消和明确确认"]
    fn revert_current_uses_fresh_status_and_enter_cancels() {
        let (_tmp, mut app) = temporary_app();
        let path = app.root.join("a.txt");
        std::fs::write(&path, "changed\n").unwrap();
        app.reload_sync().unwrap();
        select_path(&mut app, "a.txt");
        // 扫描后外部恢复原内容：r 必须重新查询，不能用旧的 M 状态生成确认框。
        std::fs::write(&path, "original\n").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.mode, Mode::Browse);
        assert!(app.confirm.is_none());
        assert!(app.notice.as_ref().unwrap().text.contains("没有可撤销"));

        std::fs::write(&path, "keep until confirmed\n").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.mode, Mode::Confirm);
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Revert(paths) => assert_eq!(paths, &vec![path.clone()]),
            _ => panic!("应为本地改动确认"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Browse);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "keep until confirmed\n"
        );
        assert!(!app.is_busy());
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
        assert!(app.items.is_empty());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；勾选包含过滤外项目，光标项不扩大范围"]
    fn revert_checked_includes_hidden_items_and_keeps_unchecked_changes() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        for rel in ["b.txt", "c.txt"] {
            std::fs::write(root.join(rel), "original\n").unwrap();
        }
        run("svn", &["add", "b.txt", "c.txt"], &root);
        run(
            "svn",
            &["commit", "--non-interactive", "-m", "files"],
            &root,
        );
        for rel in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(rel), "changed\n").unwrap();
        }
        app.reload_sync().unwrap();
        app.tree.set_checked("a.txt", true);
        app.tree.set_checked("b.txt", true);
        app.tree.set_filter(Some("c.txt".into()));
        select_path(&mut app, "c.txt");
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Revert(paths) => {
                assert_eq!(paths, &vec![root.join("a.txt"), root.join("b.txt")])
            }
            _ => panic!("应固定勾选范围"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(fresh_sign(&app, "a.txt"), 'M');
        assert_eq!(fresh_sign(&app, "b.txt"), 'M');
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        for rel in ["a.txt", "b.txt"] {
            assert_eq!(
                std::fs::read_to_string(root.join(rel)).unwrap(),
                "original\n"
            );
        }
        assert_eq!(fresh_sign(&app, "c.txt"), 'M');
        assert_eq!(app.tree.checked_count(), 0);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；目录批选只提交具体文件，折叠/搜索不漏项"]
    fn directory_batch_selection_commits_hidden_files_without_unselected_siblings() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::create_dir_all(root.join("group/nested")).unwrap();
        std::fs::create_dir(root.join("group2")).unwrap();
        for rel in [
            "group/a.txt",
            "group/nested/b.txt",
            "group/keep.txt",
            "group2/c.txt",
        ] {
            std::fs::write(root.join(rel), "original\n").unwrap();
        }
        run("svn", &["add", "group", "group2"], &root);
        run(
            "svn",
            &["commit", "--non-interactive", "-m", "setup batch"],
            &root,
        );
        for rel in ["group/a.txt", "group/nested/b.txt", "group2/c.txt"] {
            std::fs::write(root.join(rel), "changed\n").unwrap();
        }
        std::fs::write(root.join("group/new.txt"), "untracked\n").unwrap();
        app.reload_sync().unwrap();
        select_path(&mut app, "group");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.tree.checked_count(), 2);

        // 切换到完整树时，已有改动子节点不能掩盖干净的 keep.txt。
        app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE))
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        select_path(&mut app, "group/keep.txt");
        assert!(!app.tree.is_checkable("group/keep.txt"));
        app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE))
            .unwrap();

        // 搜索结果之外的旧勾选仍应进入提交面板，但不能把当前未选文件带入。
        app.tree.set_filter(Some("c.txt".into()));
        app.handle_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.mode, Mode::Commit);
        assert_eq!(
            app.commit_paths,
            vec![root.join("group/a.txt"), root.join("group/nested/b.txt")]
        );
        app.svn
            .commit("directory batch", &app.commit_paths)
            .unwrap();
        assert_eq!(fresh_sign(&app, "group2/c.txt"), 'M');
        assert_eq!(fresh_sign(&app, "group/new.txt"), '?');
        let remaining = App::fetch(&app.svn, app.sort).unwrap().0;
        assert!(
            !remaining
                .iter()
                .any(|i| matches!(i.rel.as_str(), "group/a.txt" | "group/nested/b.txt")),
            "已提交的两个文件应从 SVN 改动清单消失"
        );
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；全选重复按不扩大搜索范围"]
    fn batch_keys_respect_search_and_preserve_picks_when_switching_views() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::write(root.join("b.txt"), "original\n").unwrap();
        run("svn", &["add", "b.txt"], &root);
        run(
            "svn",
            &["commit", "--non-interactive", "-m", "setup"],
            &root,
        );
        for rel in ["a.txt", "b.txt"] {
            std::fs::write(root.join(rel), "changed\n").unwrap();
        }
        app.reload_sync().unwrap();
        app.tree.set_filter(Some("a.txt".into()));
        for _ in 0..2 {
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
                .unwrap();
        }
        assert_eq!(app.tree.checked_count(), 1);
        assert!(!app.tree.is_checked("b.txt"));
        for _ in 0..2 {
            app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE))
                .unwrap();
            assert_eq!(app.tree.filter().map(String::as_str), Some("a.txt"));
            assert_eq!(app.tree.selected().unwrap().rel, "a.txt");
            assert_eq!(app.tree.checked_count(), 1);
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(app.tree.checked_count(), 0);
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；删除/缺失目录只报告根节点时也恢复完整子树"]
    fn revert_deleted_or_missing_directory_restores_hidden_descendants() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::create_dir_all(root.join("group/nested")).unwrap();
        std::fs::write(root.join("group/nested/a.txt"), "base\n").unwrap();
        run("svn", &["add", "group"], &root);
        run("svn", &["ci", "-m", "directory"], &root);
        for deleted in [true, false] {
            if deleted {
                run("svn", &["delete", "group"], &root);
            } else {
                std::fs::remove_dir_all(root.join("group")).unwrap();
            }
            app.reload_sync().unwrap();
            assert!(app.items.iter().any(|item| item.rel == "group"), "deleted={deleted}, items={:?}", app.items);
            select_path(&mut app, "group");
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE))
                .unwrap();
            wait_for_scan(&mut app);
            assert_eq!(app.mode, Mode::Confirm);
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
                .unwrap();
            wait_for_scan(&mut app);
            assert_eq!(
                std::fs::read_to_string(root.join("group/nested/a.txt")).unwrap(),
                "base\n"
            );
            assert!(app.svn.changed(&StatusOpts::default()).unwrap().is_empty());
        }
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；确认恢复后才丢弃文件并重新拉取"]
    fn cleanup_recovery_requires_explicit_toggle_and_y() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::write(root.join("a.txt"), "local\n").unwrap();
        std::fs::write(root.join("new.txt"), "unversioned\n").unwrap();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.confirm_cleanup();
        let panel = app.confirm.as_ref().unwrap();
        assert_eq!(panel.danger(), Danger::Low);
        assert!(!panel.toggle_on(0) && !panel.toggle_on(1) && !panel.toggle_on(2));
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Tab)).unwrap();
        }
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        assert!(app.confirm.as_ref().unwrap().toggle_on(2));
        assert_eq!(app.confirm.as_ref().unwrap().danger(), Danger::High);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let frame = terminal
            .draw(|frame| app.render(frame, frame.area()))
            .unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let text: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(text.contains("彻底恢复并重新拉取"), "{text}");
        assert!(text.contains("丢弃本地文件并重新拉取"), "{text}");
        app.handle_key(key(KeyCode::Enter)).unwrap();
        assert_eq!(app.mode, Mode::Browse);
        assert!(!app.is_busy());
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "local\n"
        );
        assert!(root.join("new.txt").exists());
        app.confirm_cleanup();
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Tab)).unwrap();
        }
        app.handle_key(key(KeyCode::Char(' '))).unwrap();
        app.handle_key(key(KeyCode::Char('y'))).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "original\n"
        );
        assert!(!root.join("new.txt").exists());
        assert!(app.svn.changed(&StatusOpts::default()).unwrap().is_empty());
    }

    #[test]
    #[ignore = "需要 svn + svnadmin；目录撤销恢复修改/删除，普通新增保留文件且不碰相似前缀"]
    fn revert_directory_restores_baseline_and_preserves_added_and_unversioned_files() {
        let (_tmp, mut app) = temporary_app();
        let root = app.root.clone();
        std::fs::create_dir_all(root.join("group/inner")).unwrap();
        for rel in [
            "group/modified.txt",
            "group/deleted.txt",
            "group/missing.txt",
            "group2.txt",
        ] {
            std::fs::write(root.join(rel), "original\n").unwrap();
        }
        run("svn", &["add", "group", "group2.txt"], &root);
        run(
            "svn",
            &["commit", "--non-interactive", "-m", "directory"],
            &root,
        );
        for rel in ["group/modified.txt", "group2.txt"] {
            std::fs::write(root.join(rel), "changed\n").unwrap();
        }
        run("svn", &["propset", "svnui-test", "local", "group"], &root);
        run("svn", &["delete", "group/deleted.txt"], &root);
        std::fs::remove_file(root.join("group/missing.txt")).unwrap();
        std::fs::create_dir_all(root.join("group/new/nested")).unwrap();
        std::fs::write(root.join("group/new/nested/added.txt"), "keep added\n").unwrap();
        run("svn", &["add", "group/new"], &root);
        std::fs::write(
            root.join("group/inner/unversioned.txt"),
            "keep unversioned\n",
        )
        .unwrap();
        app.reload_sync().unwrap();
        select_path(&mut app, "group");
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        assert_eq!(app.mode, Mode::Confirm);
        match app.confirm.as_ref().unwrap().action() {
            ConfirmAction::Revert(paths) => {
                // 确认范围必须逐项列出，包含目录属性与新增目录，执行时不递归带入其他文件。
                let expected: Vec<_> = [
                    "group",
                    "group/deleted.txt",
                    "group/missing.txt",
                    "group/modified.txt",
                    "group/new",
                    "group/new/nested",
                    "group/new/nested/added.txt",
                ].into_iter().map(|rel| root.join(rel)).collect();
                assert_eq!(paths, &expected);
            }
            _ => panic!("应确认当前目录范围"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!root.join("group/deleted.txt").exists());
        assert_eq!(fresh_sign(&app, "group/new"), 'A');
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)).unwrap();
        wait_for_scan(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        wait_for_scan(&mut app);
        for rel in [
            "group/modified.txt",
            "group/deleted.txt",
            "group/missing.txt",
        ] {
            assert_eq!(
                std::fs::read_to_string(root.join(rel)).unwrap(),
                "original\n"
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.join("group/new/nested/added.txt")).unwrap(),
            "keep added\n"
        );
        assert_eq!(fresh_sign(&app, "group/new"), '?');
        assert_eq!(
            std::fs::read_to_string(root.join("group/inner/unversioned.txt")).unwrap(),
            "keep unversioned\n"
        );
        assert_eq!(fresh_sign(&app, "group2.txt"), 'M');
        assert!(!app.show_notice, "撤销应成功完成并刷新，不得出现部分执行后的错误详情");
        assert!(!app.items.iter().any(|item| item.rel == "group"), "目录属性改动也应撤销");
    }

}

#[cfg(test)]
mod consequence_tests {
    use super::*;

    /// 确认框的正文必须跟着开关走：开关已经是"保留本地文件"，
    /// 正文就不能还说"连本地文件一起删"，否则用户不知道该信哪个。
    #[test]
    fn delete_message_follows_the_toggle() {
        assert!(delete_consequence(false).contains("连本地文件一起删除"));
        assert!(delete_consequence(true).contains("本地文件保留"));
        assert!(!delete_consequence(true).contains("一起删除"));
    }
}
