"""SQLite-backed app settings, lightweight SSE event bus, and full app ZIP backup."""

from __future__ import annotations

import asyncio
import io
import json
import sqlite3
import threading
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, AsyncIterator

import backend.config as cfg

DEFAULT_SETTINGS: dict[str, Any] = {
    "theme": "dark",
    "vault_autosave": True,
    "default_export_fmt": "html",
    "ollama_url": "http://127.0.0.1:11434",
    "ollama_model": "llama3.2",
    "media_language": "",
    "app_rating": 0,
    "lan_full_access": False,
    "show_fps": False,
}

_DB_LOCK = threading.Lock()
_SUBSCRIBERS: set[tuple[asyncio.AbstractEventLoop | None, asyncio.Queue[str]]] = set()
_SUB_LOCK = threading.Lock()
DB_DIR = cfg.BASE_DIR


def _db_path() -> Path:
    return DB_DIR / "fastmojo.db"


def _connect() -> sqlite3.Connection:
    conn = sqlite3.connect(_db_path(), check_same_thread=False)
    conn.execute(
        """
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        )
        """
    )
    conn.commit()
    return conn


def get_settings() -> dict[str, Any]:
    """Load persisted settings merged with defaults."""
    result = dict(DEFAULT_SETTINGS)
    with _DB_LOCK:
        with _connect() as conn:
            rows = conn.execute("SELECT key, value_json FROM settings").fetchall()
    for key, raw in rows:
        try:
            result[key] = json.loads(raw)
        except Exception:
            result[key] = raw
    return result


def update_settings(patch: dict[str, Any]) -> dict[str, Any]:
    """Persist partial settings updates into SQLite and broadcast an SSE event."""
    now = datetime.now(timezone.utc).isoformat()
    with _DB_LOCK:
        with _connect() as conn:
            for key, value in patch.items():
                if not key or value is None:
                    continue
                conn.execute(
                    """
                    INSERT INTO settings (key, value_json, updated_at)
                    VALUES (?, ?, ?)
                    ON CONFLICT(key) DO UPDATE SET
                        value_json = excluded.value_json,
                        updated_at = excluded.updated_at
                    """,
                    (str(key), json.dumps(value), now),
                )
            conn.commit()
    updated = get_settings()
    publish_event("settings.updated", {"keys": list(patch.keys())})
    return updated


def publish_event(event_type: str, data: dict[str, Any] | None = None) -> None:
    """Broadcast a JSON event thread-safely to connected SSE subscribers."""
    payload = json.dumps({
        "type": event_type,
        "ts": datetime.now(timezone.utc).isoformat(),
        "data": data or {},
    })

    def _safe_put(q: asyncio.Queue[str], msg: str) -> None:
        try:
            q.put_nowait(msg)
        except asyncio.QueueFull:
            pass

    with _SUB_LOCK:
        for loop, q in list(_SUBSCRIBERS):
            if loop is not None and not loop.is_closed():
                try:
                    loop.call_soon_threadsafe(_safe_put, q, payload)
                    continue
                except RuntimeError:
                    pass
            _safe_put(q, payload)


async def subscribe_events(
    event_type_filter: str | None = None,
    initial_data: dict[str, Any] | None = None,
) -> AsyncIterator[str]:
    """Yield SSE-formatted event frames with optional type filtering and initial snapshot."""
    queue: asyncio.Queue[str] = asyncio.Queue(maxsize=64)
    try:
        loop: asyncio.AbstractEventLoop | None = asyncio.get_running_loop()
    except RuntimeError:
        loop = None
    entry = (loop, queue)
    with _SUB_LOCK:
        _SUBSCRIBERS.add(entry)
    try:
        hello_payload: dict[str, Any] = {
            "type": event_type_filter or "connected",
            "ts": datetime.now(timezone.utc).isoformat(),
        }
        if initial_data is not None:
            hello_payload["data"] = initial_data
        hello = json.dumps(hello_payload)
        yield f"event: connected\ndata: {hello}\n\n"
        while True:
            try:
                msg = await asyncio.wait_for(queue.get(), timeout=15.0)
                if event_type_filter:
                    try:
                        parsed = json.loads(msg)
                        if parsed.get("type") != event_type_filter:
                            continue
                    except Exception:
                        continue
                yield f"event: update\ndata: {msg}\n\n"
            except asyncio.TimeoutError:
                yield ": keepalive\n\n"
    finally:
        with _SUB_LOCK:
            _SUBSCRIBERS.discard(entry)


def build_full_backup_zip() -> bytes:
    """Package vault, uploads, converted outputs, and settings DB into a ZIP archive."""
    buf = io.BytesIO()
    roots = [
        ("vault", cfg.VAULT_DIR),
        ("uploads", cfg.UPLOAD_DIR),
        ("converted", cfg.CONVERT_DIR),
    ]
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for prefix, root in roots:
            if not root.exists():
                continue
            for item in root.rglob("*"):
                if item.is_file():
                    rel = item.relative_to(root).as_posix()
                    zf.write(item, arcname=f"{prefix}/{rel}")
        db_file = _db_path()
        if db_file.exists():
            zf.write(db_file, arcname="fastmojo.db")
    buf.seek(0)
    return buf.getvalue()
