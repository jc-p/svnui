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
    // TUI 摘要不下载路径；CLI 的完整历史仍带路径。
    assert!(!svn.log(1, &[]).unwrap()[0].paths.is_empty());
    let first_page = svn.log_summary_page(2, &[], None, None).unwrap();
    assert_eq!(first_page.iter().map(|entry| entry.revision).collect::<Vec<_>>(), vec![4, 3]);
    assert!(first_page.iter().all(|entry| entry.paths.is_empty()));
    let next_page = svn.log_summary_page(2, &[], None, Some(3)).unwrap();
    assert_eq!(next_page.iter().map(|entry| entry.revision).collect::<Vec<_>>(), vec![2, 1]);
    assert!(svn.log_summary_page(2, &[], None, Some(1)).unwrap().is_empty());
    assert!(svn.log_summary_page(2, &[], None, Some(0)).unwrap().is_empty());
    let scoped = svn.log_summary_page(1, std::slice::from_ref(&file), Some("MATCH"), Some(2)).unwrap();
    assert_eq!(scoped[0].revision, 1);
    assert!(scoped[0].paths.is_empty());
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

#[test]
fn committed_file_diff_handles_special_paths_deletion_copy_and_replacement() {
    let temp = tempfile::tempdir().unwrap();
    run("svnadmin", &["create", "repo"], temp.path());
    let url = format!("file://{}/repo", temp.path().display());
    run("svn", &["checkout", &url, "wc"], temp.path());
    let wc = temp.path().join("wc");
    std::fs::create_dir(wc.join("tracked")).unwrap();
    let special = "tracked/中文 @%#.txt";
    let target = format!("{special}@");
    std::fs::write(wc.join(special), "initial\n").unwrap();
    std::fs::write(wc.join("outside.txt"), "outside initial\n").unwrap();
    run("svn", &["add", "tracked", "outside.txt"], &wc);
    run("svn", &["commit", "-m", "add"], &wc);
    std::fs::write(wc.join(special), "changed\n").unwrap();
    std::fs::write(wc.join("outside.txt"), "outside changed\n").unwrap();
    run("svn", &["commit", "-m", "modify"], &wc);
    run("svn", &["copy", &target, "tracked/copied.txt"], &wc);
    std::fs::write(wc.join("tracked/copied.txt"), "copied change\n").unwrap();
    run("svn", &["move", &target, "tracked/renamed.txt"], &wc);
    std::fs::write(wc.join("tracked/renamed.txt"), "renamed change\n").unwrap();
    run("svn", &["delete", "outside.txt"], &wc);
    std::fs::write(wc.join("outside.txt"), "replacement\n").unwrap();
    run("svn", &["add", "outside.txt"], &wc);
    run("svn", &["commit", "-m", "copy rename replace"], &wc);
    run("svn", &["delete", "tracked/renamed.txt"], &wc);
    run("svn", &["commit", "-m", "delete"], &wc);
    // 相同路径后来重建；旧修订必须仍定位原文件，不受 HEAD 和本地正文影响。
    std::fs::write(wc.join(special), "new identity\n").unwrap();
    run("svn", &["add", &target], &wc);
    run("svn", &["commit", "-m", "reuse path"], &wc);
    run("svn", &["checkout", &format!("{url}/tracked"), "narrow"], temp.path());
    let narrow = temp.path().join("narrow");
    std::fs::write(narrow.join("copied.txt"), "uncommitted\n").unwrap();
    let svn = Svn::discover(&narrow, Duration::from_secs(5), false).unwrap();
    let diff = |rev: u64, name: &str| {
        let path = svn.log_rev(&rev.to_string(), true).unwrap().into_iter()
            .flat_map(|entry| entry.paths).find(|path| path.path.as_str() == name).unwrap();
        svn.rev_path_diff(rev, &path).unwrap().stdout
    };
    let addition = diff(1_u64, &format!("/{special}"));
    assert!(addition.contains("+initial"), "{addition}");
    let modification = diff(2, &format!("/{special}"));
    assert!(modification.contains("-initial") && modification.contains("+changed"), "{modification}");
    assert!(!modification.contains("outside"));
    let outside = diff(2, "/outside.txt");
    assert!(outside.contains("+outside changed"), "{outside}");
    let copied = diff(3, "/tracked/copied.txt");
    assert!(copied.contains("+copied change"), "{copied}");
    assert!(!copied.contains("uncommitted"));
    let renamed = diff(3, "/tracked/renamed.txt");
    assert!(renamed.contains("+renamed change"), "{renamed}");
    let replaced = diff(3, "/outside.txt");
    assert!(replaced.contains("-outside changed") && replaced.contains("+replacement"), "{replaced}");
    let deleted = diff(4, "/tracked/renamed.txt");
    assert!(deleted.contains("-renamed change"), "{deleted}");
    let moved_from = diff(3, &format!("/{special}"));
    assert!(moved_from.contains("-changed"), "{moved_from}");
}

#[test]
fn gbk_and_utf8_sql_are_readable_in_local_and_committed_directory_diffs() {
    let temp = tempfile::tempdir().unwrap();
    run("svnadmin", &["create", "repo"], temp.path());
    let url = format!("file://{}/repo", temp.path().display());
    run("svn", &["checkout", &url, "wc"], temp.path());
    let wc = temp.path().join("wc");
    std::fs::create_dir(wc.join("scripts")).unwrap();
    let gbk_path = wc.join("scripts/中文_gbk.sql");
    let utf8_path = wc.join("scripts/中文_utf8.sql");
    std::fs::write(&gbk_path, b"-- \xD6\xD0\xCE\xC4\nselect 1;\n").unwrap();
    std::fs::write(&utf8_path, "-- UTF-8 原始中文\nselect 1;\n").unwrap();
    run("svn", &["add", "scripts"], &wc);
    run("svn", &["commit", "-m", "initial sql"], &wc);
    let changed_gbk = b"-- \xD0\xDE\xB8\xC4\nselect 2;\n";
    std::fs::write(&gbk_path, changed_gbk).unwrap();
    std::fs::write(&utf8_path, "-- UTF-8 修改中文\nselect 2;\n").unwrap();
    let svn = Svn::discover(&wc, Duration::from_secs(5), false).unwrap();
    let check = |text: &str| {
        for expected in ["中文_gbk.sql", "中文_utf8.sql", "--- 中文", "+-- 修改",
            "--- UTF-8 原始中文", "+-- UTF-8 修改中文"] {
            assert!(text.contains(expected), "缺少 {expected}：{text}");
        }
        assert!(!text.contains('�'), "{text}");
    };
    check(&svn.diff(&[wc.join("scripts")], None, false).unwrap().stdout);
    let preview = svn.diff_preview(&[wc.join("scripts")],
        &svnui::svn::command::CancelToken::default()).unwrap();
    check(&preview.output.stdout);
    run("svn", &["commit", "-m", "change sql"], &wc);
    check(&svn.rev_diff_paths(2, &[wc.join("scripts")]).unwrap().stdout);
    let entry = svn.log_rev("2", true).unwrap().remove(0);
    let changed_path = entry.paths.iter()
        .find(|path| path.path.as_str().ends_with("中文_gbk.sql")).unwrap();
    let single = svn.rev_path_diff(2, changed_path).unwrap().stdout;
    assert!(single.contains("--- 中文") && single.contains("+-- 修改"), "{single}");
    assert!(!single.contains("中文_utf8.sql"));
    assert_eq!(svn.cat("scripts/中文_gbk.sql", Some("2")).unwrap(), "-- 修改\nselect 2;\n");
    assert_eq!(std::fs::read(&gbk_path).unwrap(), changed_gbk);
}
