"""Command line for the local knowledge workspace."""
import argparse
from pathlib import Path
import webbrowser

from .server import build_server


def main(argv=None):
    parser = argparse.ArgumentParser(prog="python -m MyCloud", description="个人知识云图 · 本地工作区")
    parser.add_argument("--workspace", type=Path)
    parser.add_argument("--source", type=Path)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--demo", action="store_true")
    modes.add_argument("--trial", action="store_true")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--no-browser", action="store_true")
    args = parser.parse_args(argv)
    if not 0 <= args.port <= 65535:
        parser.error("端口超出范围")
    workspace, source = args.workspace, args.source
    if args.demo or args.trial:
        if workspace or source:
            parser.error("体验与试迁模式自带独立工作区和旧稿目录")
        from .demo import prepare_demo, prepare_trial
        workspace, source = prepare_demo() if args.demo else prepare_trial()
    if workspace is None:
        parser.error("请通过 --workspace 指定工作区")
    with build_server(workspace, source, args.port) as server:
        url = "http://" + server.address + "/"
        print(f"知识云图 {url}\n工作区 {server.service.root}", flush=True)
        if not args.no_browser:
            webbrowser.open(url)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass

