"""Authenticated loopback API and read-only offline web assets."""
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import sys
import time
from urllib.parse import parse_qs, unquote, urlsplit

from .jobs import JobManager
from .migration import MigrationService
from .models import CloudError, require
from .service import KnowledgeService, public_path

WEB = Path(__file__).parent / "web"
MIME = {".mjs":"text/javascript; charset=utf-8", ".js":"text/javascript; charset=utf-8",
        ".css":"text/css; charset=utf-8", ".html":"text/html; charset=utf-8", ".woff2":"font/woff2",
        ".png":"image/png", ".ico":"image/x-icon"}
CSP = ("default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; "
       "connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
MAX_BODY = 4_000_000


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass  # Request lines can include time-limited asset signatures.

    def send_data(self, code, data, media, csp=CSP):
        self.send_response(code)
        self.send_header("Content-Type", media)
        self.send_header("Content-Length", str(len(data)))
        for name, value in (("Content-Security-Policy", csp), ("X-Content-Type-Options", "nosniff"),
                           ("Cross-Origin-Resource-Policy", "same-origin"), ("Referrer-Policy", "no-referrer"),
                           ("Cache-Control", "no-store"), ("X-Frame-Options", "DENY")):
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def result(self, value, status=200):
        self.send_data(status, json.dumps(value, ensure_ascii=False, allow_nan=False).encode(), "application/json; charset=utf-8")

    def handle_api(self, post=False):
        try:
            s = self.server
            body = None
            if post:
                lengths = self.headers.get_all("Content-Length", [])
                require(len(lengths) == 1 and lengths[0].isascii() and lengths[0].isdecimal()
                        and not self.headers.get("Transfer-Encoding"), "请求长度无效")
                count = int(lengths[0])
                self.connection.settimeout(15)
                if count > MAX_BODY:
                    # Drain without retaining an oversized upload. A bounded time window
                    # lets a Windows client receive the 413 before its socket closes.
                    remaining, deadline = count, time.monotonic() + 15
                    while remaining and time.monotonic() < deadline:
                        block = self.rfile.read(min(remaining, 65536))
                        if not block:
                            break
                        remaining -= len(block)
                    raise CloudError("请求超过 4 MB", 413)
                require(count > 0, "请求正文为空")
                body = self.rfile.read(count)
                require(len(body) == count, "请求正文不完整")
            require(self.headers.get_all("Host") == [s.address], "请求 Host 无效", 403)
            origins = self.headers.get_all("Origin", [])
            require(origins == ["http://" + s.address] or (not origins and not post), "请求 Origin 无效", 403)
            parsed = urlsplit(self.path)
            require(not parsed.scheme and not parsed.netloc and parsed.path.startswith("/"), "请求地址无效")
            route = unquote(parsed.path)
            q = {k:v[0] for k, v in parse_qs(parsed.query, keep_blank_values=True).items()}
            if not post and route == "/api/asset":
                data, media = s.service.read_signed_asset(q.get("sig", ""))
                return self.send_data(200, data, media, "default-src 'none'; sandbox" if media == "image/svg+xml" else CSP)
            if not post and not route.startswith("/api/"):
                name = route[1:] or "index.html"
                path = public_path(WEB, name)
                require(path.suffix.lower() in MIME, "文件不存在", 404)
                if name == "index.html" and not path.exists():
                    data = ('<!doctype html><html lang="zh"><meta charset="utf-8"><meta name="cloud-key" '
                            'content="{{token}}"><title>知识云图</title><h1>知识云图</h1><p>M2 本地服务已就绪。</p></html>').encode()
                else:
                    require(path.is_file(), "文件不存在", 404)
                    data = path.read_bytes()
                if name == "index.html":
                    data = data.replace(b"{{token}}", s.token.encode())
                return self.send_data(200, data, MIME[path.suffix.lower()])
            keys = self.headers.get_all("X-Cloud-Key", [])
            require(len(keys) == 1 and keys[0].isascii() and hmac.compare_digest(keys[0], s.token), "工作区会话无效", 403)
            if post:
                require(route == "/api/action", "未知写入入口", 404)
                payload = json.loads(body.decode("utf-8"))
                require(isinstance(payload, dict), "请求需要 JSON 对象")
                data = self.action(payload.pop("op"), payload)
            else:
                data = self.query(route, q)
            self.result(data)
        except (BrokenPipeError, ConnectionResetError):
            return
        except CloudError as error:
            self.result(dict(error=str(error)), error.status)
        except (ValueError, KeyError, TypeError, AttributeError, OverflowError, sqlite3.IntegrityError):
            self.result(dict(error="请求参数缺失、类型错误或引用无效"), 400)
        except (OSError, sqlite3.Error):
            self.result(dict(error="工作区文件或数据库读写失败"), 500)

    def query(self, route, q):
        s, j, m = self.server.service, self.server.jobs, self.server.migration
        if route == "/api/state":
            return s.get_state()
        if route == "/api/search":
            return s.search(q.get("query", q.get("q", "")), q.get("topic", ""), int(q.get("limit", 50)), int(q.get("offset", 0)))
        if route == "/api/read":
            return s.read_target(**q)
        if route == "/api/study":
            return j.get_study_history(q.get("target_id") or q["id"])
        if route == "/api/audit":
            key = q.get("finding_id") or q.get("id")
            return j.get_audit_detail(key) if key else j.get_audit_list(q.get("status", "all"))
        if route == "/api/original":
            return m.get_original(q["version"], q["path"])
        if route == "/api/original-draft":
            return m.get_original_draft(q["version"], q.get("item_id") or q["id"])
        reads = {"/api/anchors":s.list_anchors, "/api/job":j.get_status,
                 "/api/runs":j.list_runs, "/api/migration":m.get_migration_detail}
        return require(reads.get(route), "未知读取入口", 404)()

    def action(self, op, p):
        s, j, m = self.server.service, self.server.jobs, self.server.migration
        if op == "job":
            return j.start(p.pop("kind"), p)
        if op in ("audit", "study", "analyze", "draft"):
            return j.start(op, p)
        if op in ("save_node", "save_edge", "apply_decision"):
            return {"save_node":s.save_node, "save_edge":s.save_edge, "apply_decision":m.apply_decision}[op](p)
        if op in ("resolve_open_path", "open"):
            path = s.resolve_open_path(**p)
            if op == "open":
                if os.name == "nt":
                    os.startfile(path)
                else:
                    subprocess.Popen(["open" if sys.platform == "darwin" else "xdg-open", str(path)])
            return str(path)
        actions = dict(promote_section=s.promote_section, merge_nodes=s.merge_nodes, capture_note=s.capture_note,
                       reuse_anchor=s.reuse_anchor, pin_anchor=s.pin_anchor, update_finding=s.update_finding,
                       finding_to_gray_node=s.finding_to_gray_node, update_settings=s.update_settings,
                       rebuild_indexes=s.rebuild_indexes, snapshot=m.snapshot, recover_pending_commits=m.recover_pending_commits)
        return require(actions.get(op), "未知操作")(**p)

    def do_GET(self):
        self.handle_api()

    def do_POST(self):
        self.handle_api(True)


class Server(ThreadingHTTPServer):
    def server_close(self):
        if jobs := getattr(self, "jobs", None):
            jobs.close()
        super().server_close()


def build_server(workspace, source=None, port=0, ask=None):
    server = Server(("127.0.0.1", port), Handler)
    try:
        server.address = f"127.0.0.1:{server.server_port}"
        server.token = secrets.token_urlsafe(32)
        server.service = KnowledgeService(workspace)
        server.migration = MigrationService(server.service, source)
        server.recovery = server.migration.recover_pending_commits()
        server.service.db.sync_workspace()
        server.jobs = JobManager(server.service, server.migration, ask)
        return server
    except BaseException:
        server.server_close()
        raise

