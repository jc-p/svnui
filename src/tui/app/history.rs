//! 历史记录的后台加载；状态与结果路由仍由 App 持有。

mod load;
pub(super) use load::Loaded;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::LogPath;
use crate::svn::command::CancelToken;

use super::{background_error, short_rel, spawn_background, App, BgDone, Mode, Notice};

const DETAIL_DEBOUNCE: Duration = Duration::from_millis(150);
const DETAIL_CACHE_BYTES: usize = 8 * 1024 * 1024;
const DETAIL_CACHE_ENTRIES: usize = 32;

/// 所有历史范围共用一个正在执行的请求；刷新/换工作副本后取消旧任务，
/// 收到完成消息才释放槽位，避免连续按键不断创建 SVN 子进程。
#[derive(Default)]
pub(super) struct DetailRequests {
    pending: Option<(u64, u64, Instant)>,
    running: Option<(u64, u64, CancelToken)>,
    cache: VecDeque<(u64, Arc<Vec<LogPath>>, usize)>,
    cache_bytes: usize,
    #[cfg(test)]
    started: usize,
}

impl DetailRequests {
    pub(super) fn reset(&mut self, clear_cache: bool) {
        self.pending = None;
        if let Some((_, _, cancel)) = &self.running {
            cancel.cancel();
        }
        if clear_cache {
            self.cache.clear();
            self.cache_bytes = 0;
        }
    }

    fn schedule(&mut self, generation: u64, rev: u64, now: Instant) {
        if let Some((g, r, cancel)) = &self.running {
            if (*g, *r) == (generation, rev) && !cancel.is_cancelled() {
                self.pending = None;
                return;
            }
            cancel.cancel();
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(g, r, _)| (*g, *r) == (generation, rev))
        {
            return;
        }
        self.pending = Some((generation, rev, now + DETAIL_DEBOUNCE));
    }

    pub(super) fn take_due(&mut self, now: Instant) -> Option<(u64, u64, CancelToken)> {
        if self.running.is_some() || !self.pending.as_ref().is_some_and(|(_, _, due)| now >= *due) {
            return None;
        }
        let (generation, rev, _) = self.pending.take()?;
        let cancel = CancelToken::default();
        self.running = Some((generation, rev, cancel.clone()));
        #[cfg(test)]
        {
            self.started += 1;
        }
        Some((generation, rev, cancel))
    }

    pub(super) fn finish(&mut self, generation: u64, rev: u64) -> bool {
        if !self
            .running
            .as_ref()
            .is_some_and(|(g, r, _)| (*g, *r) == (generation, rev))
        {
            return false;
        }
        self.running
            .take()
            .is_some_and(|(_, _, cancel)| !cancel.is_cancelled())
    }

    pub(super) fn cached(&mut self, rev: u64) -> Option<Arc<Vec<LogPath>>> {
        let index = self.cache.iter().position(|(r, _, _)| *r == rev)?;
        let entry = self.cache.remove(index)?;
        let paths = Arc::clone(&entry.1);
        self.cache.push_back(entry);
        Some(paths)
    }

    pub(super) fn remember(&mut self, rev: u64, paths: Arc<Vec<LogPath>>) {
        // 按 Vec 容量和路径字节估算占用；巨大提交仅由当前面板持有，不挤满缓存。
        let bytes = paths.capacity() * std::mem::size_of::<LogPath>()
            + paths
                .iter()
                .map(|p| {
                    p.path.as_str().len() + p.copy_from.as_ref().map_or(0, |p| p.as_str().len())
                })
                .sum::<usize>();
        if bytes > DETAIL_CACHE_BYTES {
            return;
        }
        if let Some(index) = self.cache.iter().position(|(r, _, _)| *r == rev) {
            if let Some((_, _, bytes)) = self.cache.remove(index) {
                self.cache_bytes -= bytes;
            }
        }
        while self.cache.len() >= DETAIL_CACHE_ENTRIES
            || self.cache_bytes + bytes > DETAIL_CACHE_BYTES
        {
            if let Some((_, _, bytes)) = self.cache.pop_front() {
                self.cache_bytes -= bytes;
            }
        }
        self.cache_bytes += bytes;
        self.cache.push_back((rev, paths, bytes));
    }
}

impl Drop for DetailRequests {
    fn drop(&mut self) {
        self.reset(true);
    }
}

impl App {
    /// 普通浏览默认每页 50 条，避免大仓库首屏等待过长。
    pub(super) fn log_page(&self) -> usize {
        self.cfg.log.page_limit(false)
    }

    pub(super) fn log_search_page(&self) -> usize {
        self.cfg.log.page_limit(true)
    }

    pub(super) fn open_log(&mut self) {
        self.log_path = None;
        self.logpanel = None;
        self.log_archive = None;
        self.log_dates = None;
        self.log_period = crate::history_dates::DateRange::default();
        self.mode = Mode::Log;
        self.spawn_log_load(None, self.log_page(), false);
    }

    pub(super) fn open_path_log(&mut self) {
        let Some(node) = self.tree.selected() else {
            self.notice = Some(Notice::new("请先选中文件或目录；按 T 可切换到全部文件"));
            return;
        };
        // 目录标记可能来自子节点冒泡，不能据此拒绝已有目录的历史。
        if !node.is_dir && matches!(node.sign, '?' | 'I' | 'X' | 'A') {
            self.notice = Some(Notice::new("这个文件尚无已提交的历史，请先完成添加和提交"));
            return;
        }
        self.log_path = Some(node.abs.clone());
        self.logpanel = None;
        self.log_archive = None;
        self.log_dates = None;
        self.log_period = crate::history_dates::DateRange::default();
        self.mode = Mode::Log;
        self.spawn_log_load(None, self.log_page(), false);
    }

    pub(super) fn log_paths(&self) -> Vec<PathBuf> {
        self.log_path.iter().cloned().collect()
    }

    pub(super) fn log_scope_label(&self) -> String {
        self.log_path
            .as_ref()
            .map(|path| short_rel(&path.to_string_lossy(), &self.root))
            .unwrap_or_else(|| "整个工作副本".into())
    }

    pub(super) fn reload_log(&mut self) {
        self.log_error = None;
        self.start_log_load(None, self.log_page(), false, true);
    }

    pub(super) fn close_log(&mut self) {
        // 后台读取可以迟到；关闭时使旧结果失效，避免重新弹出旧路径。
        self.log_generation = self.log_generation.wrapping_add(1);
        self.cancel_log_read();
        self.log_details.reset(true);
        self.logpanel = None;
        self.log_archive = None;
        self.log_path = None;
        self.log_dates = None;
        self.log_period = crate::history_dates::DateRange::default();
        self.log_error = None;
        if self.log_read_pending {
            self.busy = None;
            self.log_read_pending = false;
        }
        self.mode = Mode::Browse;
    }

    pub(super) fn open_log_dates(&mut self) {
        if self.mode != Mode::Log { return; }
        self.keymap.cancel_pending();
        self.log_dates = Some(crate::tui::panels::log_dates::LogDatePanel::new(&self.log_period));
        self.invalidate_mouse_layout();
    }

    pub(super) fn apply_log_date_action(&mut self, action: crate::tui::panels::log_dates::DateAction) {
        use crate::tui::panels::log_dates::DateAction;
        match action {
            DateAction::Keep => {},
            DateAction::Cancel => {
                self.log_dates = None;
                self.invalidate_mouse_layout();
            }
            DateAction::Apply(dates) => {
                self.log_dates = None;
                self.invalidate_mouse_layout();
                if dates == self.log_period { return; }
                let search = if self.searching == Some(super::SearchFor::Log) {
                    // 从搜索框旁打开日期时，使用正在编辑的关键词组合查询。
                    (!self.query.trim().is_empty()).then(|| self.query.clone())
                } else {
                    self.logpanel.as_ref().and_then(|panel| panel.server_search().or(panel.filter())).cloned()
                };
                self.searching = None;
                self.log_period = dates;
                self.log_archive = None;
                self.log_view_limit = 0;
                // 清空旧范围显示并启动新代次；旧线程的缓存/最终结果不能回填。
                self.logpanel = Some(crate::tui::panels::log::LogPanel::new(Vec::new()));
                let path = self.log_path.as_ref().map(|path| short_rel(&path.to_string_lossy(), &self.root));
                if let Some(panel) = self.logpanel.as_mut() {
                    panel.set_path(path);
                    panel.set_dates(&self.log_period);
                    panel.set_server_search(search.clone());
                }
                self.log_error = None;
                let limit = if search.is_some() { self.log_search_page() } else { self.log_page() };
                self.spawn_log_load(search, limit, false);
            }
        }
    }

    /// 查询词只匹配本地摘要；下一批游标始终来自未过滤的历史范围。
    pub(super) fn spawn_log_load(&mut self, search: Option<String>, limit: usize, append: bool) {
        self.start_log_load(search, limit, append, false);
    }

    pub(super) fn cancel_log_read(&mut self) {
        if let Some(cancel) = self.log_cancel.take() {
            cancel.cancel();
        }
    }

    fn start_log_load(&mut self, search: Option<String>, limit: usize, append: bool, force: bool) {
        self.cancel_log_read();
        self.log_generation = self.log_generation.wrapping_add(1);
        self.log_details.reset(!append);
        let generation = self.log_generation;
        let cancel = CancelToken::default();
        self.log_cancel = Some(cancel.clone());
        let view_limit = if append {
            self.log_view_limit.saturating_add(limit)
        } else {
            limit
        };
        let request = load::Request {
            svn: self.svn.clone(),
            paths: self.log_paths(),
            previous: self.log_archive.clone(),
            search,
            dates: self.log_period.clone(),
            batch_size: limit,
            view_limit,
            append,
            force,
            cancel,
            cache_dir: crate::cache::cache_dir().map(|dir| dir.join("history")),
        };
        self.log_read_pending = true;
        self.busy = self.logpanel.is_none().then(|| "读取历史".into());
        let tx = self.tx.clone();
        spawn_background(
            tx.clone(),
            BgDone::HistoryLoaded(generation, Err(background_error())),
            move || {
                let result = load::run(request, |cached| {
                    let _ = tx.send(BgDone::HistoryLoaded(generation, Ok(cached)));
                });
                let _ = tx.send(BgDone::HistoryLoaded(generation, result));
            },
        );
    }

    pub(super) fn apply_history_loaded(&mut self, loaded: Loaded) {
        self.busy = None;
        self.log_read_pending = loaded.refreshing;
        self.log_view_limit = loaded.view_limit;
        let exhausted = loaded.archive.exhausted;
        self.log_archive = Some(loaded.archive);
        match self.logpanel.as_mut() {
            Some(panel) => panel.replace_entries(loaded.entries),
            None => self.logpanel = Some(crate::tui::panels::log::LogPanel::new(loaded.entries)),
        }
        let path = self
            .log_path
            .as_ref()
            .map(|path| short_rel(&path.to_string_lossy(), &self.root));
        if let Some(panel) = self.logpanel.as_mut() {
            panel.set_path(path);
            panel.set_dates(&self.log_period);
            // 历史读取线程已经完成本地匹配，此处只记录查询词用于高亮与继续搜索。
            panel.set_server_search(loaded.search);
            if self.searching == Some(super::SearchFor::Log) {
                panel.set_filter((!self.query.is_empty()).then(|| self.query.clone()));
            }
            panel.set_coverage(loaded.status, exhausted);
        }
        self.spawn_log_detail();
    }

    /// 查看某个历史版本改了什么（`svn diff -c REV`）。
    ///
    /// 用在日志面板里按 Enter：右侧已经能看到"改了哪些文件"（`-v` 摘要），
    /// 但要看**具体改了什么**得拉完整 diff。
    pub(super) fn open_rev_diff(&mut self, rev: u64) {
        self.cancel_log_read();
        self.log_generation = self.log_generation.wrapping_add(1);
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        let paths = self.log_paths();
        self.log_read_pending = true;
        self.busy = Some(format!("读取 r{} 的改动", rev));
        spawn_background(
            tx.clone(),
            BgDone::RevDiff(generation, rev, None, Err(background_error())),
            move || {
                let r = svn.rev_diff_paths(rev, &paths).map(|o| o.stdout);
                let _ = tx.send(BgDone::RevDiff(generation, rev, None, r));
            },
        );
    }

    pub(super) fn open_rev_path_diff(&mut self, rev: u64, path: crate::domain::LogPath) {
        self.cancel_log_read();
        self.log_generation = self.log_generation.wrapping_add(1);
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        let name = path.path.to_string();
        self.log_read_pending = true;
        self.busy = Some(format!("读取 r{rev} · {name} 的改动"));
        spawn_background(
            tx.clone(),
            BgDone::RevDiff(generation, rev, Some(name.clone()), Err(background_error())),
            move || {
                let result = svn.rev_path_diff(rev, &path).map(|out| out.stdout);
                let _ = tx.send(BgDone::RevDiff(generation, rev, Some(name), result));
            },
        );
    }

    pub(super) fn spawn_log_detail(&mut self) {
        let Some(rev) = self.logpanel.as_ref().and_then(|p| p.need_detail()) else {
            self.log_details.reset(false);
            return;
        };
        if let Some(paths) = self.log_details.cached(rev) {
            self.log_details.reset(false);
            if let Some(panel) = self.logpanel.as_mut() {
                panel.set_shared_detail(rev, paths);
            }
            return;
        }
        self.log_details
            .schedule(self.log_generation, rev, Instant::now());
    }

    pub(super) fn flush_log_detail(&mut self) {
        if self.mode != Mode::Log || (self.log_read_pending && self.logpanel.is_none()) {
            self.log_details.reset(false);
            return;
        }
        // 从 diff 返回或收到取消结果后，按当前选择恢复调度，无需再按一次方向键。
        self.spawn_log_detail();
        let Some((generation, rev, cancel)) = self.log_details.take_due(Instant::now()) else {
            return;
        };
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        spawn_background(
            tx.clone(),
            BgDone::LogDetail(generation, rev, Err(background_error())),
            move || {
                let paths = svn
                    .log_rev_cancellable(rev, &cancel)
                    .map(|entries| entries.into_iter().flat_map(|entry| entry.paths).collect());
                let _ = tx.send(BgDone::LogDetail(generation, rev, paths));
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date_app() -> (tempfile::TempDir, App) {
        let (dir, mut app) = super::super::refresh_tests::temporary_app();
        app.refresh_watch = None;
        app.mode = Mode::Log;
        app.log_path = Some(app.root.join("a.txt"));
        let mut panel = crate::tui::panels::log::LogPanel::new(vec![crate::domain::LogEntry {
            revision: 1, author: "reader".into(), date: "2026-03-01T00:00:00Z".into(), msg: "init".into(), paths: Vec::new(),
        }]);
        panel.set_path(Some("a.txt".into()));
        panel.set_server_search(Some("init".into()));
        app.logpanel = Some(panel);
        app.notice = None;
        app.notice_panel = None;
        (dir, app)
    }

    fn date_key(app: &mut App, code: crossterm::event::KeyCode) {
        app.handle_key(crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)).unwrap();
    }

    #[test]
    fn date_popup_cancels_draft_and_blocks_underlying_keys_and_paste() {
        use crossterm::event::KeyCode;
        let (_dir, mut app) = date_app();
        let generation = app.log_generation;
        date_key(&mut app, KeyCode::Char('t'));
        assert!(app.log_dates.is_some());
        app.handle_paste("2026-03-01".into());
        date_key(&mut app, KeyCode::Char('N'));
        date_key(&mut app, KeyCode::Char('/'));
        assert_eq!(app.log_generation, generation);
        assert!(app.searching.is_none());
        date_key(&mut app, KeyCode::Esc);
        assert!(app.log_dates.is_none());
        assert!(app.log_period.is_empty());
        assert_eq!(app.logpanel.as_ref().unwrap().server_search().map(String::as_str), Some("init"));
        assert_eq!(app.mode, Mode::Log);
    }

    #[test]
    fn date_button_preserves_a_keyword_draft_and_applies_it_with_dates() {
        use crossterm::event::KeyCode;
        let (_dir, mut app) = date_app();
        app.edit_search(crate::tui::search_bar::SearchTarget::History).unwrap();
        app.query = "draft keyword".into();
        app.dispatch_action(crate::tui::keymap::Action::HistoryDates).unwrap();
        assert_eq!(app.searching, Some(super::super::SearchFor::Log));
        date_key(&mut app, KeyCode::Esc);
        assert_eq!(app.query, "draft keyword");
        assert_eq!(app.searching, Some(super::super::SearchFor::Log));
        app.dispatch_action(crate::tui::keymap::Action::HistoryDates).unwrap();
        app.handle_paste("2030-03-01".into());
        date_key(&mut app, KeyCode::Tab);
        app.handle_paste("2030-03-02".into());
        date_key(&mut app, KeyCode::Enter);
        assert!(app.searching.is_none());
        assert_eq!(app.logpanel.as_ref().unwrap().server_search().map(String::as_str), Some("draft keyword"));
        app.close_log();
    }

    #[test]
    fn applying_dates_resets_cursor_preserves_scope_and_keyword_and_rejects_old_results() {
        use crossterm::event::KeyCode;
        let (_dir, mut app) = date_app();
        let old_generation = app.log_generation;
        let old_cancel = CancelToken::default();
        app.log_cancel = Some(old_cancel.clone());
        app.log_archive = Some(Arc::new(crate::history_cache::Archive::default()));
        app.log_view_limit = 500;
        date_key(&mut app, KeyCode::Char('t'));
        app.handle_paste("2030-03-01".into());
        date_key(&mut app, KeyCode::Tab);
        app.handle_paste("2030-03-02".into());
        date_key(&mut app, KeyCode::Enter);
        assert!(app.log_dates.is_none());
        assert!(old_cancel.is_cancelled());
        assert!(app.log_generation > old_generation);
        assert!(app.log_archive.is_none());
        assert_eq!(app.log_view_limit, 0, "应用时立即清空旧范围的展示游标");
        assert_eq!(app.log_period, crate::history_dates::DateRange::parse("2030-03-01", "2030-03-02").unwrap());
        assert_eq!(app.log_path, Some(app.root.join("a.txt")));
        assert_eq!(app.logpanel.as_ref().unwrap().server_search().map(String::as_str), Some("init"));
        let archive = Arc::new(crate::history_cache::Archive::default());
        app.tx.send(BgDone::HistoryLoaded(old_generation, Ok(Loaded {
            archive, entries: vec![], search: Some("stale".into()), view_limit: 999,
            status: "stale".into(), refreshing: false,
        }))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.log_read_pending && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.log_read_pending);
        assert_eq!(app.log_view_limit, app.log_search_page());
        assert_eq!(app.logpanel.as_ref().unwrap().server_search().map(String::as_str), Some("init"));
        assert_eq!(app.logpanel.as_ref().unwrap().len(), 0);
        let dates = app.log_period.clone();
        app.clear_search(crate::tui::search_bar::SearchTarget::History);
        assert_eq!(app.log_period, dates, "清空关键词保留日期");
        app.reload_log();
        assert_eq!(app.log_period, dates, "刷新保留日期");
        app.close_log();
        assert!(app.log_period.is_empty());
        assert!(app.log_dates.is_none());
    }

    #[test]
    fn rapid_navigation_only_requests_the_settled_revision() {
        let mut requests = DetailRequests::default();
        let now = Instant::now();
        for rev in 1..=100 {
            requests.schedule(1, rev, now + Duration::from_millis(rev));
            assert!(requests
                .take_due(now + Duration::from_millis(rev))
                .is_none());
        }
        assert!(requests
            .take_due(now + Duration::from_millis(249))
            .is_none());
        let (generation, rev, _) = requests.take_due(now + Duration::from_millis(250)).unwrap();
        assert_eq!((generation, rev), (1, 100));
    }

    #[test]
    fn cancellation_keeps_one_slot_until_the_worker_finishes() {
        let mut requests = DetailRequests::default();
        let now = Instant::now();
        requests.schedule(1, 10, now);
        let (_, _, cancel) = requests.take_due(now + DETAIL_DEBOUNCE).unwrap();
        requests.schedule(1, 10, now);
        assert!(!cancel.is_cancelled(), "同一请求不能重复发起或取消");
        requests.schedule(1, 9, now);
        assert!(cancel.is_cancelled());
        assert!(requests.take_due(now + DETAIL_DEBOUNCE).is_none());
        assert!(!requests.finish(1, 10), "取消的结果不能进入详情或缓存");
        assert_eq!(requests.take_due(now + DETAIL_DEBOUNCE).unwrap().1, 9);
        assert!(requests.finish(1, 9));
    }

    #[test]
    fn reset_rejects_old_results_without_releasing_a_new_worker() {
        let mut requests = DetailRequests::default();
        let now = Instant::now();
        requests.schedule(1, 10, now);
        requests.take_due(now + DETAIL_DEBOUNCE).unwrap();
        requests.reset(true);
        requests.schedule(2, 10, now);
        assert!(!requests.finish(1, 10));
        requests.take_due(now + DETAIL_DEBOUNCE).unwrap();
        assert!(!requests.finish(1, 10));
        assert!(requests.finish(2, 10));
    }

    #[test]
    fn detail_cache_shares_storage_evicts_lru_and_clears_on_reload() {
        let mut requests = DetailRequests::default();
        let paths = Arc::new(vec![LogPath::new('M', "/trunk/文件.sql")]);
        requests.remember(1, Arc::clone(&paths));
        for rev in 2..=DETAIL_CACHE_ENTRIES as u64 {
            requests.remember(rev, Arc::new(Vec::new()));
        }
        assert!(Arc::ptr_eq(&requests.cached(1).unwrap(), &paths));
        requests.remember(33, Arc::new(Vec::new()));
        assert!(requests.cached(2).is_none());
        assert!(requests.cached(1).is_some());
        requests.reset(false);
        assert!(requests.cached(1).is_some(), "追加下一页不应清空缓存");
        requests.reset(true);
        assert!(requests.cached(1).is_none());
        assert_eq!(requests.cache_bytes, 0);
    }

    #[test]
    fn large_details_are_not_retained_in_the_cache() {
        let mut requests = DetailRequests::default();
        let paths = Arc::new(vec![LogPath::new('M', "x".repeat(DETAIL_CACHE_BYTES + 1))]);
        requests.remember(1, paths);
        assert!(requests.cached(1).is_none());
        let paths = Arc::new(vec![LogPath::new('M', "x".repeat(DETAIL_CACHE_BYTES / 2))]);
        requests.remember(2, Arc::clone(&paths));
        requests.remember(3, paths);
        assert!(requests.cached(2).is_none());
        assert!(requests.cached(3).is_some());
        assert!(requests.cache_bytes <= DETAIL_CACHE_BYTES);
    }

    #[test]
    #[ignore = "真实工作副本的只读远端性能验证；需要 SVNUI_PERF_WC 与本轮证书授权"]
    fn real_history_navigation_performance() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let Some(root) = std::env::var_os("SVNUI_PERF_WC") else {
            eprintln!("SKIP manual working-copy benchmark: SVNUI_PERF_WC is unset");
            return;
        };
        let trust = std::env::var("SVNUI_PERF_TRUST_CERT").as_deref() == Ok("1");
        let svn =
            crate::svn::Svn::discover(std::path::Path::new(&root), Duration::from_secs(5), trust)
                .unwrap();
        let mut app = App::new(svn).unwrap();
        app.refresh_watch = None;
        app.preview_worker.cancel();
        let entries = app.svn.log_summary_page(100, &[], None, None).unwrap();
        assert!(entries.len() > 10);
        app.logpanel = Some(crate::tui::panels::log::LogPanel::new(entries));
        app.mode = Mode::Log;
        let start = Instant::now();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        for _ in 0..50 {
            app.handle_log_key(key(KeyCode::Down)).unwrap();
            app.handle_log_key(key(KeyCode::Up)).unwrap();
        }
        for _ in 0..10 {
            app.handle_log_key(key(KeyCode::Down)).unwrap();
        }
        let navigation_us = start.elapsed().as_micros();
        assert_eq!(app.log_details.started, 0, "快速输入不能启动中间版本请求");
        let start = Instant::now();
        let deadline = start + Duration::from_secs(35);
        while app.logpanel.as_ref().unwrap().need_detail().is_some() && Instant::now() < deadline {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        let settle_ms = start.elapsed().as_millis();
        let rev = app.logpanel.as_ref().unwrap().selected_rev().unwrap();
        assert!(
            app.log_details.cached(rev).is_some(),
            "必须得到可缓存的真实详情，不能把错误当作测量成功"
        );
        assert_eq!(app.log_details.started, 1);
        app.handle_log_key(key(KeyCode::Down)).unwrap();
        let start = Instant::now();
        app.handle_log_key(key(KeyCode::Up)).unwrap();
        let cached_return_us = start.elapsed().as_micros();
        assert!(app.logpanel.as_ref().unwrap().need_detail().is_none());
        assert_eq!(app.log_details.started, 1);
        app.close_log();
        eprintln!("real_history_navigation rapid_keys=110 navigation_us={navigation_us} detail_queries=1 settled_detail_ms={settle_ms} cached_return_us={cached_return_us}");
    }

    #[test]
    #[ignore = "读取 SVNUI_PERF_WC 工作副本，不写文件；历史数据使用明确的合成样本"]
    fn working_copy_render_performance() {
        use ratatui::{backend::TestBackend, Terminal};
        let Some(root) = std::env::var_os("SVNUI_PERF_WC") else {
            eprintln!("SKIP manual working-copy benchmark: SVNUI_PERF_WC is unset");
            return;
        };
        let svn =
            crate::svn::Svn::discover(std::path::Path::new(&root), Duration::from_secs(5), false)
                .unwrap();
        let start = Instant::now();
        let mut app = App::new(svn).unwrap();
        let startup_ms = start.elapsed().as_millis();
        app.refresh_watch = None;
        app.preview_worker.cancel();
        app.tree
            .switch_mode(super::super::TreeMode::All, &app.items, &app.root);
        app.tree.ensure_loaded(6, 15_000);
        let mut terminal = Terminal::new(TestBackend::new(240, 60)).unwrap();
        let iterations = 100;
        let start = Instant::now();
        for _ in 0..iterations {
            terminal.draw(|f| app.render(f, f.area())).unwrap();
        }
        let browse_us = start.elapsed().as_micros() / iterations;
        app.mode = Mode::Log;
        app.logpanel = Some(crate::tui::panels::log::LogPanel::new(
            (1..=100)
                .rev()
                .map(|revision| crate::domain::LogEntry {
                    revision,
                    author: "性能样本".into(),
                    date: "2026-12-01".into(),
                    msg: "合成历史，只测实际工作副本背景绘制开销".into(),
                    paths: Vec::new(),
                })
                .collect(),
        ));
        terminal.draw(|f| app.render(f, f.area())).unwrap();
        let start = Instant::now();
        for _ in 0..iterations {
            terminal.draw(|f| app.render(f, f.area())).unwrap();
        }
        eprintln!("working_copy_perf startup_ms={startup_ms} browse_us={browse_us} history_us={} synthetic_history_entries=100", start.elapsed().as_micros()/iterations);
    }
}
