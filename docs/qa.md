# Q&A

适用于 svnui 1.0.0；历史修复的起始版本在对应章节说明。先运行 `svnui --version`、`command -v svnui`，确认正在使用哪个程序。
本文集中记录实际遇到的问题；发布与源码步骤另见 [PUBLISH.md](../PUBLISH.md)，配色选项见 [主题配置](theme.md)。

[下载与安装](#manual-install) · [认证与证书](#authentication) · [AI 提交信息](#ai-commit) · [外观与输入](#appearance) ·
[文件树与撤销](#selection) · [构建与发布](#publishing) · [其他排查](#other-troubleshooting)

<a id="manual-install"></a>
## 下载与安装

### Q：应该下载哪个文件？Source code 能直接运行吗？

官方二进制目前提供 macOS 11+ 两种架构。执行 `uname -m`：`arm64` 选择
`aarch64-apple-darwin`，`x86_64` 选择 `x86_64-apple-darwin`。Rosetta 终端可能报告 `x86_64`，
此时选择 Intel 包也可以在该运行环境中使用。

下载 [GitCode 国内发行版](https://gitcode.com/pjc/svnui/releases) 中的 `svnui-版本-架构.tar.gz`。
**Source code** 是源码，需要 Rust 编译。其他系统没有对应预编译包时，从源码构建，不要尝试运行 macOS 包。
无法判断架构时停在 `uname -m` 的检查结果，不要关闭系统保护来强行运行不匹配的程序。

### Q：不用在线安装脚本，怎样手动安装？

以 Apple Silicon 的 1.0.0 为例：将 [安装包](https://gitcode.com/pjc/svnui/releases/download/1.0.0/svnui-1.0.0-aarch64-apple-darwin.tar.gz)
和 [SHA256SUMS](https://gitcode.com/pjc/svnui/releases/download/1.0.0/SHA256SUMS) 下载到 `~/Downloads`。

先校验实际下载的那一个包，预期显示文件名与 `OK`：

```bash
cd "$HOME/Downloads"
awk '$2 == "svnui-1.0.0-aarch64-apple-darwin.tar.gz"' SHA256SUMS | shasum -a 256 -c -
```

只在校验通过后安装；Intel 用户将文件名中的 `aarch64` 换成 `x86_64`：

```bash
mkdir -p "$HOME/.local/bin"
tar -xzf svnui-1.0.0-aarch64-apple-darwin.tar.gz -C "$HOME/.local/bin" svnui
chmod 755 "$HOME/.local/bin/svnui"
"$HOME/.local/bin/svnui" --version
```

预期版本为 `svnui 1.0.0`。校验失败或下载内容不是 tar.gz 时，停止安装并重新下载官方附件。
不要把 `shasum -c SHA256SUMS` 对“未下载的另一架构包”的缺失提示误认为当前包损坏。

### Q：GitHub 下载失败，或者下载回来的是 HTML？

优先使用 [README 的 GitCode 国内安装入口](../README.md#下载与安装)，脚本、校验清单和安装包均从国内地址取得，
不要求下载者登录或提供 Token。不指定版本时，脚本通过 GitCode 官方 API 查询最新正式版；
需要固定版本时可传 `--version 1.0.0`。查询或校验失败会停止安装，保留已有程序。

也可使用 GitHub 原始 Release 附件。`curl` 需要 `-L` 跟随跳转、`-f` 在 HTTP 错误时失败；
本项目安装脚本已包含这两项，并检查 SHA256、压缩包内容和二进制版本。
本次实测遇到过 `github.com:443` 超时、`raw.githubusercontent.com` 连接重置，但 GitHub API 仍可用。
这不是“Release 不存在”；源码脚本域名和 Release 附件域名也可能分别被网络策略阻断。

如果已安装且能够使用 GitHub CLI，可通过它下载官方附件，再按上面的手动步骤校验安装。
以下命令用于 GitHub 保留的 0.8.0 历史版本；新版本使用 GitCode。Intel 用户将 `aarch64` 替换为 `x86_64`：

```bash
mkdir -p "$HOME/Downloads/svnui-0.8.0"
gh release download 0.8.0 --repo jc-p/svnui \
  --pattern 'svnui-0.8.0-aarch64-apple-darwin.tar.gz' \
  --pattern SHA256SUMS --dir "$HOME/Downloads/svnui-0.8.0"
cd "$HOME/Downloads/svnui-0.8.0"
awk '$2 == "svnui-0.8.0-aarch64-apple-darwin.tar.gz"' SHA256SUMS | shasum -a 256 -c -
```

此时手动安装使用 0.8.0 文件名，并从当前目录执行，无需再切回 `~/Downloads`。
GitHub CLI 也无法访问时，先处理本机网络；不会自动改走未知镜像，也不能跳过校验安装。

<a id="domestic-tap"></a>
### Q：Homebrew 已配国内镜像，为什么 svnui 更新仍连接 GitHub？

Homebrew 本体镜像不覆盖第三方 tap。旧的 `jc-p/svnui` 来自 GitHub，需重新注册到 GitCode。
先确认旧 tap 内没有自己修改或新增的 formula；无法判断时先使用 README 的国内安装脚本，不移除旧 tap。
以下操作仅重新注册 tap，不卸载已经安装的 svnui：

```bash
brew untap --force jc-p/svnui
brew tap jc-p/svnui https://gitcode.com/pjc/svnui.git
brew info jc-p/svnui/svnui
```

预期 `brew info` 显示 1.0.0，并使用 GitCode 下载地址。然后升级：

```bash
HOMEBREW_NO_AUTO_UPDATE=1 brew upgrade jc-p/svnui/svnui
svnui --version
```

这里只跳过本次其他 tap 的自动刷新；后续 `brew update` 会从 GitCode 更新此 tap。
若升级后版本仍旧，见[程序路径检查](#old-version)。不需要改全局 Git URL 重写或关闭 TLS 校验。

### Q：macOS 提示“无法打开”或开发者无法验证？

浏览器下载的程序可能带有 quarantine 属性。先核对官方来源和 SHA256，
再通过“系统设置 → 隐私与安全性 → 仍要打开”处理。

检查具体程序是否带有该属性：

```bash
xattr "$HOME/.local/bin/svnui"
```

确认来源后，如确需通过命令处理，只移除这个文件的 quarantine 属性：

```bash
xattr -d com.apple.quarantine "$HOME/.local/bin/svnui"
"$HOME/.local/bin/svnui" --version
```

如果属性本就不存在，不需要执行移除命令。不要全局关闭 Gatekeeper，也不要对整个目录递归移除属性。

<a id="old-version"></a>
### Q：安装成功，为什么提示 command not found，或者还是旧版本？

安装到 `~/.local/bin` 不会自动修改 shell 配置。本机也可能同时存在 Homebrew、
`/usr/local/bin` 和用户目录里的多个程序，版本号相同也不代表二进制内容相同。

```bash
type -a svnui
"$HOME/.local/bin/svnui" --version
export PATH="$HOME/.local/bin:$PATH"
hash -r
svnui --version
```

预期 `command -v svnui` 指向用户目录。需要永久生效时将该 `export` 加入 `~/.zshrc` 或 `~/.bashrc`。
退出已经打开的旧 TUI 后再启动，新安装不会替换内存中仍在运行的旧进程。

### Q：安装到 /usr/local/bin 需要 sudo，怎么办？

下载脚本默认安装到可写的 `~/.local/bin`。源码更新也可以指定同一目录：

```bash
mkdir -p "$HOME/.local/bin"
./install-local.sh --bin-dir "$HOME/.local/bin"
```

`install-local.sh` 构建当前源码；`install.sh` 下载已发布的二进制。无需覆盖由 root 管理的旧文件。

### Q：为什么运行 SVN 功能时提示没有 svn？

svnui 是界面和命令封装，SVN 操作仍调用本机 `svn`。检查并安装：

```bash
svn --version --quiet
brew install subversion
svnui probe
```

已有自定义 SVN 时，在配置的 `[svn]` 段设置 `svn_path`，也可用 `SVNR_SVN=/绝对路径/svn`。
独立预览本地文件 `svnui preview ./README.md` 不需要 SVN；网络仓库预览仍需要。

### Q：必须输入 svnui tui 吗？不在工作副本里能启动吗？

交互式终端直接运行 `svnui` 默认进入 TUI；没有当前工作副本时进入已知项目列表，
没有已知项目时进入检出界面。自动化脚本应显式使用 CLI 子命令，TUI 需要真实终端。
旧 README 中“子命令必填”的说明已经过时。

<a id="authentication"></a>
## 认证、证书与仓库权限

### Q：命令行 svn 能登录，TUI 为什么还提示认证失败？

svnui 的 SVN 调用带 `--non-interactive`，不能在界面里回答用户名、密码或证书确认。
先在普通终端完成认证，再进入 TUI。URL 要使用自己有权限的项目路径：

```bash
svn info "https://svn.example.com/repo/trunk/project/" --username yourname
```

按 SVN 提示输入密码并选择是否缓存；成功时应显示该路径的信息。不要把真实密码写进命令或截图。
能否保存取决于本机 SVN 的缓存策略与凭据存储；若下次仍要求密码，先检查 SVN 配置及系统钥匙串是否可用。

已有可用缓存时，可验证 svnui 的非交互调用：

```bash
svnui login "https://svn.example.com/repo/trunk/project/" -u yourname
```

`svnui login` 不会弹出密码输入框。省略 URL 时仅适用于当前工作副本；未检出时要传完整 URL。
检出面板的用户名、密码留空时，SVN 会尝试使用已有缓存，不代表匿名访问。

### Q：凭据存在哪里？密码改了怎么恢复？

SVN 的认证元数据通常在 `~/.subversion/auth/`，例如 `svn.simple/`；密码也可能交给系统钥匙串。
缓存按服务器声明的认证域（realm）匹配，同一认证域可能服务多个仓库。
先用上面的 `svn info ... --username ...` 重新认证，再验证 svnui；不要打印或分享缓存文件内容。

不要为单个仓库的问题直接运行 `svnui login --logout`：它会清理所有仓库的本地认证缓存。
如果怀疑缓存损坏，应先确认受影响的认证域，再针对该条记录处理。

### Q：自建或内网服务器报 SSL 证书校验失败怎么办？

先确认访问的是正确服务器；优先修复服务器证书或配置受信任的内部 CA。
原生 SVN 可交互确认的证书问题，TUI 不一定能处理，部分 `other` 类型失败也不能永久接受。
确认服务器可信且确需放行时，可单次执行：

```bash
svnui --trust-cert update
# 或启动 TUI
svnui --trust-cert tui
```

也可在当前 shell 设置 `export SVNUI_TRUST_CERT=1`，或在配置已有 `[svn]` 段中设置 `trust_cert = true`。
旧名 `SVNR_TRUST_CERT` 仍兼容。写入 shell 配置后，需重开终端才会影响新进程。
只检查开关是否开启可运行 `printenv SVNUI_TRUST_CERT`，不要输出所有环境变量。

该开关会放行 `unknown-ca,cn-mismatch,expired,not-yet-valid,other` 等证书失败，
范围比单纯信任内部 CA 更广；只在确认过的服务器上使用，不要把它当成通用网络修复。

### Q：E170013、E175013 等错误应该先看哪个？

SVN 的错误常把外层连接失败放前面、具体原因放后面。保留完整错误链，按最具体的一条判断：

| 错误码 | 排查方向 | 下一步 |
|---|---|---|
| `E170013` | 无法访问仓库，可能包裹其他错误 | 继续看后面的证书、权限或网络错误 |
| `E175013` | 路径访问被禁止 | 核对 URL、账号及子树授权 |
| `E230001` | 证书验证失败 | 检查证书和 CA，确认可信后再考虑 `--trust-cert` |
| `E170001` / `E215004` | 认证失败或非交互调用缺少可用凭据 | 用原生 SVN 重新认证并验证缓存 |
| `E155007` | 当前路径不是工作副本 | 进入正确副本，或在支持 URL 的命令中传完整地址 |
| `E000111` | 连接被拒绝 | 核对服务、端口及 SVN 代理配置，不先删凭据 |

无法判断时，通过 `F4`（工作流内 `Shift+F4`）复制完整诊断，反馈前遮住账号、内网地址等敏感信息。

### Q：能访问子目录，为什么仓库根报 forbidden？

SVN 可以按子树授权。能访问 `/repo/trunk/project/` 不代表有权浏览 `/repo/`。
用有权限的完整 URL 登录、检出和预览，不要为了排查而强行访问仓库根。
仓库浏览器从当前工作副本的 URL 开始；上退到无权访问的目录时会提示并保留可用位置。

在工作副本内查看服务器声明的根 URL：

```bash
svn info --show-item repos-root-url
```

注意参数是 `repos-root-url`，不是 `repository-root`。核对当前路径的非交互权限可运行：

```bash
svn list --xml --non-interactive "https://svn.example.com/repo/trunk/project/"
```

如果这里也失败，先处理底层 SVN 的认证、证书或授权；更换主题和字体不会改变访问权限。

## 本人写过的提交说明

### Q：怎么找回我以前写过、已经提交到 SVN 的说明？

主面板按 `F3` 可以只读查看，无需先选择待提交文件；提交框按 `F3` 还可以插入说明。
首次填写 **SVN 用户名**，`Enter` 查询当前项目中该作者已提交的说明。
这里按作者精确匹配，区分大小写；其他人的说明中提到你的名字不会被当作本人记录。
用户名会在本次会话中按工作副本记住，按 `F2` 可修改。

`↑↓` / `j/k` 选择，`J/K` 或 `PgUp/PgDn` 阅读全文，`Home/End` 到首尾，`N` 继续查找更早记录。
从提交框进入时，选中后按 `Enter` 将说明插入草稿光标位置，已有内容保留，不会直接提交；`Esc` 返回原面板。

没有匹配项时先检查 SVN 用户名和当前仓库路径的历史读取权限。有“更早”提示时可按 `N` 继续，当前批次未命中不代表所有历史都不存在。
SVN 将 `--limit` 应用在 `--search` 之前，最近一批没有本人记录时会返回空结果。因此本人历史按修订号分批读取，再精确筛选作者，保留继续查找更早记录的游标。

<a id="ai-commit"></a>
## Codex 生成提交信息

### Q：升级后，如何快速接入 Codex？

升级保留旧配置，不会自动切换模型通道。按 [README 的三步接入](../README.md#ai-生成提交信息)
检查 CLI 与登录、用 `svnui config --path` 定位配置、修改已有 `[llm]` 段，再运行 `svnui llm --test`。
`svnui llm --preset codex` 只打印示例，不会保存配置。
首次安装 CLI、旧配置迁移和团队分发见 [完整接入步骤](ai-commit.md#复用本机-codex推荐)。

### Q：Codex 已登录，Ctrl+G 为什么还是本地规则？

Codex 通道从 0.7.2 起提供；使用 0.7.1 或更早版本时，先升级再配置 `provider = "codex"`。
在已有 `[llm]` 段设置 `enabled = true`、`provider = "codex"`，再运行：

```bash
codex --version
codex login status
svnui llm
svnui llm --test
```

最后一条会发送一个最小请求，前几条只检查本地状态。生成失败时面板显示回退原因，
不要把规则候选误认为模型已经接通。Codex 需要出现在启动 svnui 的 PATH 中，
也可在 `codex_bin` 设置绝对路径；相对的 `./codex` 不受支持，因为任务会切换到临时目录。

### Q：是否需要复制 Codex 的 Key、模型和地址？

不需要。生成通过 Codex CLI 执行，认证的读取和刷新交给 Codex，不复制到 svnui 配置。
Codex 通道忽略 svnui 原有 HTTP `base_url`、`model`、`api_key_env`；
`CODEX_HOME` 可指定原有 Codex 配置目录，但必须是绝对路径。
继承的是 CLI 配置和登录，桌面端某次聊天临时选择的模型或上下文不会自动变成提交任务的上下文。

### Q：为什么没有加载我的项目说明、MCP 或技能？

提交生成是短文本任务，输入由 svnui 的勾选清单决定。为遵守 `send_diff`，
任务在私有临时目录运行，禁用工程说明、技能说明、MCP、插件、hooks 和内置工具。
否则模型即使处于只读模式，也可能继续扫描其他文件，扩大分析范围。
已验证的 CLI 仍附加全局用户说明；工程说明禁用并不会清空全局规则，规则较长时会增加上下文开销。
个人提交格式要求可写入 svnui 的 `extra_prompt`，不需要给生成任务开放工程操作工具。

### Q：生成超时、CLI 参数不兼容，或结果格式不对？

配置示例给 Codex 90 秒。首次启动、网络或继承的较高推理设置可能增加延迟；
先用 `svnui llm --test` 区分连通性与实际改动分析，再按需调大 `timeout_secs`。
失败会回退本地规则，不覆盖手工编辑，不自动重试或切换服务商。

已用 Codex CLI 0.163.0 验证。CLI 需支持 `exec`、`--ephemeral`、`--ignore-rules`、输出 schema 和相应工具禁用开关。
老版本不兼容时应升级 CLI；不会去掉隔离限制来强行重试。
CLI 升级后可先用本机替身复核工具隔离（需已构建当前源码，缺少 CLI 时跳过）：

```bash
python3 -B -m unittest discover -s tests -p codex_cli_wire.py
```

这个回归只请求本机临时接口，不使用真实模型或凭据。
任务只采用最终结构化输出，CLI 进度、原始错误和可能含认证信息的诊断不会被填入提交框。
Unix 上超时会清理本次任务进程组，成功和失败都会清理私有临时目录。

<a id="appearance"></a>
## 外观、输入与项目切换

### Q：打开弹框后，底层主界面像被隐藏了？

1.0.0 的弹框外围保留底层文字和布局并降低对比度，内部先清除底层字符与样式，再统一铺面板底色；标题与底部提示不再出现深色色带，也不再绘制右侧和底部硬阴影。帮助、通知叠在其他面板上时只统一弱化一次背景，底栏仍显示原页面有效快捷键。
从旧版升级后需要退出原 TUI 并重新运行；路径核对方法见[旧版本排查](#old-version)。

### Q：短通知为什么不再显示“详情”快捷键？

0.9.1 的普通短通知只显示完整消息，并按内容收紧宽度；“已取消”等反馈使用中性等级。正文被省略时，才显示一个首选详情快捷键；警告和错误保留等级标题。
即使没有显示详情提示，仍可按 `Ctrl+n` 查看原文。自定义通知映射、详情滚动和复制功能继续生效。

### Q：快捷键帮助太长，怎样快速找到对应操作？

按 `Ctrl+y` 打开“命令与帮助”，非输入状态也可按 `?`。常用操作在前，其余按文件、历史、提交、分支与标签、仓库、导航和使用说明分组；直接输入操作名、快捷键或说明关键词，搜索覆盖全部分组，无需用 Tab 切换。
`↑↓` 选择，`Enter` 执行所选操作，危险操作保留原有确认与范围核对；标注“说明”的条目按 Enter 阅读。`Ctrl+U` 清空查询，`Esc` 返回结果或关闭。搜索中的 `q`、`?`、`j/k` 和数字都作为查询文字，支持中文和粘贴。
如果仍看到旧版长列表，按[旧版本排查](#old-version)核对程序路径，退出旧界面后重启。完整键位见 [TUI 操作说明](tui-keymap.md)。

### Q：快捷键要加 Fn，或者某个组合键没有反应，能改成直接按键吗？

0.9.0 常用操作直接触发：`Ctrl+o` 查看本人历史、`Ctrl+n` 查看通知、`Ctrl+y` 查看帮助，`Ctrl+p` 仍切换工作副本。旧 `Ctrl+x` 双键序列保留兼容，无需依赖它。
键盘或终端可能改变某个组合键的投递方式；本次实测中，`Ctrl+x` 需要同时按 `Fn`，但 `Ctrl+o`、`Ctrl+p` 可以直接传入程序。不同环境以实际投递为准。

也可在 `~/.config/svnui/config.toml` 配置自己的键，修改后退出并重开 TUI：

```toml
[keymap]
"personal.open" = ["ctrl+o"]
"global.notice" = ["ctrl+n"]
"global.help" = ["?", "ctrl+y"]
```

数组替换该动作的全部默认入口，`[]` 禁用入口。非法配置或冲突会提示并回退默认映射；帮助显示当前生效的按键。传统终端中的 `Ctrl+i`、`Ctrl+m`、`Ctrl+[` 应分别按 `Tab`、`Enter`、`Esc` 理解，配置时使用对应键名，`Esc` 保留不可改绑。

### Q：历史右侧内容太长，怎样滚动？

0.9.0 中按 `Tab` 把焦点切到右侧详情，使用 `↑↓` / `j/k` 纵向阅读、`PgUp/PgDn` 翻页、`Home/End` 到首尾，`←→` / `h/l` 横向滚动。
`Esc` 先把焦点退回左侧列表，再次按下才关闭历史；滚动详情不会触发 SVN 刷新。

### Q：怎样查看单个文件或文件夹的提交历史？

0.8.2 起，在文件树中把光标移到目标上，按小写 `l`；目录历史包含子项，大写 `L` 查看整个工作副本历史。查看未修改的文件时，先按 `T` 切换到全量文件树。1.0.0 也可双击文件或目录名称查看路径历史；顶栏“历史”继续查看整个工作副本。复选框与目录箭头只处理勾选和展开。
路径历史的标题显示当前路径，搜索、加载更早、刷新和版本对比都保留这个范围，与提交勾选无关。右侧的提交说明和改动文件列表展示同次提交的完整信息。
若 `l` 与 `L` 都显示整个工作副本历史，先按[程序路径检查](#old-version)确认终端实际运行的版本，再退出旧 TUI 后重开。

### Q：怎样查看某次提交里单个文件的 diff？

0.9.2 起，选中提交后按 `Tab` 进入右侧详情，使用 `↑↓` / `j/k` 选中文件，再按 `Enter` 查看该文件在这次提交中的 diff。
选中目录项时查看该目录及子项在本次提交中的改动；在左侧版本列表按 `Enter`，则查看当前历史查询范围内的整体改动。
diff 中按 `Esc` 返回原来的提交与文件选择，可以继续查看下一个文件。已删除、后来改名或未检出到本地的历史文件也可查看。

### Q：SQL 预览和历史 diff 的中文乱码怎么办？

0.9.2 起，文本预览和 diff 自动优先按 UTF-8 解码，非 UTF-8 行兼容 GBK/GB18030；同一文件夹内混用这些编码时按行处理。显示转换不改写原文件或提交字节。

升级后仍乱码时，先执行 `type -a svnui`、`svnui --version`，预期优先使用的程序版本为 `1.0.0`；若指向其他安装路径，按[程序路径检查](#old-version)处理。
退出已经打开的旧 TUI，再运行 `svnui tui`。只修改源码或完成编译不会自动替换已安装的程序，旧窗口也不会自动加载新二进制。
若确认使用 1.0.0 并重开后仍有乱码，记录实际文件编码与历史修订号，再针对该样本排查；不要直接转码覆盖原 SQL。

### Q：配置了主题，为什么界面还是没有颜色？

`NO_COLOR` 环境变量优先于 `[ui].theme`。只对这次启动去掉它：

```bash
env -u NO_COLOR svnui tui
```

在配置文件已有的 `[ui]` 段设置 `theme = "catppuccin"` 后重启；不要重复添加同名 TOML 段。
旧配置不写主题时默认 Catppuccin，未知名称会回退并提示；`terminal` 跟随终端配色。
无色模式通过形状、粗体、下划线与反显保留状态区别。

### Q：激活标题的竖条、项目标记和图标怎么区分？

0.7.1 使用 `●` / `○` 区分激活和未激活面板，用 `◆` / `◇` 标记当前工作副本和其他项目。
列表选中高亮表示光标位置，与“当前项目”是两个状态。标记使用普通 Unicode 字符，不依赖 Nerd Font。
如果仍看到旧竖条，先按[旧版本排查](#old-version)核对路径并退出旧进程。

### Q：一行成功提示为什么曾经占满屏幕？长错误去哪里看？

旧详情面板按整个窗口布局，短消息也占满高度。0.7.1 改为右上角通知和按内容定高的详情。
成功/信息保留 8 秒、警告 15 秒，错误自动打开并保留原始诊断。
当前默认用 `Ctrl+n` 查看通知详情；分支与标签面板的通知入口也相同。旧功能键仅在显式映射时使用。
详情中 `↑↓`、`PgUp/PgDn` 滚动，`Home/End` 首尾，`y` 复制全文，`Esc` 关闭。

### Q：从网页复制的中文 SVN 地址，标题为什么曾显示 %E5%8D…？

这是 URL 百分号编码，不是主题或字体问题。0.7.1 仅在显示标题时解码一次，
实际 SVN 请求仍使用原 URL。先升级并确认运行的是新程序；命令中用引号包住 URL，
不要自行重复编码、反复解码，或把 `+` 当作空格替换。

### Q：Ctrl+S 没反应，粘贴说明又像触发了 Esc？

部分终端的 IXON 流控会吞掉 `Ctrl+S`。提交说明准备好后可使用提交面板的 `C` 或 `F2`。
svnui 已启用 bracketed paste，防止粘贴转义序列被拆成 Esc。
先升级、退出旧 TUI 后再试；不要把带终端控制符的内容当普通命令粘贴到 shell 中执行。

### Q：为什么鼠标不能选中文字复制，或者预览突然不能操作？

1.0.0 默认开启鼠标；已有配置中的 `ui.mouse = false` 继续生效。捕获启用后，终端的原生文字选择会被 TUI 接管。点击右上角鼠标图标，或在文件树／预览按 `M` 关闭捕获后再选取，
或在支持的 macOS 终端中按住 Option 选择。`Tab` 切换文件树与预览焦点，`Esc` 返回文件树。
弹层显示时图片预览会暂缓，避免终端图片协议盖住文字；关闭弹层后再检查。

### Q：切换项目失败，或项目列表没有更新？

0.7.0 的补丁已让切换失败保留当前项目与面板，错误不会直接退出 TUI；登记、移除后会刷新清单。
当前副本始终列出并标记“当前”，不能从面板移除正在使用的副本。
升级后在 `Ctrl+P` 内检查，删除了实际目录的项目会标出不可用，不能靠重新高亮恢复目录。

<a id="selection"></a>
## 文件树、勾选与撤销

### Q：目录显示 [ ]、[-]、[x] 是什么？折叠和搜索会丢失勾选吗？

它们分别表示目录内文件改动未选、部分选中、全部选中。Space 在半选目录上会补齐当前搜索范围内的文件改动。
目录只是批选分组，不会因此作为递归提交目标；未纳管项需要先添加。
全选、反选遵守搜索范围并包含折叠项，已有的搜索范围外勾选会保留；
底部“隐藏”数量用于提示这些项目，提交清单仍包含全部有效勾选。

### Q：完整工程树为什么曾漏掉干净的兄弟文件？

“有改动子节点”不代表“已读取整个目录”。0.7.1 单独记录目录加载状态，
`T` 切换到全部文件后按需读取实际目录，保留筛选、勾选和可恢复的当前路径。
想检查整个工程时，先清空搜索再按 `T`；变更树压缩单子目录只改变显示，不改变实际操作路径。

### Q：大写 A 的清单包含搜索外文件，为什么没有全部加入 SVN？

确认清单列出全部扫描到的未纳管项，但存在搜索条件时只预选命中项。
需要把清单内的其他项也加入时，在确认框中显式按 `Ctrl+A`，核对数量后按 `Y`。
确认框打开后新出现的文件不自动带入，取消确认不写入 SVN。

### Q：目录撤销曾报 E155010，而且界面状态没有刷新？

旧执行路径递归撤销父目录后，再处理已解除纳管的新增子项，导致 `E155010` 和部分执行后的错误状态。
0.7.1 的 TUI 按确认清单浅撤销，先处理深层子项，再处理父目录，保留未选后代。
升级后重新扫描并核对实际文件；失败后不要假设“所有目标都没执行”，也不要直接重复破坏性操作。
CLI 显式目录撤销仍保留原来的递归语义。

<a id="publishing"></a>
## 源码构建与发布维护

### Q：离线构建报依赖未缓存，或者安装脚本看似没更新程序？

源码更新脚本使用 `--locked --offline`，首次构建前需显式准备依赖：

```bash
cargo fetch --locked
./install-local.sh --bin-dir "$HOME/.local/bin"
```

构建失败会停止安装。`--no-build` 只安装已有的 Release 构建，不能代替重新编译。
脚本会比较二进制内容、核对 PATH；不能仅因版本号相同就认定程序已更新。

### Q：已安装 target，为什么仍报 can't find crate for core？

可能同时使用了 Homebrew 的 Cargo 和 Rustup 的工具链，target 装在另一套 Rust 中。
先检查 `type -a cargo rustc`、`rustup show active-toolchain`，不要反复给同一错误环境安装 target。

要使用 stable 工具链构建 Intel 包，显式保证安装和构建使用同一套：

```bash
rustup target add --toolchain stable x86_64-apple-darwin
rustup run stable cargo build --release --locked --target x86_64-apple-darwin
```

如果 stable 尚未安装，先由维护者准备工具链。只想使用 svnui 时直接下载预编译包，不必配置交叉编译。

### Q：发布提示 dist/.release-0.7.1.lock 已有同版本任务？

该目录是发布互斥锁，正常退出会清理，强制终止可能留下空锁。
先检查是否仍有同版本 `release.sh`、`dist.sh` 或相应构建任务在运行；无法确认就停止，不能抢删锁。
**仅在确认没有运行任务后**，对确认过的遗留空锁执行：

```bash
rmdir dist/.release-0.7.1.lock
```

`rmdir` 对非空目录会拒绝删除。不要递归清空 `dist`，旧产物、manifest 和 SHA256SUMS 是恢复依据。
后续失败保留提交与已有 tag；恢复步骤见 [发布文档](../PUBLISH.md#失败恢复)。

### Q：同版本产物或 Release 已存在，能覆盖重发吗？

不能。相同版本目录只在提交、架构集合和校验和完全一致时复用；已发布附件拒绝覆盖。
二进制有变化时发新版本。构建失败保留现场，Release 成功而 tap 失败时仅重试 tap，
不要同时从本地和 Actions 发布同一 tag，也不要自动 reset 提交或删除 tag。

### Q：GitHub 已发布新版本，为什么 brew upgrade 还是旧版？

Release 和 `jc-p/homebrew-svnui` 的 formula 是两条发布链路。省略 `--tap-dir` 的本地发布只上传并校验 Release，
不会自动更新另一个仓库；Actions 未配置 tap 所需变量/凭据时也会跳过。

```bash
brew update
brew info jc-p/svnui/svnui
```

如果 formula 的版本仍旧，用户先使用 README 的下载脚本或官方附件；
维护者按 [PUBLISH.md](../PUBLISH.md) 显式同步 tap。反复重装旧 formula 不会得到尚未同步的版本。

### Q：macOS 系统 Bash 下，中文提示为什么会报 unbound variable？

系统 Bash 3 在变量名紧贴某些 UTF-8 标点时可能把标点字节算入变量名。
脚本输出中使用 `${REPORTED}` 等花括号明确边界，不写 `$REPORTED，`。
下载脚本的回归同时覆盖中文输出、空格目录和失败时保留旧程序。

<a id="other-troubleshooting"></a>
## 其他故障排查

以下问题的详细命令保留在 [故障排查](troubleshooting.md) 中，避免维护两份不同答案：

- [Yazi 列表不染色](troubleshooting.md#染色不生效)：需要在 `init.lua` 注册，按键触发才加载不足以启动 linemode。
- [Yazi 插件报错或状态栏空白](troubleshooting.md#yazi-plugin)：检查目录层级、PATH 和 Yazi 最低版本。
- [大仓库卡顿](troubleshooting.md#大仓库卡顿)：先对比原生 `svn status`，再检查缓存和 daemon，不把所有延迟归给 TUI。
- [状态显示不对](troubleshooting.md#状态显示不对)：区分属性改动、daemon 刷新残留与缓存指纹，用无缓存查询核对。
- [树冲突](troubleshooting.md#tree-conflict)：区分树与文本冲突，不能用可能丢目录改动的策略直接覆盖。
- [工作副本被锁](troubleshooting.md#工作副本被锁)：检查 SVN 锁和中断操作，先 cleanup、doctor；这与发布目录锁不同。
- [提交被拒绝](troubleshooting.md#提交被拒绝)：非交互执行中危及以上 CLI 操作需要显式 `--yes`。
- [daemon 起不来](troubleshooting.md#daemon-起不来)：检查状态、平台和监听资源，不把残留 socket 当成正在运行。
- [SVN 未安装或找不到](troubleshooting.md#svn-path)：检查探测结果和指定的 SVN 路径。
- [状态解析出现幽灵路径](troubleshooting.md#解析异常)：树冲突说明行和 summary 不是普通状态条目。
