//! 真机集成测试：**需要 svn + svnadmin**，默认全部跳过。
//!
//! 静态 fixture 测不了的东西只有这里能测：
//!   - `resolve` 之后状态是否真的归位
//!   - trio 文件（`.mine` / `.rOLD` / `.rNEW`）是否被清除
//!   - commit 是否真的产生 revision
//!
//! 跑法：
//! ```bash
//! just test-all                      # 有 svnadmin 的机器
//! cargo test -- --ignored            # 只跑这些
//! ```
//!
//! 默认由 `#[ignore]` 排除；显式执行时工具缺失和准备失败必须报错。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 显式执行集成测试即要求工具可用；不把准备失败误报为通过。
fn tool(name: &str) -> PathBuf {
    let path = std::env::var_os(format!("SVNR_TEST_{}", name.to_uppercase()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(name));
    let out = Command::new(&path)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("集成测试需要 {name}: {e}"));
    assert!(out.status.success(), "集成测试工具 {name} 不可用");
    path
}

fn svn() -> PathBuf {
    tool("svn")
}
fn svnadmin() -> PathBuf {
    tool("svnadmin")
}

fn run(exe: &Path, args: &[&str], cwd: &Path) -> std::io::Result<String> {
    let out = Command::new(exe)
        .args(args)
        .arg("--non-interactive")
        .env("LC_ALL", "C.UTF-8")
        .current_dir(cwd)
        .output()?;
    if !out.status.success() {
        return Err(std::io::Error::other(format!(
            "{} {:?} 失败 ({}): {}",
            exe.display(),
            args,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 造一个工作副本：repo + wc，含一个已提交的文件。
struct Fixture {
    _tmp: tempfile::TempDir,
    wc: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let svnadmin = svnadmin();
        let svn = svn();
        let tmp = tempfile::TempDir::new().expect("创建集成测试临时目录");
        let repo = tmp.path().join("repo");
        let wc = tmp.path().join("wc");

        let created = Command::new(&svnadmin)
            .arg("create")
            .arg(&repo)
            .output()
            .expect("启动 svnadmin create");
        assert!(
            created.status.success(),
            "创建测试仓库失败: {}",
            String::from_utf8_lossy(&created.stderr)
        );
        let url = format!("file://{}", repo.display());
        run(
            &svn,
            &["co", &url, wc.to_str().expect("临时路径为 UTF-8")],
            tmp.path(),
        )
        .expect("检出测试工作副本");
        std::fs::write(wc.join("a.txt"), "one\n").expect("创建初始文件");
        run(&svn, &["add", "a.txt"], &wc).expect("添加初始文件");
        run(&svn, &["ci", "-m", "init"], &wc).expect("提交初始文件");
        Self { _tmp: tmp, wc }
    }
}

/// 冲突的完整生命周期：制造 → 断言 C → resolve → 断言归位 + trio 清除。
///
/// 这是整个项目里**唯一**能验证"冲突真的被处理干净"的测试。
/// 静态 fixture 只能验证解析，验证不了副作用。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn conflict_lifecycle_clears_trio_files() {
    let f = Fixture::new();
    let svn = svn();

    // 本地改
    std::fs::write(f.wc.join("a.txt"), "local\n").unwrap();

    // 另一个工作副本改同一个文件并提交
    let wc2 = f.wc.parent().unwrap().join("wc2");
    let url = format!("file://{}", f.wc.parent().unwrap().join("repo").display());
    run(
        &svn,
        &["co", &url, wc2.to_str().unwrap()],
        f.wc.parent().unwrap(),
    )
    .unwrap();
    std::fs::write(wc2.join("a.txt"), "remote\n").unwrap();
    run(&svn, &["ci", "-m", "remote"], &wc2).unwrap();

    // 回来 update，应产生冲突
    run(&svn, &["up", "--accept", "postpone"], &f.wc).expect("更新并制造冲突");

    let st = run(&svn, &["status"], &f.wc).unwrap();
    assert!(
        st.lines().any(|l| l.starts_with('C')),
        "应产生冲突，实际状态：\n{st}"
    );

    // 三件套应该存在
    let trio = ["a.txt.mine", "a.txt.r1", "a.txt.r2"];
    assert!(
        f.wc.join("a.txt.mine").exists(),
        "冲突后应生成 .mine 文件（三件套之一）"
    );

    // 解决
    run(&svn, &["resolve", "--accept", "mine-full", "a.txt"], &f.wc).unwrap();

    // 断言 1：状态归位（不再是 C）
    let st2 = run(&svn, &["status"], &f.wc).unwrap();
    assert!(
        !st2.lines().any(|l| l.starts_with('C')),
        "resolve 后不应还有冲突状态，实际：\n{st2}"
    );

    // 断言 2：trio 文件被清除
    for t in trio {
        assert!(
            !f.wc.join(t).exists(),
            "resolve 后 {t} 应被 svn 自动清除，残留会污染工作副本"
        );
    }
}

/// 提交真的产生 revision，且状态清空。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn commit_produces_revision_and_clears_status() {
    let f = Fixture::new();
    let svn = svn();

    std::fs::write(f.wc.join("a.txt"), "changed\n").unwrap();
    let st = run(&svn, &["status"], &f.wc).unwrap();
    assert!(st.starts_with('M'), "应先有修改状态，实际：{st}");

    let ci = run(&svn, &["ci", "-m", "change"], &f.wc).unwrap();
    assert!(
        ci.contains("Committed revision"),
        "提交应回显 revision，实际：{ci}"
    );

    let st2 = run(&svn, &["status"], &f.wc).unwrap();
    assert!(st2.trim().is_empty(), "提交后状态应清空，实际：{st2}");
}

/// 单选新增文件时补齐父目录，但不能递归提交未勾选的兄弟文件。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn commit_selected_file_adds_parents_without_unselected_changes() {
    let f = Fixture::new();
    let exe = svn();
    let dir = "新增目录/版本 1";
    std::fs::create_dir_all(f.wc.join(dir)).unwrap();
    let selected = format!("{dir}/selected.sql");
    let unselected = format!("{dir}/unselected.sql");
    std::fs::write(f.wc.join(&selected), "selected\n").unwrap();
    std::fs::write(f.wc.join(&unselected), "unselected\n").unwrap();
    std::fs::write(f.wc.join("a.txt"), "keep local\n").unwrap();
    run(&exe, &["add", "新增目录"], &f.wc).unwrap();

    let client = svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false)
        .unwrap();
    let out = client.commit("selected file", &[f.wc.join(&selected)]).unwrap();
    assert!(out.stdout.contains("Committed revision"), "{}", out.stdout);

    let status = run(&exe, &["status"], &f.wc).unwrap();
    let entries = svnui::svn::porcelain::parse_status(&status);
    assert_eq!(entries.len(), 2, "只能留下未勾选的变更：{status}");
    assert!(entries.iter().any(|e| {
        e.path.as_str() == unselected && e.text == svnui::domain::StatusKind::Added
    }));
    assert!(entries.iter().any(|e| {
        e.path.as_str() == "a.txt" && e.text == svnui::domain::StatusKind::Modified
    }));
    assert_eq!(run(&exe, &["cat", "-r", "HEAD", &selected], &f.wc).unwrap(), "selected\n");
}

/// 显式提交目录仍包含其子树，但隐式补齐的父目录不能扩大范围。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn commit_explicit_directory_keeps_recursion_inside_selected_subtree() {
    let f = Fixture::new();
    let exe = svn();
    std::fs::create_dir_all(f.wc.join("new/selected/nested")).unwrap();
    std::fs::write(f.wc.join("new/selected/a.txt"), "a\n").unwrap();
    std::fs::write(f.wc.join("new/selected/nested/b.txt"), "b\n").unwrap();
    std::fs::write(f.wc.join("new/unselected.txt"), "keep local\n").unwrap();
    run(&exe, &["add", "new"], &f.wc).unwrap();

    let client = svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false)
        .unwrap();
    client.commit("selected directory", &[PathBuf::from("new/selected")]).unwrap();

    let status = run(&exe, &["status"], &f.wc).unwrap();
    let entries = svnui::svn::porcelain::parse_status(&status);
    assert_eq!(entries.len(), 1, "只能留下未选中的兄弟文件：{status}");
    assert_eq!(entries[0].path.as_str(), "new/unselected.txt");
    assert_eq!(entries[0].text, svnui::domain::StatusKind::Added);
    assert_eq!(run(&exe, &["cat", "-r", "HEAD", "new/selected/nested/b.txt"], &f.wc).unwrap(), "b\n");
}

/// 普通文件修改和删除照常提交；已有父目录的属性改动仍留在本地。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn commit_existing_files_preserves_unselected_parent_properties() {
    let f = Fixture::new();
    let exe = svn();
    std::fs::create_dir(f.wc.join("tracked")).unwrap();
    std::fs::write(f.wc.join("tracked/keep.txt"), "before\n").unwrap();
    std::fs::write(f.wc.join("tracked/delete.txt"), "remove\n").unwrap();
    run(&exe, &["add", "tracked"], &f.wc).unwrap();
    run(&exe, &["ci", "-m", "setup"], &f.wc).unwrap();
    std::fs::write(f.wc.join("tracked/keep.txt"), "after\n").unwrap();
    run(&exe, &["rm", "tracked/delete.txt"], &f.wc).unwrap();
    run(&exe, &["propset", "test:local", "keep local", "tracked"], &f.wc).unwrap();

    let client = svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false)
        .unwrap();
    client.commit("selected changes", &[
        PathBuf::from("tracked/keep.txt"),
        PathBuf::from("tracked/delete.txt"),
    ]).unwrap();

    let status = run(&exe, &["status"], &f.wc).unwrap();
    let entries = svnui::svn::porcelain::parse_status(&status);
    assert_eq!(entries.len(), 1, "只能留下父目录属性变更：{status}");
    assert_eq!(entries[0].path.as_str(), "tracked");
    assert_eq!(entries[0].props, svnui::domain::StatusKind::Modified);
    assert_eq!(run(&exe, &["cat", "-r", "HEAD", "tracked/keep.txt"], &f.wc).unwrap(), "after\n");
    assert_eq!(run(&exe, &["ls", "-r", "HEAD", "tracked"], &f.wc).unwrap(), "keep.txt\n");
}

/// 未指定路径时仍提交整个工作副本，保持 CLI 默认范围。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn commit_without_paths_keeps_whole_working_copy_behavior() {
    let f = Fixture::new();
    let exe = svn();
    std::fs::write(f.wc.join("a.txt"), "after\n").unwrap();
    let client = svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false)
        .unwrap();
    client.commit("all changes", &[]).unwrap();
    assert!(run(&exe, &["status"], &f.wc).unwrap().trim().is_empty());
    assert_eq!(run(&exe, &["cat", "-r", "HEAD", "a.txt"], &f.wc).unwrap(), "after\n");
}

/// 精确撤销不带入未选后代；空清单不执行，CLI 的目录递归语义保持兼容。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn exact_revert_preserves_unselected_descendants_and_recursive_cli_behavior() {
    let f = Fixture::new();
    let exe = svn();
    std::fs::create_dir(f.wc.join("tracked")).unwrap();
    for file in ["tracked/selected.txt", "tracked/keep.txt"] {
        std::fs::write(f.wc.join(file), "before\n").unwrap();
    }
    run(&exe, &["add", "tracked"], &f.wc).unwrap();
    run(&exe, &["ci", "-m", "setup"], &f.wc).unwrap();
    for file in ["tracked/selected.txt", "tracked/keep.txt"] {
        std::fs::write(f.wc.join(file), "after\n").unwrap();
    }
    run(&exe, &["propset", "test:local", "local", "tracked"], &f.wc).unwrap();
    let client = svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false)
        .unwrap();

    client.revert_exact(&[]).unwrap();
    assert_eq!(std::fs::read_to_string(f.wc.join("tracked/selected.txt")).unwrap(), "after\n");
    client.revert_exact(&[PathBuf::from("tracked"), PathBuf::from("tracked/selected.txt")]).unwrap();
    assert_eq!(std::fs::read_to_string(f.wc.join("tracked/selected.txt")).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(f.wc.join("tracked/keep.txt")).unwrap(), "after\n");
    let properties = run(&exe, &["proplist", "tracked"], &f.wc).unwrap();
    assert!(!properties.contains("test:local"), "目录属性应被精确撤销：{properties}");

    client.revert(&[PathBuf::from("tracked")], false).unwrap();
    assert_eq!(std::fs::read_to_string(f.wc.join("tracked/keep.txt")).unwrap(), "before\n");
}

/// 模拟客户端中断遗留的写锁；只写本测试创建的临时工作副本数据库。
fn leave_working_copy_locked(wc: &Path) {
    let result = Command::new("python3").arg("-c").arg(
        "import sqlite3,sys\nwith sqlite3.connect(sys.argv[1]) as db:\n db.execute(\"INSERT INTO WC_LOCK(wc_id, local_dir_relpath, locked_levels) SELECT id, '', -1 FROM WCROOT\")"
    ).arg(wc.join(".svn/wc.db")).output().expect("锁恢复测试需要 python3 sqlite3");
    assert!(
        result.status.success(),
        "设置临时写锁失败：{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "需要 svn + svnadmin + python3；仅修改临时工作副本"]
fn cleanup_unlocks_before_deleting_and_honors_each_delete_option() {
    let f = Fixture::new();
    let exe = svn();
    run(&exe, &["update"], &f.wc).unwrap();
    run(&exe, &["propset", "svn:ignore", "ignored", "."], &f.wc).unwrap();
    run(&exe, &["ci", "-m", "ignore"], &f.wc).unwrap();
    std::fs::write(f.wc.join("a.txt"), "local\n").unwrap();
    let client =
        svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false).unwrap();
    for (unversioned, ignored) in [(false, false), (true, false), (false, true), (true, true)] {
        std::fs::write(f.wc.join("new.txt"), "unversioned").unwrap();
        std::fs::write(f.wc.join("ignored"), "ignored").unwrap();
        leave_working_copy_locked(&f.wc);
        client.cleanup(unversioned, ignored, false).unwrap();
        assert_eq!(f.wc.join("new.txt").exists(), !unversioned);
        assert_eq!(f.wc.join("ignored").exists(), !ignored);
        assert_eq!(
            std::fs::read_to_string(f.wc.join("a.txt")).unwrap(),
            "local\n"
        );
        run(&exe, &["update"], &f.wc).unwrap();
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；复制/移动/替换目录的真实回退"]
fn exact_revert_handles_copied_moved_and_replaced_directories() {
    for operation in ["copy", "move", "replace"] {
        let f = Fixture::new();
        let exe = svn();
        std::fs::create_dir_all(f.wc.join("original/nested")).unwrap();
        std::fs::write(f.wc.join("original/nested/a.txt"), "base\n").unwrap();
        run(&exe, &["add", "original"], &f.wc).unwrap();
        run(&exe, &["ci", "-m", "directory"], &f.wc).unwrap();
        let target = if operation == "replace" {
            run(&exe, &["delete", "original"], &f.wc).unwrap();
            run(&exe, &["copy", "^/original", "original"], &f.wc).unwrap();
            "original"
        } else {
            run(&exe, &[operation, "original", "copied"], &f.wc).unwrap();
            "copied"
        };
        std::fs::write(f.wc.join(target).join("nested/a.txt"), "local\n").unwrap();
        std::fs::write(f.wc.join("a.txt"), "unselected\n").unwrap();
        let client =
            svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false).unwrap();
        let mut targets = vec![
            PathBuf::from(target),
            PathBuf::from(format!("{target}/nested/a.txt")),
        ];
        if operation == "move" {
            targets.extend(
                ["original", "original/nested", "original/nested/a.txt"].map(PathBuf::from),
            );
        }
        client.revert_exact(&targets).unwrap();
        assert_eq!(
            std::fs::read_to_string(f.wc.join("original/nested/a.txt")).unwrap(),
            "base\n",
            "{operation}"
        );
        assert!(!f.wc.join("copied").exists(), "{operation}");
        assert_eq!(
            std::fs::read_to_string(f.wc.join("a.txt")).unwrap(),
            "unselected\n"
        );
    }
}

#[test]
#[ignore = "需要 svn + svnadmin；精确回退不能丢弃剔除/未纳管/忽略子项"]
fn exact_revert_refuses_unconfirmed_children_before_any_write() {
    let f = Fixture::new();
    let exe = svn();
    std::fs::create_dir(f.wc.join("original")).unwrap();
    std::fs::write(f.wc.join("original/child.txt"), "base\n").unwrap();
    run(&exe, &["add", "original"], &f.wc).unwrap();
    run(
        &exe,
        &["propset", "svn:ignore", "ignored", "original"],
        &f.wc,
    )
    .unwrap();
    run(&exe, &["ci", "-m", "directory"], &f.wc).unwrap();
    run(&exe, &["copy", "original", "copied"], &f.wc).unwrap();
    let client =
        svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false).unwrap();
    std::fs::write(f.wc.join("a.txt"), "keep\n").unwrap();
    for child in ["child.txt", "new.txt", "ignored"] {
        std::fs::write(f.wc.join("copied").join(child), "keep\n").unwrap();
        let result = client.revert_exact(&[PathBuf::from("a.txt"), PathBuf::from("copied")]);
        assert!(result.is_err(), "{child} 必须在写入前拒绝");
        assert_eq!(
            std::fs::read_to_string(f.wc.join("a.txt")).unwrap(),
            "keep\n"
        );
        assert_eq!(
            std::fs::read_to_string(f.wc.join("copied").join(child)).unwrap(),
            "keep\n"
        );
        if child == "child.txt" {
            client
                .revert_exact(&[PathBuf::from("copied/child.txt")])
                .unwrap();
        } else {
            std::fs::remove_file(f.wc.join("copied").join(child)).unwrap();
        }
    }
}

#[test]
#[ignore = "需要 svn + svnadmin + python3；冲突、混乱状态清理后重新拉取"]
fn cleanup_and_update_discards_conflicts_and_mixed_local_states() {
    let f = Fixture::new();
    let exe = svn();
    run(&exe, &["update"], &f.wc).unwrap();
    std::fs::create_dir(f.wc.join("tracked")).unwrap();
    for name in [
        "tree.txt",
        "deleted.txt",
        "missing.txt",
        "obstructed.txt",
        "replaced.txt",
    ] {
        std::fs::write(f.wc.join(name), "base\n").unwrap();
    }
    std::fs::write(f.wc.join("tracked/child.txt"), "base\n").unwrap();
    run(
        &exe,
        &[
            "add",
            "tracked",
            "tree.txt",
            "deleted.txt",
            "missing.txt",
            "obstructed.txt",
            "replaced.txt",
        ],
        &f.wc,
    )
    .unwrap();
    run(&exe, &["propset", "svn:ignore", "ignored", "."], &f.wc).unwrap();
    run(&exe, &["ci", "-m", "setup"], &f.wc).unwrap();
    let wc2 = f.wc.parent().unwrap().join("wc2");
    let url = format!("file://{}", f.wc.parent().unwrap().join("repo").display());
    run(
        &exe,
        &["co", &url, wc2.to_str().unwrap()],
        f.wc.parent().unwrap(),
    )
    .unwrap();
    for path in ["a.txt", "tree.txt"] {
        std::fs::write(wc2.join(path), "remote\n").unwrap();
    }
    run(&exe, &["ci", "-m", "remote"], &wc2).unwrap();
    std::fs::write(f.wc.join("a.txt"), "local\n").unwrap();
    run(&exe, &["delete", "tree.txt"], &f.wc).unwrap();
    run(&exe, &["up", "--accept", "postpone"], &f.wc).unwrap();
    let before = run(&exe, &["status"], &f.wc).unwrap();
    assert!(
        before.lines().any(|line| line.starts_with('C')),
        "必须先制造文本冲突：{before}"
    );
    assert!(
        before
            .lines()
            .any(|line| line.as_bytes().get(6) == Some(&b'C')),
        "必须先制造树冲突：{before}"
    );
    run(&exe, &["delete", "deleted.txt", "replaced.txt"], &f.wc).unwrap();
    std::fs::write(f.wc.join("replaced.txt"), "replacement\n").unwrap();
    run(&exe, &["add", "replaced.txt"], &f.wc).unwrap();
    std::fs::remove_file(f.wc.join("missing.txt")).unwrap();
    std::fs::remove_file(f.wc.join("obstructed.txt")).unwrap();
    std::fs::create_dir(f.wc.join("obstructed.txt")).unwrap();
    std::fs::write(f.wc.join("obstructed.txt/local"), "discard").unwrap();
    std::fs::remove_dir_all(f.wc.join("tracked")).unwrap();
    std::fs::write(f.wc.join("tracked"), "obstruction").unwrap();
    run(&exe, &["copy", "^/tracked", "copied"], &f.wc).unwrap();
    std::fs::write(f.wc.join("added.txt"), "added").unwrap();
    run(&exe, &["add", "added.txt"], &f.wc).unwrap();
    for path in ["unversioned.txt", "ignored"] {
        std::fs::write(f.wc.join(path), "discard").unwrap();
    }
    // 更新后的新远端修改证明恢复流程确实重新拉取，而非只撤销到旧 BASE。
    std::fs::write(wc2.join("a.txt"), "latest\n").unwrap();
    run(&exe, &["ci", "-m", "latest"], &wc2).unwrap();
    leave_working_copy_locked(&f.wc);
    let client =
        svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false).unwrap();
    client.cleanup_and_update().unwrap();
    assert_eq!(
        std::fs::read_to_string(f.wc.join("a.txt")).unwrap(),
        "latest\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.wc.join("tree.txt")).unwrap(),
        "remote\n"
    );
    for name in [
        "deleted.txt",
        "missing.txt",
        "obstructed.txt",
        "replaced.txt",
        "tracked/child.txt",
    ] {
        assert_eq!(
            std::fs::read_to_string(f.wc.join(name)).unwrap(),
            "base\n",
            "{name}"
        );
    }
    for path in [
        "copied",
        "added.txt",
        "unversioned.txt",
        "ignored",
        "a.txt.mine",
        "a.txt.r1",
        "a.txt.r3",
    ] {
        assert!(!f.wc.join(path).exists(), "恢复后不应残留 {path}");
    }
    assert!(run(&exe, &["status", "--no-ignore"], &f.wc)
        .unwrap()
        .trim()
        .is_empty());
}

#[test]
#[ignore = "需要 svn + svnadmin；远端不可用时准确报告恢复中止阶段"]
fn cleanup_and_update_reports_update_failure_after_local_cleanup() {
    let f = Fixture::new();
    std::fs::write(f.wc.join("a.txt"), "discard\n").unwrap();
    std::fs::write(f.wc.join("new.txt"), "discard\n").unwrap();
    let repo = f.wc.parent().unwrap().join("repo");
    std::fs::rename(&repo, repo.with_file_name("repo-offline")).unwrap();
    let client =
        svnui::svn::Svn::discover(&f.wc, std::time::Duration::from_secs(10), false).unwrap();
    let error = client.cleanup_and_update().unwrap_err();
    assert!(error.to_string().contains("重新拉取失败"), "{error}");
    assert_eq!(
        std::fs::read_to_string(f.wc.join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!f.wc.join("new.txt").exists());
}

/// 7 列解析在真实输出上不产生幽灵路径。
///
/// 树冲突会多打一行说明（第 7 列 `>`），`Summary of conflicts:` 也有统计块。
/// 静态 fixture 覆盖了，但真实输出可能还有别的边缘情况。
#[test]
#[ignore = "需要 svn + svnadmin"]
fn real_status_parses_without_phantom_paths() {
    let f = Fixture::new();
    let svn = svn();

    std::fs::write(f.wc.join("a.txt"), "x\n").unwrap();
    std::fs::write(f.wc.join("new.txt"), "y\n").unwrap();
    run(&svn, &["add", "new.txt"], &f.wc).unwrap();

    let out = run(&svn, &["status"], &f.wc).unwrap();
    let entries = svnui::svn::porcelain::parse_status(&out);

    // 每条解析出来的路径都必须真实存在（或是被删除的）
    for e in &entries {
        let p = f.wc.join(e.path.as_str());
        let exists = p.exists();
        let is_deleted = e.text == svnui::domain::StatusKind::Deleted;
        assert!(
            exists || is_deleted,
            "解析出幽灵路径 {:?}（状态 {:?}）—— 说明有行没被正确跳过",
            e.path,
            e.text
        );
    }
}
