//! 历史读取在后台完成：先发布缓存，再更新连续范围；关键词只在摘要中匹配。

use std::sync::Arc;

use crate::{
    domain::{Error, LogEntry, Result},
    history_cache::{Archive, HistoryCache},
    history_dates::DateRange,
    svn::{command::CancelToken, Svn},
};

pub(in super::super) struct Loaded {
    pub archive: Arc<Archive>,
    pub entries: Vec<LogEntry>,
    pub search: Option<String>,
    pub view_limit: usize,
    pub status: String,
    pub refreshing: bool,
}

pub(super) struct Request {
    pub svn: Svn,
    pub paths: Vec<std::path::PathBuf>,
    pub previous: Option<Arc<Archive>>,
    pub search: Option<String>,
    pub dates: DateRange,
    pub batch_size: usize,
    pub view_limit: usize,
    pub append: bool,
    pub force: bool,
    pub cancel: CancelToken,
    pub cache_dir: Option<std::path::PathBuf>,
}

impl Loaded {
    fn new(
        archive: Arc<Archive>,
        request: &Request,
        refreshing: bool,
        warning: Option<&str>,
    ) -> Self {
        let selected = archive.select_in(
            request.search.as_deref(),
            request.view_limit,
            &request.dates,
        );
        let entries = selected.entries;
        let matched = selected.total;
        let range = match (archive.newest(), archive.oldest()) {
            (Some(newest), Some(oldest)) => format!("r{newest}–r{oldest}"),
            _ => "空范围".into(),
        };
        let extent = if archive.exhausted {
            if request.dates.start.is_some() {
                "已到所选日期范围起点"
            } else {
                "已到该路径历史起点"
            }
        } else {
            "N 继续更早"
        };
        let mut status = if request.search.is_some() || !request.dates.is_empty() {
            format!(
                "已检查 {} 条 · {range} · 匹配 {matched} 条 · {extent}",
                archive.entries.len()
            )
        } else {
            format!("已缓存 {} 条 · {range} · {extent}", archive.entries.len())
        };
        if refreshing {
            status.push_str(" · 后台读取中");
        }
        if let Some(warning) = warning {
            status.push_str(&format!(" · {warning}"));
        }
        Self {
            archive,
            entries,
            search: request.search.clone(),
            view_limit: request.view_limit,
            status,
            refreshing,
        }
    }
}

pub(super) fn run(request: Request, mut cached: impl FnMut(Loaded)) -> Result<Loaded> {
    let check_cancel = || {
        if request.cancel.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    };
    check_cancel()?;
    let scope = request.paths.first().unwrap_or(&request.svn.root);
    let cache = request
        .svn
        .history_info(&request.paths, &request.cancel)
        .ok()
        .and_then(|info| {
            request.cache_dir.as_ref().map(|dir| {
                if request.dates.is_empty() {
                    HistoryCache::in_dir(dir, &request.svn.root, scope, &info)
                } else {
                    HistoryCache::for_dates(dir, &request.svn.root, scope, &info, &request.dates)
                }
            })
        });
    let mut warning = cache.is_none().then_some("本地缓存不可用");
    let previous = if request.force {
        None
    } else if let Some(previous) = &request.previous {
        Some(Arc::clone(previous))
    } else {
        match cache.as_ref().map(HistoryCache::load) {
            Some(Ok(Some(archive))) => Some(Arc::new(archive)),
            Some(Err(_)) => {
                warning = Some("缓存无效，已重新读取");
                None
            }
            _ => None,
        }
    };
    check_cancel()?;
    if let Some(previous) = &previous {
        cached(Loaded::new(Arc::clone(previous), &request, true, warning));
    }
    let mut archive = previous.unwrap_or_default();
    let extend_older = request.append || request.search.is_some();
    let enough_cached = archive.has_matches_in(
        request.search.as_deref(),
        request.view_limit,
        &request.dates,
    );
    if extend_older && (archive.exhausted || enough_cached) {
        return Ok(Loaded::new(archive, &request, false, warning));
    }
    let (upper, lower) = request.dates.revision_bounds();
    let entries = request.svn.log_summary_range(
        request.batch_size,
        &request.paths,
        if extend_older { archive.oldest() } else { None },
        if extend_older { None } else { archive.newest() },
        Some((&upper, &lower)),
        &request.cancel,
    )?;
    check_cancel()?;
    // HEAD 未变化时复用原摘要，不复制全部正文，也不重写同一份磁盘缓存。
    let changed = !entries.is_empty() || extend_older || archive.entries.is_empty();
    if changed {
        let reached_start = entries
            .iter()
            .any(|entry| request.dates.reached_start(&entry.date));
        if extend_older {
            Arc::make_mut(&mut archive).append(entries, request.batch_size);
        } else {
            Arc::make_mut(&mut archive).refresh(entries, request.batch_size);
        }
        if reached_start {
            Arc::make_mut(&mut archive).exhausted = true;
        }
        if let Some(cache) = cache {
            if cache.store(&archive).is_err() {
                warning = Some("缓存写入失败");
            }
        }
    }
    check_cancel()?;
    Ok(Loaded::new(archive, &request, false, warning))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, process::Command, time::Duration};

    fn command(args: &[&str], cwd: &Path) {
        let output = Command::new("svn")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fixture() -> (tempfile::TempDir, Svn) {
        let dir = tempfile::tempdir().unwrap();
        assert!(Command::new("svnadmin")
            .args(["create", "repo"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success());
        command(
            &[
                "checkout",
                &format!("file://{}/repo", dir.path().display()),
                "wc",
            ],
            dir.path(),
        );
        let wc = dir.path().join("wc");
        for revision in 1..=5 {
            std::fs::write(wc.join("f.txt"), format!("revision {revision}\n")).unwrap();
            if revision == 1 {
                command(&["add", "f.txt"], &wc);
            }
            let message = if revision == 1 {
                "NEEDLE 中文"
            } else {
                "other"
            };
            command(&["commit", "-m", message], &wc);
        }
        let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
        (dir, svn)
    }

    fn request(
        svn: &Svn,
        dir: &Path,
        previous: Option<Arc<Archive>>,
        search: Option<&str>,
        append: bool,
    ) -> Request {
        Request {
            svn: svn.clone(),
            paths: Vec::new(),
            previous,
            search: search.map(str::to_owned),
            dates: DateRange::default(),
            batch_size: 2,
            view_limit: 10,
            append,
            force: false,
            cancel: CancelToken::default(),
            cache_dir: Some(dir.join("cache")),
        }
    }

    fn dated_fixture() -> (tempfile::TempDir, Svn, DateRange) {
        use time::{format_description::well_known::Rfc3339, Duration as TimeDuration};
        let (dir, svn) = fixture();
        let dates = DateRange::parse("2026-03-01", "2026-03-02").unwrap();
        let (upper, lower) = dates.revision_bounds();
        let instant = |bound: &str| {
            OffsetDateTime::parse(bound.trim_matches(['{', '}']), &Rfc3339).unwrap()
                + TimeDuration::microseconds(1)
        };
        use time::OffsetDateTime;
        let start = instant(&lower);
        let end = instant(&upper);
        let stamps = [
            start - TimeDuration::days(2),
            start - TimeDuration::microseconds(1),
            start,
            start + TimeDuration::hours(12),
            end - TimeDuration::microseconds(1),
            end,
        ];
        for (revision, stamp) in stamps.into_iter().enumerate() {
            let text = format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
                stamp.year(),
                u8::from(stamp.month()),
                stamp.day(),
                stamp.hour(),
                stamp.minute(),
                stamp.second(),
                stamp.microsecond()
            );
            let file = dir.path().join("date.txt");
            std::fs::write(&file, text).unwrap();
            let output = Command::new("svnadmin")
                .args([
                    "setrevprop",
                    "repo",
                    "-r",
                    &revision.to_string(),
                    "svn:date",
                    "date.txt",
                ])
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        (dir, svn, dates)
    }

    #[test]
    fn real_date_range_pages_include_both_days_without_crossing_the_lower_bound() {
        let (dir, svn, dates) = dated_fixture();
        let mut req = request(&svn, dir.path(), None, None, false);
        req.dates = dates.clone();
        let first = run(req, |_| {}).unwrap();
        assert_eq!(
            first
                .entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            vec![4, 3]
        );
        assert!(!first.archive.exhausted);
        let mut req = request(&svn, dir.path(), Some(first.archive), None, true);
        req.dates = dates.clone();
        let next = run(req, |_| {}).unwrap();
        assert_eq!(
            next.entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            vec![4, 3, 2]
        );
        assert_eq!(
            next.archive.oldest(),
            Some(1),
            "保留下界锚点推进游标，但不能显示范围外提交"
        );
        assert!(next.archive.exhausted);
        assert!(next.status.contains("已到所选日期范围起点"));
        let mut req = request(&svn, dir.path(), Some(next.archive), Some("needle"), true);
        req.dates = dates;
        let done = run(req, |_| {}).unwrap();
        assert!(
            done.entries.is_empty(),
            "r1 在日期范围之外，关键词也不能把它带回来"
        );
        assert!(done.archive.exhausted);
    }

    #[test]
    fn real_date_only_search_supports_open_ends_empty_future_and_cached_refresh() {
        let (dir, svn, _) = dated_fixture();
        for (start, end, revisions) in [
            ("", "2026-03-02", vec![4, 3, 2, 1]),
            ("2026-03-01", "", vec![5, 4, 3, 2]),
            ("2030-01-01", "", vec![]),
            ("", "2000-01-01", vec![]),
        ] {
            let mut req = request(&svn, dir.path(), None, None, false);
            req.dates = DateRange::parse(start, end).unwrap();
            req.batch_size = 10;
            let first = run(req, |_| {}).unwrap();
            assert_eq!(
                first
                    .entries
                    .iter()
                    .map(|entry| entry.revision)
                    .collect::<Vec<_>>(),
                revisions,
                "{start} {end}"
            );
            assert!(first.archive.exhausted);
            let mut req = request(&svn, dir.path(), None, None, false);
            req.dates = DateRange::parse(start, end).unwrap();
            req.batch_size = 10;
            let mut cached = false;
            let refreshed = run(req, |_| cached = true).unwrap();
            assert!(cached);
            assert_eq!(
                refreshed
                    .entries
                    .iter()
                    .map(|entry| entry.revision)
                    .collect::<Vec<_>>(),
                revisions
            );
        }
    }

    #[test]
    fn real_date_caches_are_isolated_from_unrestricted_history_and_from_other_dates() {
        let (dir, svn, dates) = dated_fixture();
        let all = run(request(&svn, dir.path(), None, None, false), |_| {}).unwrap();
        assert_eq!(all.entries[0].revision, 5);
        let mut req = request(&svn, dir.path(), None, Some("other"), false);
        req.dates = dates;
        req.batch_size = 10;
        let bounded = run(req, |_| panic!("新日期范围不能命中不限日期缓存")).unwrap();
        assert_eq!(
            bounded
                .entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            vec![4, 3, 2]
        );
        let mut req = request(&svn, dir.path(), None, None, false);
        req.dates = DateRange::parse("2026-03-01", "2026-03-01").unwrap();
        run(req, |_| panic!("不同日期不能共用范围缓存")).unwrap();
        let mut old_cache = Vec::new();
        run(request(&svn, dir.path(), None, None, false), |loaded| {
            old_cache = loaded.entries.iter().map(|entry| entry.revision).collect();
        })
        .unwrap();
        assert_eq!(old_cache, vec![5, 4], "清空日期后继续使用原缓存");
    }

    #[test]
    fn real_search_reaches_an_older_match_after_multiple_empty_batches() {
        let (dir, svn) = fixture();
        let first = run(
            request(&svn, dir.path(), None, Some("needle"), false),
            |_| {},
        )
        .unwrap();
        assert!(first.entries.is_empty());
        assert_eq!(first.archive.oldest(), Some(4));
        assert!(first.status.contains("已检查 2 条"));
        let next = run(
            request(&svn, dir.path(), Some(first.archive), Some("needle"), true),
            |_| {},
        )
        .unwrap();
        assert!(next.entries.is_empty());
        assert_eq!(next.archive.oldest(), Some(2));
        let last = run(
            request(&svn, dir.path(), Some(next.archive), Some("needle"), true),
            |_| {},
        )
        .unwrap();
        assert_eq!(
            last.entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert!(last.archive.exhausted);
        assert!(last.status.contains("已检查 5 条"));
    }

    #[test]
    fn a_fresh_reader_publishes_disk_cache_before_refresh_and_keeps_unchanged_head() {
        let (dir, svn) = fixture();
        run(request(&svn, dir.path(), None, None, false), |_| {}).unwrap();
        let cache_path = dir
            .path()
            .join("cache")
            .join(format!("{}.json", crate::cache::hash_path(&svn.root)));
        let old_time = std::time::UNIX_EPOCH + Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&cache_path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old_time))
            .unwrap();
        let mut cached = Vec::new();
        let loaded = run(request(&svn, dir.path(), None, None, false), |loaded| {
            assert!(loaded.refreshing);
            cached = loaded.entries.iter().map(|entry| entry.revision).collect();
        })
        .unwrap();
        assert_eq!(cached, vec![5, 4]);
        assert_eq!(
            loaded
                .entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            cached
        );
        assert!(!loaded.refreshing);
        assert_eq!(
            std::fs::metadata(&cache_path).unwrap().modified().unwrap(),
            old_time,
            "HEAD 未变化时不应重写磁盘缓存"
        );
        std::fs::write(svn.root.join("f.txt"), "new revision\n").unwrap();
        command(&["commit", "-m", "new"], &svn.root);
        let loaded = run(request(&svn, dir.path(), None, None, false), |_| {}).unwrap();
        assert_eq!(
            loaded
                .entries
                .iter()
                .map(|entry| entry.revision)
                .collect::<Vec<_>>(),
            vec![6, 5, 4]
        );
    }

    #[test]
    fn cancellation_after_cache_delivery_leaves_the_cache_usable() {
        let (dir, svn) = fixture();
        run(request(&svn, dir.path(), None, None, false), |_| {}).unwrap();
        let request = request(&svn, dir.path(), None, None, false);
        let cancel = request.cancel.clone();
        let result = run(request, |_| cancel.cancel());
        assert!(matches!(result, Err(Error::Cancelled)));
        let mut had_cache = false;
        run(self::request(&svn, dir.path(), None, None, false), |_| {
            had_cache = true
        })
        .unwrap();
        assert!(had_cache);
    }

    #[test]
    fn force_refresh_replaces_changed_messages_and_offline_failure_keeps_cached_view() {
        let (dir, svn) = fixture();
        let first = run(request(&svn, dir.path(), None, None, false), |_| {}).unwrap();
        let mut stale = first.archive.as_ref().clone();
        stale.entries[0].msg = "stale message".into();
        let mut force = request(&svn, dir.path(), Some(Arc::new(stale)), None, false);
        force.force = true;
        let loaded = run(force, |_| panic!("R 不应先发布旧缓存")).unwrap();
        assert_eq!(loaded.entries[0].msg, "other");
        std::fs::rename(dir.path().join("repo"), dir.path().join("repo-offline")).unwrap();
        let mut cached = false;
        let result = run(request(&svn, dir.path(), None, None, false), |_| {
            cached = true
        });
        assert!(cached);
        assert!(result.is_err());
    }
}
