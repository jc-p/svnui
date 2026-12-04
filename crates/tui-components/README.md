# tui-components

仓库内使用的 Ratatui 组件库，当前提供文件树 `tree`、文本阅读器 `reader`（`text` feature）、unified diff 展示 `diff` 与有界文件预览 `preview`（`filesystem` feature）。尚未独立发布；接口仍会随实际接入调整。

组件管理通用状态和绘制。宿主提供条目或样式行、数据读取、业务规则和事件映射，并负责终端生命周期。默认组件不启用终端后端，不执行外部命令；显式启用 `filesystem` 后可有界读取本地文件。

## 文件树示例

在仓库根目录执行交互示例：

```sh
cargo run --offline --locked -p tui-components --example file_tree -- /需要浏览的目录
```

`j/k` 或方向键移动，Enter 展开/折叠，Space 勾选，`/` 搜索，`q` 退出。示例中的终端和磁盘代码属于宿主示范，不进入库的正常依赖。

一次性快照不接管终端，可用于自动验证：

```sh
cargo run --offline --locked -p tui-components --example file_tree -- --snapshot
```

## 文本阅读器示例

只启用阅读器即可运行，不依赖文件树、SVN 或图片解析：

```sh
cargo run --offline --locked -p tui-components --no-default-features --features text --example text_reader
```

`/` 搜索，Enter 确认，Esc 取消搜索，`n/N` 跳转命中；方向键、`j/k`、PgUp/PgDn 滚动，`h/l` 横移，`q` 在非搜索状态退出。附加 `-- --snapshot` 可生成一次性文本快照。

## Diff 示例

```sh
cargo run --offline --locked -p tui-components --no-default-features --features diff --example diff_view
```

沿用阅读器的搜索与滚动操作，`[` / `]` 跳转改动块。两个示例共用终端外壳和同一个 `TextReader`，没有复制搜索、视口或阅读状态实现。

## 文件树接入边界

- `Entry<D>` 提供已知的根内相对路径；`D: EntryData` 决定选择资格、目录聚合及行装饰。无额外数据可使用 `()`。
- `TreeMode::Outline` 展示已知结构并压缩单目录链；`Lazy` 保留逐级导航，等待宿主加载。
- 刷新使用 `refresh_from_entries`，已有树切换投影使用 `switch_mode`，以路径身份恢复光标、折叠、有效勾选及视口；`set_mode` 用于直接设置模式。
- `request_children` 生成绑定当前树修订的请求；`apply_children` 回填结果。刷新后的旧请求返回 `false`，无效子项名整批拒绝。
- `set_filter` 只过滤已知节点；`set_filter_with_loader` 可在既有深度/节点限额内加载，`search_incomplete` 用于宿主提示搜索范围受限。
- 勾选仅返回符合宿主资格的真实文件节点，目录和压缩显示标签不会进入结果。
- `TreeView` 提供边框、样式、空态和滚动条；标题、应用快捷键和业务提示由宿主组装。
- 选中态默认使用柔和的深蓝灰底色，保留行内文字颜色；`TreeView::cursor_style` 单独设置当前行标记样式。svnui 按当前主题注入底色与焦点层级，无色模式使用粗体/下划线。
- 展示层默认提供层级引导线及当前行标记；`show_guides: false` 可切回空白缩进。长标签按终端列宽做中间省略，保留尾部与扩展名，真实路径及勾选目标保持不变。

当前保留同步单目录加载和字符串路径的既有行为。更广的路径平台兼容性、大目录后台读取仍待真实需求验证。

## 文本阅读器接入边界

- `ReaderLine` 接收已准备的 `Line<'static>`；`with_search_prefix` 显式排除行内前置 span，行号、时间等元数据由宿主标记，不根据业务类型猜测。
- `TextReader` 管理搜索、滚动、视口及独立轨道；`ReaderAction` 表达语义动作，键盘和应用快捷键由宿主映射。
- `ReadingState` 仅保存位置、查询、当前命中坐标和锚点，不保存正文。刷新可构造新阅读器后恢复状态，也可用 `replace_rows` 重建索引并保留搜索输入会话。
- 锚点是宿主提供的行号；组件不解析章节或 diff。替换正文会清空旧锚点，宿主应为新内容重新提供。
- `ReaderView` 注入命中/锚点样式和两条滚动条；边框、标题、横幅、内容生成和图片绘制均在宿主。
- `ReaderLimits` 默认最多 10000 个命中、256 个查询字符；布局使用 u16 偏移，行数上限夹到 65535，输入超限通过 `content_truncated` 报告。svnui 普通文件/diff 的既有 5000 行预算仍由宿主维持。
- 默认 feature 为 `tree`、`text`；可通过 `default-features = false` 和单独的 feature 仅使用所需模块。

## Diff 接入边界

- `DiffDocument` 接收已生成的 unified diff；`DiffStyle` 注入增删行、头部和上下文样式，已识别的前缀规则与原 svnui 保持一致，未知行保留展示文字。
- `DiffLimits` 默认显示前 5000 行；输入字节预算由宿主控制。行内强调保留原有单行、配对与整份计算预算，超预算退回整行着色，代码位于 `src/diff/intraline.rs`。
- 在消费 `into_lines` / `into_reader` 前检查 `is_truncated`，由宿主显示范围提示；不能用阅读器自身的行数截断标记替代 diff 来源的截断状态。
- `into_reader` 将标准 `@@` 导航交给共享阅读器。SVN 属性块等额外类型仍由宿主标记，组件不处理版本路径、工作副本或命令诊断。
- `diff` feature 自动启用 `text`，默认不启用 `diff`；仅使用阅读器时不需要构建 diff 模块。

Diff 生成、补丁应用、终端图片协议和后台预览调度继续由宿主负责。当前验证范围是 svnui 与独立示例，第二个真实 TUI 和跨平台/MSRV 验证仍待后续完成。


## 文件预览示例

只读取文本并复用阅读器，不编译图片、办公文档解析：

```sh
cargo run --offline --locked -p tui-components --no-default-features --features text,filesystem --example file_preview -- /文件路径
```

需要解析图片和文档时显式开启功能，例如查看仓库内的最小 Excel 夹具：

```sh
cargo run --offline --locked -p tui-components --no-default-features --features text,image,documents --example file_preview -- crates/tui-components/tests/fixtures/tiny.xlsx
```

附加 `--snapshot` 可输出一帧文字，交互使用阅读器的搜索、滚动和退出操作。图片示例显示解码结果和尺寸；真实终端图片协议由宿主集成。示例按 UTF-8/BOM 容错解码，svnui 继续复用既有 UTF-8、GBK/GB18030 解码器。

## 文件预览接入边界

- `preview::load` 读取普通文件，`load_with_limits` 注入字节上限，默认 2 MiB；按读取前元数据提前拒绝超限，最多多读一个字节检测读取中增长。
- `preview::from_bytes` 对已经取得的快照使用相同分流，不重新打开路径；图片和文档解析全部使用这份字节快照。普通读取错误作为 `io::Error` 返回，格式损坏与功能关闭作为不同的 `UnavailableReason` 返回。
- `FilePreview` 携带来源路径、观察到的字节数和 `PreviewContent`。增长超限时的字节数是下界，不保证为最终文件大小；宿主负责显示文案。
- 文本返回原始字节，包含 BOM。解码、语法高亮、行号、reader 的 5000 行显示预算由宿主决定；轻量加载器不依赖 UI 或编码库，SVN 命令层也不需要反向依赖组件。
- `image` 自动开启 `filesystem`，仅启用 PNG/JPEG/WebP/GIF/BMP/ICO，沿用 8192 单边像素及 64 MiB 解码分配上限。图片协议探测、渲染和回退仍在宿主。
- `documents` 自动开启 `filesystem`，提供 CSV/TSV、Excel/OpenDocument、DOCX 文本提取。字符、每表行列预算分别为 200000、2000、50；`DocumentTruncation` 区分实际字符/行/列裁剪。中文按字符边界截断，精确达到上限不报超限。
- 上述文档限制控制输入及提取结果；第三方 ZIP/XML/工作簿解析器可能先展开或构建内部数据，尚没有独立的解压内存/CPU 上限。不能将 2 MiB 输入预算视为整体解析内存保证。
- 未开启 `documents` 时，办公文档返回功能关闭，CSV/TSV 仍可按文本读取；未开启 `image` 时，常见图片扩展名或魔数返回功能关闭。压缩包、二进制及非普通文件继续返回结构化不可预览原因。
- `filesystem` 单独使用只依赖标准库；`image` 与 `documents` 不互相开启，不隐式开启 tree、reader 或 diff。终端生命周期、后台 worker、取消、代际校验及缓存失效继续由宿主负责。

当前保留仓库内路径依赖。第二个真实项目、跨平台、Rust 1.88 和真实终端图片协议仍需后续验证。


## 组合示例：文件树到预览

`file_browser` 将树、文件加载器与阅读器串在一个独立宿主内，不引用 svnui、SVN、全局配置或应用主题。

轻量文本组合：

```sh
cargo run --offline --locked -p tui-components --no-default-features \
  --features tree,text,filesystem --example file_browser -- /需要浏览的目录
```

同时开启图片和文档解析，可直接浏览仓库内夹具：

```sh
cargo run --offline --locked -p tui-components --no-default-features \
  --features tree,text,image,documents --example file_browser \
  -- crates/tui-components/tests/fixtures --select tiny.xlsx
```

加 `--snapshot` 输出一帧文字。`--select` 按需加载相对路径的父目录，拒绝绝对路径和 `..`；组件当前仍使用 UTF-8 字符串标识子路径，示例不承诺非 UTF-8 文件名兼容性。

- `Tab` 切换面板；左侧 `j/k` 或方向键选择，Enter 展开目录或进入文件阅读，Space 勾选。
- `/` 在左侧筛选已加载条目，在右侧进入正文搜索；Enter 确认，Esc 取消。右侧非搜索状态的 Esc 返回文件树。
- 阅读器沿用 `n/N`、PgUp/PgDn、`h/l` 等操作。搜索输入期间 `q`、Tab、`r` 不触发宿主退出、焦点切换或刷新。
- `r` 刷新已加载目录与当前预览；确认后的树筛选保持，刷新不为筛选递归扫描未加载目录。
- 每个可阅读文件独立保存查询与位置，最多保存最近 64 个状态；刷新会裁剪失效位置并移除已删除文件的缓存。错误、目录或空筛选结果替换旧正文。
- 宽窗口左右排列，小于 80 列上下排列；`q` 或 Ctrl+C 退出，退出与错误返回恢复终端。

组合状态与针对性测试位于 `examples/support/browser.rs`。终端生命周期、阅读按键映射、加载结果展示分别位于 `terminal.rs`、`reader_input.rs`、`preview_content.rs`，由示例共用，不进入库的正常依赖。树、搜索与视口算法仍只有库内实现。

此示例同步加载。异步取消、请求代际与真实终端图片协议继续由宿主选择；示例中的图片仅显示解码尺寸。可借此核对接入方式，不能据此宣称异步业务或第二个真实项目已验收。

其他项目可先用路径依赖试接（路径按消费者位置调整）：

```toml
tui-components = { path = "../svnui/crates/tui-components", default-features = false, features = ["tree", "text", "filesystem"] }
```

消费者仍需使用兼容的 Ratatui 0.30，并自行提供终端后端、按键、主题和调度。当前阶段已经具备 svnui 与独立组合示例的接入证据；真实第二个 TUI 尚未选定，独立建仓、发布和 API 稳定性结论继续等待实际接入。
