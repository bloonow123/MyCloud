# MyCloud · 个人知识云图

MyCloud 是面向个人长期写作、查阅和整理知识的 Windows 桌面应用。重构的目标是让文章首先成为独立可用的 Markdown 文件，再从原文中标出知识点，沿引用在云图和文章之间回读。不使用云图、Git 或 AI，也能完成日常写作。

## 当前状态

**文件化重构的设计已确定，仓库中可运行的仍是 0.3.0 数据库版。** 两者的数据模型不同。技术实验验证的是可行性，不是新版已经交付。

| 你想做什么 | 从这里开始 |
| --- | --- |
| 运行或维护已有版本 | [0.3.0 使用说明](docs/0.3.0使用说明.md) · [开发导航](#开发导航) · [构建与验证](#构建与验证) |
| 了解重构后文件怎么组织、保存和检索 | [架构与业务规则](docs/架构与业务规则.md) |
| 了解先做什么、如何验收、哪些操作应保留 | [维护与演进](docs/维护与演进.md) · [第二阶段的编辑手感](docs/维护与演进.md#第二阶段验收) |
| 参与开发或评审 | [维护与开发指引](AGENTS.md) |
| 用外部 AI 讨论、整理或写笔记 | [个人资料与写作协作](#个人资料与写作协作) |

## 快速开始

当前程序运行 `mycloud.exe` 或安装 Windows x64 当前用户版本。**0.3.0 认的是含 `mycloud.sqlite3` 的工作库，不会把一组现成的 `.md` 文件直接当作文章。** 试用请选择独立空目录，具体见[新建与打开](docs/0.3.0使用说明.md#快速开始)。已有工作库的数据、导出和换机操作见[该版数据说明](docs/0.3.0使用说明.md#数据与版本)。

重构后将直接打开普通目录，无需导入、数据库或格式升级。第一个要交付的场景是打开目录，写一篇文章，按 `Ctrl+S` 保存，再用其他编辑器和 MyCloud 分别打开核对。重构不承担旧库迁移，也不授权清理旧资料。

## 开发导航

下表定位 **0.3.0 实际代码**，用于复现、对照体验和拆取可复用的实现，不是新版模块清单。重构按[实施顺序](docs/维护与演进.md#实施顺序)推进，不以旧实现中存在某功能为保留依据。

| 从哪里开始 | 实现入口 | 代表性验证 |
| --- | --- | --- |
| 桌面启动、选库与命令 | [工作空间](frontend/src/desktop/Desktop.vue) → [Tauri 命令](desktop/src/main.rs) → [工作区与建表](desktop/src/workspace.rs) | [界面场景](frontend/tests/desktop-ui.test.mjs)、工作区模块内测试 |
| 编辑与知识范围 | [编辑器](frontend/src/editor.ts)、[即时渲染](frontend/src/live.ts)、[块级按键](frontend/src/blockKeys.ts)、[行号底色](frontend/src/knowledgeMargin.ts) | [编辑](frontend/tests/desktop-editor.test.mjs)、[行号与定位](frontend/tests/desktop-margin.test.mjs) |
| 草稿、保存与图片 | [编辑会话](frontend/src/desktop/document.ts) → [正文事务](desktop/src/store.rs) → [受管文件](desktop/src/files.rs) | [会话](frontend/tests/desktop-session.test.mjs)、[保存](desktop/src/store_tests.rs) |
| 页面树、提取与回收 | [树操作](frontend/src/desktop/tree.ts) → [树命令](desktop/src/tree.rs)、[整理](desktop/src/organize.rs) | [前端](frontend/tests/desktop-tree.test.mjs)、[核心](desktop/src/tree_tests.rs) |
| 知识与引用 | [引用选择](frontend/src/CitationDialog.vue)、[知识](desktop/src/points.rs)、[引用解析](desktop/src/references.rs)、[定位](desktop/src/anchors.rs) | [知识](desktop/src/points_tests.rs)、[引用](desktop/src/references_tests.rs) |
| 搜索、访问与云图 | [搜索与访问](desktop/src/discovery.rs)、[知识视图](frontend/src/Knowledge.vue)、[布局](frontend/src/mapLayout.ts)、[绘制与交互](frontend/src/PointMap.vue) | 搜索模块内测试、[布局](frontend/tests/mapLayout.test.mjs)、[缩放与连线](frontend/tests/desktop-map.test.mjs) |
| 导出、备份与恢复 | [面板](frontend/src/desktop/VaultDialog.vue) → [操作入口](desktop/src/vault.rs) → [可读导出](desktop/src/markdown_export.rs)、[快照](desktop/src/archive.rs)、[管理与清理](desktop/src/backups.rs) | [控制器](desktop/src/vault_tests.rs)、[快照](desktop/src/archive_tests.rs) |
| GitHub 同步 | [本机调度](frontend/src/desktop/vault.ts)、[Git 传输](desktop/src/station.rs)、[三方比较](desktop/src/merge.rs)、[接收与恢复](desktop/src/transfer.rs) | [界面](frontend/tests/desktop-vault.test.mjs)、[传输](desktop/src/station_tests.rs)、[接收](desktop/src/transfer_tests.rs) |

### 构建与验证

准备 Git、Node.js 24、npm、Rust stable MSVC（至少 1.89）、Visual Studio 的 C++ 桌面开发工具、Windows SDK 和 WebView2。在仓库根目录运行：

```powershell
npm --prefix frontend ci
npm --prefix frontend run desktop
cargo test --release --locked --manifest-path desktop/Cargo.toml --features custom-protocol
npm --prefix frontend exec -- playwright-core install chromium-headless-shell  # 首次运行界面测试
npm --prefix frontend test
```

直接运行 `desktop\target\release\mycloud.exe`，或使用同目录 `bundle\nsis\MyCloud_版本号_x64-setup.exe`。仅运行 Rust 测试时也要先执行 `npm --prefix frontend run build` 生成内嵌的 `frontend/dist-desktop/`。验证使用隔离工作区、临时 Git 裸库和无头 Chromium；桌面界面测试模拟 IPC，不能代替真实 WebView2 和安装验收。

性能样例单独执行：`node --test frontend/tests/measure-map.mjs` 测 5,000 点缩放与平移；`cargo test --release --locked --manifest-path desktop/Cargo.toml --features custom-protocol vault::measure -- --ignored --nocapture --test-threads=1` 测合成库的快照、自动清理时的写入锁等待、Git 包体和换机成本，不代表公网表现。

### 交给 Agent 的维护提示词

在 MyCloud 根目录开始会话，直接说你想做的事。例如：

- **全仓评审**：「帮我给 MyCloud 做一次全仓评审吧。」
- **查问题**：「切换文章后，刚写的内容不见了。帮我看看怎么回事，先别改。」
- **改功能**：「我想在写作区看到当前文章的字数，帮我加一下。」

[全仓评审](AGENTS.md#全仓评审)默认只报告问题，不改项目。如果 Agent 不会自动读取仓库规则，先加一句「请先读 MyCloud 的 AGENTS.md」。
