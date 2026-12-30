"""Cleaner (Space Analyzer) service: folder sizes, largest files, junk summary and duplicates.

Phase 1 of the Cleaner module. All scanners are read-only and bounded so they stay responsive on
phones and huge desktop drives. Deleting is handled by the existing ``/api/fs/delete`` endpoint
(which moves items to Trash first), keeping a review-before-delete flow.
"""

from __future__ import annotations

import hashlib
import heapq
import os
import stat as stat_mod
import time
from pathlib import Path
from typing import Any

from fastapi import HTTPException

from backend.services import fs_manager

MAX_SCAN_ENTRIES = 80_000
MAX_DUPLICATE_FILES = 40_000
MAX_SCAN_DEPTH = 16
DEFAULT_LIMIT = 50
MAX_LIMIT = 500
MAX_EMPTY_FOLDERS = 200
MAX_DUPLICATE_GROUPS = 200
DEFAULT_DUPLICATES_MIN_SIZE = 1024 * 1024  # 1 MiB
HASH_CHUNK = 64 * 1024
HASH_FULL_THRESHOLD = HASH_CHUNK * 2

SKIP_DIR_NAMES = {"$RECYCLE.BIN", "System Volume Information"}
SKIP_POSIX_DIRS = {"/proc", "/sys", "/dev", "/run"}

_APK_EXTS = {".apk", ".apks", ".xapk"}
_INSTALLER_EXTS = {".exe", ".msi", ".msp", ".dmg", ".pkg", ".deb", ".rpm"}
_TEMP_EXTS = {".tmp", ".temp", ".log", ".bak", ".old", ".dmp", ".cache", ".part"}

JUNK_KEYS = ("apk", "installers", "archives", "temp", "screen_recordings")


def _validate_dir(raw_path: str) -> Path:
    if raw_path and (
        raw_path.strip().lower().startswith("nas://") or "::" in raw_path
    ):
        raise HTTPException(
            status_code=400, detail="Cleaner only supports local folders"
        )
    path = fs_manager.validate_fs_path(raw_path)
    if not path.exists():
        raise HTTPException(status_code=404, detail="Folder not found")
    if not path.is_dir():
        raise HTTPException(status_code=400, detail="Path is not a directory")
    return path


def _is_hidden_entry(name: str, st: os.stat_result | None) -> bool:
    if name.startswith("."):
        return True
    if os.name == "nt" and st is not None:
        attrs = getattr(st, "st_file_attributes", 0)
        if attrs & getattr(stat_mod, "FILE_ATTRIBUTE_HIDDEN", 0x2):
            return True
        if attrs & getattr(stat_mod, "FILE_ATTRIBUTE_SYSTEM", 0x4):
            return True
    return False


def _should_skip_dir(path: Path, name: str) -> bool:
    if name in SKIP_DIR_NAMES:
        return True
    if os.name != "nt":
        try:
            if str(path) in SKIP_POSIX_DIRS:
                return True
        except OSError:
            return False
    return False


def _modified_ms(st: os.stat_result) -> int:
    try:
        return int(st.st_mtime * 1000)
    except (OverflowError, ValueError):
        return 0


def _junk_category(name: str, ext_with_dot: str) -> str | None:
    if ext_with_dot in _APK_EXTS:
        return "apk"
    if ext_with_dot in _INSTALLER_EXTS:
        return "installers"
    if ext_with_dot in fs_manager._ARCHIVE_EXTS:
        return "archives"
    if ext_with_dot in _TEMP_EXTS:
        return "temp"
    if ext_with_dot in fs_manager._VIDEO_EXTS:
        low = name.lower()
        if (
            "screenrecord" in low
            or "screen_record" in low
            or "screen recording" in low
            or "screen-recording" in low
        ):
            return "screen_recordings"
    return None


def _heap_push_smallest(heap: list[Any], item: Any, limit: int) -> None:
    """Keep the ``limit`` largest items (tuple ordering compares size/path first)."""
    if len(heap) < limit:
        heapq.heappush(heap, item)
    elif item > heap[0]:
        heapq.heapreplace(heap, item)


def scan_space(
    raw_path: str,
    limit: int = DEFAULT_LIMIT,
    include_hidden: bool = False,
) -> dict[str, Any]:
    """Recursively scan a folder for size totals, top folders, largest files, junk and empties."""
    root = _validate_dir(raw_path)
    started = time.perf_counter()
    limit = max(1, min(int(limit), MAX_LIMIT))

    try:
        root_entries = list(os.scandir(root))
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail="Permission denied") from exc
    except FileNotFoundError as exc:
        raise HTTPException(status_code=404, detail="Folder not found") from exc
    except OSError as exc:
        raise HTTPException(
            status_code=503, detail=f"Cannot read folder: {exc}"
        ) from exc

    top_files_heap: list[tuple[int, str, str, str, str, int]] = []
    junk_files_heap: list[tuple[int, str, str, str, int, str]] = []
    junk: dict[str, dict[str, int]] = {
        key: {"count": 0, "bytes": 0} for key in JUNK_KEYS
    }
    folders: list[dict[str, Any]] = []
    empty_folders: list[str] = []
    empty_total = 0
    total_bytes = 0
    file_count = 0
    dir_count = 0
    scanned_entries = 0
    truncated = False

    def add_file(p: Path, name: str, st: os.stat_result) -> None:
        nonlocal total_bytes, file_count
        file_count += 1
        size = int(st.st_size)
        total_bytes += size
        ext = os.path.splitext(name)[1].lower().lstrip(".")
        path_str = str(p)
        modified_ms = _modified_ms(st)
        kind = fs_manager._file_kind(name, False)
        _heap_push_smallest(
            top_files_heap,
            (size, path_str, name, ext, kind, modified_ms),
            limit,
        )
        category = _junk_category(name, f".{ext}" if ext else "")
        if category is not None:
            junk[category]["count"] += 1
            junk[category]["bytes"] += size
            _heap_push_smallest(
                junk_files_heap,
                (size, path_str, name, ext, modified_ms, category),
                limit,
            )

    for child in root_entries:
        if scanned_entries >= MAX_SCAN_ENTRIES:
            truncated = True
            break
        name = child.name
        try:
            if child.is_symlink():
                continue
            is_dir = child.is_dir(follow_symlinks=False)
            st = child.stat(follow_symlinks=False)
        except OSError:
            continue
        if not include_hidden and _is_hidden_entry(name, st):
            continue
        p = Path(child.path)
        if is_dir:
            if _should_skip_dir(p, name):
                continue
            scanned_entries += 1
            dir_count += 1
            folder_bytes = 0
            folder_files = 0
            folder_dirs = 1
            stack: list[tuple[Path, int]] = [(p, 1)]
            while stack and not truncated:
                current, depth = stack.pop()
                try:
                    with os.scandir(current) as it:
                        entries = list(it)
                except OSError:
                    continue
                if not entries:
                    empty_total += 1
                    if len(empty_folders) < MAX_EMPTY_FOLDERS:
                        empty_folders.append(str(current))
                    continue
                for entry in entries:
                    if scanned_entries >= MAX_SCAN_ENTRIES:
                        truncated = True
                        break
                    scanned_entries += 1
                    ename = entry.name
                    try:
                        if entry.is_symlink():
                            continue
                        est = entry.stat(follow_symlinks=False)
                    except OSError:
                        continue
                    if not include_hidden and _is_hidden_entry(ename, est):
                        continue
                    ep = Path(entry.path)
                    mode = est.st_mode
                    if stat_mod.S_ISDIR(mode):
                        if _should_skip_dir(ep, ename):
                            continue
                        dir_count += 1
                        folder_dirs += 1
                        if depth < MAX_SCAN_DEPTH:
                            stack.append((ep, depth + 1))
                    elif stat_mod.S_ISREG(mode):
                        add_file(ep, ename, est)
                        folder_files += 1
                        folder_bytes += int(est.st_size)
            folders.append(
                {
                    "name": name,
                    "path": str(p),
                    "size": folder_bytes,
                    "file_count": folder_files,
                    "dir_count": folder_dirs,
                }
            )
        elif stat_mod.S_ISREG(st.st_mode):
            scanned_entries += 1
            add_file(p, name, st)

    folders.sort(key=lambda f: (-f["size"], f["name"].lower(), f["path"]))
    top_files = [
        {
            "name": item[2],
            "path": item[1],
            "size": item[0],
            "ext": item[3],
            "kind": item[4],
            "modified_ms": item[5],
        }
        for item in sorted(top_files_heap, key=lambda x: (-x[0], x[1]))
    ]
    junk_files = [
        {
            "name": item[2],
            "path": item[1],
            "size": item[0],
            "ext": item[3],
            "modified_ms": item[4],
            "category": item[5],
        }
        for item in sorted(junk_files_heap, key=lambda x: (-x[0], x[1]))
    ]

    return {
        "path": str(root),
        "name": root.name or str(root),
        "total_bytes": total_bytes,
        "file_count": file_count,
        "dir_count": dir_count,
        "scanned_entries": scanned_entries,
        "truncated": truncated,
        "scan_ms": int((time.perf_counter() - started) * 1000),
        "top_folders": folders,
        "top_files": top_files,
        "junk": junk,
        "junk_files": junk_files,
        "empty_folders": empty_folders,
        "empty_folders_total": empty_total,
    }


def _partial_hash(path: str, size: int) -> str | None:
    try:
        with open(path, "rb") as fh:
            if size <= HASH_FULL_THRESHOLD:
                data = fh.read()
                return hashlib.sha256(data).hexdigest()
            hasher = hashlib.sha256()
            hasher.update(fh.read(HASH_CHUNK))
            fh.seek(-HASH_CHUNK, os.SEEK_END)
            hasher.update(fh.read(HASH_CHUNK))
            return hasher.hexdigest()
    except OSError:
        return None


def find_duplicates(
    raw_path: str,
    min_size: int = DEFAULT_DUPLICATES_MIN_SIZE,
    include_hidden: bool = False,
) -> dict[str, Any]:
    """Find duplicate files using size grouping then partial/full SHA-256 fingerprints."""
    root = _validate_dir(raw_path)
    started = time.perf_counter()
    min_size = max(1, int(min_size))

    files_by_size: dict[int, list[tuple[str, str, str, int]]] = {}
    scanned_files = 0
    truncated = False
    stack: list[tuple[Path, int]] = [(root, 0)]
    while stack and not truncated:
        current, depth = stack.pop()
        try:
            with os.scandir(current) as it:
                entries = list(it)
        except OSError:
            continue
        for entry in entries:
            if scanned_files >= MAX_DUPLICATE_FILES:
                truncated = True
                break
            name = entry.name
            try:
                if entry.is_symlink():
                    continue
                st = entry.stat(follow_symlinks=False)
            except OSError:
                continue
            if not include_hidden and _is_hidden_entry(name, st):
                continue
            p = Path(entry.path)
            mode = st.st_mode
            if stat_mod.S_ISDIR(mode):
                if _should_skip_dir(p, name):
                    continue
                if depth < MAX_SCAN_DEPTH:
                    stack.append((p, depth + 1))
                continue
            if not stat_mod.S_ISREG(mode):
                continue
            scanned_files += 1
            size = int(st.st_size)
            if size < min_size or size <= 0:
                continue
            ext = os.path.splitext(name)[1].lower().lstrip(".")
            files_by_size.setdefault(size, []).append(
                (str(p), name, ext, _modified_ms(st))
            )

    candidates = {size: items for size, items in files_by_size.items() if len(items) > 1}
    candidate_files = sum(len(items) for items in candidates.values())

    grouped: dict[tuple[int, str], list[dict[str, Any]]] = {}
    for size, items in candidates.items():
        for path_str, name, ext, modified_ms in items:
            digest = _partial_hash(path_str, size)
            if digest is None:
                continue
            grouped.setdefault((size, digest), []).append(
                {
                    "name": name,
                    "path": path_str,
                    "size": size,
                    "ext": ext,
                    "modified_ms": modified_ms,
                }
            )

    groups: list[dict[str, Any]] = []
    total_wasted = 0
    for (size, digest), items in grouped.items():
        if len(items) < 2:
            continue
        items.sort(key=lambda it: it["path"])
        wasted = size * (len(items) - 1)
        total_wasted += wasted
        groups.append(
            {
                "size": size,
                "hash": digest,
                "wasted_bytes": wasted,
                "count": len(items),
                "items": items,
            }
        )
    groups.sort(key=lambda g: (-g["wasted_bytes"], -g["size"], g["hash"]))
    total_groups = len(groups)

    return {
        "path": str(root),
        "min_size": min_size,
        "scanned_files": scanned_files,
        "candidate_files": candidate_files,
        "truncated": truncated,
        "scan_ms": int((time.perf_counter() - started) * 1000),
        "groups": groups[:MAX_DUPLICATE_GROUPS],
        "total_groups": total_groups,
        "total_wasted_bytes": total_wasted,
    }
