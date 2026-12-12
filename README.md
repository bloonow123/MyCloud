# MyCloud · 个人知识云图

MyCloud 是个人知识管理项目。目标是在不同电脑上用浏览器读写同一份 Markdown 笔记，在文章与知识云图之间自由切换。

**正式版处于设计阶段。** [设计与推进](docs/设计与推进.md#当前接手位置)说明已定方向和待验证项；[开发任务书](docs/开发任务书.md)从编辑、保存和引用的独立验证开始。当前根目录中的代码是[本地试验版](docs/试验版架构.md)，没有公网登录能力，请勿直接对外部署。

## 仓库布局

- [ExampleNotes/](ExampleNotes/)：原有笔记和附件。过渡期可继续用 Typora 编辑，正式迁入时再留存原稿。整理公式空行时请在此目录运行 `python normalize_markdown.py --dry-run` 预览，避免扫描整个仓库。
- [docs/](docs/)：项目文档；[docs/AI/](docs/AI/) 存放 AI 协作规则和个人写作风格。
- [samples/](samples/)：独立的体验和验收样例。

## 启动

以下命令只适用于本地试验版：Python 提供网页和 API，浏览器打开云图，系统默认的 Markdown 编辑器负责编辑原文。

仓库根目录本身就是 Python 包 `MyCloud`。在 **`MyCloud/` 的上一级目录**（例如 `<本地目录>`）执行以下命令。使用 Python 3.12 或更高版本，随 Python 提供的 SQLite 需支持 FTS5 trigram。前端资源随程序提供，无需安装 npm 依赖。

```sh
python -m MyCloud --demo
```

程序默认打开本机浏览器，按 Ctrl+C 停止。无图形界面时可加 `--no-browser --port 8765`，服务仅监听 `127.0.0.1`。体验库可搜索“监听端口”，或从 HTTPS 进入预置学习记录。发起新的 AI 任务需要[本机 AI 环境](docs/AI/AI使用规则.md#应用如何调用模型)。

| 模式 | 工作区与来源 |
| --- | --- |
| `--demo` | 从 [samples/](samples/) 初始化 `MyCloud/.cloud-demo/`，再次打开沿用已有进度。 |
| `--trial` | 从 [ExampleNotes/](ExampleNotes/) 只读复制[白名单](demo.py)中的四篇长文及配图，在 `MyCloud/.cloud-trial/` 隔离试迁，不是正式入库。 |
| `--workspace "工作区目录" [--source "旧稿目录"]` | 自选工作区。旧稿目录可选，须与工作区相互独立；相对路径从运行命令的位置计算。 |

备份时停止程序并保存整个工作区，包括 Markdown、图片、隐藏目录 `.cloud/` 中的数据库及原稿快照。只复制正文无法恢复知识关系与个人判断。

## 验证

同样从 `MyCloud/` 的上一级目录运行。Python 测试使用临时工作区，完整测试中的试迁用例需要上述四篇笔记及配图。前端测试使用 Node.js。

```sh
python -B -m unittest discover -s MyCloud/tests
node --test MyCloud/tests/test_m3_frontend.mjs
```

程序入口见 [cli.py](cli.py)，HTTP 服务见 [server.py](server.py)，界面见 [web/](web/)。项目进展、架构和使用场景见[文档导航](docs/README.md)，协作约定见 [AGENTS.md](AGENTS.md)。
