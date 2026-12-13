# MyCloud · 个人知识云图

在不同电脑上用浏览器读写同一份 Markdown 笔记，逐步把笔记中的引用组织成知识云图。

**当前是 P2 本机验证版，不是公网部署版。** 已能登录、打开笔记、即时编辑、手动保存并重开。页面树、跨页引用和云图尚未接入正式工作区。当前只有一套程序：[浏览器前端](frontend/)和[同源后端](backend/)。P1 的实验与选型见[设计与推进](docs/设计与推进.md)。

## 第一次启动

使用 Python 3.12+、uv、Node.js 24 和 npm。以下命令在仓库根目录执行。

```sh
uv sync --locked
npm --prefix frontend ci
npm --prefix frontend run build
```


```sh
uv run --locked python -m backend init --workspace ../MyCloud-Try --username reader --samples
uv run --locked python -m backend serve --workspace ../MyCloud-Try
```

打开 [http://127.0.0.1:8795/](http://127.0.0.1:8795/)，按 Ctrl+C 停止。**以后只运行第二条命令**，不要再初始化。前端代码有改动时重新构建。`--port` 可换端口；浏览器按访问地址隔离草稿，换端口不会带过去。

## 试用与恢复

- **浮点数的有效精度**：点公式、表格或图片，原位编辑源码。光标移出后重新渲染。`Ctrl+/` 切换源码模式，`Ctrl+F` 页内查找。
- **自由书写**：输入中文、粘贴图片、撤销和重做。点击「保存」或按 `Ctrl+S` 才写到服务器。刷新后可以选择恢复本机草稿，恢复不自动发布。
- **长文试写**：用 `Ctrl+End` 到末尾输入一行，切到别篇再返回。左侧大纲可直接定位。
- **保存结果待核**：先核对。查不到凭据时只重试原请求，后续输入仍需另存。遇到版本冲突先对照，下载按钮仅导出 Markdown 正文，不打包图片。
- **会话**：单账号，无注册。登录有效期为 12 小时，重启后端须重新登录。退出会使同一浏览器的其他标签页回到登录界面，但不会删除 IndexedDB 中的草稿。只在可信设备上试用。清理站点数据、隐私模式或浏览器强制关闭可能丢失本机草稿。

## 数据边界

- `init` 才创建工作区。`--samples` 从[独立样例](samples/examples/)和[生成脚本](backend/fixtures.py)创建三份可修改的副本。不读取 `ExampleNotes/` 或旧试写库。测试阶段不要存放正式资料。
- `notes/*.md` 是正文，`notes/assets/` 存放图片，`mycloud.sqlite3` 保存账号、库标识、修订和保存凭据。保留 `.writer` 锁文件。不要手动改动工作区、用同步工具双写或只拿其中一个文件还原。
- `serve` 只打开已初始化的库。遇到支持的旧结构时，先将数据库快照写入同级 `<工作区名>.backups/` 并校验，再升级。**快照不含正文和图片，不能代替整库备份。** 不识别的版本、损坏的数据库和未能核实的中断写入会阻止启动，不会自动重建。
- 服务只监听 `127.0.0.1`。`--origin` 用于指定 HTTPS 反向代理的浏览器来源，代理须保留对应的 Host；该参数本身不提供 HTTPS 或公网访问。部署和完整恢复留到 P5 验证。

## 验证

在完成构建后执行。测试在系统临时目录创建独立工作区，浏览器测试经实际服务入口登录并写入。默认使用已安装的 Edge；PowerShell 中可先设置 `$env:MYCLOUD_BROWSER = 'chrome'` 改用 Chrome。

```sh
uv run --locked python -B -m unittest discover -s backend/tests
npm --prefix frontend test
```
