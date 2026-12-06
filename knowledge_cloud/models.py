"""Value types shared by the Markdown, database and service layers."""

from collections.abc import Iterable
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from hashlib import sha256
import unicodedata
from uuid import uuid4


class CloudError(Exception):
    def __init__(self, message: str, status: int = 400):
        super().__init__(message)
        self.status = status


def now_ts() -> str:
    return datetime.now(timezone(timedelta(hours=8))).isoformat(
        sep=" ", timespec="milliseconds"
    )[:-6]


def uid(prefix: str) -> str:
    return f"{prefix}-{uuid4().hex}"


def sha256_bytes(data: bytes) -> str:
    return sha256(data).hexdigest()


def sha256_text(text: str) -> str:
    return sha256_bytes(text.encode("utf-8"))


def unique[T](items: Iterable[T]) -> list[T]:
    return list(dict.fromkeys(items))


def parse_pipe_strings(value: str | Iterable[str] | None) -> list[str]:
    items = value.split("|") if isinstance(value, str) else value or ()
    return unique(item.strip() for item in items if item.strip())


def require[T](value: T, message: str, status: int = 400) -> T:
    if not value:
        raise CloudError(message, status)
    return value


def normalize_search_text(text: str) -> str:
    return unicodedata.normalize("NFKC", text).lower()


@dataclass
class ParsedSection:
    section_key: str
    title: str
    heading_path: list[str]
    level: int
    role: str
    explicit_key: str | None
    raw_start: int
    raw_end: int
    line_start: int
    line_end: int
    body_start: int
    body_sha256: str
    topics: list[str] = field(default_factory=list)
    aliases: list[str] = field(default_factory=list)


@dataclass(frozen=True)
class ParsedTransclusion:
    kind: str
    key: str
    raw_start: int
    raw_end: int
    path: str | None
    path_start: int | None
    path_end: int | None


@dataclass(frozen=True)
class ParsedAssetRef:
    src: str
    raw_start: int
    raw_end: int
    path_start: int = 0
    path_end: int = 0


@dataclass
class ParsedDocument:
    rel_path: str
    kind: str
    explicit_key: str | None
    title: str
    lf_text: str
    has_bom: bool
    has_crlf: bool
    content_sha256: str
    topics: list[str]
    aliases: list[str]
    sections: list[ParsedSection]
    transclusions: list[ParsedTransclusion]
    assets: list[ParsedAssetRef]


@dataclass
class SearchSnippet:
    """Ranges are half-open code-point offsets relative to snippet."""
    doc_id: str
    section_uid: str
    section_key: str
    revision: int
    title: str
    heading_path: list[str]
    snippet: str
    match_ranges: list[tuple[int, int]]
    line_start: int
    line_end: int
    raw_start: int
    raw_end: int


@dataclass
class SearchHit:
    section_uid: str
    rank: tuple
    window: tuple[int, int]
    raw_window: tuple[int, int] = (0, 0)


@dataclass
class SearchResponse:
    node_ids: list[str] = field(default_factory=list)
    edge_ids: list[str] = field(default_factory=list)
    topic_counts: dict[str, int] = field(default_factory=dict)
    snippets: list[SearchSnippet] = field(default_factory=list)
    total: int = 0
    node_best_anchor: dict[str, dict] = field(default_factory=dict)
