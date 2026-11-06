//! 文件与目录历史的真实 SVN 验证，只写入测试拥有的临时 file:// 仓库。

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use svnui::svn::Svn;

fn run(command: &str, args: &[&str], cwd: &Path) {
    let output = Command::new(command)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn file_and_directory_history_keep_search_pagination_and_diff_scoped() {
    let temp = tempfile::tempdir().unwrap();
    run("svnadmin", &["create", "repo"], temp.path());
    let url = format!("file://{}/repo", temp.path().display());
    run(
        "svn",
        &["checkout", "--non-interactive", &url, "wc"],
        temp.path(),
    );
    let wc = temp.path().join("wc");
    std::fs::create_dir_all(wc.join("tracked/nested")).unwrap();
    let file = wc.join("tracked/nested/记录 @.txt");
    let sibling = wc.join("tracked/sibling.txt");
    let outside = wc.join("outside.txt");
    for path in [&file, &sibling, &outside] {
        std::fs::write(path, "initial\n").unwrap();
    }
    // add 的目标不包含 @；文件名由 SVN 递归处理。
    run("svn", &["add", "tracked", "outside.txt"], &wc);
    run("svn", &["commit", "-m", "MATCH initial"], &wc);
    std::fs::write(&file, "file change\n").unwrap();
    std::fs::write(&outside, "outside shared change\n").unwrap();
    run("svn", &["commit", "-m", "MATCH shared"], &wc);
    std::fs::write(&sibling, "sibling change\n").unwrap();
    run("svn", &["commit", "-m", "MATCH sibling"], &wc);
    std::fs::write(&outside, "outside only\n").unwrap();
    run("svn", &["commit", "-m", "MATCH outside"], &wc);

    let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
    let revisions = |paths: &[PathBuf], limit, search| {
        svn.log_search(limit, paths, search)
            .unwrap()
            .into_iter()
            .map(|entry| entry.revision)
            .collect::<Vec<_>>()
    };
    assert_eq!(revisions(&[], 50, None), vec![4, 3, 2, 1]);
    assert_eq!(revisions(std::slice::from_ref(&file), 1, None), vec![2]);
    assert_eq!(revisions(std::slice::from_ref(&file), 50, None), vec![2, 1]);
    assert_eq!(
        revisions(std::slice::from_ref(&file), 50, Some("MATCH")),
        vec![2, 1]
    );
    let directory = wc.join("tracked");
    assert_eq!(
        revisions(std::slice::from_ref(&directory), 50, None),
        vec![3, 2, 1]
    );
    assert_eq!(
        revisions(std::slice::from_ref(&directory), 50, Some("outside")),
        Vec::<u64>::new()
    );

    let diff = svn
        .rev_diff_paths(2, std::slice::from_ref(&file))
        .unwrap()
        .stdout;
    assert!(diff.contains("+file change"));
    assert!(!diff.contains("outside.txt"));
    assert!(svn.rev_diff(2).unwrap().stdout.contains("outside.txt"));
    let range = svn
        .rev_range_diff_paths(3, 1, std::slice::from_ref(&directory))
        .unwrap()
        .stdout;
    assert!(range.contains("+file change"));
    assert!(range.contains("+sibling change"));
    assert!(!range.contains("outside.txt"));
    assert!(svn
        .rev_range_diff(1, 3)
        .unwrap()
        .stdout
        .contains("outside.txt"));

    // 工作副本外的目标沿用已有路径校验，不允许扩大查询范围。
    let foreign = temp.path().join("foreign.txt");
    std::fs::write(&foreign, "outside working copy\n").unwrap();
    assert!(svn.log(10, std::slice::from_ref(&foreign)).is_err());
    assert!(svn
        .rev_diff_paths(2, std::slice::from_ref(&foreign))
        .is_err());
    assert!(svn.rev_range_diff_paths(1, 3, &[foreign]).is_err());
}
