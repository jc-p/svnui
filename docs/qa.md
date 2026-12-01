# Q&A

适用于 svnui 1.0.7；历史修复的起始版本在对应章节说明。先运行 `svnui --version`、`command -v svnui`，确认正在使用哪个程序。
本文集中记录实际遇到的问题；发布与源码步骤另见 [PUBLISH.md](../PUBLISH.md)，配色选项见 [主题配置](theme.md)。

[首次接入](#first-run) · [下载与安装](#manual-install) · [认证与证书](#authentication) · [AI 提交信息](#ai-commit) · [外观与输入](#appearance) ·
[文件树与撤销](#selection) · [构建与发布](#publishing) · [其他排查](#other-troubleshooting)

<a id="first-run"></a>
## 首次接入与初始化

### Q：刚装好 svnui，应该先信任证书、登录，还是初始化？

已有 SVN 工作副本时直接进入该目录；还没有副本时，按下面的顺序完成首次接入。示例的仓库地址、用户名和本地目录都要替换成自己的值，URL 使用管理员提供的**有权限的项目路径**。

**1. 检查工具。**

```bash
svn --version --quiet
svnui --version
```

两条命令应分别显示版本。找不到 `svn` 时先处理[SVN 安装与路径](#svn-install)，不要继续排查证书。

**2. 在普通终端完成认证与证书确认，再验证非交互访问。**

```bash
svn info "https://svn.example.com/repo/trunk/project/" --username yourname
svn info --non-interactive "https://svn.example.com/repo/trunk/project/" --username yourname
```

第一条允许交互输入密码和核对证书；第二条应无需提示就成功返回路径信息；可读取信息不代表拥有提交权限，写权限仍由服务器授权。报证书错误时转到[证书信任](#svn-certificate)，报密码或权限错误时转到[认证与授权](#authentication)。**这一步未通过，先停在这里，不反复检出或初始化。**

**3. 检出到新的本地目录。** 已有可用工作副本时跳过检出，只需进入副本并检查根目录。

```bash
svn checkout --non-interactive "https://svn.example.com/repo/trunk/project/" ./my-project --username yourname
cd ./my-project
svn info --show-item wc-root
```

预期检出完成，最后一条显示工作副本根目录。`my-project` 使用新的目录名，不把仓库直接检出到存放其他文件的目录。若第 2 步采用了单次证书放行，后续检出也需要同样的信任设置，见[放行开关的作用范围](#svn-trust-scope)。

**4. 需要自定义配置时初始化，再打开界面。**

```bash
svnui config --init
svnui config --path
svnui probe
svnui tui
```

`--init` 只补建缺失的配置，已有文件不覆盖；`--path` 显示配置路径，文件缺失时也会尝试补建。`probe` 应识别出 SVN 程序和工作副本根，随后进入文件树。普通查看与提交可使用默认配置，接入 Codex 是另一项可选配置，不是 SVN 登录的前置条件。前面若需要单次 `--trust-cert`，启动 TUI 时也按[信任开关](#svn-trust-scope)携带该参数，或先完成 CA／持久设置；初始化不会继承上一条命令的开关。

### Q：`svnui config --init` 报“不在工作副本”，初始化顺序错了吗？

svnui **1.0.1 的 `config` 子命令仍要求工作副本环境**，包括 `--init` 和 `--path`。它创建的是 svnui 配置，不会替你检出仓库、创建 `.svn` 或信任服务器。程序启动时可能已经自动补建配置，所以会连续看到“已生成配置文件”和“不在 SVN 工作副本”。前一句表示文件已创建，后一句表示当前目录不满足子命令的运行条件，不是让你重复初始化。先完成上面的检出，再在副本内运行；也可以显式指定已有副本：

```bash
svnui --cwd "/path/to/my-project" config --init
svnui --cwd "/path/to/my-project" config --path
```

也可以直接运行 `svnui tui` 进入项目选择或检出界面；配置子命令的目录限制不等于 TUI 无法启动。首次认证与证书确认仍先在普通终端完成。

还没有副本、又需要单次放行内网证书时，先使用[带 URL 的登录与检出命令](#svn-trust-scope)，不必先初始化 svnui 配置。不要手工创建 `.svn`，也不要运行 `svnadmin create` 来“初始化客户端”；后者创建的是服务端仓库。

### Q：代码目录已经有了，为什么仍然不是 SVN 工作副本？

先在该目录运行 `svn info`。能显示工作副本信息才继续；普通下载、解压或 Git 克隆得到的目录不因此变成 SVN 工作副本。无法确定目录来源时，保留原文件，另选新目录检出，不直接覆盖现有内容。检出中断留下的目录也先用 `svn info` 检查，不通过就回到首次接入步骤定位原始错误。

### Q：svnui 配置、SVN 认证和 Codex 登录是一回事吗？

- `svnui config --init`：创建界面、预览与可选 AI 等配置；路径以 `svnui config --path` 为准。
- SVN 客户端配置与认证：通常位于 `~/.subversion/`，决定 SVN 服务器连接、证书和凭据缓存；密码也可能由系统钥匙串等服务保存。
- `codex login`：只关系到可选的 Codex CLI，不会登录 SVN 仓库。

配置文件按 `SVNUI_CONFIG` → `$XDG_CONFIG_HOME/svnui/config.toml` → `~/.config/svnui/config.toml` 定位。修改已有 `[svn]`、`[ui]`、`[llm]` 段，不重复追加同名段；`--init --force` 会覆盖已有配置，不用于修复认证或证书。普通配置解析失败可能回退默认值，编辑后用 `svnui config` 核对文件中的设置，不能把“没有报错”当成配置已生效。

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

以 Apple Silicon 的 1.0.7 为例：将 [安装包](https://gitcode.com/pjc/svnui/releases/download/1.0.7/svnui-1.0.7-aarch64-apple-darwin.tar.gz)
和 [SHA256SUMS](https://gitcode.com/pjc/svnui/releases/download/1.0.7/SHA256SUMS) 下载到 `~/Downloads`。

先校验实际下载的那一个包，预期显示文件名与 `OK`：

```bash
cd "$HOME/Downloads"
awk '$2 == "svnui-1.0.7-aarch64-apple-darwin.tar.gz"' SHA256SUMS | shasum -a 256 -c -
```

只在校验通过后安装；Intel 用户将文件名中的 `aarch64` 换成 `x86_64`：

```bash
mkdir -p "$HOME/.local/bin"
tar -xzf svnui-1.0.7-aarch64-apple-darwin.tar.gz -C "$HOME/.local/bin" svnui
chmod 755 "$HOME/.local/bin/svnui"
"$HOME/.local/bin/svnui" --version
```

预期版本为 `svnui 1.0.7`。校验失败或下载内容不是 tar.gz 时，停止安装并重新下载官方附件。
不要把 `shasum -c SHA256SUMS` 对“未下载的另一架构包”的缺失提示误认为当前包损坏。

### Q：GitHub 下载失败，或者下载回来的是 HTML？

优先使用 [README 的 GitCode 国内安装入口](../README.md#下载与安装)，脚本、校验清单和安装包均从国内地址取得，
不要求下载者登录或提供 Token。不指定版本时，脚本通过 GitCode 官方 API 查询最新正式版；
需要固定版本时可传 `--version 1.0.7`。查询或校验失败会停止安装，保留已有程序。

若 GitCode 的脚本下载或最新版本 API 返回 HTTP 429，先稍后重试；
仍失败时按[手动安装](#manual-install)下载归档与 `SHA256SUMS` 并校验。
已有本地 `install.sh` 时可显式传 `--source gitcode --version 1.0.7`，跳过最新版本查询。

若 GitCode API 返回 HTTP 429，表示接口暂时限流。1.0.7 发布时，原始脚本 API 和最新版本查询 API 均遇到过此情况，发行版四个附件直链仍可匿名下载并通过校验。README 的一键命令已改用官网提供的不可变 Git Blob 脚本直链，并显式传 `--version 1.0.7` 跳过最新版本查询；该脚本已与发行版源码逐字节核对。也可按本节的手动安装步骤处理。
API 请求失败不等于发行附件不可用，不要关闭校验或直接覆盖旧安装。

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

预期 `brew info` 显示 1.0.7，并使用 GitCode 下载地址。然后升级：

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

<a id="svn-install"></a>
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

### Q：TUI 检出成功后为什么没有切换，项目列表也找不到？

svnui 1.0.2 在检出成功后只提示退出并切换目录，没有自动打开新副本，
因此也没有生成用于项目历史的状态缓存。1.0.3 起检出成功后会自动切换，更新文件树、
文件监听和历史缓存；打开项目面板会高亮新副本，切走后也能再次找到。

先运行 `svnui --version` 和 `command -v svnui`，确认使用的是 1.0.3 或更新版本。
升级磁盘上的程序后，退出旧界面并重新运行 `svnui tui`。已经检出的项目不必重新检出，
进入该目录启动一次 svnui 即可记录历史。若提示“已检出到……，但自动打开失败”，
保留该目录，先在其中执行 `svn info` 核对副本，再查看通知中的具体错误；不要直接重复检出。

<a id="authentication"></a>
## 认证、证书与仓库权限

### Q：命令行 svn 能登录，TUI 为什么还提示认证失败？

svnui 的 SVN 调用带 `--non-interactive`，无法在界面里回答证书确认或临时弹出的密码提示。先用同一操作系统用户，在普通终端完成首次交互认证，再检查下面这条是否成功：

```bash
svn info --non-interactive "https://svn.example.com/repo/trunk/project/" --username yourname
```

成功后可验证 svnui 的调用：

```bash
svnui login "https://svn.example.com/repo/trunk/project/" -u yourname
```

原生 SVN 没有单独的 `svn login` 命令；首次 `svn info` 等需要认证的操作会询问凭据。`svnui login` 是对非交互验证的封装，**不会弹出密码输入框**。省略 URL 时只适用于已有工作副本；未检出时传完整项目 URL。不要把真实密码写进命令、截图或共享配置。

检出面板的用户名、密码留空时，SVN 会尝试已有缓存，不代表匿名访问。交互命令只选了证书的临时接受时，下一次非交互调用仍可能失败，见下节。

<a id="svn-certificate"></a>
### Q：首次出现“证书不受信任”，应该怎么选？

在普通终端运行 `svn info "项目 URL" --username yourname`，查看它显示的主机名、签发者、有效期和指纹，向管理员核对服务器地址与证书身份。**无法核对或证书意外变化时先拒绝并停在这里**，不要仅凭“是内网地址”就接受。

确认可信后，以当前 SVN 提示实际提供的选项为准：

- `(R)eject`：拒绝连接。
- `accept (t)emporarily`：仅供这次调用接受；随后启动的 svnui 是另一个进程，不能据此认为已经长期信任。
- `accept (p)ermanently`：当前客户端允许且缓存可写时，保存该证书的信任记录，后续调用可复用；不等于在整个操作系统里安装了 CA。

接受后再运行上一节的 `svn info --non-interactive ...`。它也能成功，才继续检出或进入 TUI。浏览器或其他 SVN 图形客户端能访问，不足以证明当前命令行 SVN 使用的证书与凭据存储也已配置。

### Q：为什么只有 `R` 和 `t`，没有 `p`？选了 `t` 后每次还问？

部分客户端版本或证书失败类型不提供永久接受，例如某些被归类为 `other` 的失败；缓存被禁用或不可用时也不能假定选择会持久保存。**提示中没有 `p` 就不尝试硬选，也不反复执行 `config --init`。**

优先让管理员修复证书链、主机名或有效期，或按下一节配置内部 CA。经核验且确需临时访问时，可以使用[svnui 的单次放行](#svn-trust-scope)；它不会把一次 `t` 变成永久接受。

### Q：内部 CA、自签名、域名不匹配、过期证书，要一样处理吗？

先看完整错误，不把所有情况都当成“缺少信任”：

| 失败类型 | 含义 | 优先处理 |
|---|---|---|
| `unknown-ca` | 当前 SVN 不认识签发 CA | 让管理员提供可信的 CA 证书，配置到当前 SVN 客户端 |
| `cn-mismatch` | URL 主机名与证书不符 | 使用证书覆盖的正确域名，或修正服务端证书 |
| `expired` | 证书已过期 | 请管理员更新证书，不把长期放行当作续期 |
| `not-yet-valid` | 证书尚未生效 | 检查本机时间、时区和证书生效时间 |
| `other` | 其他未单独分类的校验错误 | 保留完整错误链，让管理员核对证书及客户端兼容情况 |

一个连接可能同时命中多项。网上的旧 `--trust-server-cert` 在当前 SVN 中等价于只放行 `unknown-ca`，不能据此处理域名不匹配或 `other`。如果当前客户端报 `invalid option`，先用 `svn help -v info` 检查支持项，并通过 `svnui probe` 核对实际调用的 SVN 路径与版本；不要把参数不兼容当成密码错误。

长期使用内部 CA 时，向管理员取得经过核验的 PEM 格式 CA 文件，再合并修改当前 SVN 的 `~/.subversion/servers`，例如只对一个主机设置：

```ini
[groups]
company-svn = svn.example.com

[company-svn]
ssl-authority-files = /absolute/path/company-ca.pem
```

主机名和 CA 路径替换为真实值；保留已有分组，不用整段示例覆盖原文件。修改的是 **SVN 的 `servers` 文件，不是 svnui 的 TOML**。不要下载来路不明的 CA；配置后回到 `svn info --non-interactive ...` 验证。Windows 的 SVN 配置目录通常是 `%APPDATA%\Subversion`，实际以当前客户端与 `--config-dir` 设置为准。

<a id="svn-trust-scope"></a>
### Q：`--trust-cert` 怎么用？它会永久信任、保存密码吗？

`--trust-cert` 是对本次 svnui 进程的证书校验放行，不是账户登录，也不保证持久保存证书或密码。确认服务器身份后，按实际阶段单独使用下面对应的命令：

```bash
svnui --trust-cert login "https://svn.example.com/repo/trunk/project/" -u yourname
svnui --trust-cert checkout "https://svn.example.com/repo/trunk/project/" ./my-project --username yourname
svnui --trust-cert --cwd "/path/to/my-project" tui
```

登录这一条仍需要可用凭据；先在普通终端认证。检出使用新目录；已有副本时只运行最后一条。进入一个进程前使用了开关，不会自动给之后的新进程打开。

它会放行 `unknown-ca,cn-mismatch,expired,not-yet-valid,other`，范围比信任某个内部 CA 更广，且**不是按单个仓库或主机限定**。不要把它作为所有 HTTPS 错误的默认答案。

仅给一次启动设置环境变量，也可写成：

```bash
SVNUI_TRUST_CERT=1 svnui tui
```

需要保留 svnui 级设置时，在实际配置文件已有 `[svn]` 段里修改下面的字段，再重启 TUI：

```toml
[svn]
trust_cert = true
```

这会影响使用该配置启动的后续 SVN 调用，包括切换到其他工作副本；它不是 CA 文件配置，也不是永久接受某张证书。关闭时移除启动参数，将该字段改回 `false`，并在当前 shell 清除新旧两个环境变量：

```bash
unset SVNUI_TRUST_CERT SVNR_TRUST_CERT
```

旧名 `SVNR_TRUST_CERT` 仍兼容，两者任一启用都可能继续放行。只检查这两个值可用 `printenv SVNUI_TRUST_CERT SVNR_TRUST_CERT`；不要输出全部环境变量。`svnui config` 显示文件配置值，不能单凭它排除命令行或环境变量的影响；改完后启动新进程验证。

### Q：登录成功却下次还要密码，或密码修改后一直失败？

先用普通终端重新运行 `svn info "项目 URL" --username yourname`，按提示输入新密码，再用 `--non-interactive` 验证。一次成功不能保证凭据确实已缓存，能否保存取决于当前 SVN 构建、缓存策略和系统凭据存储。

依次核对：

- **用户与程序是否一致**：不要用 `sudo svn ...` 作为普通用户 svnui 的登录前置；用 `command -v svn` 与 `svnui probe` 核对程序路径。自定义过 `[svn].svn_path` 或 `SVNR_SVN` 时尤其要核对。
- **配置目录是否一致**：原生命令若使用了其他 `--config-dir`，不应假定 svnui 能复用那一份缓存。SVN 的认证元数据通常在 `~/.subversion/auth/`，密码还可能存入 macOS 钥匙串等服务；图形客户端可能使用另一套存储。
- **是否允许缓存**：`--no-auth-cache` 只验证当前调用，不保存新凭据；SVN 的 `store-auth-creds`、`store-passwords` 策略也可能禁止保存。只检查相关配置项及凭据存储状态，不公开认证缓存文件内容，也不为免提示而强制开启明文密码保存。
- **是否换了地址或认证域**：主机、端口或服务器声明的认证域（realm）不同，已有记录可能不适用；同一 realm 也可能服务多个仓库。

可在本机用 `svnui auth` 查看缓存条目的摘要（SVN 1.9+），但缓存存在不等于服务器仍接受它；输出也不要原样公开。`svnui --no-cache` 处理的是状态缓存，不会重新登录或清空 SVN 认证。不要为单个仓库直接运行 `svnui login --logout`，它会删除所有仓库的本地认证缓存目录，其中也可能包含证书信任记录；先确定受影响的记录，再由本人或管理员处理。

### Q：`svn+ssh://` 的主机信任、HTTPS 客户端证书，也用 `--trust-cert` 吗？

- **`svn+ssh://` 的首次主机密钥确认**属于 SSH。先在普通终端用同一个 URL 执行 `svn info`，按管理员提供的主机密钥指纹核验，并配置可供后续调用使用的 SSH 认证。出现 `REMOTE HOST IDENTIFICATION HAS CHANGED` 时先核验变更原因，不直接清空 `known_hosts` 或关闭 SSH 主机密钥检查；`--trust-cert` 不处理这类问题。
- **HTTPS 要求个人客户端证书或私钥口令**属于双向认证。服务端 CA 被信任不代表已提供客户端身份；向管理员取得正确的客户端证书及配置要求，再用原生 SVN 验证，不用放行服务端证书来代替它。
- **macOS“无法打开”或 Homebrew tap 信任提示**属于安装入口，回到[下载与安装](#manual-install)处理，与 SVN 服务器证书分开。

### Q：E170013、E175013 等错误应该先看哪个？

SVN 常把外层连接失败放前面、具体原因放后面。保留完整错误链，按最具体的一条判断：

| 错误码或提示 | 排查方向 | 下一步 |
|---|---|---|
| `E170013` | 无法访问仓库的外层错误 | 继续看后面的证书、认证、权限或网络错误 |
| `E175013` / `forbidden` | 路径访问被禁止 | 核对项目 URL、账号及子树授权；信任证书不授予仓库权限 |
| `E230001` / `certificate verification failed` | HTTPS 证书验证失败 | 按[证书信任](#svn-certificate)检查身份、CA、域名和有效期 |
| `E170001` / `E215004` | 认证失败或没有可用凭据 | 普通终端重新认证，再验证非交互访问 |
| `E155007` / “不在工作副本” | 当前路径不是 SVN 工作副本 | 检出、进入已有副本，或用 `--cwd` 指定副本；不反复初始化配置 |
| `E000111` / `Connection refused` | 服务或端口不可达 | 检查 VPN、服务地址、端口及 SVN 代理，不先删除凭据 |

无法判断时先停止检出或更新，通过 `Ctrl+n` 打开通知并用 `y` 复制完整诊断（自定义键位以帮助为准），向管理员提供客户端版本、发生阶段、错误链以及交互／非交互哪一步失败。反馈前遮住账号、内网地址和个人信息，不附密码、认证缓存或整份私有配置。

### Q：能访问子目录，为什么仓库根报 forbidden？

SVN 可以按子树授权。能访问 `/repo/trunk/project/` 不代表有权浏览 `/repo/`。用有权限的完整项目 URL 登录、检出和预览，不强行把 URL 截成仓库根。
仓库浏览器从当前工作副本的 URL 开始；上退到无权访问的目录时会提示并保留可用位置。

在工作副本内查看服务器声明的根 URL：

```bash
svn info --show-item repos-root-url
```

核对当前项目路径的非交互权限可运行：

```bash
svn list --xml --non-interactive "https://svn.example.com/repo/trunk/project/"
```

这里也失败时先处理底层 SVN 的认证、证书或授权。证书与缓存机制参考 [SVNBook：HTTP／HTTPS 认证](https://svnbook.red-bean.com/en/1.8/svn.serverconfig.httpd.html)、[凭据缓存](https://svnbook.red-bean.com/en/1.8/svn.serverconfig.netmodel.html#svn.serverconfig.netmodel.credcache)与[客户端配置](https://svnbook.red-bean.com/en/1.8/svn.advanced.confarea.html#svn.advanced.confarea.opts.servers)；具体可用参数以当前 `svn help -v info` 为准，svnui 行为以本节适用版本为准。

<a id="本人写过的提交说明"></a>
## 提交信息历史

### Q：怎样快速复制上一次提交的信息？

从 1.0.5 起，通过 svnui 提交框成功提交后，实际提交的完整信息会自动保存在本机；例如 `fix（xxx）：  修改脚本`，多行正文、空行和重复提交记录也会保留。取消、失败及零改动的提交不会进入历史。

在主面板或提交框按 `Ctrl+O` 打开“提交信息历史”。列表按当前项目展示，最新记录在前；`↑↓` / `j/k` 选择，按 `Enter` 复制完整原文，`Esc` 返回原面板。两个入口行为一致，复制不会改写当前草稿。

记录默认保存在 `~/.config/svnui/commit-message-history.jsonl`，跟随配置目录；重启后仍能查看，列表最多展示近期 200 条，更早记录保留在文件中。无需填写 SVN 用户名，也不查询作者日志。

首次使用时，旧版本和其他客户端提交过的信息不会自动补录；完成一次成功提交后即可在列表中找到。若历史保存失败，提交回执会单独提示，实际提交仍已成功，不要因此重复提交。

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
即使没有显示详情提示，提交框外仍可按 `Ctrl+n` 查看原文；提交框内点击“通知”按钮。自定义通知映射、详情滚动和复制功能继续生效。

### Q：快捷键帮助太长，怎样快速找到对应操作？

提交框外按 `Ctrl+y` 打开“命令与帮助”，非输入状态也可按 `?`；提交框内点击“帮助”按钮。常用操作在前，其余按文件、历史、提交、分支与标签、仓库、导航和使用说明分组；直接输入操作名、快捷键或说明关键词，搜索覆盖全部分组，无需用 Tab 切换。
`↑↓` 选择，`Enter` 执行所选操作，危险操作保留原有确认与范围核对；标注“说明”的条目按 Enter 阅读。`Ctrl+U` 清空查询，`Esc` 返回结果或关闭。搜索中的 `q`、`?`、`j/k` 和数字都作为查询文字，支持中文和粘贴。
如果仍看到旧版长列表，按[旧版本排查](#old-version)核对程序路径，退出旧界面后重启。完整键位见 [TUI 操作说明](tui-keymap.md)。

### Q：快捷键要加 Fn，或者某个组合键没有反应，能改成直接按键吗？

1.0.5 默认不使用 F 键或 `Ctrl+X` 双键入口。`Ctrl+O` 打开提交信息历史，`Ctrl+P` 切换工作副本；提交框外用 `Ctrl+Y` 查看帮助、`Ctrl+N` 查看通知。提交框内这两个键分别用于恢复删除内容和向下移动，帮助、通知通过框内按钮打开。

如果终端拦截某个组合键，可以使用界面按钮，或配置其他可用的单次组合键。

也可在 `~/.config/svnui/config.toml` 配置自己的键，修改后退出并重开 TUI：

```toml
[keymap]
"personal.open" = ["ctrl+o"]
"global.notice" = ["ctrl+n"]
"global.help" = ["?", "ctrl+y"]
```

数组替换该动作的全部默认入口，`[]` 禁用入口。非法配置或冲突会提示并回退默认映射；帮助显示当前生效的按键。传统终端中的 `Ctrl+i`、`Ctrl+m`、`Ctrl+[` 应分别按 `Tab`、`Enter`、`Esc` 理解，配置时使用对应键名，`Esc` 保留不可改绑。

### Q：搜索框在哪里，如何清空或继续查找？

1.0.2 起，历史搜索、文件过滤、正文查找和项目过滤在当前面板顶部显示输入框、匹配数量与搜索范围。按 `/` 进入输入；有查询时也可点击输入框继续编辑，点击 `×` 清空。

历史输入先过滤已加载记录，按 `Enter` 再向 SVN 查询更早的匹配；清空服务端查询后重新读取当前路径的历史。文件和项目过滤按 `Enter` 保留条件，输入时按 `Esc` 清空。正文查找按 `Enter` 确认，再用 `n` / `N` 跳到下一处或上一处；输入时按 `Esc` 恢复进入查找前的查询与阅读位置。

历史、文件和项目的命中词会高亮；正文沿用原有匹配高亮。过滤不改变已有文件勾选，搜索框上的滚轮不会滚动下面的列表。窗口较窄时搜索提示会缩减，给正文保留空间。

### Q：历史右侧内容太长，怎样滚动？

0.9.0 中按 `Tab` 把焦点切到右侧详情，使用 `↑↓` / `j/k` 纵向阅读、`PgUp/PgDn` 翻页、`Home/End` 到首尾，`←→` / `h/l` 横向滚动。
`Esc` 先把焦点退回左侧列表，再次按下才关闭历史；滚动详情不会触发 SVN 刷新。

### Q：怎样查看单个文件或文件夹的提交历史？

0.8.2 起，在文件树中把光标移到目标上，按小写 `l`；目录历史包含子项，大写 `L` 查看整个工作副本历史。查看未修改的文件时，先按 `T` 切换到全量文件树。1.0.0 也可双击文件或目录名称查看路径历史；顶栏“历史”继续查看整个工作副本。复选框与目录箭头只处理勾选和展开。
路径历史的标题显示当前路径，搜索、加载更早、刷新和版本对比都保留这个范围，与提交勾选无关。右侧的提交说明和改动文件列表展示同次提交的完整信息。
若 `l` 与 `L` 都显示整个工作副本历史，先按[程序路径检查](#old-version)确认终端实际运行的版本，再退出旧 TUI 后重开。

### Q：大仓库历史第一次打开慢，搜索提示“已检查范围”是什么意思？

1.0.6 起，普通历史默认每批读取 50 条摘要，首次读取仍需等待 SVN 服务器；已读摘要会按仓库身份和路径缓存在本机，之后打开先显示缓存，再后台检查新提交。按 `R` 可跳过缓存重新读取，更新被修改过的提交说明。

搜索只对已检查的摘要匹配，并显示数量和版本范围。当前范围无匹配不代表整个仓库没有匹配；按 `N` 继续检查更早历史，每批至少检查 100 条摘要，零匹配也会推进扫描位置。尚未缓存的记录仍需联网读取，按 `Esc` 可以退出并取消读取。

已有 `log.page_size` 显式配置会覆盖新默认值。如果升级后普通浏览仍一次读取 100 条，可在本机配置的 `[log]` 段将 `page_size` 改为 `50`，保存后重启 svnui。

### Q：历史搜索怎样按日期筛选？

1.0.7 起，历史搜索框右侧的日历图标和 `t` 都能打开日期选择。按 `YYYY-MM-DD` 填写，包含开始、结束当天；首次选择默认结束于本地今天，两端都可手动留空。可仅按日期查询，也可和关键词组合；清空关键词、刷新保留日期，选择“不限时间”恢复原缓存范围。

### Q：历史滚动条能拖动吗？升级后为什么还是旧界面？

1.0.7 起，提交列表、详情右侧和底边的浅色滑块均可拖动，点击细线轨道可定位。松开鼠标、调整窗口或打开帮助、日期框时停止拖动。历史路径会收拢公共目录；横向滚动时短文件名保持可见，打开 diff 继续使用完整路径。

升级写入磁盘不会替换正在运行的 TUI。若仍看到旧界面或滚动条无法拖动，先运行 `command -v svnui`、`svnui --version` 确认版本为 `1.0.7`，退出旧进程后重新启动。

### Q：怎样查看某次提交里单个文件的 diff？

0.9.2 起，选中提交后按 `Tab` 进入右侧详情，使用 `↑↓` / `j/k` 选中文件，再按 `Enter` 查看该文件在这次提交中的 diff。
选中目录项时查看该目录及子项在本次提交中的改动；在左侧版本列表按 `Enter`，则查看当前历史查询范围内的整体改动。
diff 中按 `Esc` 返回原来的提交与文件选择，可以继续查看下一个文件。已删除、后来改名或未检出到本地的历史文件也可查看。

### Q：SQL 预览和历史 diff 的中文乱码怎么办？

0.9.2 起，文本预览和 diff 自动优先按 UTF-8 解码，非 UTF-8 行兼容 GBK/GB18030；同一文件夹内混用这些编码时按行处理。显示转换不改写原文件或提交字节。

升级后仍乱码时，先执行 `type -a svnui`、`svnui --version`，预期优先使用的程序版本为 `1.0.7`；若指向其他安装路径，按[程序路径检查](#old-version)处理。
退出已经打开的旧 TUI，再运行 `svnui tui`。只修改源码或完成编译不会自动替换已安装的程序，旧窗口也不会自动加载新二进制。
若确认使用 1.0.7 并重开后仍有乱码，记录实际文件编码与历史修订号，再针对该样本排查；不要直接转码覆盖原 SQL。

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

部分终端的 IXON 流控会吞掉 `Ctrl+S`。提交说明准备好后，可直接点击提交框内的“提交”按钮，或为 `commit.submit` 配置其他可用的修饰组合键。普通 Enter 始终换行，不执行提交。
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
后续失败保留提交与已有 tag；恢复步骤见 [发布文档](../PUBLISH.md#旧-github-自动发布的失败恢复)。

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
