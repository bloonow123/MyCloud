# MyCloud · 个人知识云图

面向个人长期写作、整理与回读的 Windows 桌面应用。直接在普通目录中编辑 Markdown。可以只写文章，也可以把一段原文标成知识点，从引用一路读回出处。无需账户、数据库或常驻服务。

[快速开始](#快速开始) · [日常使用](#日常使用) · [知识点与云图](#知识点与云图) · [Git 与备份](#git-与备份) · [开发导航](#开发导航) · [构建与验证](#构建与验证) · [许可与致谢](#许可与致谢)

## 当前状态

当前桌面版 **0.4.3**，面向 Windows x64。文章是 UTF-8 的 `.md` 文件，目录、图片和待办都在本地。仅打开目录不会创建索引文件、重排文章或改动图片。没有 Git 也可以完整使用写作、查找与云图功能。

本仓库仅包含软件及其开发资料。构建、测试和运行都不依赖特定的笔记库。要在应用内使用 Git，请打开知识库自身的仓库根目录，而非软件工程目录。

日常使用见下文；设计约定见[架构与业务规则](docs/架构与业务规则.md)，修改功能前应保护的行为见[维护与演进](docs/维护与演进.md)。

## 快速开始

1. 运行 Windows x64 版 `mycloud.exe`，或使用当前用户安装包。需要 WebView2；如果系统尚未安装，安装时可能需要联网。只有源码时见[构建与验证](#构建与验证)。
2. 选「打开知识库」，指定已有的普通 Markdown 目录或空目录。也可以「新建知识库」，输入目录名后选择存放位置。打开不会导入、改写文章或初始化 Git。
3. 从左侧打开文章，或按 `Ctrl+N` 在根目录新建文章。目录右侧「…」可以在其中新建文章和目录。文章名即文件名，不需要正文标题、编号或头信息。
4. 用 `Ctrl+S` 或点击底部的「未保存」**手动保存**，可在其他编辑器中直接核对同一文件。没有自动保存、本机持久草稿或异常退出恢复。正常关闭、切库和退出时会提示处理未保存的输入。

## 日常使用

| 操作 | 用法 |
| --- | --- |
| 切换显示 | 在右下角选择「即时渲染」「源码显示」或「阅读」。`Ctrl+/` 切换前两种模式；「阅读」只读查看当前输入。三种模式共用正文、选区和编辑历史 |
| 窗口与标签 | 拖动标签栏空白处移动窗口，双击最大化或还原。`Ctrl+Tab` / `Ctrl+Shift+Tab` 切换文章，`Ctrl+W` 关闭。悬停标签看完整路径 |
| 编辑命令 | 在正文右键打开菜单，可剪贴、撤销、重做、设置段落格式、插入表格、公式、图片和链接。阅读时仅提供复制、反向链接和查找 |
| 知识库与设置 | 点击左上角的库名切换知识库。点击左下角的齿轮或按 `Ctrl+,` 打开排版设置，分别调整「即时渲染」和「源码显示」。「阅读」沿用即时渲染的排版 |
| 侧栏 | 拖动右侧分隔线调宽度，双击恢复默认。知识库根目录、本篇大纲和知识点可分别折叠 |
| 段落、公式、代码 | 即时渲染下回车分段。点击行内公式显示源码；编辑块公式时在源码下实时预览，离开恢复渲染。代码块隐藏成对围栏和语言名，切到「源码显示」可修改。代码与公式块内可以换行，`Ctrl+Enter` 出块 |
| 表格 | 输入带竖线的表头后回车成表。普通表格直接在单元格内编辑，点击公式只展开该公式。`Tab` / `Shift+Tab` 前后移动，回车向下或离表，`Ctrl+Enter` 插行，`Shift+Enter` 格内换行 |
| 目录链接 | 对库内相对目录链接（如 `[资料](资料/)`），编辑时 `Ctrl+点击`、阅读时直接点击，在侧栏展开并定位目录，不离开当前文章 |
| 快速打开 | `Ctrl+P` 按目录路径、文章名或知识点名查找，同名项看路径 |
| 篇内查找 | `Ctrl+F` 查当前输入。编辑模式点查找框左边的箭头展开替换 |
| 全文搜索 | `Ctrl+Shift+F` 在已保存的 Markdown 源码中逐字查找，区分大小写，包含公式、代码、路径和知识标记。可选目录、展开文章、跳转到命中处 |
| 刷新知识库 | 工作区空闲时按 `F5` 重新扫描磁盘，保留未保存输入；`Ctrl+R` 不会重新加载窗口 |
| 改名、移动、复制和删除 | 条目右侧「…」。改名或移动会维护能确定的链接；若移走的文章尚未保存，先确认「保存并移动」或「保存并重命名」，也可以取消。删除使用 Windows 回收站，删除目录包括其中其他文件；恢复后可点「刷新」 |
| 检查链接 | 点击侧栏底部的链环图标查看失效链接和异常标记，核对目标及受影响范围后再批量修复。普通章节找不到时，点击出处手动更正；暂时无法核对的目标请解除占用后再刷新。在正文右键选择「反向链接」可看哪些已保存文章引用当前文章 |

**排版。** 即时渲染默认字号 24 px、行高 1.4 倍、段间距 10 px，正文最宽 1200 px。代码块和表格用渲染字号的 95%，行内代码与正文等大，标题中的代码跟随标题。源码显示默认字号 14 px、行高 1.4 倍。两种模式优先使用本机的霞鹜文楷等宽，未安装时自动回退。已有偏好会保留，可在排版设置中恢复默认。

**外部修改。** 未修改的标签自动重载；有未保存输入时保留当前内容并提示。保存前再按实际文件核对。若有冲突可比较、采用磁盘版本、明确覆盖或取消。对照期间磁盘再变，需要重新核对。不要把“保存了上一版”理解为后续输入也已经保存。

**文件已移走或删除。** 保留标签中的输入，原路径空闲时可选择「重新创建」。如果上级目录也已移走，先按「新建父目录」逐层建回空目录，再单独确认恢复文章。此操作不会找回被移走的图片等文件。

**图片。** 原有库内相对图片路径可以继续用。插图或粘贴 PNG、JPEG、GIF、WebP、BMP 时，文件立即写入文章同级的 `名称.assets`，正文插入相对链接。放弃正文或删除图片标记不会自动清除图片文件。

**跨文章粘贴。** 同库内来源明确时会复制图片、调整路径。只复制 `[文字][标识]` 而未选中定义时，会按复制时的目标展开为行内链接；一并复制定义遇到同名标识时，会给粘入的标识加编号。代码、公式和注释示例保留原文。若提示无法自动处理，请核对链接和图片。

## 知识点与云图

选中一段连续原文，右键选「收为知识点」，输入篇内唯一的名称；未选择时可用「整篇收为知识点」。边界可完整嵌套，不可部分交叉。`Ctrl+Alt+K` 选择已保存的知识点作为目标；`Ctrl+K` 或输入 `[[` 可选择文章。写入的是标准 Markdown 链接，不是动态嵌入。若填写名称或选目标期间正文重载，请重新选择原文。

例如，在 `精度与舍入.md` 中，下面这段文字会引用同目录 `浮点表示.md` 里名为「最低位单位」的点：

```markdown
<a name="mycloud:舍入误差"></a>

可以用[ULP](浮点表示.md#mycloud:最低位单位)作单位比较误差。

<!-- /mycloud -->
```

保存后，有效的知识引用从所在的最内层点连向目标。普通链接和点外跳转不产生知识边。悬停可临时预览库内原文，编辑时 `Ctrl+点击` 跳转，阅读时直接点击。自由剪贴或外部改名不会自动推断原目标去了哪里；需要时用「检查链接」。

「知识云图」按一级目录和二级目录形成领域与方向。100% 表示当前画布的全景视野，点击右下角「适应画布」回到全景。缩放进入知识点，查看摘录、引用及出处，打开原文后可返回先前视野。`Alt+←` 可返回。灰点是独立的待办，在云图中新建、编辑或完成；首次保存才创建 `.mycloud/todos.json`，不改 Markdown。

## Git 与备份

可直接复制整个知识库目录备份。要用 Git，先安装系统 Git 并配置身份和凭据，准备好远端仓库。左下角「Git 管理」支持初始化、关联远端、查看变更和差异、勾选文件提交、检查远端、推送与快进拉取。在另一台电脑上可从启动页「从 Git 克隆」。

- 目录树显示文章自身的 Git 状态，如 `M` 已修改、`U` 未跟踪、`A` 新增。目录圆点表示其中有文章变更。只改图片不标记文章，图片状态请看「Git 版本管理」。
- 保存、提交、推送分别确认，不自动同步。未保存输入、未跟踪和被忽略的文件不因推送而得到保护。核对文章、图片和待办是否都在希望提交的范围内，别把同一目录中无关或私密文件一起提交。
- 提交的是勾选文件当前的磁盘内容。若「修改」变成了「删除」等，请重新核对并勾选。如果 Git 记录删除但本机仍有副本，或无法确认文件已删除，面板会标为「待核对」，请使用外部 Git 工具处理。
- 拉取前先处理未保存和未提交的改动。**本地分支尚无提交时，首次拉取要求目录里只有 `.git`**，即使其他文件已被忽略。建议换机时直接克隆到新目录。克隆后若提示未检出分支，目录会保留；用外部 Git 工具检出所需分支后，选择「打开知识库」，无需重复克隆。
- 只做快进，不强推、不自动暂存改动。分叉、合并冲突、变基、部分暂存等复杂状态交给外部 Git 工具，完成后再刷新。只打开和克隆可信来源。

## 开发导航

先读 [AGENTS.md](AGENTS.md)。稳定规则见[架构与业务规则](docs/架构与业务规则.md)，验收场景见[维护与演进](docs/维护与演进.md)。

| 场景 | 实现入口 | 代表性验证 |
| --- | --- | --- |
| 桌面与文件操作 | [工作空间](frontend/src/desktop/Desktop.vue)、[窗口控制](frontend/src/desktop/WindowCaption.vue)、[Windows 贴靠](desktop/src/caption.rs)、[编辑会话](frontend/src/desktop/documents.ts)、[命令](desktop/src/main.rs)、[文件](desktop/src/files.rs)、[整理](desktop/src/organize.rs) | [窗口场景](frontend/tests/desktop-ui.test.mjs)、[磁盘集成](desktop/tests/workspace.rs) |
| 写作与排版 | [编辑器](frontend/src/editor.ts)、[右键菜单](frontend/src/desktop/EditorMenu.vue)、[行尾](frontend/src/editorText.ts)、[即时渲染](frontend/src/live.ts)、[代码围栏](frontend/src/codeFences.ts)、[块级按键](frontend/src/blockKeys.ts)、[文章结构](frontend/src/editorStructure.ts)、[排版设置](frontend/src/desktop/typography.ts) | [编辑](frontend/tests/desktop-editor.test.mjs)、[范围](frontend/tests/desktop-margin.test.mjs)、[排版](frontend/tests/desktop-typography.test.mjs) |
| 解析、检索与诊断 | [知识语义](desktop/src/markdown.rs)、[链接改写](desktop/src/markdown/rewrite.rs)、[索引](desktop/src/library.rs)、[查询](desktop/src/query.rs)、[检索界面](frontend/src/desktop/SearchDialog.vue) | [语义测试](desktop/src/markdown/tests.rs)、[文件监听](desktop/tests/workspace.rs) |
| 云图与待办 | [知识视图](frontend/src/Knowledge.vue)、[布局](frontend/src/mapLayout.ts)、[绘制](frontend/src/PointMap.vue)、[待办](desktop/src/todos.rs) | [布局测试](frontend/tests/mapLayout.test.mjs)、[缩放与回读](frontend/tests/desktop-map.test.mjs) |
| Git | [面板](frontend/src/desktop/GitDialog.vue)、[操作](desktop/src/git.rs)、[进程](desktop/src/git/process.rs) | [交互](frontend/tests/desktop-git.test.mjs)、[双工作区](desktop/src/git/tests.rs) |
| 许可与打包 | [关于窗口](frontend/src/desktop/AboutDialog.vue)、[声明生成](frontend/scripts/notices.mjs)、[桌面构建](frontend/scripts/desktop.mjs) | [离线查看](frontend/tests/desktop-ui.test.mjs)、[发布核对](docs/维护与演进.md#许可与发布) |

## 构建与验证

准备 Git、Node.js 24、npm、Rust stable MSVC（至少 1.89）、Visual Studio 的 C++ 桌面开发工具、Windows SDK 和 WebView2。在仓库根目录运行：

```powershell
npm --prefix frontend ci
npm --prefix frontend run desktop
cargo test --release --locked --manifest-path desktop/Cargo.toml --features custom-protocol
npm --prefix frontend exec -- playwright-core install chromium-headless-shell  # 首次运行界面测试
npm --prefix frontend test
```

直接运行 `desktop\target\release\mycloud.exe`，或使用同目录 `bundle\nsis\MyCloud_版本号_x64-setup.exe`。仅运行 Rust 测试时也要先执行 `npm --prefix frontend run build` 生成内嵌的 `frontend/dist-desktop/`。验证使用隔离工作区、临时 Git 裸库和无头 Chromium；桌面界面测试模拟 IPC，不能代替真实 WebView2 和安装验收。

桌面构建会先核对第三方声明，再将本机用户目录、Cargo 缓存及工程目录映射为通用的编译路径。单独核对可用 `npm --prefix frontend run notices:check`。依赖或资源有变化时，按[许可与发布](docs/维护与演进.md#许可与发布)更新声明。

格式与静态检查：

```powershell
cargo fmt --manifest-path desktop/Cargo.toml -- --check
cargo clippy --release --locked --manifest-path desktop/Cargo.toml --features custom-protocol --all-targets -- -D warnings
```

性能样例：`node --test frontend/tests/measure-map.mjs` 在合成数据上测 5,000 点的缩放与平移，不代表真实库端到端性能。

### 交给 Agent 的维护提示词

在 MyCloud 根目录开始会话，直接说你想做的事。例如：

- **全仓评审**：「帮我给 MyCloud 做一次全仓评审吧。」
- **查问题**：「切换文章后，刚写的内容不见了。帮我看看怎么回事，先别改。」
- **改功能**：「我想在写作区看到当前文章的字数，帮我加一下。」

[全仓评审](AGENTS.md#全仓评审)默认只报告问题，不改项目。如果 Agent 不会自动读取仓库规则，先加一句「请先读 MyCloud 的 AGENTS.md」。

## 许可与致谢

Copyright (c) 2026 Bloonow。除另有说明外，MyCloud 的自有代码和随附文档采用 [MIT 许可证](LICENSE)。第三方代码、字体、图标等保留各自的版权和许可，详见[第三方声明](THIRD_PARTY_NOTICES.md)。软件许可不改变你对笔记、图片和其他个人资料的权利。

点击启动页的「关于 MyCloud」，或在排版设置中选择「关于 MyCloud」，即可离线查阅两份原文。选择「第三方声明」后，可按组件名、作者或许可文本搜索。仅在点击「项目主页」时才会请求系统浏览器打开 [GitHub 仓库](https://github.com/bloonow123/MyCloud)。

MyCloud 由 Bloonow 设计和维护。感谢 GPT 在产品设计讨论、代码实现、测试和文档整理中提供协助。
