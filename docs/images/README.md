# README 界面配图

这三张 PNG 展示 svnui 1.0.1 的 Tokyo Night 界面，来自 `examples/docs_capture.rs` 创建的临时 `file://` SVN 示例工作副本。实际 `App` 经 ratatui `TestBackend` 渲染为 SVG，再转换为 PNG。文件、作者及提交说明仅作演示，不包含真实项目；这些是界面渲染图，不是终端截图或对真实远端仓库的操作记录。

需要本机有项目要求的 Rust、已缓存的锁定依赖、SVN（含 `svnadmin`）、`rsvg-convert` 和支持中文的等宽字体。生成器使用 Maple Mono NF CN；缺失时由系统回退，字体效果可能不同。

在仓库根目录执行。明确指定主题和终端尺寸，SVG 与其他演示场景放在新建的临时目录：

```bash
preview_dir="$(mktemp -d "${TMPDIR:-/tmp}/svnui-readme.XXXXXX")"
cargo run --offline --locked --example docs_capture -- "$preview_dir" tokyo-night 180 40
rsvg-convert "$preview_dir/overview.svg" -o docs/images/overview.png
rsvg-convert "$preview_dir/commit.svg" -o docs/images/commit.png
rsvg-convert "$preview_dir/help.svg" -o docs/images/help.png
```

预期得到三张 1832 × 912 的图片：

- `overview.png`：文件树、差异预览、顶栏工具与底栏工作区入口。
- `commit.png`：文件清单与多行提交说明。
- `help.png`：分组命令、搜索输入与 Enter 执行提示。

生成器会检查预期画面内容；示例仓库、隔离配置与缓存在退出时自动清理，不调用模型、不操作真实项目或远端仓库，也不修改用户配置。依赖缺失或画面断言失败时先处理报错，不使用旧图充当本轮结果。

完成后逐张检查中文与图标、边框和底部提示，确认图片符合当前界面，再删除本次 SVG 临时目录：

```bash
rm -rf -- "$preview_dir"
```
