"""Explicit library creation, then a single local web process."""
import argparse
from getpass import getpass
from pathlib import Path
import socket
import sqlite3
import sys

import uvicorn

from .app import BUILD, create_app, public_origin
from .auth import hash_password
from .backup import backup, restore, verify
from .storage import Problem, initialize, workspace


def create_library(args):
    username = args.username.strip()
    if not username or not username.isprintable() or len(username) > 64:
        raise Problem(400, "用户名需为 1 至 64 个可显示字符")
    if args.password_stdin:
        password = sys.stdin.readline().rstrip("\r\n")
    elif sys.stdin.isatty():
        password = getpass("设置密码（至少 15 个字符）：")
        if password != getpass("再次输入密码："):
            raise Problem(400, "两次输入的密码不一致")
    else:
        raise Problem(400, "请在终端交互输入密码，或使用 --password-stdin")
    password_hash = hash_password(password, local_only=args.preview)
    if args.preview or args.samples:
        from .fixtures import examples
        notes, assets = examples()
    else:
        notes, assets = {"scratch": ("我的第一篇笔记", "")}, {}
    initialize(args.workspace, username, password_hash, notes, assets)
    print("MyCloud 工作区已初始化。")


def serve(args):
    if not 0 <= args.port <= 65535:
        raise Problem(400, "端口超出范围")
    if not (BUILD / "index.html").is_file():
        raise Problem(400, "请先在 frontend 目录执行 npm run build")
    with socket.create_server(("127.0.0.1", args.port)) as sock:
        url = f"http://127.0.0.1:{sock.getsockname()[1]}"
        origin = public_origin(args.origin or url)
        if args.origin and not args.origin.startswith("https://"):
            raise Problem(400, "反向代理的外部地址必须使用 HTTPS")
        with workspace(args.workspace) as store:
            app = create_app(store, origin)
            config = uvicorn.Config(app, access_log=False, proxy_headers=False, ws="none",
                                    server_header=False, log_level="warning", lifespan="on")
            print(origin + "/", flush=True)
            server = uvicorn.Server(config)
            server.run(sockets=[sock])
            if not server.started:
                raise SystemExit(1)


def main():
    parser = argparse.ArgumentParser(prog="python -m backend", description="MyCloud 个人知识库")
    commands = parser.add_subparsers(dest="command", required=True)
    init = commands.add_parser("init", help="在新的独立目录创建工作区")
    init.add_argument("--username", required=True)
    init.add_argument("--preview", action="store_true", help="创建仅限本机使用的样例库")
    init.add_argument("--samples", action="store_true", help="用独立样例代替空白笔记")
    init.add_argument("--password-stdin", action="store_true", help="从标准输入读取一行密码")
    run = commands.add_parser("serve", help="启动本机服务")
    run.add_argument("--port", type=int, default=8795)
    run.add_argument("--origin", help="使用 HTTPS 反向代理时，指定浏览器访问的完整源，不含末尾斜杠")
    save = commands.add_parser("backup", help="停服后将整库备份到新目录")
    check = commands.add_parser("verify", help="只读校验整库快照")
    recover = commands.add_parser("restore", help="将快照恢复到新工作区，不覆盖原库")
    for command in (init, run, save, recover):
        command.add_argument("--workspace", required=True, type=Path, help="仓库外独立工作区")
    for command in (save, check, recover):
        command.add_argument("--snapshot", required=True, type=Path, help="仓库外独立快照目录")
    args = parser.parse_args()
    try:
        if args.command == "init":
            create_library(args)
        elif args.command == "serve":
            serve(args)
        else:
            if args.command == "backup":
                manifest = backup(args.workspace, args.snapshot)
                result = "整库备份已完成并校验"
            elif args.command == "verify":
                manifest = verify(args.snapshot)
                result = "整库快照校验通过"
            else:
                manifest = restore(args.snapshot, args.workspace)
                result = "已恢复到新工作区，请核对后切换服务并重新登录"
            print(f"{result}。快照时间：{manifest['createdAt']}（UTC+08:00），共 {len(manifest['files'])} 个数据文件。")
    except Problem as exc:
        parser.error(str(exc))
    except (OSError, sqlite3.Error, ValueError):
        if args.command in ("backup", "verify", "restore"):
            parser.error("整库操作未能确认完成，请核对目录、文件完整性、权限和磁盘空间")
        parser.error("无法初始化或启动，请检查目录、访问地址和端口")


if __name__ == "__main__":
    main()
