//! 历史记录的后台加载；状态与结果路由仍由 App 持有。

use std::path::PathBuf;

use super::{background_error, short_rel, spawn_background, App, BgDone, Mode, Notice};

impl App {
    /// 首次打开历史时加载多少条。
    ///
    /// 100 而不是 200：svn log 是**联网**操作，每多一条都要等服务器。
    /// 首屏 100 条足够翻找，更早的靠搜索（服务端 `--search`）定位。
    /// 每次加载多少条提交。来自配置 `log.page_size`（默认 100）。
    ///
    /// `svn log` 是联网操作：拉太多要等服务器，拉太少要反复翻页。
    /// 上下限卡在 10..=2000 —— 配置写错也不至于一次拉十万条。
    pub(super) fn log_page(&self) -> usize {
        self.cfg.log.page_size.clamp(10, 2000)
    }

    pub(super) fn open_log(&mut self) {
        self.log_path = None;
        self.logpanel = None;
        self.mode = Mode::Log;
        self.reload_log();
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
        self.mode = Mode::Log;
        self.reload_log();
    }

    pub(super) fn log_paths(&self) -> Vec<PathBuf> {
        self.log_path.iter().cloned().collect()
    }

    pub(super) fn log_scope_label(&self) -> String {
        self.log_path.as_ref()
            .map(|path| short_rel(&path.to_string_lossy(), &self.root))
            .unwrap_or_else(|| "整个工作副本".into())
    }

    pub(super) fn reload_log(&mut self) {
        self.log_error = None;
        self.spawn_log_load(None, self.log_page(), false);
    }

    pub(super) fn close_log(&mut self) {
        // 后台读取可以迟到；关闭时使旧结果失效，避免重新弹出旧路径。
        self.log_generation = self.log_generation.wrapping_add(1);
        self.logpanel = None;
        self.log_path = None;
        self.log_error = None;
        if self.log_read_pending {
            self.busy = None;
            self.log_read_pending = false;
        }
        self.mode = Mode::Browse;
    }

    /// 拉日志。`search` 非空时走服务端 `--search`。
    ///
    /// `append`：是否把结果追加到现有列表（搜索是替换，不是追加）。
    pub(super) fn spawn_log_load(&mut self, search: Option<String>, limit: usize, append: bool) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        self.log_generation = self.log_generation.wrapping_add(1);
        let generation = self.log_generation;
        let paths = self.log_paths();
        self.log_read_pending = true;
        // 版本不够就退回本地过滤：旧 svn 不认识 --search，
        // 直接传会报错。这种情况下至少还能搜已加载的 100 条。
        let use_search = search.is_some() && svn.supports_log_search();
        self.busy = Some(match (&search, use_search) {
            (Some(kw), true) => format!("搜索“{}”…", kw),
            (Some(_), false) => "搜索（本地）…".into(),
            (None, _) => "读取历史".into(),
        });
        spawn_background(tx.clone(), BgDone::LogLoad(generation, Err(background_error()), search.clone(), append), move || {
            let r = if use_search {
                svn.log_search(limit, &paths, search.as_deref())
            } else {
                svn.log(limit, &paths)
            };
            let _ = tx.send(BgDone::LogLoad(generation, r, search.clone(), append));
        });
    }

    /// 查看某个历史版本改了什么（`svn diff -c REV`）。
    ///
    /// 用在日志面板里按 Enter：右侧已经能看到"改了哪些文件"（`-v` 摘要），
    /// 但要看**具体改了什么**得拉完整 diff。
    pub(super) fn open_rev_diff(&mut self, rev: u64) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        let paths = self.log_paths();
        self.log_read_pending = true;
        self.busy = Some(format!("读取 r{} 的改动", rev));
        spawn_background(tx.clone(), BgDone::RevDiff(generation, rev, None, Err(background_error())), move || {
            let r = svn.rev_diff_paths(rev, &paths).map(|o| o.stdout);
            let _ = tx.send(BgDone::RevDiff(generation, rev, None, r));
        });
    }

    pub(super) fn open_rev_path_diff(&mut self, rev: u64, path: crate::domain::LogPath) {
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        let name = path.path.to_string();
        self.log_read_pending = true;
        self.busy = Some(format!("读取 r{rev} · {name} 的改动"));
        spawn_background(tx.clone(), BgDone::RevDiff(generation, rev, Some(name.clone()), Err(background_error())), move || {
            let result = svn.rev_path_diff(rev, &path).map(|out| out.stdout);
            let _ = tx.send(BgDone::RevDiff(generation, rev, Some(name), result));
        });
    }

    pub(super) fn spawn_log_detail(&mut self) {
        let Some(rev) = self.logpanel.as_ref().and_then(|p| p.need_detail()) else {
            return;
        };
        let svn = self.svn.clone();
        let tx = self.tx.clone();
        let generation = self.log_generation;
        spawn_background(tx.clone(), BgDone::LogDetail(generation, rev, Err(background_error())), move || {
            let paths = svn.log_rev(&rev.to_string(), true)
                .map(|entries| entries.into_iter().flat_map(|entry| entry.paths).collect());
            let _ = tx.send(BgDone::LogDetail(generation, rev, paths));
        });
    }
}
