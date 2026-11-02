# AI 生成提交信息

[返回 README](../README.md) · [Q&A](qa.md#ai-commit)

提交面板按 `Ctrl+G` 生成可编辑候选，再按一次轮换候选。生成不会自动提交，已有编辑内容不会被覆盖；
未启用 AI 或请求失败时使用本地规则，并显示当前来源或回退原因。

## 复用本机 Codex（推荐）

Codex 通道从 **0.7.2** 起提供，按 [README](../README.md#下载与安装) 安装或升级即可使用，无需从源码编译。
升级保留已有配置，不会自动启用 AI，也不会把原有 HTTP 通道切换成 Codex。

### 准备 Codex CLI

已经能在终端使用 Codex 的用户直接检查下面两项。尚未安装 CLI 或只有桌面端的用户，
先按 [Codex CLI 官方安装说明](https://developers.openai.com/codex/cli/) 安装命令行程序，
再运行 `codex login` 完成自己的登录。在准备启动 svnui 的同一终端中检查：

```bash
svnui --version
codex --version
codex login status
```

预期：svnui 版本不低于 0.7.2，Codex 可执行且登录状态可用。当前项目已验证的 CLI 版本为 0.163.0；
这不是最低版本承诺，旧 CLI 参数不兼容时见 [Q&A](qa.md#ai-commit)。
已有公司网关或自定义模型的用户继续使用自己的 Codex CLI 配置，不需要再次登录或改服务商；
`login status` 只检查认证状态，实际模型权限和连通性在后面的 `--test` 中确认。

### 找到配置并启用 Codex

在同一终端进入已有 SVN 工作副本，初始化缺失的配置，再取得实际路径。
当前 `svnui config` 仍需工作副本环境：

```bash
cd /path/to/your/working-copy
svnui config --init
svnui config --path
```

`--init` 在文件已存在时保留原内容；不要加 `--force`。路径优先级是 `SVNUI_CONFIG` →
`$XDG_CONFIG_HOME/svnui/config.toml` → `~/.config/svnui/config.toml`，以 `--path` 输出为准。
用文本编辑器打开该文件，例如：

```bash
vi "$(svnui config --path)"
```

在已有 `[llm]` 段中逐项修改下面的字段，没有该段时再添加。保留其他配置段，同名字段不要重复：

```toml
[llm]
enabled = true
provider = "codex"
codex_bin = "codex"
timeout_secs = 90
send_diff = false
```

`svnui llm --preset codex` 只打印这类示例，不联网、不写配置；执行它不等于已经启用。
不要运行 `svnui llm --preset codex > 配置文件`，这会覆盖主题、SVN 等其他设置。
已有 DeepSeek / 智谱 / Ollama 配置时，只需修改上面这些字段，原有 HTTP 字段可以保留。
无需再填写模型、服务商地址或 API Key：由 Codex CLI 自己读取本机配置与登录，尊重 `CODEX_HOME`。
`codex_bin` 也可填可执行文件的绝对路径。切换为 Codex 后，原有 `base_url`、`model`、`api_key_env`
不再参与请求；桌面端某次聊天临时选择的模型不保证等于 CLI 配置，需以 CLI 实际生效配置为准。

### 自检后重新打开界面

保存配置后运行：

```bash
svnui llm        # 查看通道和生效策略，不联网
svnui llm --test # 只发送最小 OK 请求，验证 Codex 实际连通性
```

第一条应显示 `预设: codex`、`启用: true`、`发送 diff: false`；第二条成功时显示 `连通正常` 和
`通道: Codex CLI`，失败返回非零退出码。`--test` 不发送工作副本内容，但会实际请求模型并使用服务额度。
检查通过后退出已打开的旧界面，在 SVN 工作副本中重新运行 `svnui tui`，勾选文件，按 `C` → `Ctrl+G`。
核对候选及来源，再按 `Ctrl+S` / `F2` 提交；生成不会自动提交。

| 检查结果 | 下一步 |
|---|---|
| 找不到 `codex` | 先完成 CLI 安装；或用 `command -v codex` 找到路径，填入 `codex_bin` 的绝对路径 |
| 登录不可用或自检提示认证失败 | 在同一终端检查 Codex 登录；使用标准登录时运行 `codex login`，使用公司配置时核对该配置及认证 |
| 仍显示其他预设或 `启用: false` | 核对 `svnui config --path` 对应的文件，确认修改的是唯一的 `[llm]` 段并已保存 |
| TOML 无法解析 | 修正重复段、重复字段或引号错误，再运行 `svnui llm`；不要把回退规则当成接通 |
| CLI 参数不兼容、超时或执行失败 | 按 [Q&A](qa.md#ai-commit) 检查 CLI 版本、超时、网络、模型权限与额度 |

无法判断时停在自检步骤，保留 `svnui --version`、`codex --version` 和脱敏后的失败提示供排查；
不要分享 Key、认证文件或整份 Codex 私有配置。

### 给其他人分发接入步骤

给同事发送本指南和上面的 `[llm]` 片段即可。每个人在自己的机器上安装 CLI、完成认证并合并配置，
再各自执行 `svnui llm --test`。无需复制你的 Codex 认证文件或整份 svnui 配置。
若使用非默认 `CODEX_HOME`，应在启动 svnui 前设置为该用户机器上的绝对路径，不能照搬他人的路径。

## 数据范围与运行边界

生成在独立临时目录运行，只传入本次勾选的文件清单，启用 `send_diff` 后才附带差异正文。
任务禁用工程说明、技能说明、MCP、插件、hooks 和内置工具，不执行自动提交；超时返回本地规则。
Codex CLI 仍可能附加其全局用户说明，这部分也会进入模型上下文；这里不复制或改写你的全局规则。
Unix 上超时会清理任务所在进程组，临时输出在成功和失败后都会移除。Codex 首次启动和继承的推理设置
可能增加耗时，可按需调整 `timeout_secs`。本机 CLI 版本兼容性与常见问题见 [Q&A](qa.md#ai-commit)。

## 已有 HTTP 模型配置

已有的 DeepSeek、智谱、Ollama 通道继续兼容；暂不扩展更多模型适配。
`svnui llm --preset zhipu` / `svnui llm --preset ollama` 可查看原有示例。
仅这些 HTTP 通道使用 `base_url`、`model` 和 `api_key_env`；显式地址与模型优先于预设。
云端 Key 默认由 `SVNUI_LLM_KEY` 环境变量提供；Ollama 由用户自行准备本地服务和模型，不发送 Authorization。

所有通道默认只发送勾选文件的路径与状态；配置 `send_diff = true` 后才发送 diff 正文，
受 `max_diff_bytes` 的 UTF-8 字节预算限制。`--test` 不发送工作副本内容，实际请求会使用对应模型服务的额度。
生成失败保留本地规则候选，不会自动切换服务商。配置路径支持 `SVNUI_CONFIG`、`XDG_CONFIG_HOME`，
默认 `~/.config/svnui/config.toml`。
