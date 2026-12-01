//! 提交历史摘要缓存。范围必须连续；关键词匹配不参与扫描游标计算。

use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    domain::{LogEntry, RepoInfo},
    history_dates::DateRange,
};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;

pub(crate) struct Selection {
    pub entries: Vec<LogEntry>,
    pub total: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Archive {
    pub entries: Vec<LogEntry>,
    /// 只有服务器确实返回不足一批时，才能断言该路径没有更早记录。
    pub exhausted: bool,
}

impl Archive {
    pub fn newest(&self) -> Option<u64> {
        self.entries.first().map(|entry| entry.revision)
    }

    pub fn oldest(&self) -> Option<u64> {
        self.entries.last().map(|entry| entry.revision)
    }

    pub fn append(&mut self, mut entries: Vec<LogEntry>, limit: usize) {
        self.exhausted = entries.len() < limit;
        for entry in &mut entries {
            entry.paths.clear();
        }
        self.entries.extend(entries);
        self.entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.revision));
        self.entries.dedup_by_key(|entry| entry.revision);
    }

    /// 增量查询覆盖旧缓存顶端才可合并；新提交超过一批时重新建立连续范围，
    /// 避免跨越未下载的缺口却声称已经搜索过该段历史。
    pub fn refresh(&mut self, entries: Vec<LogEntry>, limit: usize) {
        if self.entries.is_empty() || entries.len() >= limit {
            *self = Self::default();
            self.append(entries, limit);
        } else {
            let exhausted = self.exhausted;
            self.append(entries, limit);
            self.exhausted = exhausted;
        }
    }

    fn matching_entries(&self, query: Option<&str>) -> impl Iterator<Item = &LogEntry> {
        let query = query.map(str::to_lowercase);
        self.entries
            .iter()
            .filter(move |entry| query.as_deref().is_none_or(|query| matches(entry, query)))
    }

    /// 匹配数覆盖全部已缓存范围，正文只复制当前展示额度。
    pub fn select(&self, query: Option<&str>, limit: usize) -> Selection {
        if query.is_none() {
            return Selection {
                entries: self.entries.iter().take(limit).cloned().collect(),
                total: self.entries.len(),
            };
        }
        let mut selected = Selection {
            entries: Vec::new(),
            total: 0,
        };
        for entry in self.matching_entries(query) {
            selected.total += 1;
            if selected.entries.len() < limit {
                selected.entries.push(entry.clone());
            }
        }
        selected
    }

    pub fn select_in(&self, query: Option<&str>, limit: usize, dates: &DateRange) -> Selection {
        if dates.is_empty() {
            return self.select(query, limit);
        }
        let mut selection = Selection {
            entries: Vec::new(),
            total: 0,
        };
        for entry in self
            .matching_entries(query)
            .filter(|entry| dates.contains(&entry.date))
        {
            selection.total += 1;
            if selection.entries.len() < limit {
                selection.entries.push(entry.clone());
            }
        }
        selection
    }

    pub fn has_matches_in(&self, query: Option<&str>, at_least: usize, dates: &DateRange) -> bool {
        if dates.is_empty() {
            return self.has_matches(query, at_least);
        }
        at_least == 0
            || self
                .matching_entries(query)
                .filter(|entry| dates.contains(&entry.date))
                .nth(at_least - 1)
                .is_some()
    }

    pub fn has_matches(&self, query: Option<&str>, at_least: usize) -> bool {
        if query.is_none() {
            return self.entries.len() >= at_least;
        }
        at_least == 0 || self.matching_entries(query).nth(at_least - 1).is_some()
    }
}

fn matches(entry: &LogEntry, query: &str) -> bool {
    entry.msg.to_lowercase().contains(query)
        || entry.author.to_lowercase().contains(query)
        || entry.revision.to_string().contains(query)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    root: PathBuf,
    scope: PathBuf,
    url_fingerprint: String,
    uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u32,
    identity: Identity,
    archive: Archive,
}

pub(crate) struct HistoryCache {
    path: PathBuf,
    identity: Identity,
}

impl HistoryCache {
    pub fn in_dir(dir: &Path, root: &Path, scope: &Path, info: &RepoInfo) -> Self {
        Self::for_dates(dir, root, scope, info, &DateRange::default())
    }

    pub fn for_dates(
        dir: &Path,
        root: &Path,
        scope: &Path,
        info: &RepoInfo,
        dates: &DateRange,
    ) -> Self {
        let period = dates.cache_key();
        let suffix = period
            .as_ref()
            .map(|key| format!("-{}", crate::cache::hash_path(Path::new(key))))
            .unwrap_or_default();
        Self {
            // 不限日期沿用旧文件名和 identity，已有缓存无需重新下载。
            path: dir.join(format!("{}{suffix}.json", crate::cache::hash_path(scope))),
            identity: Identity {
                root: root.to_owned(),
                scope: scope.to_owned(),
                url_fingerprint: crate::cache::hash_path(Path::new(&info.url)),
                uuid: info.uuid.clone(),
                period,
            },
        }
    }

    pub fn load(&self) -> io::Result<Option<Archive>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("历史缓存超过大小上限"));
        }
        let doc: Document =
            serde_json::from_slice(&bytes).map_err(|_| io::Error::other("历史缓存格式无效"))?;
        if doc.version != VERSION || doc.identity != self.identity {
            return Ok(None);
        }
        if doc.archive.entries.len() > MAX_ENTRIES
            || doc
                .archive
                .entries
                .windows(2)
                .any(|pair| pair[0].revision <= pair[1].revision)
            || doc
                .archive
                .entries
                .iter()
                .any(|entry| entry.revision == 0 || !entry.paths.is_empty())
        {
            return Err(io::Error::other("历史缓存范围或摘要无效"));
        }
        Ok(Some(doc.archive))
    }

    pub fn store(&self, archive: &Archive) -> io::Result<()> {
        let mut archive = archive.clone();
        if archive.entries.len() > MAX_ENTRIES {
            archive.entries.truncate(MAX_ENTRIES);
            archive.exhausted = false;
        }
        let mut doc = Document {
            version: VERSION,
            identity: self.identity.clone(),
            archive,
        };
        let bytes = loop {
            let bytes = serde_json::to_vec(&doc).map_err(io::Error::other)?;
            if bytes.len() as u64 <= MAX_BYTES {
                break bytes;
            }
            if doc.archive.entries.len() <= 1 {
                return Err(io::Error::other("单条历史摘要超过缓存上限"));
            }
            // 保留从最新版本开始的连续前缀，裁剪后不能再标成完整历史。
            doc.archive.entries.truncate(doc.archive.entries.len() / 2);
            doc.archive.exhausted = false;
        };
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("历史缓存目录无效"))?;
        std::fs::create_dir_all(parent)?;
        // NamedTempFile 在 Unix 上使用 0600；同目录原子替换避免中断留下半份 JSON。
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_data()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(revision: u64, message: &str) -> LogEntry {
        LogEntry {
            revision,
            author: "Reader".into(),
            date: "2026-12-01".into(),
            msg: message.into(),
            paths: Vec::new(),
        }
    }

    fn info() -> RepoInfo {
        RepoInfo {
            root: "/wc".into(),
            url: "https://host/repo/trunk".into(),
            relative_url: None,
            revision: 9,
            repository_root: None,
            uuid: Some("repository-a".into()),
        }
    }

    #[test]
    fn selection_counts_the_whole_cache_but_returns_only_the_requested_page() {
        let archive = Archive {
            entries: (1..=10_000)
                .rev()
                .map(|rev| entry(rev, "COMMON 中文"))
                .collect(),
            exhausted: false,
        };
        let selected = archive.select(Some("common"), 50);
        assert_eq!(selected.total, 10_000);
        assert_eq!(selected.entries.len(), 50);
        assert_eq!(selected.entries[0].revision, 10_000);
        assert_eq!(selected.entries[49].revision, 9951);
        assert!(archive.has_matches(Some("common"), 10_000));
        assert!(!archive.has_matches(Some("missing"), 1));
        assert_eq!(archive.select(None, 0).total, 10_000);
        assert!(archive.select(None, 0).entries.is_empty());
    }

    #[test]
    #[ignore = "本地合成数据性能对照，不访问工作副本或远端"]
    fn cached_page_selection_performance() {
        use std::{hint::black_box, time::Instant};
        let archive = Archive {
            entries: (1..=10_000)
                .rev()
                .map(|rev| entry(rev, &"x".repeat(512)))
                .collect(),
            exhausted: false,
        };
        let iterations = 100;
        let start = Instant::now();
        for _ in 0..iterations {
            let mut all = archive.entries.clone();
            all.truncate(50);
            black_box(all);
        }
        let old_us = start.elapsed().as_micros() / iterations;
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(archive.select(None, 50));
        }
        eprintln!("cached_page_perf cached_entries=10000 shown=50 old_copy_all_us={old_us} selected_page_us={}",start.elapsed().as_micros()/iterations);
    }

    #[test]
    fn empty_match_batches_advance_the_unfiltered_cursor() {
        let mut archive = Archive::default();
        archive.append(vec![entry(9, "other"), entry(7, "other")], 2);
        assert!(archive.select(Some("needle"), 50).entries.is_empty());
        assert_eq!(archive.oldest(), Some(7));
        archive.append(vec![entry(5, "other"), entry(3, "other")], 2);
        assert_eq!(archive.oldest(), Some(3));
        archive.append(vec![entry(1, "NEEDLE 中文")], 2);
        assert_eq!(archive.select(Some("needle"), 50).entries[0].revision, 1);
        assert!(archive.exhausted);
        assert_eq!(archive.select(Some("reader"), 50).total, 5);
        assert_eq!(archive.select(Some("7"), 50).entries[0].revision, 7);
    }

    #[test]
    fn refresh_merges_only_when_the_new_range_reaches_the_cache() {
        let original = Archive {
            entries: vec![entry(5, "old"), entry(4, "old")],
            exhausted: true,
        };
        let mut archive = original.clone();
        archive.refresh(vec![entry(6, "new")], 2);
        assert_eq!(
            archive
                .entries
                .iter()
                .map(|e| e.revision)
                .collect::<Vec<_>>(),
            vec![6, 5, 4]
        );
        assert!(archive.exhausted);
        let mut archive = original;
        archive.refresh(vec![entry(8, "new"), entry(7, "new")], 2);
        assert_eq!(
            archive
                .entries
                .iter()
                .map(|e| e.revision)
                .collect::<Vec<_>>(),
            vec![8, 7]
        );
        assert!(
            !archive.exhausted,
            "r6 缺口尚未下载，不能合并 r5 以下的旧范围"
        );
    }

    #[test]
    fn cache_roundtrip_is_scoped_and_has_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let info = info();
        let cache = HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc/a"), &info);
        let archive = Archive {
            entries: vec![entry(9, "private message")],
            exhausted: true,
        };
        cache.store(&archive).unwrap();
        assert_eq!(cache.load().unwrap().unwrap().entries, archive.entries);
        let other = HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc/b"), &info);
        assert!(other.load().unwrap().is_none());
        let mut changed = info;
        changed.uuid = Some("repository-b".into());
        let other =
            HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc/a"), &changed);
        assert!(other.load().unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&cache.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        changed.url = "https://user:private-password@host/repo/branch".into();
        let cache =
            HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc/a"), &changed);
        cache.store(&archive).unwrap();
        assert!(!std::fs::read_to_string(&cache.path)
            .unwrap()
            .contains("private-password"));
    }

    #[test]
    fn corrupt_or_oversized_cache_is_rejected_without_removing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let cache = HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc"), &info());
        std::fs::write(&cache.path, b"{half-json").unwrap();
        assert!(cache.load().is_err());
        assert!(cache.path.exists());
        File::create(&cache.path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(cache.load().is_err());
    }

    #[test]
    fn bounded_cache_retains_a_contiguous_prefix_and_does_not_claim_completion() {
        let dir = tempfile::tempdir().unwrap();
        let cache = HistoryCache::in_dir(dir.path(), Path::new("/wc"), Path::new("/wc"), &info());
        let archive = Archive {
            entries: (1..=MAX_ENTRIES as u64 + 1)
                .rev()
                .map(|rev| entry(rev, "message"))
                .collect(),
            exhausted: true,
        };
        cache.store(&archive).unwrap();
        let cached = cache.load().unwrap().unwrap();
        assert_eq!(cached.entries.len(), MAX_ENTRIES);
        assert_eq!(cached.newest(), archive.newest());
        assert!(!cached.exhausted);
        assert!(std::fs::metadata(&cache.path).unwrap().len() <= MAX_BYTES);
        let large = Archive {
            entries: (1..=12)
                .rev()
                .map(|rev| entry(rev, &"x".repeat(1024 * 1024)))
                .collect(),
            exhausted: true,
        };
        cache.store(&large).unwrap();
        let cached = cache.load().unwrap().unwrap();
        assert!(cached.entries.len() < large.entries.len());
        assert_eq!(cached.newest(), large.newest());
        assert!(!cached.exhausted);
        assert!(std::fs::metadata(&cache.path).unwrap().len() <= MAX_BYTES);
    }
}
