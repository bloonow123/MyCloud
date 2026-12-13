"""One account, server-side sessions. A process restart invalidates all cookies."""
from asyncio import Lock
from collections import deque
from dataclasses import dataclass
from secrets import compare_digest, token_urlsafe
from time import monotonic as now
from urllib.parse import urlsplit

from argon2 import PasswordHasher
from argon2.exceptions import InvalidHashError, VerificationError
from fastapi import Request, Response
from starlette.concurrency import run_in_threadpool

from .storage import Problem, Store


hasher = PasswordHasher()
MIN_PASSWORD_LENGTH = 15
LOCAL_ONLY = "local-only:"


def hash_password(password: str, *, local_only: bool = False) -> str:
    if not MIN_PASSWORD_LENGTH <= len(password) <= 256:
        raise Problem(400, f"密码请使用 {MIN_PASSWORD_LENGTH} 至 256 个字符")
    encoded = hasher.hash(password)
    return LOCAL_ONLY + encoded if local_only else encoded


def verify_password(encoded: str, password: str) -> bool:
    try:
        return hasher.verify(encoded.removeprefix(LOCAL_ONLY), password)
    except (VerificationError, UnicodeEncodeError):
        return False
    except InvalidHashError as exc:
        raise Problem(503, "账号配置异常") from exc


@dataclass(frozen=True)
class Session:
    csrf: str
    expires: float
    authenticated: bool


class Accounts:
    """All session mutations run on the event loop, never in a worker thread."""

    def __init__(self, store: Store, origin: str, ttl: int):
        self.store = store
        self.origin = origin
        self.secure = origin.startswith("https://")
        if self.secure and store.password_hash.startswith(LOCAL_ONLY):
            raise Problem(400, "试用库仅限本机，不能用于反向代理")
        # Different loopback ports share a cookie jar. Do not replace another
        # local instance's current session when opening an isolated preview.
        self.cookie = "__Host-mycloud" if self.secure else f"mycloud-local-{urlsplit(origin).port or 80}"
        self.ttl = ttl
        self.sessions: dict[str, Session] = {}
        self.failures: deque[float] = deque()
        self.login_lock = Lock()

    def _session(self, request: Request):
        key = request.cookies.get(self.cookie)
        session = self.sessions.get(key)
        if session and now() >= session.expires:
            del self.sessions[key]
            return None
        return session

    def require(self, request: Request):
        session = self._session(request)
        login = request.url.path == "/api/login"
        if not login and (not session or not session.authenticated):
            raise Problem(401, "请重新登录")
        if request.method == "POST":
            csrf = request.headers.get("x-csrf-token", "")
            if (request.headers.get("origin") != self.origin or not session
                    or not csrf.isascii() or not compare_digest(csrf, session.csrf)):
                raise Problem(403, "页面验证失效，请刷新登录状态")
        return session

    def _issue(self, response: Response, authenticated: bool):
        # Keep a flood of anonymous visits from evicting authenticated devices.
        expired = [key for key, session in self.sessions.items() if session.expires <= now()]
        for key in expired:
            del self.sessions[key]
        group = [key for key, s in self.sessions.items() if s.authenticated == authenticated]
        if len(group) >= (16 if authenticated else 128):
            del self.sessions[group[0]]
        ttl = self.ttl if authenticated else 900
        key = token_urlsafe(32)
        session = Session(token_urlsafe(32), now() + ttl, authenticated)
        self.sessions[key] = session
        response.set_cookie(self.cookie, key, max_age=ttl, secure=self.secure, httponly=True, samesite="strict")
        return session

    def status(self, request: Request, response: Response):
        session = self._session(request) or self._issue(response, False)
        return self._describe(session)

    def _describe(self, session: Session):
        data = dict(authenticated=session.authenticated, csrf=session.csrf)
        if session.authenticated:
            data.update(username=self.store.username, library=self.store.library,
                        expiresIn=max(1, int(session.expires - now())))
        return data

    async def login(self, request: Request, response: Response, data: dict):
        username, password = data.get("username"), data.get("password")
        if not isinstance(username, str) or not isinstance(password, str) or len(password) > 256:
            raise Problem(400, "用户名或密码格式无效")
        # Serialize expensive verifications for a single account and check the
        # rolling limit inside the lock, including simultaneous requests.
        async with self.login_lock:
            session = self.require(request)
            while self.failures and now() - self.failures[0] >= 60:
                self.failures.popleft()
            if len(self.failures) >= 5:
                raise Problem(429, "登录尝试过于频繁，请稍后再试")
            valid = await run_in_threadpool(verify_password, self.store.password_hash, password)
            # Older libraries have no local-only marker. Their short passwords
            # may still unlock a local session, but never a proxied one.
            if not valid or username != self.store.username or (self.secure and len(password) < MIN_PASSWORD_LENGTH):
                self.failures.append(now())
                raise Problem(401, "用户名或密码不正确")
            if self._session(request) is not session:
                raise Problem(403, "登录状态已变化，请重试")
            self.failures.clear()
            del self.sessions[request.cookies[self.cookie]]
            return self._describe(self._issue(response, True))

    def logout(self, request: Request, response: Response):
        self.require(request)
        del self.sessions[request.cookies[self.cookie]]
        response.delete_cookie(self.cookie, secure=self.secure, httponly=True, samesite="strict")
