//! 本机提交信息日志。只追加真实提交的原文，不从 SVN 日志推断用户身份。

use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 128 * 1024;
const MAX_ENTRIES: usize = 200;
static ACCESS: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Entry {
    pub project: PathBuf,
    pub message: String,
}

#[derive(Default)]
pub(crate) struct Page {
    pub entries: Vec<Entry>,
    pub skipped: usize,
    pub limited: bool,
}

pub(crate) fn path() -> io::Result<PathBuf> {
    crate::config::Config::path()
        .and_then(|path| {
            path.parent()
                .map(|parent| parent.join("commit-message-history.jsonl"))
        })
        .ok_or_else(|| io::Error::other("无法确定本地提交信息历史路径"))
}

/// 一次追加一个完整 JSON 记录；前置换行隔离意外中断留下的不完整尾行。
pub(crate) fn append(path: &Path, project: &Path, message: &str) -> io::Result<()> {
    if message.trim().is_empty() {
        return Ok(());
    }
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "提交信息超过本地历史单条上限",
        ));
    }
    let _access = ACCESS
        .lock()
        .map_err(|_| io::Error::other("历史文件锁不可用"))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("历史文件缺少目录"))?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    std::fs::create_dir_all(parent)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let entry = Entry {
        project: project.to_path_buf(),
        message: message.to_owned(),
    };
    let mut record = vec![b'\n'];
    serde_json::to_writer(&mut record, &entry)?;
    record.push(b'\n');
    // O_APPEND 下用单次写入追加，避免不同进程的正常记录相互覆盖。
    if file.write(&record)? != record.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "提交信息历史未写完整",
        ));
    }
    file.sync_data()
}

/// 原文件保留全部记录；界面有界读取近期内容，按项目筛选并保留重复提交。
pub(crate) fn load(path: &Path, project: &Path) -> io::Result<Page> {
    let _access = ACCESS
        .lock()
        .map_err(|_| io::Error::other("历史文件锁不可用"))?;
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Page::default()),
        Err(error) => return Err(error),
    };
    let size = file.metadata()?.len();
    let offset = size.saturating_sub(MAX_READ_BYTES);
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file.take(MAX_READ_BYTES));
    let mut line = Vec::new();
    if offset > 0 {
        reader.read_until(b'\n', &mut line)?;
    }
    let mut page = Page {
        limited: offset > 0,
        ..Page::default()
    };
    let mut entries = VecDeque::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<Entry>(&line) {
            Ok(entry) if entry.project == project && !entry.message.trim().is_empty() => {
                entries.push_back(entry);
                if entries.len() > MAX_ENTRIES {
                    entries.pop_front();
                    page.limited = true;
                }
            }
            Ok(_) => {}
            Err(_) => page.skipped += 1,
        }
    }
    page.entries = entries.into_iter().rev().collect();
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_messages_survive_reopen_and_duplicates_remain_in_history() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.jsonl");
        let project = Path::new("/wc/project");
        let message = "fix（xxx）：  修改脚本\n\n完整正文🙂\n第二行";
        append(&path, project, message).unwrap();
        append(&path, Path::new("/other"), "其他项目").unwrap();
        append(&path, project, message).unwrap();
        let page = load(&path, project).unwrap();
        assert_eq!(page.entries.len(), 2);
        assert!(page.entries.iter().all(|entry| entry.message == message));
        assert_eq!(page.skipped, 0);
    }

    #[test]
    fn interrupted_tail_does_not_destroy_old_or_new_records() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.jsonl");
        let project = Path::new("/wc");
        append(&path, project, "before").unwrap();
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{broken")
            .unwrap();
        append(&path, project, "after").unwrap();
        let page = load(&path, project).unwrap();
        assert_eq!(
            page.entries
                .iter()
                .map(|entry| entry.message.as_str())
                .collect::<Vec<_>>(),
            ["after", "before"]
        );
        assert_eq!(page.skipped, 1);
    }

    #[test]
    fn view_is_bounded_without_deleting_saved_messages() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.jsonl");
        for i in 0..=MAX_ENTRIES {
            append(&path, Path::new("/wc"), &format!("message {i}")).unwrap();
        }
        let page = load(&path, Path::new("/wc")).unwrap();
        assert_eq!(page.entries.len(), MAX_ENTRIES);
        assert_eq!(page.entries[0].message, format!("message {MAX_ENTRIES}"));
        assert!(page.limited);
        assert_eq!(
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter(|line| !line.is_empty())
                .count(),
            MAX_ENTRIES + 1
        );
    }

    #[test]
    fn new_files_are_private_and_missing_history_is_empty() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.jsonl");
        assert!(load(&path, Path::new("/wc")).unwrap().entries.is_empty());
        append(&path, Path::new("/wc"), "message").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
