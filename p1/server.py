"""Serve the P1 editor and a single local sample workspace. Never bind publicly."""
import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import mimetypes
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from urllib.parse import parse_qs

import fixtures
import references
import topics
from storage import IMAGE, NOTE, REQUEST, Problem, checked, workspace


ROOT = Path(__file__).resolve().parent
DIST = ROOT / "dist"
MAX_REQUEST = 40 * 1024 * 1024


class Server(ThreadingHTTPServer):
    daemon_threads = False  # Join active writers before closing the workspace.

    def __init__(self, store, port):
        self.store = store
        self.resources = ExitStack()
        super().__init__(("127.0.0.1", port), Handler)
        try:
            folder = self.resources.enter_context(TemporaryDirectory(prefix="mycloud-references-"))
            reference_store = self.resources.enter_context(workspace(Path(folder), references.fixtures))
            self.lab = references.ReferenceLab(reference_store)
        except BaseException:
            self.server_close()
            raise

    def server_close(self):
        super().server_close()
        self.resources.close()


class Handler(BaseHTTPRequestHandler):
    timeout = 15

    def log_message(self, fmt, *args):
        pass  # Do not log document URLs or client-supplied text.

    def respond(self, status, content, mime="application/json; charset=utf-8"):
        body = content if isinstance(content, bytes) else json.dumps(content, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; "
                         "font-src 'self' data:; img-src 'self' blob: data:; object-src 'none'; "
                         "base-uri 'none'; frame-ancestors 'none'")
        self.end_headers()
        self.wfile.write(body)

    def dispatch(self):
        host = self.headers.get("Host")
        port = self.server.server_port
        origin = self.headers.get("Origin")
        if (host not in (f"127.0.0.1:{port}", f"localhost:{port}")
                or origin is not None and origin != f"http://{host}"
                or self.headers.get("Sec-Fetch-Site", "none") not in ("none", "same-origin")):
            raise Problem(403, "仅允许本机同源访问")
        path, _, query = self.path.partition("?")
        route, _, key = path.rpartition("/")
        store = self.server.store
        if self.command == "POST":
            if not origin or self.headers.get("X-MyCloud") != "editor":
                raise Problem(403, "保存需由当前试写页面发起")
            if self.headers.get_content_type() != "application/json":
                raise Problem(415, "仅接受 JSON")
            trial = path == "/api/references"
            if not trial and (route != "/api/notes" or not NOTE.fullmatch(key)):
                raise Problem(404, "保存目标无效")
            length = int(self.headers.get("Content-Length", "-1"))
            if trial and length > 128 * 1024:
                raise Problem(413, "引用实验请求不能超过 128 KiB")
            if not 0 < length <= MAX_REQUEST:
                raise Problem(413, "请求为空或超过 40 MiB")
            payload = self.rfile.read(length)
            if len(payload) != length:
                raise Problem(400, "未收到完整请求")
            data = json.loads(payload.decode("utf-8"))
            return self.respond(200, self.server.lab.save(data) if trial else store.save(key, data))
        if path == "/api/references":
            return self.respond(200, self.server.lab.list())
        if path in ("/api/topics", "/api/topic-search"):
            params = parse_qs(query, max_num_fields=3)
            count = int(params.get("count", ["500"])[0])
            result = (topics.dataset(count) if path == "/api/topics" else
                      topics.search(count, params.get("q", [""])[0]))
            return self.respond(200, result)
        if path == "/api/notes":
            return self.respond(200, store.notes())
        if route == "/api/notes" and NOTE.fullmatch(key):
            return self.respond(200, store.read(key))
        if route == "/api/operations" and REQUEST.fullmatch(key):
            return self.respond(200, store.operation(key))
        if route == "/assets" and IMAGE.fullmatch(key):
            return self.respond(200, store.image(key), mimetypes.guess_type(key)[0])
        if path in ("/", "/index.html"):
            file = checked(DIST) / "index.html"
        elif route == "/static" and re.fullmatch(r"[a-zA-Z0-9_-]+[.][a-zA-Z0-9_.-]+", key):
            file = checked(checked(DIST) / "static") / key
        else:
            raise Problem(404, "地址无效")
        if not checked(file).is_file():
            raise Problem(404, "前端文件不存在，请重新构建")
        mime = "text/javascript" if file.suffix == ".js" else mimetypes.guess_type(file.name)[0]
        self.respond(200, file.read_bytes(), mime or "application/octet-stream")

    def do_GET(self):
        try:
            self.dispatch()
        except references.Confirmation as exc:
            self.respond(412, dict(error=str(exc), token=exc.token, affected=exc.affected))
        except Problem as exc:
            self.respond(exc.status, {"error": str(exc)})
        except (ValueError, RecursionError):
            self.respond(400, {"error": "请求格式无效"})
        except ConnectionError:
            return  # A disconnected browser does not undo a committed save.
        except (OSError, sqlite3.Error):
            self.respond(503, {"error": "暂时无法核实存储状态，请保留本机草稿"})

    do_POST = do_GET


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8793)
    parser.add_argument("--workspace", type=Path, default=ROOT / ".workspace")
    args = parser.parse_args()
    if not 0 <= args.port <= 65535:
        parser.error("端口超出范围")
    if not (DIST / "index.html").is_file():
        parser.error("请先在 p1 目录执行 npm run build")
    try:
        with workspace(args.workspace, fixtures.notes) as store, Server(store, args.port) as server:
            print(f"http://127.0.0.1:{server.server_port}/", flush=True)
            server.serve_forever()
    except Problem as exc:
        parser.error(str(exc))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
