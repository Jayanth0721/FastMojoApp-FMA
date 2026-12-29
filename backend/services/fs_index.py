"""Local filename index and structured search-as-you-type (Phase C, Module 3).

Persists a compact SQLite filename index under the user cache directory (no admin rights).
Search supports structured filters (``type:``, ``ext:``, ``size:``, ``modified:``, ``content:``)
plus plain filename terms. When a folder is outside the indexed roots, search falls back to a
bounded live directory scan so results stay instant without requiring opt-in indexing.
"""

from __future__ import annotations

import datetime as _dt
import os
import re
import shutil
import sqlite3
import tempfile
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any, Iterable, Sequence

from fastapi import HTTPException

INDEX_SCHEMA_VERSION = "1"
MAX_SCAN_ENTRIES = 50_000
MAX_SCAN_DEPTH = 24
MAX_SEARCH_LIMIT = 1000
DEFAULT_SEARCH_LIMIT = 200
CONTENT_MAX_FILE_BYTES = 2 * 1024 * 1024
CONTENT_MAX_FILES = 600
CONTENT_SEARCH_BUDGET_SEC = 2.5
CONTENT_WORKERS = 4
TEXT_SEARCH_EXTS = {
    "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "xml", "html", "htm", "css", "scss", "js", "jsx", "ts", "tsx",
    "rs", "py", "rb", "go", "java", "kt", "c", "h", "cc", "cpp", "hpp", "cs", "php",
    "sh", "bat", "ps1", "sql", "vue", "svelte", "tex",
}

_ENTRY_COLUMNS = (
    "path", "name", "is_dir", "size", "modified_ms", "created_ms",
    "ext", "kind", "mime", "hidden", "readonly",
)
_ENTRY_SELECT = (
    "path, name, is_dir, size, modified_ms, created_ms, ext, kind, mime, hidden, readonly"
)

_TYPE_ALIASES = {
    "video": "video", "videos": "video", "movie": "video", "movies": "video",
    "audio": "audio", "music": "audio", "sound": "audio",
    "image": "image", "images": "image", "photo": "image", "photos": "image",
    "picture": "image", "pictures": "image", "img": "image",
    "pdf": "pdf", "pdfs": "pdf",
    "archive": "archive", "archives": "archive", "zip": "archive", "compressed": "archive",
    "text": "text", "doc": "document", "docs": "document", "document": "document", "documents": "document",
    "note": "text", "notes": "text",
    "folder": "folder", "folders": "folder", "dir": "folder", "dirs": "folder",
    "directory": "folder", "directories": "folder",
    "file": "file", "files": "file",
}

_DOCUMENT_EXTS = (
    "pdf", "doc", "docx", "ppt", "pptx", "xls", "xlsx",
    "txt", "md", "markdown", "rtf", "odt", "ods", "odp",
    "csv", "tsv", "epub",
)

_SIZE_RE = re.compile(r"^(>=|<=|>|<|=)?\s*(\d+(?:\.\d+)?)\s*([kmgt]?i?b?|[kmgt])?$", re.IGNORECASE)
_TOKEN_RE = re.compile(r'(?:[^\s"]+|"[^"]*")+')

_STATE_LOCK = threading.Lock()
_BUILD_LOCK = threading.Lock()
_STATE: dict[str, Any] = {
    "dir": None,
    "building": False,
    "error": None,
    "progress": 0,
    "started": 0.0,
    "elapsed_ms": 0,
    "entry_count": 0,
    "truncated": False,
    "last_built_ms": 0,
    "roots": [],
}
_INCREMENTAL_LOCK = threading.Lock()
_INCREMENTAL_PENDING: set[str] = set()
_INCREMENTAL_TIMER: threading.Timer | None = None
_INCREMENTAL_DEBOUNCE_SEC = 0.8

_CONTENT_GEN = 0
_CONTENT_GEN_LOCK = threading.Lock()
_SEARCH_POOL: ThreadPoolExecutor | None = None
_POOL_LOCK = threading.Lock()


# ---------------------------------------------------------------------------
# Paths / config
# ---------------------------------------------------------------------------

def index_dir() -> Path:
    override = os.environ.get("FASTMOJO_FS_INDEX_DIR", "").strip()
    if override:
        return Path(override)
    if os.name == "nt":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / "FastMojoApp" / "fs_index"
    xdg = os.environ.get("XDG_CACHE_HOME", "").strip()
    base_dir = Path(xdg) if xdg else Path.home() / ".cache"
    return base_dir / "FastMojoApp" / "fs_index"


def _db_path() -> Path:
    return index_dir() / "index.sqlite3"


def _config_path() -> Path:
    return index_dir() / "config.json"


def _state() -> dict[str, Any]:
    """Return the in-memory state for the current index directory."""
    current = str(index_dir())
    if _STATE.get("dir") != current:
        with _STATE_LOCK:
            if _STATE.get("dir") != current:
                _STATE.update({
                    "dir": current,
                    "building": False,
                    "error": None,
                    "progress": 0,
                    "started": 0.0,
                    "elapsed_ms": 0,
                    "entry_count": 0,
                    "truncated": False,
                    "last_built_ms": 0,
                    "roots": [],
                })
    return _STATE


def load_config() -> dict[str, Any]:
    raw: dict[str, Any] = {}
    try:
        cfg_path = _config_path()
        if cfg_path.exists():
            import json

            data = json.loads(cfg_path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                raw = data
    except (OSError, ValueError):
        raw = {}
    roots_raw = raw.get("roots")
    roots: list[str] = []
    if isinstance(roots_raw, list):
        for item in roots_raw:
            if isinstance(item, str) and item.strip() and item.strip() not in roots:
                roots.append(item.strip())
    return {
        "enabled": bool(raw.get("enabled", False)),
        "roots": roots,
        "content_search": bool(raw.get("content_search", True)),
    }


def save_config(config: dict[str, Any]) -> dict[str, Any]:
    import json

    directory = index_dir()
    directory.mkdir(parents=True, exist_ok=True)
    cfg = {
        "enabled": bool(config.get("enabled", False)),
        "roots": list(config.get("roots") or []),
        "content_search": bool(config.get("content_search", True)),
    }
    target = _config_path()
    tmp = target.with_name(f"config.{uuid.uuid4().hex[:8]}.tmp")
    tmp.write_text(json.dumps(cfg, indent=2), encoding="utf-8")
    os.replace(tmp, target)
    return cfg


def _normalize_roots(raw_roots: Iterable[str], *, strict: bool = True) -> list[str]:
    from backend.services.fs_manager import validate_fs_path

    roots: list[str] = []
    seen: set[str] = set()
    for raw in raw_roots:
        if not isinstance(raw, str) or not raw.strip():
            continue
        if "::" in raw or raw.strip().lower().startswith("nas://"):
            raise HTTPException(status_code=400, detail="Index roots must be local folders")
        path = validate_fs_path(raw)
        if not path.exists() or not path.is_dir():
            if strict:
                raise HTTPException(status_code=404, detail=f"Folder not found: {path}")
            continue
        key = os.path.normcase(os.path.normpath(str(path)))
        if key in seen:
            continue
        seen.add(key)
        roots.append(str(path))
        if len(roots) >= 16:
            break
    return roots


# ---------------------------------------------------------------------------
# Scanning / index storage
# ---------------------------------------------------------------------------

def _like_escape(value: str) -> str:
    return value.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")


def _entry_row(path_str: str, st: os.stat_result | None, is_dir: bool) -> tuple[Any, ...]:
    from backend.services.fs_manager import _file_kind, _is_hidden

    p = Path(path_str)
    name = p.name or path_str
    ext = "" if is_dir else p.suffix.lower().lstrip(".")
    import mimetypes

    mime = "inode/directory" if is_dir else (mimetypes.guess_type(name)[0] or "application/octet-stream")
    modified_ms = int(st.st_mtime * 1000) if st is not None else 0
    created_ms = int(
        (getattr(st, "st_birthtime", None) if st is not None else None)
        or (st.st_ctime if st is not None else 0)
    ) * 1000 if st is not None else 0
    readonly = bool(st is not None and not (st.st_mode & 0o200))
    size = 0 if is_dir or st is None else int(st.st_size)
    return (
        path_str,
        name,
        int(bool(is_dir)),
        size,
        modified_ms,
        created_ms,
        ext,
        _file_kind(name, is_dir),
        mime,
        int(_is_hidden(name, st)),
        int(readonly),
    )


def _scan_subtree(
    root_path: str,
    *,
    max_entries: int = MAX_SCAN_ENTRIES,
    max_depth: int = MAX_SCAN_DEPTH,
    cancel_check: Any = None,
) -> tuple[list[tuple[Any, ...]], bool]:
    """Iteratively scan ``root_path``'s descendants, skipping symlink loops and hidden system dirs."""
    rows: list[tuple[Any, ...]] = []
    truncated = False
    root = Path(root_path)
    if not root.is_dir():
        return rows, truncated
    stack: list[tuple[str, int]] = [(str(root), 0)]
    while stack:
        if len(rows) >= max_entries:
            truncated = True
            break
        if cancel_check is not None and cancel_check():
            truncated = True
            break
        current, depth = stack.pop()
        try:
            with os.scandir(current) as it:
                for de in it:
                    if len(rows) >= max_entries:
                        truncated = True
                        break
                    if cancel_check is not None and cancel_check():
                        truncated = True
                        break
                    try:
                        is_dir = de.is_dir(follow_symlinks=False)
                        is_link = de.is_symlink()
                        st = de.stat(follow_symlinks=False)
                    except OSError:
                        continue
                    rows.append(_entry_row(de.path, st, is_dir))
                    if is_dir and not is_link and depth < max_depth:
                        stack.append((de.path, depth + 1))
        except OSError:
            continue
    return rows, truncated


def _create_schema(conn: sqlite3.Connection) -> None:
    conn.executescript(
        """
        CREATE TABLE IF NOT EXISTS entries (
            path TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            name_lower TEXT NOT NULL,
            path_lower TEXT NOT NULL,
            is_dir INTEGER NOT NULL,
            size INTEGER NOT NULL,
            modified_ms INTEGER NOT NULL,
            created_ms INTEGER NOT NULL,
            ext TEXT NOT NULL,
            kind TEXT NOT NULL,
            mime TEXT NOT NULL,
            hidden INTEGER NOT NULL,
            readonly INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_entries_name_lower ON entries(name_lower);
        CREATE INDEX IF NOT EXISTS idx_entries_path_lower ON entries(path_lower);
        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        """
    )


def _insert_rows(conn: sqlite3.Connection, rows: Sequence[tuple[Any, ...]]) -> None:
    def with_lower(row: tuple[Any, ...]) -> tuple[Any, ...]:
        # row: path, name, is_dir, size, modified_ms, created_ms, ext, kind, mime, hidden, readonly
        path_s, name = row[0], row[1]
        return (
            path_s,
            name,
            name.lower(),
            os.path.normcase(os.path.normpath(path_s)),
            *row[2:],
        )

    conn.executemany(
        """
        INSERT OR REPLACE INTO entries
        (path, name, name_lower, path_lower, is_dir, size, modified_ms, created_ms,
         ext, kind, mime, hidden, readonly)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        [with_lower(r) for r in rows],
    )


def _row_to_entry(row: Sequence[Any]) -> dict[str, Any]:
    return {
        "id": row[0],
        "path": row[0],
        "name": row[1],
        "is_dir": bool(row[2]),
        "is_symlink": False,
        "size": int(row[3]),
        "modified_ms": int(row[4]),
        "created_ms": int(row[5]),
        "ext": row[6],
        "kind": row[7],
        "mime": row[8],
        "hidden": bool(row[9]),
        "readonly": bool(row[10]),
    }


def _read_meta(db: Path) -> dict[str, str]:
    if not db.exists():
        return {}
    try:
        conn = sqlite3.connect(str(db), timeout=2.0)
        try:
            rows = conn.execute("SELECT key, value FROM meta").fetchall()
            return {str(k): str(v) for k, v in rows}
        finally:
            conn.close()
    except sqlite3.Error:
        return {}


def _write_meta(conn: sqlite3.Connection, values: dict[str, str]) -> None:
    conn.executemany(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)",
        list(values.items()),
    )


def _run_build(roots: list[str]) -> None:
    state = _state()
    started = time.monotonic()
    directory = index_dir()
    directory.mkdir(parents=True, exist_ok=True)
    tmp_db = directory / f"index.{uuid.uuid4().hex[:8]}.tmp.sqlite3"
    rows: list[tuple[Any, ...]] = []
    truncated = False
    try:
        per_root = max(1000, MAX_SCAN_ENTRIES // max(1, len(roots)))
        for root in roots:
            if len(rows) >= MAX_SCAN_ENTRIES:
                truncated = True
                break
            root_rows, root_trunc = _scan_subtree(
                root, max_entries=min(per_root, MAX_SCAN_ENTRIES - len(rows))
            )
            rows.extend(root_rows)
            truncated = truncated or root_trunc
            with _STATE_LOCK:
                state["progress"] = len(rows)
        conn = sqlite3.connect(str(tmp_db), timeout=10.0)
        try:
            _create_schema(conn)
            _insert_rows(conn, rows)
            _write_meta(conn, {
                "schema": INDEX_SCHEMA_VERSION,
                "entry_count": str(len(rows)),
                "last_built_ms": str(int(time.time() * 1000)),
                "roots": "\n".join(roots),
                "truncated": "1" if truncated else "0",
            })
            conn.commit()
        finally:
            conn.close()
        os.replace(tmp_db, _db_path())
        elapsed_ms = int((time.monotonic() - started) * 1000)
        with _STATE_LOCK:
            state.update({
                "building": False,
                "error": None,
                "progress": len(rows),
                "entry_count": len(rows),
                "truncated": truncated,
                "elapsed_ms": elapsed_ms,
                "last_built_ms": int(time.time() * 1000),
                "roots": list(roots),
            })
    except Exception as exc:  # pragma: no cover - defensive background path
        try:
            tmp_db.unlink(missing_ok=True)
        except OSError:
            pass
        with _STATE_LOCK:
            state.update({
                "building": False,
                "error": str(exc),
                "elapsed_ms": int((time.monotonic() - started) * 1000),
            })


def _start_build(roots: list[str]) -> bool:
    """Start a background rebuild if one is not already running."""
    state = _state()
    with _STATE_LOCK:
        if state.get("building"):
            return False
        state.update({
            "building": True,
            "error": None,
            "progress": 0,
            "started": time.monotonic(),
            "roots": list(roots),
        })
    thread = threading.Thread(
        target=_run_build, args=(list(roots),), name="fma-fs-index-build", daemon=True
    )
    thread.start()
    return True


def rebuild_now(roots: list[str] | None = None) -> None:
    """Synchronously rebuild the index (used by tests and explicit maintenance)."""
    target_roots = list(roots) if roots is not None else load_config()["roots"]
    _run_build(target_roots)


# ---------------------------------------------------------------------------
# Incremental refresh (debounced after file mutations)
# ---------------------------------------------------------------------------

def _indexed_root_for(path: str, roots: list[str]) -> str | None:
    try:
        norm = os.path.normcase(os.path.normpath(path))
    except (OSError, ValueError):
        return None
    for root in roots:
        root_norm = os.path.normcase(os.path.normpath(root))
        if norm == root_norm:
            return root
        prefix = root_norm.rstrip("\\/") + os.sep
        if norm.startswith(prefix):
            return root
    return None


def notify_paths_changed(paths: Sequence[str | os.PathLike[str]]) -> None:
    """Schedule a debounced incremental refresh for changed filesystem paths."""
    cfg = load_config()
    if not cfg["enabled"] or not cfg["roots"]:
        return
    if not _db_path().exists():
        return
    pending: set[str] = set()
    for raw in paths:
        try:
            text = os.path.normpath(str(raw))
        except (TypeError, ValueError):
            continue
        if not text or "::" in text or text.lower().startswith("nas://"):
            continue
        if _indexed_root_for(text, cfg["roots"]) is not None:
            pending.add(text)
    if not pending:
        return
    global _INCREMENTAL_TIMER
    with _INCREMENTAL_LOCK:
        _INCREMENTAL_PENDING.update(pending)
        if _INCREMENTAL_TIMER is not None and _INCREMENTAL_TIMER.is_alive():
            _INCREMENTAL_TIMER.cancel()
        _INCREMENTAL_TIMER = threading.Timer(_INCREMENTAL_DEBOUNCE_SEC, _flush_incremental)
        _INCREMENTAL_TIMER.daemon = True
        _INCREMENTAL_TIMER.start()


def _flush_incremental() -> None:
    with _INCREMENTAL_LOCK:
        pending = sorted(_INCREMENTAL_PENDING, key=len)
        _INCREMENTAL_PENDING.clear()
    if not pending:
        return
    cfg = load_config()
    if not cfg["enabled"] or not cfg["roots"]:
        return
    db = _db_path()
    if not db.exists():
        return
    try:
        conn = sqlite3.connect(str(db), timeout=5.0)
        try:
            _create_schema(conn)
            for raw in pending:
                p = Path(raw)
                path_str = str(p)
                path_lower = os.path.normcase(os.path.normpath(path_str))
                prefix_like = _like_escape(path_lower.rstrip("\\/") + os.sep) + "%"
                if p.exists() and p.is_dir() and not p.is_symlink():
                    conn.execute(
                        "DELETE FROM entries WHERE path_lower = ? OR path_lower LIKE ? ESCAPE '\\' OR path_lower = ?",
                        (path_lower, prefix_like, os.path.normcase(path_str)),
                    )
                    rows, _ = _scan_subtree(path_str)
                    _insert_rows(conn, rows)
                elif p.exists():
                    st = p.stat()
                    _insert_rows(conn, [_entry_row(path_str, st, False)])
                else:
                    conn.execute(
                        "DELETE FROM entries WHERE path_lower = ? OR path_lower LIKE ? ESCAPE '\\'",
                        (path_lower, prefix_like),
                    )
            total = conn.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
            _write_meta(conn, {
                "entry_count": str(total),
                "last_built_ms": str(int(time.time() * 1000)),
            })
            conn.commit()
            state = _state()
            with _STATE_LOCK:
                if not state.get("building"):
                    state["entry_count"] = int(total)
                    state["last_built_ms"] = int(time.time() * 1000)
        finally:
            conn.close()
    except sqlite3.Error:
        return


# ---------------------------------------------------------------------------
# Query parsing
# ---------------------------------------------------------------------------

def _parse_size(value: str) -> tuple[str, int] | None:
    m = _SIZE_RE.match(value.strip())
    if not m:
        return None
    op = m.group(1) or "="
    try:
        number = float(m.group(2))
    except ValueError:
        return None
    unit = (m.group(3) or "").lower()
    mult = 1
    if unit.startswith("k"):
        mult = 1024
    elif unit.startswith("m"):
        mult = 1024 ** 2
    elif unit.startswith("g"):
        mult = 1024 ** 3
    elif unit.startswith("t"):
        mult = 1024 ** 4
    return op, int(number * mult)


def _local_ms(dt: _dt.datetime) -> int:
    return int(dt.timestamp() * 1000)


def _parse_modified(value: str, now: _dt.datetime) -> list[tuple[str, int]]:
    """Return one or more ``(op, threshold_ms)`` constraints."""
    text = value.strip().lower()
    today = now.replace(hour=0, minute=0, second=0, microsecond=0)
    if text in ("today", "todays"):
        return [(">=", _local_ms(today))]
    if text == "yesterday":
        start = today - _dt.timedelta(days=1)
        return [(">=", _local_ms(start)), ("<", _local_ms(today))]
    if text in ("week", "7d"):
        return [(">=", _local_ms(now - _dt.timedelta(days=7)))]
    if text in ("month", "30d"):
        return [(">=", _local_ms(now - _dt.timedelta(days=30)))]
    if text in ("year", "365d"):
        return [(">=", _local_ms(now - _dt.timedelta(days=365)))]
    m = re.match(r"^(>=|<=|>|<|=)?\s*(\d{4})(?:-(\d{1,2})(?:-(\d{1,2}))?)?$", text)
    if not m:
        return []
    op = m.group(1) or "="
    year = int(m.group(2))
    month = int(m.group(3) or 1)
    day = int(m.group(4) or 1)
    try:
        dt = _dt.datetime(year, month, day)
    except ValueError:
        return []
    return [(op, _local_ms(dt))]


def parse_query(raw_query: str, now: _dt.datetime | None = None) -> dict[str, Any]:
    """Parse structured search syntax into normalized filters."""
    now = now or _dt.datetime.now()
    query = (raw_query or "").strip()
    filters: dict[str, Any] = {
        "raw": query,
        "terms": [],
        "types": [],
        "exts": [],
        "sizes": [],
        "modified": [],
        "content": [],
        "show_hidden": False,
    }
    if not query:
        return filters
    tokens = [tok.strip('"') for tok in _TOKEN_RE.findall(query)]
    for token in tokens:
        if not token:
            continue
        low = token.lower()
        if ":" in token:
            key, value = token.split(":", 1)
            key_l = key.lower()
            val = value.strip().strip('"')
            if key_l == "type" and val:
                mapped = _TYPE_ALIASES.get(val.lower(), val.lower())
                if mapped not in filters["types"]:
                    filters["types"].append(mapped)
                continue
            if key_l in ("ext", "extension") and val:
                ext = val.lower().lstrip(".")
                if ext and ext not in filters["exts"]:
                    filters["exts"].append(ext)
                continue
            if key_l in ("size", "bytes") and val:
                parsed = _parse_size(val)
                if parsed:
                    filters["sizes"].append(list(parsed))
                continue
            if key_l == "modified" and val:
                constraints = _parse_modified(val, now)
                filters["modified"].extend([list(c) for c in constraints])
                continue
            if key_l in ("content", "contains") and val:
                filters["content"].append(val)
                continue
            if key_l in ("name", "filename", "file") and val:
                term_val = val.lower()
                if term_val not in filters["terms"]:
                    filters["terms"].append(term_val)
                continue
            # Unknown "key:value" falls through as a plain name term.
        term = low
        if term and term not in filters["terms"]:
            filters["terms"].append(term)
    return filters


def _kinds_for_types(types: Sequence[str]) -> tuple[list[str], bool]:
    kinds: list[str] = []
    wants_file = False
    for t in types:
        if t == "folder":
            kinds.append("folder")
        elif t == "file":
            wants_file = True
        else:
            kinds.append(t)
    return kinds, wants_file


def _entry_matches(
    name: str,
    is_dir: bool,
    size: int,
    modified_ms: int,
    kind: str,
    ext: str,
    filters: dict[str, Any],
) -> bool:
    if not filters["show_hidden"] and name.startswith("."):
        return False
    name_lower = name.lower()
    for term in filters["terms"]:
        if term not in name_lower:
            return False
    if filters["types"]:
        kinds, wants_file = _kinds_for_types(filters["types"])
        wants_doc = not is_dir and "document" in kinds and ext.lower().lstrip(".") in _DOCUMENT_EXTS
        if not (
            (is_dir and "folder" in kinds)
            or wants_doc
            or (not is_dir and (kind in kinds or (wants_file and kind != "folder")))
        ):
            return False
    if filters["exts"] and (is_dir or ext.lower() not in filters["exts"]):
        return False
    for op, threshold in filters["sizes"]:
        if not _compare_int(int(size), op, int(threshold)):
            return False
    for op, threshold in filters["modified"]:
        if not _compare_int(int(modified_ms), op, int(threshold)):
            return False
    return True


def _compare_int(value: int, op: str, threshold: int) -> bool:
    if op == ">":
        return value > threshold
    if op == ">=":
        return value >= threshold
    if op == "<":
        return value < threshold
    if op == "<=":
        return value <= threshold
    return value == threshold


def _sql_op(op: str) -> str:
    return op if op in (">", ">=", "<", "<=", "=") else "="


def _bump_content_generation() -> int:
    global _CONTENT_GEN
    with _CONTENT_GEN_LOCK:
        _CONTENT_GEN += 1
        return _CONTENT_GEN


def _content_search(
    candidates: list[dict[str, Any]],
    content_terms: Sequence[str],
    limit: int,
    generation: int | None = None,
) -> list[dict[str, Any]]:
    if not content_terms or not candidates:
        return candidates[:limit]
    if generation is None:
        generation = _bump_content_generation()
    deadline = time.monotonic() + CONTENT_SEARCH_BUDGET_SEC
    terms = [t.lower() for t in content_terms]
    eligible = [
        e for e in candidates
        if not e["is_dir"]
        and e.get("ext", "").lower() in TEXT_SEARCH_EXTS
        and int(e.get("size", 0)) <= CONTENT_MAX_FILE_BYTES
    ][:CONTENT_MAX_FILES]

    def check(entry: dict[str, Any]) -> dict[str, Any] | None:
        if time.monotonic() > deadline or _CONTENT_GEN != generation:
            return None
        try:
            data = Path(entry["path"]).read_bytes()
        except OSError:
            return None
        if _CONTENT_GEN != generation:
            return None
        text = data.decode("utf-8", errors="ignore").lower()
        return entry if all(t in text for t in terms) else None

    global _SEARCH_POOL
    with _POOL_LOCK:
        if _SEARCH_POOL is None:
            _SEARCH_POOL = ThreadPoolExecutor(max_workers=CONTENT_WORKERS, thread_name_prefix="fma-search")
        pool = _SEARCH_POOL
    out: list[dict[str, Any]] = []
    try:
        for res in pool.map(check, eligible):
            if res is not None:
                out.append(res)
                if len(out) >= limit:
                    break
            if _CONTENT_GEN != generation or time.monotonic() > deadline:
                break
    except Exception:
        return out[:limit]
    return out[:limit]


# ---------------------------------------------------------------------------
# Search (index-backed with live-scan fallback)
# ---------------------------------------------------------------------------

def _search_index(
    filters: dict[str, Any],
    root: str | None,
    limit: int,
) -> tuple[list[dict[str, Any]], bool]:
    db = _db_path()
    conn = sqlite3.connect(f"{db.resolve().as_uri()}?mode=ro", uri=True, timeout=3.0)
    try:
        clauses: list[str] = []
        params: list[Any] = []
        if not filters.get("show_hidden"):
            clauses.append("hidden = 0")
        if root:
            root_norm = os.path.normcase(os.path.normpath(root))
            prefix = _like_escape(root_norm.rstrip("\\/") + os.sep) + "%"
            clauses.append("path_lower LIKE ? ESCAPE '\\'")
            params.append(prefix)
        if filters["types"]:
            kinds, wants_file = _kinds_for_types(filters["types"])
            sub: list[str] = []
            if "folder" in kinds:
                sub.append("is_dir = 1")
                kinds = [k for k in kinds if k != "folder"]
            if "document" in kinds:
                dmarks = ",".join("?" for _ in _DOCUMENT_EXTS)
                sub.append(f"(is_dir = 0 AND LOWER(LTRIM(ext, '.')) IN ({dmarks}))")
                params.extend(_DOCUMENT_EXTS)
                kinds = [k for k in kinds if k != "document"]
            if kinds:
                marks = ",".join("?" for _ in kinds)
                sub.append(f"(is_dir = 0 AND kind IN ({marks}))")
                params.extend(kinds)
            if wants_file:
                sub.append("(is_dir = 0 AND kind != 'folder')")
            if sub:
                clauses.append("(" + " OR ".join(sub) + ")")
            else:
                clauses.append("0 = 1")
        if filters["exts"]:
            marks = ",".join("?" for _ in filters["exts"])
            clauses.append(f"(is_dir = 0 AND ext IN ({marks}))")
            params.extend([e.lower() for e in filters["exts"]])
        for op, threshold in filters["sizes"]:
            clauses.append(f"size {_sql_op(op)} ?")
            params.append(int(threshold))
        for op, threshold in filters["modified"]:
            clauses.append(f"modified_ms {_sql_op(op)} ?")
            params.append(int(threshold))
        for term in filters["terms"]:
            clauses.append("name_lower LIKE ? ESCAPE '\\'")
            params.append("%" + _like_escape(term.lower()) + "%")
        where = (" WHERE " + " AND ".join(clauses)) if clauses else ""
        fetch_limit = max(limit, CONTENT_MAX_FILES) if filters["content"] else limit + 1
        sql = (
            f"SELECT {_ENTRY_SELECT} FROM entries{where} "
            "ORDER BY is_dir DESC, name_lower ASC, path_lower ASC LIMIT ?"
        )
        rows = conn.execute(sql, [*params, int(fetch_limit)]).fetchall()
    finally:
        conn.close()
    entries = [_row_to_entry(r) for r in rows]
    if filters["content"]:
        entries = _content_search(entries, filters["content"], limit)
        return entries, len(entries) >= limit
    truncated = len(entries) > limit
    return entries[:limit], truncated


def _live_scan(
    root: Path,
    filters: dict[str, Any],
    limit: int,
) -> tuple[list[dict[str, Any]], bool]:
    deadline = time.monotonic() + 4.5
    rows, truncated = _scan_subtree(str(root), cancel_check=lambda: time.monotonic() > deadline)
    all_entries = [_row_to_entry(row) for row in rows]
    matched: list[dict[str, Any]] = [
        entry for entry in all_entries
        if _entry_matches(
            entry["name"], entry["is_dir"], entry["size"], entry["modified_ms"],
            entry["kind"], entry["ext"], filters,
        )
    ]
    matched.sort(key=lambda e: (not e["is_dir"], e["name"].lower(), e["path"].lower()))
    if filters["content"]:
        matched = _content_search(matched, filters["content"], limit)
        return matched, len(matched) >= limit or truncated
    out = matched[:limit]
    over = len(matched) > limit or truncated
    if filters["terms"] and len(out) < limit and _load_config().get("content_search", True):
        seen = {e["path"].lower() for e in out}
        no_term = dict(filters)
        no_term["terms"] = []
        candidates = [
            e for e in all_entries
            if not e["is_dir"]
            and e["path"].lower() not in seen
            and _entry_matches(
                e["name"], e["is_dir"], e["size"], e["modified_ms"],
                e["kind"], e["ext"], no_term,
            )
        ]
        for hit in _content_search(candidates, filters["terms"], limit - len(out)):
            if hit["path"].lower() not in seen:
                seen.add(hit["path"].lower())
                out.append(hit)
    return out, over


def search(
    raw_query: str,
    root: str | None = None,
    limit: int = DEFAULT_SEARCH_LIMIT,
    show_hidden: bool = False,
) -> dict[str, Any]:
    """Search indexed roots (or live-scan ``root``) with structured filters."""
    from backend.services.fs_manager import validate_fs_path

    limit = max(1, min(int(limit or DEFAULT_SEARCH_LIMIT), MAX_SEARCH_LIMIT))
    filters = parse_query(raw_query)
    filters["show_hidden"] = bool(show_hidden)
    generation = _bump_content_generation() if filters["content"] else _CONTENT_GEN

    root_str: str | None = None
    root_path: Path | None = None
    if root is not None and root.strip():
        raw = root.strip()
        if "::" in raw or raw.lower().startswith("nas://"):
            raise HTTPException(status_code=400, detail="Search inside archives or network shares is not supported")
        root_path = validate_fs_path(raw)
        if not root_path.exists() or not root_path.is_dir():
            raise HTTPException(status_code=404, detail="Folder not found (it may be offline or removed)")
        root_str = str(root_path)

    if not filters["raw"] or not (
        filters["terms"] or filters["types"] or filters["exts"] or filters["sizes"]
        or filters["modified"] or filters["content"]
    ):
        return {
            "query": raw_query,
            "root": root_str,
            "source": "index" if load_config()["enabled"] else "scan",
            "entries": [],
            "total": 0,
            "truncated": False,
            "filters": _public_filters(filters),
        }

    cfg = load_config()
    db = _db_path()
    index_ready = cfg["enabled"] and db.exists()
    covered = bool(
        index_ready
        and (
            (root_str is None and cfg["roots"])
            or (root_str is not None and _indexed_root_for(root_str, cfg["roots"]) is not None)
        )
    )
    if covered:
        try:
            entries, truncated = _search_index(filters, root_str, limit)
            return {
                "query": raw_query,
                "root": root_str,
                "source": "index",
                "entries": entries,
                "total": len(entries),
                "truncated": truncated,
                "filters": _public_filters(filters),
            }
        except sqlite3.Error:
            pass
    if root_path is None:
        if cfg["enabled"] and not db.exists():
            _start_build(cfg["roots"]) if cfg["roots"] else None
            entries: list[dict[str, Any]] = []
            return {
                "query": raw_query,
                "root": None,
                "source": "index",
                "entries": entries,
                "total": 0,
                "truncated": False,
                "indexing": True,
                "filters": _public_filters(filters),
            }
        raise HTTPException(status_code=400, detail="Provide a root folder to search, or enable the local index")
    entries, truncated = _live_scan(root_path, filters, limit)
    return {
        "query": raw_query,
        "root": root_str,
        "source": "scan",
        "entries": entries,
        "total": len(entries),
        "truncated": truncated,
        "filters": _public_filters(filters),
    }


def _public_filters(filters: dict[str, Any]) -> dict[str, Any]:
    return {
        "terms": list(filters["terms"]),
        "types": list(filters["types"]),
        "exts": list(filters["exts"]),
        "sizes": [list(s) for s in filters["sizes"]],
        "modified": [list(m) for m in filters["modified"]],
        "content": list(filters["content"]),
    }


# ---------------------------------------------------------------------------
# Public status / config handlers
# ---------------------------------------------------------------------------

def index_status() -> dict[str, Any]:
    cfg = load_config()
    state = _state()
    db = _db_path()
    meta = _read_meta(db)
    with _STATE_LOCK:
        building = bool(state.get("building"))
        error = state.get("error")
        entry_count = state.get("entry_count") or 0
        if not building and not entry_count and meta.get("entry_count"):
            entry_count = int(meta.get("entry_count") or 0)
            state["entry_count"] = entry_count
        last_built_ms = state.get("last_built_ms") or int(meta.get("last_built_ms") or 0)
        truncated = bool(state.get("truncated")) or meta.get("truncated") == "1"
        progress = state.get("progress") if building else entry_count
        elapsed_ms = state.get("elapsed_ms") or 0
        if building and state.get("started"):
            elapsed_ms = int((time.monotonic() - float(state["started"])) * 1000)
        indexed_roots = state.get("roots") if building else cfg["roots"]
    db_bytes = 0
    try:
        if db.exists():
            db_bytes = db.stat().st_size
    except OSError:
        pass
    return {
        "enabled": cfg["enabled"],
        "content_search": cfg["content_search"],
        "roots": cfg["roots"],
        "building": building,
        "progress": int(progress or 0),
        "entry_count": int(entry_count),
        "truncated": truncated,
        "elapsed_ms": int(elapsed_ms),
        "last_built_ms": int(last_built_ms),
        "error": error,
        "db_bytes": db_bytes,
        "db_ready": db.exists(),
        "indexed_roots": indexed_roots if indexed_roots is not None else cfg["roots"],
        "index_dir": str(index_dir()),
    }


def configure_index(payload: dict[str, Any]) -> dict[str, Any]:
    cfg = load_config()
    if "enabled" in payload:
        cfg["enabled"] = bool(payload["enabled"])
    if "content_search" in payload:
        cfg["content_search"] = bool(payload["content_search"])
    if "roots" in payload:
        raw_roots = payload.get("roots")
        if not isinstance(raw_roots, list):
            raise HTTPException(status_code=400, detail="roots must be a list of folder paths")
        cfg["roots"] = _normalize_roots(raw_roots)
    elif cfg["enabled"] and not cfg["roots"]:
        from backend import config as app_cfg

        default_root = str(app_cfg.WORKSPACE_ROOT) if Path(app_cfg.WORKSPACE_ROOT).is_dir() else None
        if default_root:
            cfg["roots"] = _normalize_roots([default_root])
    saved = save_config(cfg)
    if saved["enabled"]:
        _start_build(saved["roots"])
    return {"success": True, **index_status()}


def rebuild_index(payload: dict[str, Any] | None = None) -> dict[str, Any]:
    payload = payload or {}
    cfg = load_config()
    if "roots" in payload:
        raw_roots = payload.get("roots")
        if not isinstance(raw_roots, list):
            raise HTTPException(status_code=400, detail="roots must be a list of folder paths")
        cfg["roots"] = _normalize_roots(raw_roots)
        cfg["enabled"] = True
    if not cfg["roots"]:
        raise HTTPException(status_code=400, detail="No index roots configured")
    saved = save_config(cfg)
    started = _start_build(saved["roots"])
    if not started:
        # A build was already running; restart once it finishes if roots differ.
        pass
    return {"success": True, "started": started, **index_status()}
