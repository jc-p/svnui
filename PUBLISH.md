# svnui 打包与发布

**GitCode 为主仓库和正式发布入口，GitHub 保留历史副本。** 当前本地 `origin` 指向
`https://gitcode.com/pjc/svnui.git`，`main` 跟踪 `origin/main`；GitHub 远端名为 `github`，不自动推送。
日常 `git pull --ff-only` / `git push` 使用 GitCode。首次克隆也使用 GitCode 地址，GitHub 备份按需手动维护。

发布产物按版本保存在 `dist/releases/<版本>/`，包括两个 macOS 架构的 tar 包、`SHA256SUMS` 和记录源码提交的 `manifest.json`。既有版本不会被清空，已发布 Release 和附件不会被覆盖。
新版本按本文的 [GitCode 主发布流程](#gitcode-主发布流程) 操作；下文 GitHub 自动发布部分仅保留旧流程说明。

## 准备

使用 Rustup 管理的 Cargo，提前安装两个目标架构和所需依赖。安装、联网准备与发布分开执行：

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo fetch --locked
```

打包前提交当前改动，确保 `Cargo.toml` 与 `Cargo.lock` 的 svnui 版本一致。GitCode 发布需要仓库 push 权限和网页创建发行版、上传附件的权限。
离线打包不依赖 GitHub、`gh` 或 origin 的托管平台；GitCode 附件目前通过网页发布。

## 先验证本地包

当前版本可以先纯打包：

```bash
./scripts/dist.sh --no-publish --offline
# 或仅验证本机架构：
./scripts/dist.sh --no-publish --offline --host-only
```

`--no-publish` 不提交、不创建 tag、不 push/pull、不调用 gh/brew、不查找或修改 tap。`--offline` 对 Cargo 使用 `--locked --offline`，缺失目标架构时明确失败，不自动安装。两者可独立组合：未指定 `--offline` 时 Cargo 可能下载锁定依赖。

`release.sh <当前版本> --no-publish --offline` 同样是纯打包；指定其他版本会拒绝，不会先修改版本再发布。同版本目录只在 commit、版本、目标集合和校验和全部一致时复用。若有意重新构建同一版本，先手动保留旧目录并移走；脚本不会自动删除旧产物。

正式发布需要双架构。`--host-only` 产物只供本地验证，不能带占位校验和更新双架构 formula。

## 测试入口

本地、GitCode 执行环境和 GitHub CI 共用 `scripts/verify.sh`。准备 Bash、Python 3.10+、Git；
Rust 检查另外需要项目要求的 Rust 工具链和已缓存的锁定依赖，真实 SVN 回归需要 `svn`、`svnadmin`。
可先用 `command -v python3 git cargo svn svnadmin` 核对命令，依赖不全时停在环境准备阶段。
脚本不会安装工具或下载依赖；缺少锁定依赖时，需另行联网运行 `cargo fetch --locked` 后再重试。

```bash
# 默认只检查安装与发布脚本，不构建或发布真实安装包
bash scripts/verify.sh scripts
# 按范围执行；任一步失败返回非零，不继续后面的检查
bash scripts/verify.sh unit
bash scripts/verify.sh svn
bash scripts/verify.sh features
# 完整验证（脚本 → 普通测试 → 真实 SVN → 功能边界）
bash scripts/verify.sh all
```

所有 Cargo 命令均为 `--offline --locked`，功能边界覆盖无默认功能、仅 TUI 两种组合。
配置与缓存指向每次新建的临时目录，退出自动清理，不读取维护者的 svnui 配置与缓存。
预期各组测试显示 `OK` / `test result: ok`，功能检查成功退出；非零退出即验证失败，不能据此发布。
原有 `just test`、`just test-svn` 保留；也可用 `just verify-scripts`、`just verify` 调用共用入口。
没有顺带开启全仓严格 fmt/clippy，避免把历史问题混进发布加固。

### macOS 安装与升级验证

`.github/workflows/ci.yml` 的日常检查覆盖 Linux、macOS ARM64 和 Intel。
两个 macOS job 构建当前源码的二进制，执行真实归档、SHA256 校验、首次安装及覆盖旧版本的回归，
并检查仓库内 Homebrew formula 的 Ruby 语法。安装目标均为临时目录，不替换维护者的安装。

在 macOS 本地复现原生安装回归：

```bash
cargo build --offline --locked --bin svnui
SVNUI_TEST_BINARY="$PWD/target/debug/svnui" bash scripts/verify.sh scripts
```

预期 `test_native_binary_fresh_install_and_upgrade` 执行成功；未设置 `SVNUI_TEST_BINARY` 时，
此项会明确跳过，其他安装测试仍使用命令替身运行。下载请求由临时替身提供本地附件，
因此这些测试证明本机安装流程，公开 GitCode 下载、Homebrew 实际安装和跨平台运行结果仍需分别验收。

### 在 GitCode 执行环境中调用

GitHub Actions 配置只在 GitHub 生效，不会随源码迁移自动成为 GitCode 流水线。
为 GitCode 项目准备可检出待测提交、安装好上述工具和锁定依赖的执行环境后，
将工作目录设为仓库根目录，执行 `bash scripts/verify.sh all`，并以退出码作为流水线结果。
已有依赖缓存时不需要发布 Token；日志应保留被测提交 `git rev-parse HEAD` 和各组测试结果。

需要原生安装验收时，另在 ARM64 / Intel macOS 执行环境运行上面的原生安装命令。
若当前 GitCode 项目尚未配置执行器，先在本地跑同一入口并记录结果；这只表示本地验证完成，
不能标记为“GitCode CI 已运行通过”。实际远端流水线需配置执行器并推送这些文件后验证。

## 旧 GitHub 自动发布（归档说明）

此节仅适用于 origin 仍指向 GitHub 的旧 checkout，需要 GitHub CLI 和原 tap 写权限。
当前 GitCode 工作区会在旧自动入口修改版本或推送前停止，不按本节发布。
以下以新版本 `0.8.2` 为例；已发布版本（例如 `0.8.0`）不要重复发布：

```bash
./scripts/release.sh 0.8.2 --offline --tap-dir /绝对路径/homebrew-svnui
```

流程依次为：本地版本提交与 tag → 推源码提交 → 双架构构建和二进制版本检查 → 提升 staging 为版本目录 → 指定准确源码提交创建 Release → 回下载并校验所有附件 → 更新显式 tap 的 formula、提交和推送。

也可以分步执行：

```bash
./scripts/bump.sh 0.8.2
# bump 仅修改 package/lock 的 svnui 版本，提交并创建本地 tag；不构建、不联网。
git push origin HEAD
./scripts/dist.sh --offline --tap-dir /绝对路径/homebrew-svnui
```

发布前本地与远端已有 tag 都必须指向当前源码提交；创建新 Release 显式使用该提交。仅推源码提交，**不要同时推 tag 触发另一条 Actions 发布路径**。

省略 `--tap-dir` 时仅发布并验证 Release；不自动查找或同步其他本机 tap。`--no-push` 让 tap 只提交不推送；`--brew-update` 只有成功推送 tap 后才调用 brew。用户安装版本不会由脚本自动升级。

## 旧 GitHub 自动发布的失败恢复

- 构建或版本检查失败：既有版本目录不变，本次 staging 清理；版本提交及 tag 保留。按错误信息修复后重跑，不自动 reset。
- 同版本产物存在：先核对 manifest 及 SHA256SUMS，再复用；不一致则停止，不覆盖。
- GitHub API 查询失败：停止，不能把权限/网络失败当作“版本不存在”。
- Release 已存在：拒绝创建或上传，不能用 `--clobber` 覆盖；要改二进制应使用新版本。
- Release 创建失败：不修改 tap。
- Release 成功但回下载校验失败：保留已发布附件，停止 tap 更新，人工核验问题。
- Release 成功但 tap 失败：保留本地产物和 Release，仅重试 tap：

```bash
./scripts/dist.sh --tap-only --tap-dir /同一绝对路径/homebrew-svnui
```

恢复入口使用原来的干净源码 checkout 和 `dist/releases/<版本>`；重新下载附件比对本地 manifest 和校验和后才操作 tap，不重新构建或上传。tap push 失败而本地已提交时，再次执行会复用该提交并重试 push。脚本不自动 pull、合并或重写 tap 历史；发生分叉由维护者处理。

同版本任务使用 `dist/.release-<版本>.lock` 互斥；普通退出会清理。若进程被强制终止，先确认没有运行中的任务，再手动移除遗留锁与 `.stage-*` 目录。

## GitHub Actions 旧流程

此流程保留在 GitHub 副本中，不是 GitCode 的发布入口。不要为日常 GitCode 更新向 GitHub 推送 tag。
旧流程通过推送新 tag，或手动输入已存在的未发布 tag 触发。所有源码和 formula 模板 checkout 绑定该 tag，并核对 Cargo/lock 版本及源码提交。两个 macOS runner 原生构建、运行普通和 ignored 回归；发布使用与本地相同的 `dist.sh` 验证流程。

不要与本地发布同时运行。每 tag 的 Actions 通过 concurrency 互斥，脚本拒绝覆盖已有版本。跨本地与 Actions 的同时竞态仍可能有一方报错停止，不能依赖它实现跨机器互斥。

配置仓库 Variable `HOMEBREW_TAP_REPO=jc-p/homebrew-svnui` 和 Secret `HOMEBREW_TAP_TOKEN`（仅该 tap 的 Contents 写权限）。未配置时明确 warning，Release 保留，tap 跳过。凭据不写入 clone URL。

如果只有 tap 失败，可手动运行 workflow，输入已发布 tag 并勾选 `tap_only`。这会跳过构建及上传，下载原始附件、核对 manifest/source，然后重试 tap。工作流配置的静态检查与替身测试不能代替远端实际执行；推送获授权后需核验 Actions 状态。

安装或升级由用户单独执行：

```bash
brew tap jc-p/svnui https://gitcode.com/pjc/svnui.git
brew upgrade jc-p/svnui/svnui
svnui --version
```

## 发布后的下载与文档核验

- 确认 Release 的双架构附件、`SHA256SUMS`、`manifest.json` 都可下载，且版本与 tag 对应。
- 更新 [README](README.md) 的当前正式版、双架构直链和指定版本示例，以及 [Q&A](docs/qa.md) 中的手动安装示例和适用版本。
- 下载脚本 `install.sh` 默认从 GitCode 查询最新正式版，`--version` 可固定已发布版本；GitHub 下载需显式选择。先跑安装脚本回归，再安装到临时目录验证；不要覆盖现有用户程序作为测试。
- README 的国内安装命令使用不可变 Git Blob 的 `install.sh`，推送文档后核对公开脚本可访问。Release 说明应链接 README 下载区及 Q&A。
- 验证 Homebrew formula 是否同步；未同步时明确告知使用 Release 或下载脚本，不能把 Release 成功当成 tap 成功。
- 将本次实际遇到的问题、原因、恢复步骤与适用版本补入 Q&A；不覆盖旧版本二进制来修正文档。

```bash
bash -n install.sh
python3 -B -m unittest discover -s tests -p install_script.py
```

## GitCode 主发布流程

GitCode 项目为 `https://gitcode.com/pjc/svnui`。同一仓库提供源码、安装脚本和 `Formula/svnui.rb`；
GitHub 仓库与旧 tap 保留现状，不是主发布的前置步骤。`dist.sh` 不会自动上传 GitCode。

1. 在干净工作区提交需求、更新日志等改动，再创建新版本提交与本地 tag，离线打包。
   以下以尚未发布的 `0.8.2` 为例；已有版本目录或 tag 不覆盖。

```bash
./scripts/bump.sh 0.8.2
./scripts/dist.sh --no-publish --offline
```

2. 确认 `dist/releases/<版本>` 的 manifest 源码提交、版本及双架构 SHA256，再推送源码和 tag 到 GitCode：

```bash
git push origin main refs/tags/0.8.2
```

3. 在 GitCode 项目「发行版」中选择已有 tag，上传该目录的两份 `.tar.gz`、`SHA256SUMS`、`manifest.json`，再发布。
   使用刚验证的原附件，不重打包、不覆盖原版本；说明中记录 manifest 对应的源码提交。
4. 用不带 Cookie、Token 的请求下载全部四份附件，逐一比对本地校验和。公开下载地址为：

```text
https://gitcode.com/pjc/svnui/releases/download/<版本>/<附件名>
```

5. 只有匿名下载及校验通过后，更新本仓库 `Formula/svnui.rb` 的双架构地址、SHA256 和版本测试，
   并更新 README / Q&A 的国内版本入口。提交推送到 GitCode `main` 后，再从临时安装目录验证安装脚本。

```bash
bash install.sh --source gitcode --version <版本> --bin-dir /临时可写目录/bin
```

6. 本机发布完成并通过公开附件、临时安装校验后，自动将本次正式版安装到维护者本机的
   `~/.local/bin/svnui`，作为每次发包的收尾步骤，不再单独等待升级确认。

```bash
bash install.sh --source gitcode --version <版本> --bin-dir "$HOME/.local/bin"
command -v svnui
svnui --version
```

核对 PATH 首选程序是该安装文件，版本号与本次发布一致，并将安装后的二进制与已验证的本机架构归档逐字节比对。
安装失败时保留已有程序，分别报告发行版发布状态与本机升级状态；不要把发布成功视为本机已升级。
磁盘文件升级不会替换已运行的旧 TUI 进程，用户需退出旧界面后重新运行。

国内入口默认通过 `https://api.gitcode.com/api/v5/repos/pjc/svnui/releases/latest?type=latest` 查询最新正式版，校验正式版状态与版本号后下载；`--version` 可固定版本并跳过查询。
安装脚本当前使用官网文件页“下载”按钮提供的 `https://raw.gitcode.com/pjc/svnui/blobs/<Git blob>/install.sh` 不可变地址；
可用 `git rev-parse <版本>:install.sh` 核对 blob。更新 README 前匿名下载，并与该版本的 Git blob 逐字节比对。
1.0.7 发布时，旧原始脚本 API `https://api.gitcode.com/api/v5/repos/pjc/svnui/raw/install.sh?ref=<源码提交>` 返回 429；
旧的 raw 引用路径也曾返回 403，不应只凭域名推断可用。以实际匿名下载及内容比对为准。
上传、匿名下载或校验失败时，保留已有版本和现有 formula，不切换到未验证的附件。

安装脚本的不可变入口须包含自动查询逻辑；GitCode 最新版本 API 返回 429 时，README 当前正式版命令显式传 `--version` 跳过查询，并验证该命令可安装。下载地址不可用或内容不一致时，保留已验证的入口，先修复下载链路。
历史上 0.8.1 发布时沿用 `5acfbc1a896b17a6a69741e260a47cb56ad9fd5f/install.sh`，通过显式参数下载新版本；该旧脚本要求指定版本。
