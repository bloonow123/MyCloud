"""Same-origin browser entry. Only the built interface is public, never the data root."""
import json
from pathlib import Path
import re
import sqlite3
from urllib.parse import urlsplit

from fastapi import FastAPI, Request, Response
from fastapi.responses import JSONResponse
from starlette.concurrency import run_in_threadpool

from . import anchors, blocks, extract, points, references, tree, visits
from .auth import Accounts
from .storage import Problem, Store


BUILD = Path(__file__).resolve().parents[1] / "frontend/dist"
MIME = {
    "css": "text/css", "js": "text/javascript", "svg": "image/svg+xml",
    "png": "image/png", "jpg": "image/jpeg", "webp": "image/webp", "gif": "image/gif",
    "woff2": "font/woff2", "woff": "font/woff", "ttf": "font/ttf",
}


def public_origin(value: str):
    parsed = urlsplit(value)
    if (not parsed.hostname or parsed.username is not None or parsed.password is not None
            or parsed.port == 0 or value != f"{parsed.scheme}://{parsed.netloc}"
            or not re.fullmatch("[a-zA-Z0-9.-]+(:[0-9]+)?", parsed.netloc)
            or not (parsed.scheme == "https" or parsed.scheme == "http" and parsed.hostname == "127.0.0.1")):
        raise ValueError("只支持本机 HTTP 或指定的 HTTPS 来源")
    port = parsed.port
    default = 443 if parsed.scheme == "https" else 80
    suffix = f":{port}" if port and port != default else ""
    return f"{parsed.scheme}://{parsed.hostname}{suffix}"


async def read_json(request: Request, limit: int):
    if request.headers.get("content-type", "").partition(";")[0].strip().lower() != "application/json":
        raise Problem(415, "仅接受 JSON")
    data = bytearray()
    async for chunk in request.stream():
        if len(data) + len(chunk) > limit:
            raise Problem(413, "请求过大")
        data.extend(chunk)
    try:
        obj = json.loads(data.decode("utf-8"))
        if not isinstance(obj, dict):
            raise ValueError()
        return obj
    except (ValueError, RecursionError) as exc:
        raise Problem(400, "请求格式无效") from exc


def create_app(store: Store, origin: str, *, dist: Path | None = None, session_ttl: int = 43200):
    origin = public_origin(origin)
    host = urlsplit(origin).netloc
    public = (dist or BUILD).resolve()
    if store.root.resolve().is_relative_to(public) or public.is_relative_to(store.root.resolve()):
        raise Problem(409, "工作区和静态资源目录必须分离")
    accounts = Accounts(store, origin, session_ttl)
    app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)

    @app.middleware("http")
    async def protect(request: Request, call_next):
        if request.headers.get("host", "").lower() != host:
            return JSONResponse({"error":"访问地址不匹配"}, status_code=400)
        try:
            response = await call_next(request)
        except (OSError, sqlite3.Error):
            response = JSONResponse({"error":"无法核实工作区状态，请保留本机内容"}, status_code=503)
        response.headers.update({
            "Cache-Control": "no-store",
            "Content-Security-Policy": ("default-src 'self'; style-src 'self' 'unsafe-inline'; "
                                        "img-src 'self' blob: data:; font-src 'self' data:; "
                                        "object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
            "X-Content-Type-Options": "nosniff",
            "Referrer-Policy": "no-referrer",
            "Cross-Origin-Resource-Policy": "same-origin",
        })
        return response

    @app.exception_handler(Problem)
    async def problem(request: Request, exc: Problem):
        detail = {"error": str(exc)}
        if isinstance(exc, anchors.Impact):
            detail["impact"] = {"token": exc.token, "items": exc.items}
        return JSONResponse(detail, status_code=exc.status)

    @app.get("/api/session")
    async def status(request: Request, response: Response):
        return accounts.status(request, response)

    @app.post("/api/login")
    async def login(request: Request, response: Response):
        return await accounts.login(request, response, await read_json(request, 4096))

    @app.post("/api/logout", status_code=204)
    async def logout(request: Request, response: Response):
        accounts.logout(request, response)

    @app.get("/api/notes")
    async def notes(request: Request):
        accounts.require(request)
        return await run_in_threadpool(store.notes)

    @app.get("/api/search")
    async def search(request: Request):
        accounts.require(request)
        params = request.query_params
        try:
            offset = int(params.get("offset", "0"))
            limit = int(params.get("limit", "20"))
        except ValueError as exc:
            raise Problem(400, "分页参数无效") from exc
        query = params.get("q", "")
        result = await run_in_threadpool(store.search, query, offset, limit)
        if not offset:
            result["points"] = await run_in_threadpool(points.search, store, query)
        return result

    @app.post("/api/search/rebuild")
    async def rebuild_search(request: Request):
        accounts.require(request)
        data = await read_json(request, 1024)
        accounts.require(request)
        if data.get("library") != store.library:
            raise Problem(409, "工作区已切换，请重新登录")
        return await run_in_threadpool(store.rebuild_search)

    @app.get("/api/points")
    async def knowledge(request: Request):
        accounts.require(request)
        return await run_in_threadpool(points.snapshot, store)

    @app.get("/api/points/{point}/excerpt")
    async def excerpt(point: str, request: Request):
        accounts.require(request)
        params = request.query_params
        try:
            revision = int(params.get("revision", ""))
        except ValueError as exc:
            raise Problem(400, "请指定有效的原文修订") from exc
        return await run_in_threadpool(points.excerpt, store, point, params.get("note"), params.get("anchor"), revision)

    @app.get("/api/points/{point}/merge")
    async def merge_preview(point: str, request: Request):
        accounts.require(request)
        target = request.query_params.get("target", "")
        return await run_in_threadpool(points.preview_merge, store, point, target)

    @app.post("/api/points")
    async def change_point(request: Request):
        accounts.require(request)
        data = await read_json(request, 1024 * 1024)
        accounts.require(request)
        return await run_in_threadpool(points.submit, store, data)

    @app.get("/api/recent")
    async def recent(request: Request):
        accounts.require(request)
        return await run_in_threadpool(visits.recent, store)

    @app.post("/api/visits", status_code=204)
    async def record_visit(request: Request):
        accounts.require(request)
        data = await read_json(request, 1024)
        accounts.require(request)
        await run_in_threadpool(visits.record, store, data)

    @app.post("/api/tree")
    async def change_tree(request: Request):
        accounts.require(request)
        payload = await read_json(request, 4096)
        accounts.require(request)
        return await run_in_threadpool(store.change_tree, payload)

    @app.get("/api/trash")
    async def trash(request: Request):
        accounts.require(request)
        return await run_in_threadpool(store.trash)

    @app.get("/api/notes/{note}/deletion")
    async def deletion(note: str, request: Request):
        accounts.require(request)
        return await run_in_threadpool(store.deletion_preview, note)

    @app.get("/api/notes/{note}/extraction")
    async def extraction(note: str, request: Request):
        accounts.require(request)
        try:
            start = int(request.query_params.get("start", ""))
        except ValueError as exc:
            raise Problem(400, "请选择要提取的章节") from exc
        return await run_in_threadpool(extract.preview, store, note, start)

    @app.get("/api/notes/{note}")
    async def read(note: str, request: Request):
        accounts.require(request)
        return await run_in_threadpool(store.read, note)

    @app.get("/api/notes/{note}/targets")
    async def targets(note: str, request: Request):
        accounts.require(request)
        doc = await run_in_threadpool(store.read, note)
        doc["text"] = doc["text"].replace("\r\n", "\n").replace("\r", "\n")
        return doc | {"choices": await run_in_threadpool(blocks.choices, doc["text"])}

    def links_for(note):
        with store._session() as db:
            return dict(library=store.library, items=references.backlinks(store, db, tree.note_id(note)))

    @app.get("/api/notes/{note}/backlinks")
    async def backlinks(note: str, request: Request):
        accounts.require(request)
        return await run_in_threadpool(links_for, note)

    @app.post("/api/notes/{note}/anchors")
    async def bind(note: str, request: Request):
        accounts.require(request)
        data = await read_json(request, 4096)
        accounts.require(request)
        return await run_in_threadpool(anchors.bind, store, note, data)

    @app.get("/api/references/{note}")
    async def preview(note: str, request: Request):
        accounts.require(request)
        return await run_in_threadpool(references.preview, store, note, request.query_params.get("anchor"))

    @app.post("/api/references/{note}/detach")
    async def detach(note: str, request: Request):
        accounts.require(request)
        data = await read_json(request, 4096)
        accounts.require(request)
        if data.get("library") != store.library:
            raise Problem(409, "工作区已切换，未转换引用")
        if not isinstance(data.get("token"), str) or not data["token"]:
            raise Problem(400, "请先查看完整的引用预览")
        return await run_in_threadpool(references.preview, store, note, data.get("anchor"), detach=data["token"])

    @app.post("/api/notes/{note}")
    async def save(note: str, request: Request):
        accounts.require(request)
        payload = await read_json(request, 40 * 1024 * 1024)
        accounts.require(request)
        return await run_in_threadpool(store.save, note, payload)

    @app.get("/api/operations/{operation}")
    async def operation(operation: str, request: Request):
        accounts.require(request)
        return await run_in_threadpool(store.operation, operation)

    @app.get("/assets/{name}")
    async def image(name: str, request: Request):
        accounts.require(request)
        data = await run_in_threadpool(store.image, name)
        return Response(data, media_type=MIME[name.rsplit(".", 1)[1]])

    def resource(file: Path, mime: str):
        if (not file.is_file() or file.resolve() != file or file.stat().st_nlink != 1):
            raise Problem(404, "资源不存在")
        return Response(file.read_bytes(), media_type=mime)

    @app.get("/")
    def index():
        return resource(public / "index.html", "text/html")

    @app.get("/static/{name}")
    def static(name: str):
        mime = MIME.get(name.rsplit(".", 1)[-1])
        if not mime or not re.fullmatch(r"[a-zA-Z0-9_-]+[.][a-zA-Z0-9_.-]+", name):
            raise Problem(404, "资源不存在")
        return resource(public / "static" / name, mime)

    return app
