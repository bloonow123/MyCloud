"""Run python app.py [--workspace DIRECTORY] [--source OLD_NOTES]."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import threading
from urllib.parse import parse_qs, urlsplit
import webbrowser

from assistant_jobs import Jobs
from library import Library, need
from migration import Migration
from workspace import WorkspaceError


HERE = Path(__file__).resolve().parent
STATIC = {
    "index.html": "text/html",
    "ui.js": "text/javascript",
    "map.js": "text/javascript",
    "desks.js": "text/javascript",
    "style.css": "text/css",
}


def open_markdown(path):
    if sys.platform == "win32":
        os.startfile(path, "open")
    else:
        subprocess.Popen(["open" if sys.platform == "darwin" else "xdg-open", str(path)])


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_data(self, status, content, mime):
        if isinstance(content, str):
            content = content.encode()
        self.send_response(status)
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(content)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        )
        self.end_headers()
        self.wfile.write(content)

    def result(self, value, status=200):
        self.send_data(status, json.dumps(value, ensure_ascii=False), "application/json")

    def handle_request(self, post):
        server = self.server
        try:
            if post:
                count = int(self.headers.get("Content-Length", 0))
                need(0 < count <= 4_000_000, "请求大小不合适。")
                # Windows can reset a connection closed with request bytes still unread.
                # Receive the bounded payload before replying, then authorize it before decoding.
                self.connection.settimeout(15)
                body = self.rfile.read(count)
                need(len(body) == count, "请求正文不完整。")
            need(self.headers.get("Host") == server.address, "请求地址无效。")
            url = urlsplit(self.path)
            file = url.path.lstrip("/") or "index.html"
            if not post and file in STATIC:
                content = (HERE / "web" / file).read_text("utf-8")
                if file == "index.html":
                    content = content.replace("{{token}}", server.token)
                self.send_data(200, content, STATIC[file])
                return
            need(
                secrets.compare_digest(self.headers.get("X-Cloud-Key", ""), server.token),
                "工作区会话已失效，请重新打开页面。",
            )
            lib, jobs, mig = server.lib, server.jobs, server.migration
            if post:
                need(
                    self.headers.get("Origin", "http://" + server.address) == "http://" + server.address,
                    "来源不匹配。",
                )
                need(file == "api/action", "未知的写入入口。")
                p = json.loads(body)
                need(isinstance(p, dict), "请求格式无效。")
                op = p.pop("op")
                if op == "open":
                    path = lib.source_path(p["ref"], p.get("repair", False))
                    open_markdown(path)
                    data = True
                elif op == "job":
                    data = jobs.start(p["kind"], p)
                elif op == "snapshot":
                    data = mig.snapshot()
                elif op == "decision":
                    data = mig.decision(p)
                else:
                    data = lib.edit(op, p)
            else:
                q = {k: v[0] for k, v in parse_qs(url.query).items()}
                if file == "api/state":
                    data = dict(lib.snapshot(), job=jobs.status(), source=server.migration.source.name)
                elif file == "api/read":
                    data = lib.read(q["ref"])
                elif file == "api/original":
                    data = mig.original(q["version"], q["path"])
                elif file == "api/original-draft":
                    data = mig.original_draft(q["version"], q["id"])
                elif file == "api/job":
                    data = jobs.status()
                else:
                    self.result({"error": "找不到页面。"}, 404)
                    return
            self.result(data)
        except ConnectionError:
            return
        except (WorkspaceError, ValueError, KeyError, TypeError, OSError) as exc:
            self.result({"error": str(exc)}, 400)
        except Exception as exc:
            self.result({"error": f"操作失败：{exc}"}, 500)

    def do_GET(self):
        self.handle_request(False)

    def do_POST(self):
        self.handle_request(True)


def build_server(directory, source, port=0, ask=None):
    lib = Library(directory)
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.lib = lib
    server.migration = Migration(lib, source)
    server.jobs = Jobs(lib, server.migration, ask) if ask else Jobs(lib, server.migration)
    server.address = f"127.0.0.1:{server.server_port}"
    server.token = secrets.token_urlsafe(32)
    return server


def main():
    parser = argparse.ArgumentParser(description="个人知识云图 · 本地工作区")
    parser.add_argument("--workspace", type=Path)
    parser.add_argument("--source", type=Path, help="供首次建图的独立旧稿目录")
    parser.add_argument(
        "--demo", action="store_true", help="打开独立的整版体验库，含已完成的样例巡查和学习资料"
    )
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--no-browser", action="store_true")
    args = parser.parse_args()
    if args.demo:
        if args.workspace or args.source:
            parser.error("--demo 自带独立工作区和旧稿目录。")
        from demo import prepare

        directory, source = prepare(HERE)
    else:
        directory, source = args.workspace or HERE / "examples", args.source or HERE / "旧稿样例"
    server = build_server(directory, source, args.port)
    url = "http://" + server.address + "/"
    print(f"知识云图  {url}\n工作区：{server.lib.ws.root}\n按 Ctrl+C 退出。", flush=True)
    threading.Thread(target=server.jobs.schedule, daemon=True).start()
    if not args.no_browser:
        webbrowser.open(url)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.jobs.close()
        server.server_close()


if __name__ == "__main__":
    main()
