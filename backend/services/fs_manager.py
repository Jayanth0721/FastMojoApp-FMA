"""Filesystem core: roots, async-friendly directory listing, file ops, trash and undo/redo journal.

Phase A of the File Manager plan (`file_manager_implement.md`). All handlers are synchronous and
are offloaded to worker threads by the router so slow folders or offline network shares never
block the event loop.
"""

from __future__ import annotations

import ctypes
import datetime as _dt
import hashlib
import io
import mimetypes
import os
import re
import shutil
import stat as stat_mod
import struct
import subprocess
import tempfile
import threading
import time
import uuid
import zipfile
from pathlib import Path
from typing import Any

from fastapi import HTTPException, Request
from fastapi.responses import FileResponse, Response, StreamingResponse

from backend import config as cfg
from backend.config import find_bundled_binary, hidden_subprocess_kwargs
from backend.services.media import _serve_file_with_ranges

FS_OP_TIMEOUT_SEC = 8.0
MAX_LIST_LIMIT = 2000
DEFAULT_LIST_LIMIT = 500
JOURNAL_LIMIT = 100
MAX_TEXT_PREVIEW_BYTES = 256 * 1024
MAX_FOLDER_SIZE_ENTRIES = 50_000
THUMB_MIN_SIZE = 48
THUMB_MAX_SIZE = 1024
THUMB_DEFAULT_SIZE = 256
THUMB_VERSION = "v2"
FFMPEG_THUMB_TIMEOUT_SEC = 3.5


def thumb_cache_dir() -> Path:
    override = os.environ.get("FASTMOJO_THUMB_CACHE_DIR")
    if override:
        return Path(override)
    return Path(tempfile.gettempdir()) / "FastMojoApp" / "fs_thumbnails"

_IMAGE_EXTS = set(cfg.IMAGE_EXTENSIONS) | {".heic", ".avif", ".ico", ".raw", ".jfif"}
_AUDIO_EXTS = set(cfg.AUDIO_EXTENSIONS) | {".opus", ".aiff", ".amr"}
_VIDEO_EXTS = set(cfg.VIDEO_EXTENSIONS) | {".ts", ".mts", ".m2ts", ".3gp"}
_DOCUMENT_THUMB_EXTS = {".docx", ".pptx", ".txt", ".md", ".markdown", ".rtf"}
_DOCUMENT_EXTS = {
    ".pdf", ".doc", ".docx", ".ppt", ".pptx", ".xls", ".xlsx",
    ".txt", ".md", ".markdown", ".rtf", ".odt", ".ods", ".odp",
    ".csv", ".epub", ".html", ".htm",
}
_ARCHIVE_EXTS = {".zip", ".7z", ".rar", ".tar", ".gz", ".bz2", ".xz", ".tgz", ".iso"}

_DEVICE_SCAN_MAX_FILES = 20_000
_DEVICE_SCAN_MAX_DEPTH = 6
_DEVICE_SCAN_SKIP_DIRS = {
    ".git", ".venv", "node_modules", "__pycache__", ".cache", "target",
    "AppData", "$RECYCLE.BIN", "System Volume Information",
}

_WIN_RESERVED_NAMES = {
    "CON", "PRN", "AUX", "NUL",
    *(f"COM{i}" for i in range(1, 10)),
    *(f"LPT{i}" for i in range(1, 10)),
}


# ---------------------------------------------------------------------------
# Path validation
# ---------------------------------------------------------------------------


def validate_fs_path(raw: str) -> Path:
    """Validate and resolve an absolute user-supplied filesystem path.

    Rejects empty paths, null bytes, relative paths and explicit ``..`` traversal segments.
    """
    if raw is None:
        raise HTTPException(status_code=400, detail="Path is required")
    if "\x00" in raw:
        raise HTTPException(status_code=400, detail="Invalid path")
    text = raw.strip().strip('"').strip()
    if not text:
        raise HTTPException(status_code=400, detail="Path is required")
    candidate = Path(text)
    if not candidate.is_absolute():
        raise HTTPException(status_code=400, detail="Path must be absolute")
    if any(part == ".." for part in candidate.parts):
        raise HTTPException(status_code=400, detail="Invalid path traversal")
    try:
        return candidate.resolve(strict=False)
    except (OSError, RuntimeError) as exc:
        raise HTTPException(status_code=400, detail=f"Invalid path: {exc}") from exc


def validate_entry_name(raw: str) -> str:
    """Validate a single new file/folder name (no separators or traversal)."""
    if raw is None or "\x00" in raw:
        raise HTTPException(status_code=400, detail="Invalid name")
    name = raw.strip()
    if not name or name in {".", ".."}:
        raise HTTPException(status_code=400, detail="Invalid name")
    if any(sep in name for sep in ("/", "\\")):
        raise HTTPException(status_code=400, detail="Name cannot contain path separators")
    if os.name == "nt":
        if name.endswith((".", " ")):
            raise HTTPException(status_code=400, detail="Name cannot end with a dot or space")
        if any(ch in '<>:"|?*' or ord(ch) < 32 for ch in name):
            raise HTTPException(status_code=400, detail="Name contains invalid characters")
        if name.split(".", 1)[0].upper() in _WIN_RESERVED_NAMES:
            raise HTTPException(status_code=400, detail="Name is reserved by Windows")
    return name


# ---------------------------------------------------------------------------
# Metadata helpers
# ---------------------------------------------------------------------------


def _file_kind(name: str, is_dir: bool) -> str:
    if is_dir:
        return "folder"
    ext = Path(name).suffix.lower()
    if ext in _VIDEO_EXTS:
        return "video"
    if ext in _AUDIO_EXTS:
        return "audio"
    if ext in _IMAGE_EXTS:
        return "image"
    if ext == ".pdf":
        return "pdf"
    if ext in {".md", ".markdown", ".txt"}:
        return "text"
    if ext in _ARCHIVE_EXTS:
        return "archive"
    return "file"


def _is_hidden(name: str, st: os.stat_result | None) -> bool:
    if name.startswith("."):
        return True
    if os.name == "nt" and st is not None:
        attrs = getattr(st, "st_file_attributes", 0)
        if attrs & getattr(stat_mod, "FILE_ATTRIBUTE_HIDDEN", 0x2):
            return True
        if attrs & getattr(stat_mod, "FILE_ATTRIBUTE_SYSTEM", 0x4):
            return True
    return False


def _entry_dict(path: Path, st: os.stat_result | None, is_dir: bool, is_symlink: bool) -> dict[str, Any]:
    name = path.name or str(path)
    ext = "" if is_dir else path.suffix.lower().lstrip(".")
    mime = "inode/directory" if is_dir else (mimetypes.guess_type(name)[0] or "application/octet-stream")
    modified_ms = int(st.st_mtime * 1000) if st is not None else 0
    created_ms = int(getattr(st, "st_birthtime", st.st_ctime if st is not None else 0) * 1000) if st is not None else 0
    readonly = bool(st is not None and not (st.st_mode & stat_mod.S_IWRITE))
    return {
        "id": str(path),
        "path": str(path),
        "name": name,
        "is_dir": bool(is_dir),
        "is_symlink": bool(is_symlink),
        "size": 0 if is_dir or st is None else int(st.st_size),
        "child_count": 0,
        "modified_ms": modified_ms,
        "created_ms": created_ms,
        "ext": ext,
        "kind": _file_kind(name, is_dir),
        "mime": mime,
        "hidden": _is_hidden(name, st),
        "readonly": readonly,
    }


def _notify_index_changed(paths: list[Any]) -> None:
    """Best-effort incremental refresh hook for the optional filename index."""
    try:
        from backend.services import fs_index

        fs_index.notify_paths_changed([str(p) for p in paths if p is not None])
    except Exception:
        pass


def _safe_stat(entry: os.DirEntry) -> os.stat_result | None:
    try:
        return entry.stat(follow_symlinks=False)
    except OSError:
        try:
            return entry.stat(follow_symlinks=True)
        except OSError:
            return None


# ---------------------------------------------------------------------------
# Roots / places
# ---------------------------------------------------------------------------


def _drive_label(path: str) -> str:
    if os.name == "nt":
        try:
            kind = ctypes.windll.kernel32.GetDriveTypeW(path)
            return {
                2: "Removable Disk",
                3: "Local Disk",
                4: "Network Drive",
                5: "Optical Drive",
                6: "RAM Disk",
            }.get(kind, "Drive")
        except Exception:
            return "Drive"
    return "Drive"


def _disk_usage(path: str) -> tuple[int | None, int | None]:
    try:
        usage = shutil.disk_usage(path)
        return int(usage.total), int(usage.free)
    except OSError:
        return None, None


def list_roots() -> dict[str, Any]:
    """Return drives, user folders, workspace folders, and user-pinned roots."""
    roots: list[dict[str, Any]] = []
    seen: set[str] = set()

    def add(entry: dict[str, Any]) -> None:
        key = os.path.normcase(entry["path"])
        if key in seen:
            return
        seen.add(key)
        roots.append(entry)

    # 1. Drives / mount points
    if os.name == "nt":
        for letter in "ABCDEFGHIJKLMNOPQRSTUVWXYZ":
            drive = f"{letter}:\\"
            if os.path.exists(drive):
                total, free = _disk_usage(drive)
                add({
                    "id": f"drive:{letter}",
                    "name": f"{letter}: ({_drive_label(drive)})",
                    "path": drive,
                    "kind": "drive",
                    "total_bytes": total,
                    "free_bytes": free,
                })
    else:
        add({"id": "drive:root", "name": "/", "path": "/", "kind": "drive", **_usage_fields("/")})
        for mount_base in ("/mnt", "/media", "/storage", "/Volumes"):
            base = Path(mount_base)
            if base.is_dir():
                try:
                    for child in sorted(base.iterdir(), key=lambda p: p.name.lower()):
                        if child.is_dir():
                            add({
                                "id": f"mount:{child}",
                                "name": child.name,
                                "path": str(child),
                                "kind": "drive",
                                **_usage_fields(str(child)),
                            })
                except OSError:
                    continue

    # 2. User folders
    home = Path.home()
    for label, folder_name in (
        ("Home", ""),
        ("Desktop", "Desktop"),
        ("Documents", "Documents"),
        ("Downloads", "Downloads"),
        ("Pictures", "Pictures"),
        ("Music", "Music"),
        ("Videos", "Videos"),
    ):
        target = home / folder_name if folder_name else home
        if target.is_dir():
            add({
                "id": f"user:{folder_name.lower() or 'home'}",
                "name": label,
                "path": str(target),
                "kind": "user",
            })

    # 3. FastMojoApp workspace folders (hot-swappable via storage settings)
    for label, root_id, path in (
        ("Workspace", "workspace:root", cfg.WORKSPACE_ROOT),
        ("Vault", "workspace:vault", str(cfg.VAULT_DIR)),
        ("Uploads", "workspace:uploads", str(cfg.UPLOAD_DIR)),
        ("Converted", "workspace:converted", str(cfg.CONVERT_DIR)),
    ):
        if path and Path(path).is_dir():
            add({"id": root_id, "name": label, "path": str(Path(path)), "kind": "workspace"})

    # 4. User-added local media roots
    try:
        from backend.services.storage_db import get_settings

        for raw in get_settings().get("local_media_roots") or []:
            if not isinstance(raw, str) or not raw.strip():
                continue
            p = Path(raw.strip())
            if p.is_dir():
                add({
                    "id": f"pinned:{p}",
                    "name": p.name or str(p),
                    "path": str(p),
                    "kind": "pinned",
                })
    except Exception:
        pass

    # 5. Configured WebDAV NAS shares (`nas://<provider>/`, resolved by cloud.py)
    try:
        from backend.services import cloud

        for share_cfg in cloud.nas_share_configs():
            provider = str(share_cfg.get("provider", ""))
            add({
                "id": f"nas:{provider}",
                "name": str(share_cfg.get("name") or provider),
                "path": f"nas://{provider}/",
                "kind": "nas",
            })
    except Exception:
        pass

    default_path = cfg.WORKSPACE_ROOT if Path(cfg.WORKSPACE_ROOT).is_dir() else str(home)
    return {"roots": roots, "home": str(home), "default_path": default_path}


def _usage_fields(path: str) -> dict[str, Any]:
    total, free = _disk_usage(path)
    return {"total_bytes": total, "free_bytes": free}


def _device_category_roots() -> list[Path]:
    """Standard user folders (and pinned media roots) scanned for device category totals."""
    home = Path.home()
    candidates: list[Path] = []
    for name in ("Pictures", "Videos", "Music", "Documents", "Downloads", "Desktop", "OneDrive"):
        p = home / name
        if p.is_dir():
            candidates.append(p)
    try:
        from backend.services.storage_db import get_settings

        for raw in get_settings().get("local_media_roots") or []:
            if isinstance(raw, str) and raw.strip():
                p = Path(raw.strip())
                if p.is_dir():
                    candidates.append(p)
    except Exception:
        pass
    resolved: list[Path] = []
    for c in candidates:
        try:
            r = c.resolve()
        except OSError:
            continue
        if r not in resolved:
            resolved.append(r)
    # Skip roots nested inside another root to avoid double counting.
    return [r for r in resolved if not any(other != r and other in r.parents for other in resolved)]


def device_category_counts() -> dict[str, Any]:
    """Count photos, videos, audio and documents stored in the device's user folders."""
    totals = {key: {"count": 0, "bytes": 0} for key in ("image", "video", "audio", "document")}
    scanned = 0
    truncated = False
    for root in _device_category_roots():
        stack: list[tuple[Path, int]] = [(root, 0)]
        while stack and not truncated:
            current, depth = stack.pop()
            try:
                with os.scandir(current) as it:
                    entries = list(it)
            except OSError:
                continue
            for entry in entries:
                if scanned >= _DEVICE_SCAN_MAX_FILES:
                    truncated = True
                    break
                name = entry.name
                if name.startswith(".") or name in _DEVICE_SCAN_SKIP_DIRS:
                    continue
                try:
                    if entry.is_symlink():
                        continue
                    if entry.is_dir(follow_symlinks=False):
                        if depth < _DEVICE_SCAN_MAX_DEPTH:
                            stack.append((Path(entry.path), depth + 1))
                        continue
                    if not entry.is_file(follow_symlinks=False):
                        continue
                    scanned += 1
                    ext = os.path.splitext(name)[1].lower()
                    if ext in _VIDEO_EXTS:
                        category = "video"
                    elif ext in _AUDIO_EXTS:
                        category = "audio"
                    elif ext in _IMAGE_EXTS:
                        category = "image"
                    elif ext in _DOCUMENT_EXTS:
                        category = "document"
                    else:
                        continue
                    size = entry.stat(follow_symlinks=False).st_size
                except OSError:
                    continue
                totals[category]["count"] += 1
                totals[category]["bytes"] += int(size)
    return {**totals, "scanned_files": scanned, "truncated": truncated}


# ---------------------------------------------------------------------------
# Listing / stat
# ---------------------------------------------------------------------------


def _sort_entries(entries: list[dict[str, Any]], sort: str, order: str) -> list[dict[str, Any]]:
    reverse = str(order).lower() == "desc"
    key_name = (sort or "name").lower()

    def key_fn(e: dict[str, Any]) -> Any:
        if key_name == "size":
            return e["size"]
        if key_name == "modified":
            return e["modified_ms"]
        if key_name in ("type", "kind"):
            return (e["ext"], e["name"].lower())
        return e["name"].lower()

    folders = sorted((e for e in entries if e["is_dir"]), key=key_fn, reverse=reverse)
    files = sorted((e for e in entries if not e["is_dir"]), key=key_fn, reverse=reverse)
    return folders + files


def list_directory(
    raw_path: str,
    sort: str = "name",
    order: str = "asc",
    show_hidden: bool = False,
    cursor: str | None = None,
    limit: int = DEFAULT_LIST_LIMIT,
) -> dict[str, Any]:
    """List a directory with folders-first sorting and opaque offset pagination."""
    if isinstance(raw_path, str) and raw_path.strip().lower().startswith("nas://"):
        from backend.services import cloud

        return cloud.list_nas_directory(
            raw_path,
            sort=sort,
            order=order,
            show_hidden=show_hidden,
            cursor=cursor,
            limit=limit,
        )
    if isinstance(raw_path, str) and "::" in raw_path:
        from backend.services import fs_archives

        return fs_archives.list_archive(
            raw_path,
            sort=sort,
            order=order,
            show_hidden=show_hidden,
            cursor=cursor,
            limit=limit,
        )
    path = validate_fs_path(raw_path)
    if not path.exists():
        raise HTTPException(status_code=404, detail="Folder not found")
    if not path.is_dir():
        raise HTTPException(status_code=400, detail="Path is not a directory")

    try:
        offset = int(cursor) if cursor not in (None, "") else 0
    except (TypeError, ValueError) as exc:
        raise HTTPException(status_code=400, detail="Invalid cursor") from exc
    if offset < 0:
        raise HTTPException(status_code=400, detail="Invalid cursor")
    limit = max(1, min(int(limit or DEFAULT_LIST_LIMIT), MAX_LIST_LIMIT))

    entries: list[dict[str, Any]] = []
    try:
        with os.scandir(path) as it:
            for de in it:
                st = _safe_stat(de)
                if not show_hidden and _is_hidden(de.name, st):
                    continue
                try:
                    is_dir = de.is_dir(follow_symlinks=True)
                except OSError:
                    is_dir = False
                is_link = False
                try:
                    is_link = de.is_symlink()
                except OSError:
                    pass
                entry = _entry_dict(Path(de.path), st, is_dir, is_link)
                if is_dir:
                    entry["child_count"] = _folder_stats(Path(de.path), recursive=False)[0]
                entries.append(entry)
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except FileNotFoundError as exc:
        raise HTTPException(status_code=404, detail="Folder not found") from exc
    except OSError as exc:
        raise HTTPException(status_code=503, detail=f"Cannot read folder: {exc}") from exc

    sorted_entries = _sort_entries(entries, sort, order)
    total = len(sorted_entries)
    page = sorted_entries[offset: offset + limit]
    next_cursor = str(offset + limit) if offset + limit < total else None
    parent = str(path.parent) if path.parent != path else None
    return {
        "path": str(path),
        "parent": parent,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": (sort or "name").lower(),
        "order": "desc" if str(order).lower() == "desc" else "asc",
    }


def _folder_stats(path: Path, recursive: bool) -> tuple[int, int]:
    """Return ``(child_count, total_size)`` for a directory, bounded and symlink-safe."""
    child_count = 0
    total_size = 0
    seen = 0
    stack: list[Path] = [path]
    while stack and seen < MAX_FOLDER_SIZE_ENTRIES:
        current = stack.pop()
        try:
            with os.scandir(current) as it:
                for de in it:
                    seen += 1
                    if seen >= MAX_FOLDER_SIZE_ENTRIES:
                        break
                    if current == path:
                        child_count += 1
                    if not recursive:
                        continue
                    try:
                        if de.is_symlink():
                            continue
                        if de.is_dir(follow_symlinks=False):
                            stack.append(Path(de.path))
                        else:
                            total_size += de.stat(follow_symlinks=False).st_size
                    except OSError:
                        continue
        except OSError:
            continue
        if not recursive:
            break
    return child_count, total_size


def stat_path(raw_path: str, recursive: bool = False) -> dict[str, Any]:
    """Return metadata for one path plus shallow child count and optional recursive folder size."""
    if isinstance(raw_path, str) and raw_path.strip().lower().startswith("nas://"):
        from backend.services import cloud

        return cloud.stat_nas_path(raw_path, recursive=recursive)
    if isinstance(raw_path, str) and "::" in raw_path:
        from backend.services import fs_archives

        return fs_archives.stat_archive_entry(raw_path, recursive=recursive)
    path = validate_fs_path(raw_path)
    try:
        st = path.stat()
    except FileNotFoundError as exc:
        raise HTTPException(status_code=404, detail="Path not found") from exc
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except OSError as exc:
        raise HTTPException(status_code=503, detail=f"Cannot stat path: {exc}") from exc

    is_dir = path.is_dir()
    entry = _entry_dict(path, st, is_dir, path.is_symlink())
    entry["accessed_ms"] = int(st.st_atime * 1000)
    if is_dir:
        child_count, folder_size = _folder_stats(path, recursive=recursive)
        entry["child_count"] = child_count
        entry["recursive_size"] = bool(recursive)
        if recursive:
            entry["size"] = folder_size
    else:
        entry["child_count"] = 0
        entry["recursive_size"] = False
    return entry


# ---------------------------------------------------------------------------
# Mutations: mkdir / rename / copy / move / delete
# ---------------------------------------------------------------------------


def _push_journal(op: dict[str, Any]) -> dict[str, Any]:
    with _JOURNAL_LOCK:
        _UNDO_STACK.append(op)
        if len(_UNDO_STACK) > JOURNAL_LIMIT:
            del _UNDO_STACK[: len(_UNDO_STACK) - JOURNAL_LIMIT]
        _REDO_STACK.clear()
    return op


def _new_op(kind: str, label: str, **payload: Any) -> dict[str, Any]:
    return {
        "id": uuid.uuid4().hex[:12],
        "kind": kind,
        "label": label,
        "ts": time.time(),
        **payload,
    }


def make_directory(parent_raw: str, name_raw: str) -> dict[str, Any]:
    parent = validate_fs_path(parent_raw)
    name = validate_entry_name(name_raw)
    if not parent.is_dir():
        raise HTTPException(status_code=404, detail="Parent folder not found")
    target = parent / name
    if target.exists() or target.is_symlink():
        raise HTTPException(status_code=409, detail=f"An item named '{name}' already exists")
    try:
        target.mkdir()
        st = target.stat()
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except OSError as exc:
        raise HTTPException(status_code=400, detail=f"Cannot create folder: {exc}") from exc
    _push_journal(_new_op("mkdir", f"New folder {name}", created=[str(target)]))
    _notify_index_changed([target])
    return {**_entry_dict(target, st, True, False), "success": True, **_journal_public()}


def rename_path(raw_path: str, new_name_raw: str) -> dict[str, Any]:
    path = validate_fs_path(raw_path)
    new_name = validate_entry_name(new_name_raw)
    if not path.exists():
        raise HTTPException(status_code=404, detail="Item not found")
    if path.parent == path:
        raise HTTPException(status_code=400, detail="Cannot rename a drive root")
    target = path.parent / new_name
    same_item = os.path.normcase(str(target)) == os.path.normcase(str(path))
    if not same_item and (target.exists() or target.is_symlink()):
        raise HTTPException(status_code=409, detail=f"An item named '{new_name}' already exists")
    if str(target) == str(path):
        return {**_entry_dict(path, path.stat(), path.is_dir(), path.is_symlink()), "success": True, **_journal_public()}
    try:
        os.rename(path, target)
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except OSError as exc:
        raise HTTPException(status_code=400, detail=f"Cannot rename: {exc}") from exc
    _push_journal(_new_op("rename", f"Rename {path.name} to {new_name}", pairs=[[str(path), str(target)]]))
    _notify_index_changed([path, target])
    st = target.stat()
    return {**_entry_dict(target, st, target.is_dir(), target.is_symlink()), "success": True, **_journal_public()}


def _validate_transfer(sources: list[str], dest_raw: str) -> tuple[list[Path], Path, list[tuple[Path, Path]]]:
    if not sources:
        raise HTTPException(status_code=400, detail="No source paths provided")
    dest = validate_fs_path(dest_raw)
    if not dest.is_dir():
        raise HTTPException(status_code=404, detail="Destination folder not found")

    resolved_sources: list[Path] = []
    seen: set[str] = set()
    for raw in sources:
        src = validate_fs_path(raw)
        if not src.exists() and not src.is_symlink():
            raise HTTPException(status_code=404, detail=f"Source not found: {src.name or src}")
        if src.parent == src:
            raise HTTPException(status_code=400, detail="Cannot copy or move a drive root")
        key = os.path.normcase(str(src))
        if key in seen:
            continue
        seen.add(key)
        resolved_sources.append(src)

    pairs: list[tuple[Path, Path]] = []
    for src in resolved_sources:
        if src.is_dir():
            try:
                dest.relative_to(src)
            except ValueError:
                pass
            else:
                raise HTTPException(status_code=400, detail="Cannot copy or move a folder into itself")
        target = dest / src.name
        if target.exists() or target.is_symlink():
            raise HTTPException(status_code=409, detail=f"Destination already exists: {src.name}")
        pairs.append((src, target))
    return resolved_sources, dest, pairs


def _copy_single(src: Path, target: Path) -> None:
    if src.is_dir() and not src.is_symlink():
        shutil.copytree(src, target, symlinks=True)
    else:
        shutil.copy2(src, target, follow_symlinks=False)


def _move_single(src: Path, target: Path) -> None:
    shutil.move(str(src), str(target))


def copy_paths(sources: list[str], dest_raw: str) -> dict[str, Any]:
    """Copy files/folders into ``dest``. Rejects overwrite collisions before touching disk."""
    _, _, pairs = _validate_transfer(sources, dest_raw)
    done: list[list[str]] = []
    try:
        for src, target in pairs:
            _copy_single(src, target)
            done.append([str(src), str(target)])
    except (OSError, shutil.Error) as exc:
        for _, created in done:
            try:
                p = Path(created)
                if p.is_dir() and not p.is_symlink():
                    shutil.rmtree(p, ignore_errors=True)
                else:
                    p.unlink(missing_ok=True)
            except OSError:
                pass
        raise HTTPException(status_code=400, detail=f"Copy failed: {exc}") from exc
    label = f"Copy {len(done)} item{'s' if len(done) != 1 else ''}"
    _push_journal(_new_op("copy", label, pairs=done))
    _notify_index_changed([created for _, created in done])
    return {"success": True, "count": len(done), "pairs": done, **_journal_public()}


def move_paths(sources: list[str], dest_raw: str) -> dict[str, Any]:
    """Move files/folders into ``dest``. Rejects overwrite collisions before touching disk."""
    _, _, pairs = _validate_transfer(sources, dest_raw)
    done: list[list[str]] = []
    try:
        for src, target in pairs:
            _move_single(src, target)
            done.append([str(src), str(target)])
    except (OSError, shutil.Error) as exc:
        for original, moved in done:
            try:
                shutil.move(moved, original)
            except OSError:
                pass
        raise HTTPException(status_code=400, detail=f"Move failed: {exc}") from exc
    label = f"Move {len(done)} item{'s' if len(done) != 1 else ''}"
    _push_journal(_new_op("move", label, pairs=done))
    _notify_index_changed([p for pair in done for p in pair])
    return {"success": True, "count": len(done), "pairs": done, **_journal_public()}


def delete_paths(paths: list[str], trash: bool = True) -> dict[str, Any]:
    """Send items to the OS Recycle Bin (default) or permanently delete them."""
    if not paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    targets: list[Path] = []
    seen: set[str] = set()
    for raw in paths:
        p = validate_fs_path(raw)
        if p.parent == p:
            raise HTTPException(status_code=400, detail="Cannot delete a drive root")
        if not p.exists() and not p.is_symlink():
            raise HTTPException(status_code=404, detail=f"Item not found: {p.name or p}")
        key = os.path.normcase(str(p))
        if key not in seen:
            seen.add(key)
            targets.append(p)

    if trash:
        items = _trash_paths(targets)
        label = f"Delete {len(items)} item{'s' if len(items) != 1 else ''}"
        _push_journal(_new_op("trash", label, items=items))
        _notify_index_changed(targets)
        return {
            "success": True,
            "count": len(items),
            "trashed": True,
            "items": [it["path"] for it in items],
            **_journal_public(),
        }

    try:
        for p in targets:
            if p.is_dir() and not p.is_symlink():
                shutil.rmtree(p)
            else:
                p.unlink()
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except OSError as exc:
        raise HTTPException(status_code=400, detail=f"Delete failed: {exc}") from exc
    _notify_index_changed(targets)
    return {
        "success": True,
        "count": len(targets),
        "trashed": False,
        "items": [str(p) for p in targets],
        **_journal_public(),
    }


# ---------------------------------------------------------------------------
# Trash backends (OS recycle bin + internal fallback)
# ---------------------------------------------------------------------------


class _SHFILEOPSTRUCTW(ctypes.Structure):
    _fields_ = [
        ("hwnd", ctypes.c_void_p),
        ("wFunc", ctypes.c_uint),
        ("pFrom", ctypes.c_wchar_p),
        ("pTo", ctypes.c_wchar_p),
        ("fFlags", ctypes.c_ushort),
        ("fAnyOperationsAborted", ctypes.c_int),
        ("hNameMappings", ctypes.c_void_p),
        ("lpszProgressTitle", ctypes.c_wchar_p),
    ]


def _internal_trash_dir() -> Path:
    override = os.environ.get("FMA_FS_TRASH_DIR", "").strip()
    base = Path(override) if override else (Path(tempfile.gettempdir()) / "fastmojo_fs_trash")
    base.mkdir(parents=True, exist_ok=True)
    return base


def _internal_trash(targets: list[Path]) -> list[dict[str, Any]]:
    trash_dir = _internal_trash_dir()
    items: list[dict[str, Any]] = []
    for p in targets:
        token = uuid.uuid4().hex[:12]
        stored = trash_dir / f"{token}__{p.name}"
        shutil.move(str(p), str(stored))
        items.append({"path": str(p), "backend": "internal", "stored": str(stored)})
    return items


def _freedesktop_trash(targets: list[Path]) -> list[dict[str, Any]]:
    data_home = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local" / "share")
    trash_root = Path(data_home) / "Trash"
    files_dir = trash_root / "files"
    info_dir = trash_root / "info"
    files_dir.mkdir(parents=True, exist_ok=True)
    info_dir.mkdir(parents=True, exist_ok=True)
    items: list[dict[str, Any]] = []
    for p in targets:
        name = p.name or "item"
        candidate = name
        if (files_dir / candidate).exists():
            candidate = f"{p.stem}.{uuid.uuid4().hex[:6]}{p.suffix}"
        dest = files_dir / candidate
        shutil.move(str(p), str(dest))
        info_path = info_dir / f"{candidate}.trashinfo"
        original = str(p).replace("\n", "").replace("\r", "")
        info_path.write_text(
            "[Trash Info]\n"
            f"Path={original}\n"
            f"DeletionDate={_dt.datetime.now().strftime('%Y-%m-%dT%H:%M:%S')}\n",
            encoding="utf-8",
        )
        items.append({
            "path": str(p),
            "backend": "freedesktop",
            "stored": str(dest),
            "info": str(info_path),
        })
    return items


def _windows_recycle_bin(targets: list[Path]) -> list[dict[str, Any]]:
    paths = [str(p) for p in targets]
    for p in paths:
        if len(p) >= 260:
            raise RuntimeError("Path too long for Recycle Bin")
    buf = "\x00".join(paths) + "\x00\x00"
    op = _SHFILEOPSTRUCTW()
    op.hwnd = None
    op.wFunc = 3  # FO_DELETE
    op.pFrom = buf
    op.pTo = None
    op.fFlags = 0x0040 | 0x0010 | 0x0400 | 0x0004  # ALLOWUNDO | NOCONFIRMATION | NOERRORUI | SILENT
    res = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(op))
    if res != 0 or op.fAnyOperationsAborted:
        raise RuntimeError(f"Recycle Bin operation failed (code 0x{res:X})")
    return [{"path": str(p), "backend": "recycle_bin"} for p in targets]


def _trash_paths(targets: list[Path]) -> list[dict[str, Any]]:
    mode = os.environ.get("FMA_FS_TRASH_BACKEND", "").strip().lower()
    if mode == "internal":
        return _internal_trash(targets)
    try:
        if os.name == "nt":
            return _windows_recycle_bin(targets)
        return _freedesktop_trash(targets)
    except Exception as exc:
        if isinstance(exc, (PermissionError, FileNotFoundError)):
            raise HTTPException(status_code=403, detail=f"Trash failed: {exc}") from exc
        # Fall back to the app-managed trash so deletes still stay undoable.
        return _internal_trash(targets)


def _restore_internal(item: dict[str, Any]) -> None:
    stored = Path(item["stored"])
    original = Path(item["path"])
    if not stored.exists() and not stored.is_symlink():
        raise HTTPException(status_code=404, detail=f"Trashed item missing: {original.name}")
    if original.exists() or original.is_symlink():
        raise HTTPException(status_code=409, detail=f"Original location is occupied: {original}")
    original.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(str(stored), str(original))


def _restore_freedesktop(item: dict[str, Any]) -> None:
    stored = Path(item["stored"])
    original = Path(item["path"])
    if not stored.exists() and not stored.is_symlink():
        raise HTTPException(status_code=404, detail=f"Trashed item missing: {original.name}")
    if original.exists() or original.is_symlink():
        raise HTTPException(status_code=409, detail=f"Original location is occupied: {original}")
    original.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(str(stored), str(original))
    try:
        Path(item.get("info", "")).unlink(missing_ok=True)
    except OSError:
        pass


def _windows_recycle_bin_dirs(original_paths: list[str]) -> list[Path]:
    """Return candidate per-user Recycle Bin folders for the drives of ``original_paths``."""
    bases: list[Path] = []
    seen: set[str] = set()
    for raw in original_paths:
        drive = Path(raw).drive or os.environ.get("SystemDrive", "C:")
        base = Path(drive + "\\$Recycle.Bin")
        key = os.path.normcase(str(base))
        if key not in seen:
            seen.add(key)
            bases.append(base)
    dirs: list[Path] = []
    for base in bases:
        if not base.is_dir():
            continue
        dirs.append(base)
        try:
            dirs.extend(p for p in base.iterdir() if p.is_dir())
        except OSError:
            pass
    return dirs


def _parse_recycle_info(info_path: Path) -> tuple[str | None, int]:
    """Parse a Windows ``$I`` metadata file → (original path, deletion FILETIME)."""
    try:
        data = info_path.read_bytes()
    except OSError:
        return None, 0
    if len(data) < 28:
        return None, 0
    version = struct.unpack_from("<Q", data, 0)[0]
    deleted = struct.unpack_from("<Q", data, 16)[0]
    if version >= 2:
        name_len = struct.unpack_from("<I", data, 24)[0]
        if name_len:
            raw = data[28 : 28 + name_len * 2]
            text = raw.decode("utf-16-le", errors="ignore")
            return (text.split("\x00", 1)[0] or None), deleted
        raw = data[28:]
    else:
        raw = data[24 : 24 + 520]
    text = raw.decode("utf-16-le", errors="ignore")
    return (text.split("\x00", 1)[0] or None), deleted


def _restore_windows_recycle_bin(items: list[dict[str, Any]]) -> None:
    """Restore items trashed through the Windows Recycle Bin by moving ``$R`` payloads back."""
    if os.name != "nt":
        raise HTTPException(status_code=400, detail="Recycle Bin restore is only available on Windows")
    wanted = {os.path.normcase(os.path.abspath(it["path"])) for it in items}
    matches: dict[str, tuple[int, Path, str]] = {}
    for bin_dir in _windows_recycle_bin_dirs([it["path"] for it in items]):
        try:
            infos = list(bin_dir.glob("$I*"))
        except OSError:
            continue
        for info in infos:
            original, deleted = _parse_recycle_info(info)
            if not original:
                continue
            key = os.path.normcase(os.path.abspath(original))
            if key not in wanted:
                continue
            prev = matches.get(key)
            if prev is None or deleted >= prev[0]:
                matches[key] = (deleted, info, original)
    missing = wanted - matches.keys()
    if missing:
        raise HTTPException(status_code=409, detail="Could not find item(s) in the Recycle Bin")
    # Validate every pair before touching disk so a multi-item restore is all-or-nothing.
    payloads: dict[str, tuple[Path, Path, Path]] = {}
    for key, (_, info, original) in matches.items():
        payload = info.parent / ("$R" + info.name[2:])
        if not payload.exists() and not payload.is_symlink():
            raise HTTPException(
                status_code=409, detail=f"Recycle Bin data missing for {Path(original).name}"
            )
        if os.path.exists(original) or os.path.islink(original):
            raise HTTPException(status_code=409, detail=f"Original location is occupied: {original}")
        payloads[key] = (payload, Path(original), info)
    for payload, original, info in payloads.values():
        original.parent.mkdir(parents=True, exist_ok=True)
        try:
            shutil.move(str(payload), str(original))
        except OSError as exc:
            raise HTTPException(
                status_code=409, detail=f"Could not restore {original.name} from the Recycle Bin: {exc}"
            ) from exc
        try:
            info.unlink()
        except OSError:
            pass


def _restore_trash_items(items: list[dict[str, Any]]) -> None:
    if not items:
        return
    backend = items[0].get("backend", "internal")
    if backend == "internal":
        for it in items:
            _restore_internal(it)
    elif backend == "freedesktop":
        for it in items:
            _restore_freedesktop(it)
    else:
        _restore_windows_recycle_bin(items)


# ---------------------------------------------------------------------------
# Undo / Redo journal
# ---------------------------------------------------------------------------

_JOURNAL_LOCK = threading.Lock()
_UNDO_STACK: list[dict[str, Any]] = []
_REDO_STACK: list[dict[str, Any]] = []


def _journal_public() -> dict[str, Any]:
    with _JOURNAL_LOCK:
        undo_top = _UNDO_STACK[-1]["label"] if _UNDO_STACK else None
        redo_top = _REDO_STACK[-1]["label"] if _REDO_STACK else None
        return {
            "can_undo": bool(_UNDO_STACK),
            "can_redo": bool(_REDO_STACK),
            "undo_count": len(_UNDO_STACK),
            "redo_count": len(_REDO_STACK),
            "undo_label": undo_top,
            "redo_label": redo_top,
        }


def journal_state() -> dict[str, Any]:
    return _journal_public()


def reset_journal() -> None:
    """Test helper: clear undo/redo stacks."""
    with _JOURNAL_LOCK:
        _UNDO_STACK.clear()
        _REDO_STACK.clear()


def _move_pairs_checked(moves: list[tuple[Path, Path]], verb: str) -> None:
    """Move every ``(src, dst)`` pair, tolerating swaps/cycles via a two-phase rename."""
    if not moves:
        return
    src_keys = {os.path.normcase(str(src)) for src, _ in moves}
    for src, dst in moves:
        if not src.exists() and not src.is_symlink():
            raise HTTPException(status_code=409, detail=f"Cannot {verb}: missing {src.name}")
        if (dst.exists() or dst.is_symlink()) and os.path.normcase(str(dst)) not in src_keys:
            raise HTTPException(status_code=409, detail=f"Cannot {verb}: destination exists {dst.name}")
    if len(moves) == 1:
        src, dst = moves[0]
        dst.parent.mkdir(parents=True, exist_ok=True)
        try:
            shutil.move(str(src), str(dst))
        except OSError as exc:
            raise HTTPException(status_code=409, detail=f"Cannot {verb}: {exc}") from exc
        return
    temps: list[tuple[Path, Path, Path]] = []
    try:
        for src, dst in moves:
            tmp = src.parent / f".fma_tmp_{uuid.uuid4().hex}"
            shutil.move(str(src), str(tmp))
            temps.append((tmp, src, dst))
        for tmp, _src, dst in temps:
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(tmp), str(dst))
    except OSError as exc:
        for tmp, src, _dst in temps:
            if tmp.exists() or tmp.is_symlink():
                try:
                    if not src.exists() and not src.is_symlink():
                        shutil.move(str(tmp), str(src))
                except OSError:
                    pass
        raise HTTPException(status_code=409, detail=f"Cannot {verb}: {exc}") from exc


def _apply_op(op: dict[str, Any], reverse: bool) -> dict[str, Any]:
    """Execute one journal operation in reverse (undo) or forward (redo) direction."""
    kind = op["kind"]
    if kind in ("rename", "move"):
        pairs = op.get("pairs") or []
        if reverse:
            _move_pairs_checked([(Path(moved), Path(original)) for original, moved in pairs], "undo")
        else:
            _move_pairs_checked([(Path(original), Path(moved)) for original, moved in pairs], "redo")
    elif kind == "copy":
        pairs = op.get("pairs") or []
        if reverse:
            # Undo copy: send created copies to trash (recoverable), keeping originals untouched.
            existing = [Path(dst) for _, dst in pairs if Path(dst).exists() or Path(dst).is_symlink()]
            if existing:
                op["undo_trash"] = _trash_paths(existing)
        else:
            undo_trash = op.get("undo_trash")
            if undo_trash:
                # Restoring the copies trashed during undo puts them back in place.
                _restore_trash_items(undo_trash)
                op.pop("undo_trash", None)
            else:
                for src_s, dst_s in pairs:
                    src, dst = Path(src_s), Path(dst_s)
                    if not src.exists() and not src.is_symlink():
                        raise HTTPException(status_code=409, detail=f"Cannot redo: source missing {src.name}")
                    if dst.exists() or dst.is_symlink():
                        raise HTTPException(status_code=409, detail=f"Cannot redo: destination exists {dst.name}")
                    _copy_single(src, dst)
    elif kind == "archive":
        archive = Path(op["archive"])
        if reverse:
            if archive.exists() or archive.is_symlink():
                op["undo_trash"] = _trash_paths([archive])
            else:
                raise HTTPException(status_code=409, detail=f"Cannot undo: archive missing {archive.name}")
        else:
            undo_trash = op.get("undo_trash")
            if undo_trash:
                _restore_trash_items(undo_trash)
                op.pop("undo_trash", None)
            else:
                for src_s in op.get("sources") or []:
                    if not Path(src_s).exists() and not Path(src_s).is_symlink():
                        raise HTTPException(status_code=409, detail=f"Cannot redo: source missing {Path(src_s).name}")
                if archive.exists() or archive.is_symlink():
                    raise HTTPException(status_code=409, detail=f"Cannot redo: destination exists {archive.name}")
                _write_zip_archive([Path(s) for s in op.get("sources") or []], archive)
    elif kind == "mkdir":
        for created in op.get("created") or []:
            p = Path(created)
            if reverse:
                if not p.exists():
                    continue
                if any(p.iterdir()):
                    raise HTTPException(status_code=409, detail=f"Cannot undo: folder '{p.name}' is not empty")
                p.rmdir()
            else:
                p.mkdir(parents=True, exist_ok=False)
    elif kind == "trash":
        items = op.get("items") or []
        if reverse:
            _restore_trash_items(items)
        else:
            existing = [Path(it["path"]) for it in items if Path(it["path"]).exists() or Path(it["path"]).is_symlink()]
            if len(existing) != len(items):
                raise HTTPException(status_code=409, detail="Cannot redo delete: an item is missing")
            op["items"] = _trash_paths(existing)
    else:
        raise HTTPException(status_code=400, detail=f"Unsupported undo operation: {kind}")
    return op


def undo_last() -> dict[str, Any]:
    with _JOURNAL_LOCK:
        if not _UNDO_STACK:
            raise HTTPException(status_code=409, detail="Nothing to undo")
        op = _UNDO_STACK.pop()
    try:
        _apply_op(op, reverse=True)
    except HTTPException:
        with _JOURNAL_LOCK:
            _UNDO_STACK.append(op)
        raise
    except Exception as exc:
        with _JOURNAL_LOCK:
            _UNDO_STACK.append(op)
        raise HTTPException(status_code=409, detail=f"Undo failed: {exc}") from exc
    with _JOURNAL_LOCK:
        _REDO_STACK.append(op)
    _notify_index_changed(_op_index_paths(op))
    return {"success": True, "action": op["kind"], "label": op["label"], **_journal_public()}


def _op_index_paths(op: dict[str, Any]) -> list[str]:
    out: list[str] = []
    for pair in op.get("pairs") or []:
        if isinstance(pair, (list, tuple)):
            out.extend(str(p) for p in pair if p)
    for key in ("created", "sources"):
        for p in op.get(key) or []:
            out.append(str(p))
    for item in op.get("items") or []:
        if isinstance(item, dict) and item.get("path"):
            out.append(str(item["path"]))
        elif isinstance(item, str):
            out.append(item)
    if op.get("archive"):
        out.append(str(op["archive"]))
    return out


def redo_last() -> dict[str, Any]:
    with _JOURNAL_LOCK:
        if not _REDO_STACK:
            raise HTTPException(status_code=409, detail="Nothing to redo")
        op = _REDO_STACK.pop()
    try:
        _apply_op(op, reverse=False)
    except HTTPException:
        with _JOURNAL_LOCK:
            _REDO_STACK.append(op)
        raise
    except Exception as exc:
        with _JOURNAL_LOCK:
            _REDO_STACK.append(op)
        raise HTTPException(status_code=409, detail=f"Redo failed: {exc}") from exc
    with _JOURNAL_LOCK:
        _UNDO_STACK.append(op)
    _notify_index_changed(_op_index_paths(op))
    return {"success": True, "action": op["kind"], "label": op["label"], **_journal_public()}


# ---------------------------------------------------------------------------
# Raw streaming & text preview (Quick Look)
# ---------------------------------------------------------------------------


def build_raw_file_response(raw_path: str, request: Request) -> StreamingResponse | FileResponse:
    """Stream any local file with HTTP byte-range support (local-only endpoint)."""
    if isinstance(raw_path, str) and raw_path.strip().lower().startswith("nas://"):
        from backend.services import cloud

        return cloud.nas_raw_response(raw_path, request)
    if isinstance(raw_path, str) and "::" in raw_path:
        from backend.services import fs_archives

        data, media_type = fs_archives.read_archive_entry_bytes(raw_path)
        total = len(data)
        headers = {"Accept-Ranges": "bytes", "X-Content-Type-Options": "nosniff"}
        range_header = request.headers.get("range", "")
        if range_header.lower().startswith("bytes=") and total > 0:
            spec = range_header.split("=", 1)[1].split(",", 1)[0].strip()
            start_s, _, end_s = spec.partition("-")
            try:
                if start_s:
                    start = int(start_s)
                    end = int(end_s) if end_s else total - 1
                else:
                    suffix = int(end_s)
                    start = max(0, total - suffix)
                    end = total - 1
            except ValueError:
                start, end = 0, total - 1
            if start < 0 or start >= total or end < start:
                return Response(
                    status_code=416,
                    headers={**headers, "Content-Range": f"bytes */{total}"},
                )
            end = min(end, total - 1)
            chunk = data[start: end + 1]
            headers.update({
                "Content-Range": f"bytes {start}-{end}/{total}",
                "Content-Length": str(len(chunk)),
            })
            return Response(content=chunk, status_code=206, media_type=media_type, headers=headers)
        headers["Content-Length"] = str(total)
        return Response(content=data, media_type=media_type, headers=headers)
    path = validate_fs_path(raw_path)
    if not path.exists():
        raise HTTPException(status_code=404, detail="File not found")
    if not path.is_file():
        raise HTTPException(status_code=400, detail="Path is not a file")
    media_type = mimetypes.guess_type(str(path))[0] or "application/octet-stream"
    if media_type.startswith("text/") or media_type in ("application/json", "application/javascript"):
        media_type = f"{media_type}; charset=utf-8"
    resp = _serve_file_with_ranges(path, media_type, request)
    resp.headers["X-Content-Type-Options"] = "nosniff"
    return resp


def _thumbnail_cache_key(path: Path, st: os.stat_result, size: int) -> str:
    raw = f"{THUMB_VERSION}|{str(path).lower()}|{st.st_size}|{st.st_mtime_ns}|{size}".encode("utf-8", "replace")
    return hashlib.sha256(raw).hexdigest()


def _render_image_thumbnail(path: Path, size: int) -> bytes:
    try:
        from PIL import Image, ImageOps
    except ImportError as exc:  # pragma: no cover - Pillow is bundled in production
        raise HTTPException(status_code=503, detail="Image thumbnails require Pillow") from exc
    try:
        with Image.open(path) as opened:
            img = ImageOps.exif_transpose(opened)
            if img.mode in ("RGBA", "LA") or (img.mode == "P" and "transparency" in img.info):
                rgba = img.convert("RGBA")
                bg = Image.new("RGB", rgba.size, (24, 27, 35))
                bg.paste(rgba, mask=rgba.split()[-1])
                img = bg
            else:
                img = img.convert("RGB")
            img.thumbnail((size, size), Image.Resampling.LANCZOS)
            buf = io.BytesIO()
            img.save(buf, format="JPEG", quality=82, optimize=True)
            return buf.getvalue()
    except HTTPException:
        raise
    except Exception as exc:
        raise HTTPException(status_code=415, detail="Could not decode image thumbnail") from exc


def _render_video_thumbnail(path: Path, size: int) -> bytes:
    ffmpeg_bin = find_bundled_binary("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="Video thumbnails require ffmpeg")
    vf = f"scale={size}:{size}:force_original_aspect_ratio=decrease"
    base_args = [
        ffmpeg_bin,
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        str(path),
        "-frames:v",
        "1",
        "-vf",
        vf,
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "pipe:1",
    ]
    attempts = []
    try:
        large = path.stat().st_size > 64 * 1024
    except OSError:
        large = False
    if large:
        attempts.append(
            [ffmpeg_bin, "-hide_banner", "-loglevel", "error", "-ss", "0.5", *base_args[1:]]
        )
    attempts.append(base_args)
    for cmd in attempts:
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                timeout=FFMPEG_THUMB_TIMEOUT_SEC,
                check=False,
                **hidden_subprocess_kwargs(),
            )
        except (OSError, subprocess.TimeoutExpired):
            continue
        if proc.returncode == 0 and len(proc.stdout) > 32:
            return proc.stdout
    raise HTTPException(status_code=415, detail="Could not extract video poster frame")


def build_thumbnail_response(raw_path: str, size: int = THUMB_DEFAULT_SIZE) -> Response:
    """Return a disk-cached JPEG thumbnail for an image, video, or document file.

    Cache entries are keyed by path, size, mtime and byte length so edits automatically
    invalidate stale thumbnails without any watcher or cleanup daemon.
    """
    path = validate_fs_path(raw_path)
    try:
        st = path.stat()
    except FileNotFoundError as exc:
        raise HTTPException(status_code=404, detail="File not found") from exc
    except OSError as exc:
        raise HTTPException(status_code=400, detail="Cannot read file metadata") from exc
    if not stat_mod.S_ISREG(st.st_mode):
        raise HTTPException(status_code=400, detail="Thumbnails are only available for files")
    size = max(THUMB_MIN_SIZE, min(THUMB_MAX_SIZE, int(size)))
    ext = path.suffix.lower()
    if ext not in _IMAGE_EXTS and ext not in _VIDEO_EXTS and ext not in _DOCUMENT_THUMB_EXTS:
        raise HTTPException(status_code=415, detail="No thumbnail available for this file type")
    cache_dir = thumb_cache_dir()
    cache_dir.mkdir(parents=True, exist_ok=True)
    key = _thumbnail_cache_key(path, st, size)
    cache_path = cache_dir / f"{key}.jpg"
    if cache_path.is_file():
        try:
            data = cache_path.read_bytes()
            if len(data) > 32:
                return Response(
                    content=data,
                    media_type="image/jpeg",
                    headers={"Cache-Control": "private, max-age=3600", "X-Thumb-Cache": "hit"},
                )
        except OSError:
            pass
    if ext in _VIDEO_EXTS:
        data = _render_video_thumbnail(path, size)
    elif ext in _IMAGE_EXTS:
        data = _render_image_thumbnail(path, size)
    elif ext in _DOCUMENT_THUMB_EXTS:
        data = _render_document_thumbnail(path, size)
    else:
        raise HTTPException(status_code=415, detail="No thumbnail available for this file type")
    tmp = cache_dir / f"{key}.{os.getpid()}.{threading.get_ident()}.tmp"
    try:
        tmp.write_bytes(data)
        os.replace(tmp, cache_path)
    except OSError:
        try:
            tmp.unlink(missing_ok=True)
        except OSError:
            pass
    return Response(
        content=data,
        media_type="image/jpeg",
        headers={"Cache-Control": "private, max-age=3600", "X-Thumb-Cache": "miss"},
    )


def _render_text_thumbnail(path: Path, size: int) -> bytes:
    """Render .txt/.md/.rtf content to a JPEG thumbnail using Pillow."""
    try:
        from PIL import Image, ImageDraw, ImageFont
    except ImportError as exc:
        raise HTTPException(status_code=503, detail="Document thumbnails require Pillow") from exc
    try:
        raw = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        raw = ""
    lines = raw.splitlines()[:12]
    if not lines:
        lines = ["(empty)"]
    # Estimate font size from thumbnail size.
    font_size = max(10, size // 10)
    try:
        font = ImageFont.truetype("consola.ttf", font_size)
    except OSError:
        try:
            font = ImageFont.truetype("cour.ttf", font_size)
        except OSError:
            font = ImageFont.load_default()
    # Measure text.
    dummy = Image.new("RGB", (1, 1))
    draw = ImageDraw.Draw(dummy)
    max_w = max(draw.textlength(line, font=font) for line in lines)
    line_h = font.getbbox("Ay")[3] - font.getbbox("Ay")[1]
    pad = 20
    img_w = int(max_w) + pad * 2
    img_h = len(lines) * line_h + pad * 2 + 40
    img = Image.new("RGB", (img_w, img_h), (24, 27, 35))
    draw = ImageDraw.Draw(img)
    draw.rectangle([pad, pad, pad + 60, pad + 60], fill=(100, 116, 139))
    draw.text((pad + 16, pad + 16), "TXT", fill=(255, 255, 255), font=font)
    y = pad + 80
    for line in lines:
        draw.text((pad * 2 + 10, y), line[:80], fill=(229, 231, 235), font=font)
        y += line_h + 4
    img.thumbnail((size, size), Image.Resampling.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, format="JPEG", quality=82, optimize=True)
    return buf.getvalue()


def _render_document_thumbnail(path: Path, size: int) -> bytes:
    """Render page 1 of .docx/.pptx/.txt/.md/.rtf to a JPEG thumbnail."""
    ext = path.suffix.lower()
    # Plain text / Markdown / RTF → render directly with Pillow.
    if ext in {".txt", ".md", ".markdown", ".rtf"}:
        return _render_text_thumbnail(path, size)
    # DOCX / PPTX → convert to PDF via existing converter, then render page 1.
    if ext in {".docx", ".pptx"}:
        try:
            from backend.services import converter
        except ImportError as exc:
            raise HTTPException(status_code=503, detail="Converter service unavailable") from exc
        try:
            import pymupdf
        except ImportError as exc:
            raise HTTPException(status_code=503, detail="Document thumbnails require PyMuPDF") from exc
        pdf_bytes = path.read_bytes()
        tmp_pdf = Path(tempfile.gettempdir()) / f"fma_thumb_{uuid.uuid4().hex}.pdf"
        try:
            if ext == ".docx":
                converter.convert_docx_to_pdf(pdf_bytes, str(tmp_pdf))
            else:
                converter.convert_pptx_to_pdf(pdf_bytes, str(tmp_pdf))
            doc = pymupdf.open(str(tmp_pdf))
            try:
                page = doc.load_page(0)
                pix = page.get_pixmap(matrix=pymupdf.Matrix(1.0, 1.0), alpha=False)
                img_bytes = pix.tobytes("jpeg")
                # Re-encode to target size via Pillow.
                from PIL import Image
                img = Image.open(io.BytesIO(img_bytes))
                img.thumbnail((size, size), Image.Resampling.LANCZOS)
                buf = io.BytesIO()
                img.save(buf, format="JPEG", quality=82, optimize=True)
                return buf.getvalue()
            finally:
                doc.close()
        finally:
            try:
                tmp_pdf.unlink(missing_ok=True)
            except OSError:
                pass
    raise HTTPException(status_code=415, detail="No thumbnail available for this file type")


def read_text_preview(raw_path: str, max_bytes: int = MAX_TEXT_PREVIEW_BYTES) -> dict[str, Any]:
    """Return a bounded UTF-8 text preview for Markdown/code/plain-text Quick Look."""
    if isinstance(raw_path, str) and raw_path.strip().lower().startswith("nas://"):
        from backend.services import cloud

        return cloud.nas_text_preview(raw_path, max_bytes=max_bytes)
    if isinstance(raw_path, str) and "::" in raw_path:
        from backend.services import fs_archives

        data, mime = fs_archives.read_archive_entry_bytes(raw_path, max_bytes=max(1024, min(int(max_bytes or MAX_TEXT_PREVIEW_BYTES), 2_000_000)))
        max_bytes = max(1024, min(int(max_bytes or MAX_TEXT_PREVIEW_BYTES), 2_000_000))
        head = data[:max_bytes]
        binary = b"\x00" in head[:4096]
        content = "" if binary else head.decode("utf-8", errors="replace").lstrip("\ufeff")
        inner_name = raw_path.split("::", 1)[1].rstrip("/").rsplit("/", 1)[-1]
        return {
            "path": raw_path,
            "name": inner_name,
            "size": len(data),
            "truncated": len(data) >= max_bytes,
            "binary": binary,
            "content": content,
            "mime": mime,
        }
    path = validate_fs_path(raw_path)
    if not path.exists():
        raise HTTPException(status_code=404, detail="File not found")
    if not path.is_file():
        raise HTTPException(status_code=400, detail="Path is not a file")
    max_bytes = max(1024, min(int(max_bytes or MAX_TEXT_PREVIEW_BYTES), 2_000_000))
    size = path.stat().st_size
    try:
        with open(path, "rb") as fh:
            head = fh.read(max_bytes)
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except OSError as exc:
        raise HTTPException(status_code=503, detail=f"Cannot read file: {exc}") from exc
    truncated = size > len(head)
    if len(head) > max_bytes:
        head = head[:max_bytes]
    binary = b"\x00" in head[:4096]
    content = "" if binary else head.decode("utf-8", errors="replace").lstrip("\ufeff")
    mime = mimetypes.guess_type(str(path))[0] or "text/plain"
    return {
        "path": str(path),
        "name": path.name,
        "size": size,
        "truncated": truncated,
        "binary": binary,
        "content": content,
        "mime": mime,
    }


# ---------------------------------------------------------------------------
# Batch rename (Phase B)
# ---------------------------------------------------------------------------

_N_INDEX_RE = re.compile(r"\{n(?::0?(\d+))?\}")


def _split_name_ext(name: str, is_dir: bool) -> tuple[str, str]:
    """Split a file name into ``(stem, ext_without_dot)``; folders keep their full name."""
    if is_dir or (name.startswith(".") and name.count(".") == 1):
        return name, ""
    stem, suffix = os.path.splitext(name)
    return stem, suffix[1:] if suffix.startswith(".") else suffix


def _apply_case(text: str, case: str) -> str:
    if case == "lower":
        return text.lower()
    if case == "upper":
        return text.upper()
    if case == "title":
        return re.sub(r"[A-Za-z0-9]+", lambda m: m.group(0)[:1].upper() + m.group(0)[1:].lower(), text)
    return text


def _render_rename_template(
    pattern: str, stem: str, ext: str, is_dir: bool, index: int, date_str: str
) -> str:
    out = pattern.replace("{name}", stem).replace("{ext}", ext).replace("{date}", date_str)

    def _num(match: re.Match[str]) -> str:
        width = int(match.group(1)) if match.group(1) else 0
        text = str(index)
        return text.zfill(width) if width else text

    out = _N_INDEX_RE.sub(_num, out)
    if "{ext}" not in pattern and not is_dir and ext:
        out = f"{out}.{ext}"
    return out


def batch_rename(
    paths: list[str],
    pattern: str = "{name}",
    find: str = "",
    replace: str = "",
    use_regex: bool = False,
    case: str = "none",
    start: int = 1,
    step: int = 1,
    dry_run: bool = True,
    date: str | None = None,
) -> dict[str, Any]:
    """Preview or apply a batch rename with templates, find/replace, regex and case transforms."""
    if not paths:
        raise HTTPException(status_code=400, detail="No items provided")
    case = (case or "none").lower()
    if case not in ("none", "lower", "upper", "title"):
        raise HTTPException(status_code=400, detail="Invalid case transform")
    template = (pattern or "").strip() or "{name}"
    date_str = (date or "").strip() or _dt.date.today().isoformat()
    compiled: re.Pattern[str] | None = None
    if use_regex and find:
        try:
            compiled = re.compile(find)
        except re.error as exc:
            raise HTTPException(status_code=400, detail=f"Invalid regex: {exc}") from exc

    items: list[dict[str, Any]] = []
    seen_sources: set[str] = set()
    sources: list[Path] = []
    for raw in paths:
        p = validate_fs_path(raw)
        if not p.exists() and not p.is_symlink():
            raise HTTPException(status_code=404, detail=f"Item not found: {p.name or p}")
        if p.parent == p:
            raise HTTPException(status_code=400, detail="Cannot rename a drive root")
        key = os.path.normcase(str(p))
        if key in seen_sources:
            continue
        seen_sources.add(key)
        sources.append(p)

    for idx, src in enumerate(sources):
        is_dir = src.is_dir()
        old_name = src.name
        stem, ext = _split_name_ext(old_name, is_dir)
        index = start + idx * step
        candidate = _render_rename_template(template, stem, ext, is_dir, index, date_str)
        if find:
            if compiled is not None:
                candidate = compiled.sub(replace, candidate)
            else:
                candidate = candidate.replace(find, replace)
        candidate = _apply_case(candidate, case)
        error: str | None = None
        try:
            new_name = validate_entry_name(candidate)
        except HTTPException as exc:
            new_name = candidate
            error = str(exc.detail)
        items.append({
            "path": str(src),
            "parent": str(src.parent),
            "old_name": old_name,
            "new_name": new_name,
            "new_path": str(src.parent / new_name),
            "is_dir": is_dir,
            "changed": new_name != old_name,
            "error": error,
        })

    # Collision detection: duplicates inside the batch (all rows flagged) and items not being renamed.
    by_parent_new: dict[tuple[str, str], list[dict[str, Any]]] = {}
    for item in items:
        if item["error"] or not item["changed"]:
            continue
        parent_key = os.path.normcase(item["parent"])
        new_key = (parent_key, os.path.normcase(item["new_name"]))
        by_parent_new.setdefault(new_key, []).append(item)
    for group in by_parent_new.values():
        if len(group) > 1:
            for item in group:
                item["error"] = f"Duplicate new name '{item['new_name']}'"
    for item in items:
        if item["error"] or not item["changed"]:
            continue
        target = Path(item["new_path"])
        target_key = os.path.normcase(str(target))
        if target_key not in seen_sources and (target.exists() or target.is_symlink()):
            item["error"] = f"Destination already exists: {item['new_name']}"

    changed_count = sum(1 for it in items if it["changed"] and not it["error"])
    error_count = sum(1 for it in items if it["error"])
    preview = {
        "dry_run": bool(dry_run),
        "pattern": template,
        "date": date_str,
        "items": items,
        "changed_count": changed_count,
        "error_count": error_count,
        "can_apply": error_count == 0 and changed_count > 0,
    }
    if dry_run:
        return preview

    if error_count:
        first = next(it for it in items if it["error"])
        detail = f"{first['old_name']}: {first['error']}"
        status = 409 if "exists" in first["error"] or "Duplicate" in first["error"] else 400
        raise HTTPException(status_code=status, detail=detail)
    if changed_count == 0:
        return {**preview, "success": True, "renamed": 0, **_journal_public()}

    moves = [
        (Path(it["path"]), Path(it["new_path"]))
        for it in items
        if it["changed"] and not it["error"]
    ]
    _move_pairs_checked(moves, "rename")
    label = f"Batch rename {len(moves)} item{'s' if len(moves) != 1 else ''}"
    _push_journal(_new_op("rename", label, pairs=[[str(a), str(b)] for a, b in moves]))
    _notify_index_changed([p for pair in moves for p in pair])
    return {
        **preview,
        "dry_run": False,
        "success": True,
        "renamed": len(moves),
        **_journal_public(),
    }


# ---------------------------------------------------------------------------
# ZIP archive creation (File Shelf)
# ---------------------------------------------------------------------------


def _unique_arcname(arcname: str, used: set[str]) -> str:
    if arcname.lower() not in used:
        used.add(arcname.lower())
        return arcname
    p = Path(arcname)
    parent = "" if str(p.parent) in ("", ".") else str(p.parent).replace("\\", "/")
    stem, suffix = p.stem, p.suffix
    idx = 2
    while True:
        cand_name = f"{stem} ({idx}){suffix}"
        cand = f"{parent}/{cand_name}" if parent else cand_name
        if cand.lower() not in used:
            used.add(cand.lower())
            return cand
        idx += 1


def _write_zip_archive(sources: list[Path], target: Path) -> int:
    """Write ``sources`` into a ZIP at ``target`` atomically; returns the number of entries."""
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".fma_zip_", suffix=".tmp")
    os.close(fd)
    tmp_path = Path(tmp_name)
    used: set[str] = set()
    entries = 0
    target_key = os.path.normcase(os.path.abspath(str(target)))
    try:
        with zipfile.ZipFile(tmp_path, "w", zipfile.ZIP_DEFLATED) as zf:
            for src in sources:
                if src.is_dir() and not src.is_symlink():
                    for root, dirs, files in os.walk(src):
                        rel = os.path.relpath(root, src)
                        arc_dir = src.name if rel == "." else f"{src.name}/{rel.replace(os.sep, '/')}"
                        if not dirs and not files:
                            zf.writestr(_unique_arcname(arc_dir.rstrip("/") + "/", used), b"")
                            entries += 1
                            continue
                        for fname in files:
                            fpath = Path(root) / fname
                            if os.path.normcase(os.path.abspath(str(fpath))) == target_key:
                                continue
                            arc = f"{arc_dir}/{fname}" if rel != "." else f"{src.name}/{fname}"
                            zf.write(fpath, _unique_arcname(arc, used))
                            entries += 1
                else:
                    zf.write(src, _unique_arcname(src.name, used))
                    entries += 1
        os.replace(tmp_path, target)
    except Exception:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise
    return entries


def create_zip_archive(paths: list[str], dest_raw: str, name: str = "") -> dict[str, Any]:
    """Create a ZIP archive of ``paths`` inside ``dest_raw`` and journal it for undo/redo."""
    if not paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    dest = validate_fs_path(dest_raw)
    if not dest.is_dir():
        raise HTTPException(status_code=404, detail="Destination folder not found")
    sources: list[Path] = []
    seen: set[str] = set()
    for raw in paths:
        src = validate_fs_path(raw)
        if not src.exists() and not src.is_symlink():
            raise HTTPException(status_code=404, detail=f"Source not found: {src.name or src}")
        if src.parent == src:
            raise HTTPException(status_code=400, detail="Cannot archive a drive root")
        key = os.path.normcase(str(src))
        if key in seen:
            continue
        seen.add(key)
        sources.append(src)

    explicit_name = (name or "").strip()
    if explicit_name:
        archive_name = explicit_name if explicit_name.lower().endswith(".zip") else f"{explicit_name}.zip"
        archive_name = validate_entry_name(archive_name)
        target = dest / archive_name
        if target.exists() or target.is_symlink():
            raise HTTPException(status_code=409, detail=f"Destination already exists: {archive_name}")
    else:
        stamp = _dt.datetime.now().strftime("%Y%m%d-%H%M%S")
        archive_name = f"Archive {stamp}.zip"
        target = dest / archive_name
        idx = 2
        while target.exists() or target.is_symlink():
            archive_name = f"Archive {stamp} ({idx}).zip"
            target = dest / archive_name
            idx += 1
    try:
        entries = _write_zip_archive(sources, target)
    except (OSError, zipfile.BadZipFile, ValueError) as exc:
        raise HTTPException(status_code=400, detail=f"Could not create archive: {exc}") from exc
    label = f"Create archive {archive_name}"
    _push_journal(_new_op("archive", label, archive=str(target), sources=[str(s) for s in sources]))
    _notify_index_changed([target])
    return {
        "success": True,
        "archive": str(target),
        "name": archive_name,
        "entries": entries,
        "size": target.stat().st_size,
        **_journal_public(),
    }


# ---------------------------------------------------------------------------
# File Shelf helpers: convert, stage to uploads for Wi-Fi transfer
# ---------------------------------------------------------------------------


def convert_shelf_paths(paths: list[str], target_format: str | None = None) -> dict[str, Any]:
    """Convert shelf files server-side using the existing Converter pipeline."""
    if not paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    from backend.services import converter

    results: list[dict[str, Any]] = []
    for raw in paths:
        p = validate_fs_path(raw)
        if not p.exists():
            results.append({"source": str(p), "name": p.name, "success": False, "error": "File not found"})
            continue
        if not p.is_file():
            results.append({"source": str(p), "name": p.name, "success": False, "error": "Only files can be converted"})
            continue
        try:
            data = p.read_bytes()
        except OSError as exc:
            results.append({"source": str(p), "name": p.name, "success": False, "error": str(exc)})
            continue
        try:
            res = converter.convert_uploaded_document(p.name, data, target_format=target_format)
        except Exception as exc:  # converter normally returns structured errors
            res = {"success": False, "error": str(exc)}
        results.append({"source": str(p), "name": p.name, **res})
    converted = sum(1 for r in results if r.get("success"))
    return {
        "success": converted > 0 and converted == len(results),
        "converted": converted,
        "failed": len(results) - converted,
        "results": results,
    }


def stage_paths_to_uploads(paths: list[str]) -> list[str]:
    """Copy shelf files into the uploads directory and return their stored names for transfer."""
    if not paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    if len(paths) > 25:
        raise HTTPException(status_code=400, detail="Transfer supports up to 25 files at a time")
    uploads = Path(cfg.UPLOAD_DIR)
    uploads.mkdir(parents=True, exist_ok=True)
    staged: list[str] = []
    for raw in paths:
        src = validate_fs_path(raw)
        if not src.exists():
            raise HTTPException(status_code=404, detail=f"File not found: {src.name or src}")
        if not src.is_file():
            raise HTTPException(status_code=400, detail=f"Only files can be transferred: {src.name}")
        base_name = validate_entry_name(src.name)
        stem, suffix = os.path.splitext(base_name)
        candidate = base_name
        idx = 1
        while (uploads / candidate).exists():
            candidate = f"{stem}_{idx}{suffix}"
            idx += 1
        target = uploads / candidate
        try:
            shutil.copy2(src, target)
        except OSError as exc:
            raise HTTPException(status_code=400, detail=f"Could not stage {src.name}: {exc}") from exc
        staged.append(candidate)
    return staged
