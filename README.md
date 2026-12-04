# svnui
[![zread](https://img.shields.io/badge/Ask_Zread-_.svg?style=for-the-badge&color=00b0aa&labelColor=000000&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB3aWR0aD0iMTYiIGhlaWdodD0iMTYiIHZpZXdCb3g9IjAgMCAxNiAxNiIgZmlsbD0ibm9uZSIgeG1sbnM9Imh0dHA6Ly93d3cudzMub3JnLzIwMDAvc3ZnIj4KPHBhdGggZD0iTTQuOTYxNTYgMS42MDAxSDIuMjQxNTZDMS44ODgxIDEuNjAwMSAxLjYwMTU2IDEuODg2NjQgMS42MDE1NiAyLjI0MDFWNC45NjAxQzEuNjAxNTYgNS4zMTM1NiAxLjg4ODEgNS42MDAxIDIuMjQxNTYgNS42MDAxSDQuOTYxNTZDNS4zMTUwMiA1LjYwMDEgNS42MDE1NiA1LjMxMzU2IDUuNjAxNTYgNC45NjAxVjIuMjQwMUM1LjYwMTU2IDEuODg2NjQgNS4zMTUwMiAxLjYwMDEgNC45NjE1NiAxLjYwMDFaIiBmaWxsPSIjZmZmIi8%2BCjxwYXRoIGQ9Ik00Ljk2MTU2IDEwLjM5OTlIMi4yNDE1NkMxLjg4ODEgMTAuMzk5OSAxLjYwMTU2IDEwLjY4NjQgMS42MDE1NiAxMS4wMzk5VjEzLjc1OTlDMS42MDE1NiAxNC4xMTM0IDEuODg4MSAxNC4zOTk5IDIuMjQxNTYgMTQuMzk5OUg0Ljk2MTU2QzUuMzE1MDIgMTQuMzk5OSA1LjYwMTU2IDE0LjExMzQgNS42MDE1NiAxMy43NTk5VjExLjAzOTlDNS42MDE1NiAxMC42ODY0IDUuMzE1MDIgMTAuMzk5OSA0Ljk2MTU2IDEwLjM5OTlaIiBmaWxsPSIjZmZmIi8%2BCjxwYXRoIGQ9Ik0xMy43NTg0IDEuNjAwMUgxMS4wMzg0QzEwLjY4NSAxLjYwMDEgMTAuMzk4NCAxLjg4NjY0IDEwLjM5ODQgMi4yNDAxVjQuOTYwMUMxMC4zOTg0IDUuMzEzNTYgMTAuNjg1IDUuNjAwMSAxMS4wMzg0IDUuNjAwMUgxMy43NTg0QzE0LjExMTkgNS42MDAxIDE0LjM5ODQgNS4zMTM1NiAxNC4zOTg0IDQuOTYwMVYyLjI0MDFDMTQuMzk4NCAxLjg4NjY0IDE0LjExMTkgMS42MDAxIDEzLjc1ODQgMS42MDAxWiIgZmlsbD0iI2ZmZiIvPgo8cGF0aCBkPSJNNCAxMkwxMiA0TDQgMTJaIiBmaWxsPSIjZmZmIi8%2BCjxwYXRoIGQ9Ik00IDEyTDEyIDQiIHN0cm9rZT0iI2ZmZiIgc3Ryb2tlLXdpZHRoPSIxLjUiIHN0cm9rZS1saW5lY2FwPSJyb3VuZCIvPgo8L3N2Zz4K&logoColor=ffffff)](https://zread.ai/xiaoyang111222/cn-math-taxonomy)

**看清每一处改动，掌控每一次提交。**

svnui 是一个用 Rust 构建的 **Subversion 终端工作台**。改动文件树、彩色 diff、提交编辑、版本历史与冲突对比，都在同一个终端窗口里。
键盘连续操作，鼠标点选勾选；从检查改动到完成提交，把每天的 SVN 工作做得清楚、顺手。

接入已有的 **Codex CLI**，还可以根据勾选文件生成提交说明候选。说明可编辑，范围可核对，最后由你决定提交。

[下载安装](#下载与安装) · [快速上手](#快速上手) · [功能亮点](#可以做什么) · [快捷键](#tui-键位) · [接入 Codex](#ai-生成提交信息) · [Q&A](docs/qa.md) · [更新日志](CHANGELOG.md)

![svnui 工作台：左侧选择文件与提交范围，右侧阅读差异，顶栏切换项目和工具](docs/images/overview.png)

> 1.0.1 的 Tokyo Night 界面，由实际 TUI 渲染生成。配图使用临时 SVN 仓库与演示数据。

## 可以做什么

- **改动与上下文，一起看。** 在改动树和全部文件之间切换，搜索路径、展开目录，在右侧阅读 diff 或文件内容。还支持图片、CSV、Excel 和 Word（.docx）预览。
- **提交范围，自己掌控。** 先勾选再提交；搜索和折叠后保留有效选择，目录可批选文件改动，提交前再核对完整清单。
- **提交说明，写到满意再交。** 多行编辑、会话草稿保留、提交信息自动留存与复制，再按需接入 Codex 生成可编辑候选。
- **历史，追到具体文件。** 双击文件或目录查看路径历史；查看整个工作副本的提交、打开某次提交里单个文件的 diff，也能做版本对比和逐行追溯（blame）。
- **冲突，摆在一起比。** 宽屏并排阅读本地、传入和工作文件三份内容，窄屏按焦点切换；执行处理前核对文件与操作范围。
- **想做什么，直接搜。** 打开“命令与帮助”，搜索操作名、实际快捷键或使用说明；方向键选择，Enter 执行操作，危险操作继续保留确认。
- **多个工作副本，随时切换。** `Ctrl+p` 打开工作区列表；也可浏览远端目录并检出，在分支与标签面板创建分支、创建标签、切换分支或预演合并。

普通使用无需 Rust 或 Yazi。界面使用 Nerd Fonts 图标，请在终端选择 Nerd Fonts 3.3+ 字体（建议 Mono 变体，如 JetBrainsMono Nerd Font Mono）。SVN 操作需要本机安装 `svn` 并配置仓库访问权限。

主仓库与后续更新以 [GitCode：pjc/svnui](https://gitcode.com/pjc/svnui) 为准；
[GitHub](https://github.com/jc-p/svnui) 保留历史副本，不保证同步后续版本。

## 下载与安装

当前正式版 **[1.0.8（GitCode 国内下载）](https://gitcode.com/pjc/svnui/releases/1.0.8)**，提供 macOS 11+ 的双架构安装包。
0.8.1 起在 GitCode 独立发布；GitHub 保留 [0.8.0 历史版本](https://github.com/jc-p/svnui/releases/tag/0.8.0)。
下载二进制无需 Rust；使用 SVN 功能需要本机有 `svn`，可先运行 `svn --version --quiet` 检查。
Linux 等其他系统请[从源码构建](#从源码构建)。

### 一条命令安装或升级（推荐）

```bash
curl -fsSL 'https://raw.gitcode.com/pjc/svnui/blobs/b1ac87208606faaefb6f893fd975079d50c49189/install.sh' | bash -s -- --version 1.0.8
```

脚本识别当前终端架构，从 GitCode 下载指定正式版，校验 SHA256 和二进制版本，
再安装到 `~/.local/bin/svnui`。不需要 sudo，不修改 shell 配置；下载、校验或新程序启动失败时保留旧安装。
推荐命令固定到已验证的当前正式版，跳过最新版本 API 查询；GitCode API 暂时限流（HTTP 429）时也可安装。
省略 `--version` 时，脚本仍支持查询最新正式版；查询失败会停止并保留已有安装。
脚本链接固定到已验证的不可变 Git Blob，避免分支原文地址不可用或更新时内容漂移。

首次安装后，将用户目录加入当前终端的 PATH 并核对版本：

```bash
export PATH="$HOME/.local/bin:$PATH"
hash -r
svnui --version
```

需要永久生效时，将 `export PATH="$HOME/.local/bin:$PATH"` 加入 `~/.zshrc`（Bash 用户用 `~/.bashrc`）。
指定版本或安装目录：

```bash
curl -fsSL 'https://raw.gitcode.com/pjc/svnui/blobs/b1ac87208606faaefb6f893fd975079d50c49189/install.sh' | bash -s -- --version 1.0.8 --bin-dir "$HOME/.local/bin"
```

GitHub 保留 0.8.0 的历史安装入口，后续新版本请使用 GitCode：

```bash
curl -fsSL https://raw.githubusercontent.com/jc-p/svnui/0.8.0/install.sh | bash -s -- --version 0.8.0
```

不想执行在线脚本，可以使用下面的官方安装包，按 [Q&A 的手动安装步骤](docs/qa.md#manual-install) 校验并安装。
GitHub 网页或脚本域名连接失败时，优先使用 GitCode 国内入口。

### 直接下载安装包

| Mac 类型 | `uname -m` | 1.0.8 安装包 |
|---|---|---|
| Apple Silicon（M 系列） | `arm64` | [下载 ARM64](https://gitcode.com/pjc/svnui/releases/download/1.0.8/svnui-1.0.8-aarch64-apple-darwin.tar.gz) |
| Intel，或运行在 Rosetta 下的终端 | `x86_64` | [下载 x86_64](https://gitcode.com/pjc/svnui/releases/download/1.0.8/svnui-1.0.8-x86_64-apple-darwin.tar.gz) |

[SHA256SUMS](https://gitcode.com/pjc/svnui/releases/download/1.0.8/SHA256SUMS) ·
[源码提交与产物清单](https://gitcode.com/pjc/svnui/releases/download/1.0.8/manifest.json) ·
[国内发行版列表](https://gitcode.com/pjc/svnui/releases)

选择 `svnui-版本-架构.tar.gz`，Release 页面里的 **Source code** 是源码，不是可直接运行的程序。
不确定架构时先执行 `uname -m`，不要凭文件名猜。

### Homebrew

首次安装使用 GitCode 仓库内的 formula，tap 名仍为 `jc-p/svnui`：

```bash
brew tap jc-p/svnui https://gitcode.com/pjc/svnui.git
brew install jc-p/svnui/svnui
```

**已经添加过 GitHub tap 的用户，先按 [Q&A 换源](docs/qa.md#domestic-tap)**；
只给 Homebrew 本体配置中科大等镜像，不会更换自定义 tap 和安装包的下载地址。
若 Homebrew 提示第三方 tap 未受信任，再按提示执行 `brew trust --tap jc-p/svnui`。
升级前先核对 formula 提供的版本：

```bash
brew update
brew info jc-p/svnui/svnui
brew upgrade jc-p/svnui/svnui
```

GitCode Release 与仓库内 formula 分别更新；如果 formula 尚未提供需要的版本，使用上面的安装脚本或直接下载。
GitHub 的旧 tap 保留历史版本，后续升级请先切换到 GitCode。
不混用安装来源时更容易升级；已有多个 `svnui` 时见 [Q&A：升级后仍运行旧版](docs/qa.md#old-version)。

### 从源码构建

需要 Rust 1.88+、Git，以及使用 SVN 功能时所需的 `svn`。

```bash
git clone https://gitcode.com/pjc/svnui.git
cd svnui
cargo build --release --locked
mkdir -p "$HOME/.local/bin"
./install-local.sh --no-build
```

这会构建 `main` 的当前源码；复现特定发布版本时，在构建前先 `git checkout 1.0.8`。
首次构建可能下载依赖；使用 `--locked` 保持依赖版本一致。

### 本地源码更新

```bash
mkdir -p "$HOME/.local/bin"
./install-local.sh
```

`install-local.sh` 离线构建当前源码，校验安装结果与 PATH；它与下载预编译包的 `install.sh` 用途不同。
依赖未缓存时先执行 `cargo fetch --locked`。默认安装到 `~/.local/bin`，与正式版下载脚本保持一致；需要其他目录时使用 `--bin-dir DIR`。
更新完成后退出旧界面，重新运行 `svnui tui`。

## 快速上手

首次在这台机器上接入仓库，先按 [Q&A：首次接入与初始化](docs/qa.md#first-run) 完成证书核验、认证和检出；已有工作副本可直接从下面开始。

进入已有 SVN 工作副本，检查环境后打开界面：

```bash
cd /path/to/your/working-copy
svnui probe
svnui tui
```

`probe` 应识别出 SVN 路径、版本和工作副本根。首次连接失败时，按 [认证与证书说明](docs/qa.md#authentication) 处理后再进入。
也可直接运行 `svnui`；交互式终端默认进入 TUI，不在工作副本中时进入项目选择或检出界面。

第一次提交只需四步：

1. 用 `↑↓` / `j/k` 选择文件，在右侧阅读 diff；`Tab` 切到预览后可翻页。
2. 按 `Space` 勾选要提交的文件；选中目录时会批选其中的文件改动。未纳管项先用 `a` 添加。
3. 按 `C` 打开提交框，写说明。`Enter` 换行，`Ctrl+G` 生成候选，`Ctrl+O` 找回自己以前写过的说明。
4. 核对文件清单和说明，按 `Ctrl+S` 提交。`Esc` 返回时保留本次会话的草稿。

如果只提交部分文件，请先勾选。未勾选时按 `C` 会自动选择全部可提交改动，提交前务必核对文件清单。

**主面板只用 `q` 退出。** `Esc` 逐层返回或清空过滤；输入框中的 `q`、`?` 都是文字。
有疑问按 `Ctrl+Y` 查看帮助，非输入状态也可按 `?`。

## 界面与操作

### 命令与帮助

![命令与帮助：常用操作优先，按组展示并统一搜索，Enter 执行所选操作](docs/images/help.png)

打开后按“常用操作、文件操作、历史与对比、提交与说明、分支与标签、仓库与同步、导航、使用说明”分组展示。直接输入操作名称、快捷键或说明关键词，搜索覆盖所有分组；方向键选择，`Enter` 执行所选操作。分支和标签命令直接打开对应表单，删除、撤销、提交等继续沿用原有范围核对与确认，不绕过验证。

面板按当前页面提供操作；在预览中也可进入文件树和顶部工具对应的常用操作。键位读取实际绑定，`l` 与 `L` 保留不同含义。使用说明也在统一搜索中，选中后 `Enter` 阅读，`Esc` 返回结果或关闭；`Ctrl+U` 清空查询。支持中文、粘贴和光标编辑，普通字符仅查询，只有明确确认所选操作后才执行。

### 鼠标选择与复制

鼠标默认开启：单击文件行查看 diff，双击文件或目录名称查看该路径的历史（与 `l` 相同）；右上角“历史”仍查看整个工作副本（与 `L` 相同）。点击复选框勾选，点击目录箭头展开或收起；这些控件不触发双击历史。滚轮作用于指针所在面板；导航、提交入口、提交框按钮与弹层右上角 `×` 可以点击，键盘操作继续可用。

工作台由文件树和 diff 组成；顶栏项目名可点击切换副本，历史、远端、分支及帮助直接显示为工具入口。快捷键可在帮助面板查看。提交通过状态栏入口或提交快捷键按需打开，返回后保留草稿。底栏“查看工作区”显示项目切换的实际快捷键（默认 `Ctrl+p`），也可点击进入项目列表；`Ctrl+n` 继续查看通知。

要用终端拖选复制，先点击右上角鼠标图标关闭捕获，预期图标切换为关闭状态。在文件树或预览中按 `M` 恢复；编辑框里的 `M` 仍作为文字。关闭捕获后终端不再发送点击，需使用快捷键恢复。

如果启动后没有鼠标响应，检查已有 `[ui]` 配置中的 `mouse`；显式 `mouse = false` 会保持关闭。改为 `true` 并重启后，应在右上角看到启用状态的鼠标图标。自定义过鼠标快捷键时，以实际绑定代替 `M`。

### 提交说明可以慢慢写

![提交面板：核对文件清单，编辑多行提交说明](docs/images/commit.png)

返回文件树不会清空草稿。通过提交框成功提交后，实际提交的完整信息会自动保存到本机历史；多行正文和格式一并保留，重启后仍可查看。
主面板或提交框按 `Ctrl+O` 打开“提交信息历史”，列表按当前项目显示，最新在前；选中后按 `Enter` 复制全文，返回后可粘贴复用。无需填写用户名，也不查询 SVN 作者日志。完整操作见 [提交信息历史](docs/tui-keymap.md#提交框)。

### 外观、提示与文件预览

内置 Catppuccin、Nord、Tokyo Night、终端配色和无色模式，设置方法见 [主题配置](docs/theme.md)。
`●` / `○` 表示焦点，文件类型、面板标题及通知等级使用 Nerd Fonts 图标；SVN 状态仍保留 `M/A/D/C/?` 等字母。普通提示在右上角，按 `Ctrl+N` 查看全文，各页面使用相同入口。

本地文件可独立预览，无需先进入 SVN 工作副本：

```bash
svnui preview ./notes.txt
svnui preview ./diagram.png
svnui preview ./report.xlsx
```

支持文本、常见图片、CSV/TSV、Excel 和 Word（.docx）；默认上限 2 MiB，超出时显示原因。
也可预览远端 SVN 目录：`svnui preview "https://svn.example.com/repo/trunk/project/"`。
详见 [预览操作与限制](docs/tui-keymap.md#预览区)。

## TUI 键位

常用操作如下；`Ctrl+Y` 查看帮助、`Ctrl+N` 查看通知。提交框内这两个键用于编辑，帮助和通知点击框内按钮：

| 任务 | 按键 | 说明 |
|---|---|---|
| 选择 / 阅读 | `↑↓` / `j/k`、`Tab` | 移动光标，切换文件树与预览 |
| 选择提交范围 | `Space`、`Ctrl+A` | 勾选当前项；全选当前筛选内改动 |
| 提交 | `C` → `Ctrl+S` | 编辑说明，再确认提交 |
| 提交信息历史 | `Ctrl+O` | 自动保存本机成功提交的信息，选中后复制全文 |
| 搜索 / 刷新 | `/`、`R` | 搜路径；重新扫描工作副本 |
| 提交历史 / 项目 | `l`、`L`、`Ctrl+P` | 当前文件或目录历史；整个工作副本历史；切换工作副本 |
| 帮助 / 返回 / 退出 | `Ctrl+Y`、`Esc`、`q` | 帮助；逐层返回；退出主面板 |

注意大小写：`r` 丢弃本地改动，`R` 刷新；`d` 删除版本项及本地文件，`D` 保留本地文件。
危险操作会先列范围确认，执行前请核对清单。

提交说明支持终端式编辑：`Ctrl+A/E` 跳到行首/尾，`Ctrl+U/K` 删除到行首/尾，`Ctrl+W` 删除前一个词，`Alt+B/F` 按词跳转。点击“清空”可清理整份说明，`Ctrl+Z` 撤销、`Ctrl+R` 重做、`Ctrl+Y` 恢复最近删除的文本。

[TUI 完整键位与边界说明](docs/tui-keymap.md) · [Yazi 插件键位（可选）](docs/keymap.md)

## AI 生成提交信息

提交框按 `Ctrl+G` 生成可编辑候选，不自动提交。未启用 AI 或请求失败时使用本地规则，并显示来源或失败原因。
**升级 svnui 会保留原配置，不会自动启用或切换到 Codex。** 已有 Codex CLI 的用户按下面三步接入；
尚未安装 CLI 或只有 Codex 桌面端的用户，先看[首次安装与登录](docs/ai-commit.md#准备-codex-cli)。

**1. 检查本机 Codex，并定位 svnui 配置文件。** 在准备启动 svnui 的终端中，进入 SVN 工作副本后运行：

```bash
cd /path/to/your/working-copy
codex --version
codex login status
svnui config --init
svnui config --path
```

登录不可用时先运行 `codex login`，完成后重新检查。`--init` 只补缺失的配置，不覆盖已有文件；
`--path` 打印实际路径，默认是 `~/.config/svnui/config.toml`，也支持 `SVNUI_CONFIG` / `XDG_CONFIG_HOME`。

**2. 打开上一步打印的文件，修改已有 `[llm]` 段中的对应字段。** 没有该段时再添加：

```toml
[llm]
enabled = true
provider = "codex"
codex_bin = "codex"
timeout_secs = 90
send_diff = false
```

保存时避免重复的 `[llm]` 或同名字段。`svnui llm --preset codex` 只打印上面的配置示例，不写配置；
不要用 `>` 将示例覆盖到整个配置文件。无需另填模型地址和 Key，Codex CLI 读取自己的配置与登录。

**3. 验证后重新打开界面。** 以下检查不需要进入 SVN 工作副本：

```bash
svnui llm
svnui llm --test
```

第一条应显示 `预设: codex`、`启用: true`；第二条会发送最小请求，成功时显示 `连通正常` 和 `通道: Codex CLI`。
自检不发送工作副本内容，会使用模型服务额度。保存配置后退出旧界面，在 SVN 工作副本中重新运行 `svnui tui`，
勾选文件 → `C` → `Ctrl+G` 生成候选，再人工核对后提交。
默认只发送勾选文件路径和状态；`send_diff = true` 才附带差异正文。

接入失败、旧 HTTP 配置迁移、团队分发与数据范围见 [AI 提交说明指南](docs/ai-commit.md)。

## 文档与开发

- [TUI 快捷键与操作说明](docs/tui-keymap.md)：选择范围、提交、历史、冲突与确认框。
- [命令行、构建与开发](docs/advanced.md)：分支操作、参数、缓存与 feature 开关。
- [命令参考](docs/cli.md) · [主题配置](docs/theme.md) · [发布流程](PUBLISH.md)。
- [Q&A](docs/qa.md)：安装、认证、旧版本、复制输入、模型与发布中遇到的问题。
- [专项故障排查](docs/troubleshooting.md)：Yazi、树冲突和 SVN 路径。

## License

[MIT](LICENSE)
