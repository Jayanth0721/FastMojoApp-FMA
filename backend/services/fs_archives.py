"""Virtual archive browsing and safe extraction (Phase C, Module 8).

Archives are browsed in place using virtual paths of the form ``<absolute archive path>::<inner>``.
ZIP and TAR (including gzip/bzip2/xz) are read natively; 7Z and RAR use the system bsdtar
(``tar.exe`` on Windows) when available. Entry paths are always validated against zip-slip and
absolute-path escapes before anything is listed or extracted.
"""

from __future__ import annotations

import datetime as _dt
import mimetypes
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import time
import zipfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable

from fastapi import HTTPException

ARCHIVE_SUFFIXES = (
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz",
    ".zip", ".tar", ".7z", ".rar",
)
NATIVE_SUFFIXES = (".zip", *(".tar", ".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz"))
MAX_EXTRACT_ENTRIES = 10_000
MAX_EXTRACT_BYTES = 2 * 1024 * 1024 * 1024
MAX_ARCHIVE_PREVIEW_BYTES = 256 * 1024 * 1024
EXTERNAL_TIMEOUT_SEC = 10.0
_MONTHS = {
    "jan": 1, "feb": 2, "mar": 3, "apr": 4, "may": 5, "jun": 6,
    "jul": 7, "aug": 8, "sep": 9, "oct": 10, "nov": 11, "dec": 12,
}


def is_archive_name(name: str) -> bool:
    low = (name or "").lower()
    return any(low.endswith(suffix) for suffix in ARCHIVE_SUFFIXES)


def is_virtual_path(raw: str | None) -> bool:
    return bool(raw) and "::" in str(raw)


def _normalize_inner(raw: str | None) -> str:
    text = str(raw or "")
    if "\x00" in text:
        raise HTTPException(status_code=400, detail="Invalid archive path")
    text = text.replace("\\", "/")
    segs: list[str] = []
    for seg in text.split("/"):
        if seg in ("", "."):
            continue
        if seg == "..":
            raise HTTPException(status_code=400, detail="Invalid path traversal in archive path")
        segs.append(seg)
    return "/".join(segs)


def _normalize_member_name(raw: str) -> tuple[str, bool] | None:
    """Normalize a member path from an archive; returns ``(name, is_dir_hint)`` or None if unsafe."""
    if not raw or "\x00" in raw:
        return None
    text = raw.replace("\\", "/")
    is_dir_hint = text.endswith("/")
    if text.startswith("/"):
        return None
    segs: list[str] = []
    for seg in text.split("/"):
        if seg in ("", "."):
            continue
        if seg == "..":
            return None
        if len(segs) == 0 and len(seg) == 2 and seg[1] == ":" and seg[0].isalpha():
            return None
        if ":" in seg:
            return None
        segs.append(seg)
    if not segs:
        return None
    return "/".join(segs), is_dir_hint


def parse_archive_virtual(raw: str) -> tuple[Path, str]:
    """Parse ``<archive>::<inner>`` into a validated archive path and normalized inner path."""
    from backend.services.fs_manager import validate_fs_path

    if raw is None or "\x00" in str(raw):
        raise HTTPException(status_code=400, detail="Invalid path")
    text = str(raw).strip()
    if "::" not in text:
        archive_raw, inner_raw = text, ""
    else:
        archive_raw, inner_raw = text.split("::", 1)
        if "::" in inner_raw:
            raise HTTPException(status_code=400, detail="Invalid archive path")
    archive = validate_fs_path(archive_raw)
    if not archive.exists() or not archive.is_file():
        raise HTTPException(status_code=404, detail="Archive not found")
    if not is_archive_name(archive.name):
        raise HTTPException(status_code=400, detail="Unsupported archive format")
    inner = _normalize_inner(inner_raw)
    return archive, inner


def archive_kind(archive: Path) -> str:
    low = archive.name.lower()
    if low.endswith(".zip"):
        return "zip"
    if low.endswith((".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz")):
        return "tar"
    if low.endswith(".7z"):
        return "7z"
    if low.endswith(".rar"):
        return "rar"
    return "unknown"


def _mtime_ms(ts: float | int | tuple[int, ...] | None) -> int:
    if ts is None:
        return 0
    try:
        if isinstance(ts, tuple):
            return int(time.mktime((*ts, 0, 0, -1)) * 1000)
        return int(float(ts) * 1000)
    except (OverflowError, ValueError, OSError):
        return 0


@dataclass
class _Member:
    name: str
    is_dir: bool
    size: int
    modified_ms: int


def _zip_members(archive: Path) -> list[_Member]:
    out: list[_Member] = []
    try:
        with zipfile.ZipFile(archive) as zf:
            for info in zf.infolist():
                parsed = _normalize_member_name(info.filename)
                if not parsed:
                    continue
                name, dir_hint = parsed
                is_dir = bool(dir_hint or info.is_dir())
                mtime = _mtime_ms(getattr(info, "date_time", None))
                out.append(_Member(name, is_dir, 0 if is_dir else int(info.file_size), mtime))
    except zipfile.BadZipFile as exc:
        raise HTTPException(status_code=400, detail=f"Cannot read ZIP archive: {exc}") from exc
    except OSError as exc:
        raise HTTPException(status_code=503, detail=f"Cannot read archive: {exc}") from exc
    return out


def _tarfile_mode(archive: Path) -> str:
    low = archive.name.lower()
    if low.endswith((".tar.gz", ".tgz")):
        return "r:gz"
    if low.endswith((".tar.bz2", ".tbz2")):
        return "r:bz2"
    if low.endswith((".tar.xz", ".txz")):
        return "r:xz"
    return "r:"


def _tar_members(archive: Path) -> list[_Member]:
    out: list[_Member] = []
    try:
        with tarfile.open(archive, _tarfile_mode(archive)) as tf:
            for member in tf.getmembers():
                parsed = _normalize_member_name(member.name)
                if not parsed:
                    continue
                name, _dir_hint = parsed
                is_dir = bool(member.isdir())
                size = 0 if (is_dir or not member.isfile()) else int(member.size)
                out.append(_Member(name, is_dir, size, int(member.mtime or 0) * 1000))
    except (tarfile.TarError, OSError, EOFError, ValueError) as exc:
        raise HTTPException(status_code=400, detail=f"Cannot read TAR archive: {exc}") from exc
    return out


def _external_tool() -> str | None:
    return shutil.which("tar") or shutil.which("bsdtar") or shutil.which("7z") or shutil.which("7za")


def _parse_bsdtar_verbose(text: str) -> list[_Member] | None:
    now = _dt.datetime.now()
    members: list[_Member] = []
    for line in text.splitlines():
        if not line.strip():
            continue
        parts = line.split(None, 8)
        if len(parts) < 9:
            return None
        mode, size_s, month_s, day_s, time_or_year, name = (
            parts[0], parts[4], parts[5], parts[6], parts[7], parts[8],
        )
        try:
            size = int(size_s)
        except ValueError:
            size = 0
        parsed = _normalize_member_name(name)
        if not parsed:
            continue
        member_name, _hint = parsed
        is_dir = mode.startswith("d") or (not mode.startswith("l") and name.endswith("/"))
        modified_ms = 0
        month = _MONTHS.get(month_s.lower())
        if month:
            try:
                day = int(day_s)
                if ":" in time_or_year:
                    hour, minute = (int(x) for x in time_or_year.split(":", 1))
                    dt = _dt.datetime(now.year, month, day, hour, minute)
                else:
                    dt = _dt.datetime(int(time_or_year), month, day)
                modified_ms = int(dt.timestamp() * 1000)
            except (ValueError, OverflowError):
                modified_ms = 0
        members.append(_Member(member_name, is_dir, 0 if is_dir else size, modified_ms))
    return members


def _external_members(archive: Path) -> list[_Member]:
    tool = _external_tool()
    if not tool:
        raise HTTPException(
            status_code=415,
            detail="7Z and RAR archives require the system tar (bsdtar) or 7z executable",
        )
    try:
        proc = subprocess.run(
            [tool, "-tvf", str(archive)],
            capture_output=True,
            timeout=EXTERNAL_TIMEOUT_SEC,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    except subprocess.TimeoutExpired as exc:
        raise HTTPException(status_code=504, detail="Archive listing timed out") from exc
    except OSError as exc:
        raise HTTPException(status_code=503, detail=f"Cannot run external archive tool: {exc}") from exc
    if proc.returncode != 0:
        err = (proc.stderr or b"").decode("utf-8", "replace").strip()
        raise HTTPException(status_code=400, detail=f"Cannot read archive: {err or 'invalid archive'}")
    text = (proc.stdout or b"").decode("utf-8", "replace")
    parsed = _parse_bsdtar_verbose(text)
    if parsed is not None:
        return parsed
    # Fallback to name-only listing.
    try:
        proc2 = subprocess.run(
            [tool, "-tf", str(archive)],
            capture_output=True,
            timeout=EXTERNAL_TIMEOUT_SEC,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise HTTPException(status_code=504, detail="Archive listing failed") from exc
    if proc2.returncode != 0:
        err = (proc2.stderr or b"").decode("utf-8", "replace").strip()
        raise HTTPException(status_code=400, detail=f"Cannot read archive: {err or 'invalid archive'}")
    members: list[_Member] = []
    for line in (proc2.stdout or b"").decode("utf-8", "replace").splitlines():
        parsed = _normalize_member_name(line.strip())
        if not parsed:
            continue
        name, hint = parsed
        members.append(_Member(name, bool(hint), 0, 0))
    return members


def list_members(archive: Path) -> list[_Member]:
    kind = archive_kind(archive)
    if kind == "zip":
        return _zip_members(archive)
    if kind == "tar":
        return _tar_members(archive)
    return _external_members(archive)


def _entry_dict(
    path_str: str,
    name: str,
    is_dir: bool,
    size: int,
    modified_ms: int,
) -> dict[str, Any]:
    from backend.services.fs_manager import _file_kind

    ext = "" if is_dir else Path(name).suffix.lower().lstrip(".")
    mime = "inode/directory" if is_dir else (mimetypes.guess_type(name)[0] or "application/octet-stream")
    return {
        "id": path_str,
        "path": path_str,
        "name": name,
        "is_dir": bool(is_dir),
        "is_symlink": False,
        "size": 0 if is_dir else int(size),
        "child_count": 0,
        "modified_ms": int(modified_ms),
        "created_ms": int(modified_ms),
        "ext": ext,
        "kind": _file_kind(name, is_dir),
        "mime": mime,
        "hidden": name.startswith("."),
        "readonly": True,
    }


def _children(members: Iterable[_Member], inner: str) -> dict[str, dict[str, Any]]:
    inner_segs = inner.split("/") if inner else []
    children: dict[str, dict[str, Any]] = {}
    for member in members:
        segs = member.name.split("/")
        if len(segs) <= len(inner_segs):
            continue
        if inner_segs and segs[: len(inner_segs)] != inner_segs:
            continue
        segs = segs[len(inner_segs):]
        if not segs:
            continue
        name = segs[0]
        is_dir = len(segs) > 1 or member.is_dir
        existing = children.get(name)
        if existing is not None:
            if existing["is_dir"] and not is_dir:
                continue
            if not existing["is_dir"] and is_dir:
                children[name] = {
                    "name": name, "is_dir": True, "size": 0, "modified_ms": member.modified_ms,
                }
            continue
        children[name] = {
            "name": name,
            "is_dir": is_dir,
            "size": 0 if is_dir else member.size,
            "modified_ms": member.modified_ms,
        }
    return children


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


def list_archive(
    raw_path: str,
    *,
    sort: str = "name",
    order: str = "asc",
    show_hidden: bool = False,
    cursor: str | None = None,
    limit: int = 500,
) -> dict[str, Any]:
    from backend.services.fs_manager import DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT

    archive, inner = parse_archive_virtual(raw_path)
    try:
        offset = int(cursor) if cursor not in (None, "") else 0
    except (TypeError, ValueError) as exc:
        raise HTTPException(status_code=400, detail="Invalid cursor") from exc
    if offset < 0:
        raise HTTPException(status_code=400, detail="Invalid cursor")
    limit = max(1, min(int(limit or DEFAULT_LIST_LIMIT), MAX_LIST_LIMIT))
    members = list_members(archive)
    children = _children(members, inner)
    root_virtual = f"{archive}::"
    entries: list[dict[str, Any]] = []
    for name, item in children.items():
        if not show_hidden and name.startswith("."):
            continue
        child_inner = f"{inner}/{name}" if inner else name
        entry = _entry_dict(
            f"{root_virtual}{child_inner}",
            name,
            bool(item["is_dir"]),
            int(item["size"]),
            int(item["modified_ms"]),
        )
        if entry["is_dir"]:
            entry["child_count"] = len(_children(members, child_inner))
        entries.append(entry)
    sorted_entries = _sort_entries(entries, sort, order)
    total = len(sorted_entries)
    page = sorted_entries[offset: offset + limit]
    next_cursor = str(offset + limit) if offset + limit < total else None
    if inner:
        parent_inner = inner.rsplit("/", 1)[0] if "/" in inner else ""
        parent = f"{root_virtual}{parent_inner}" if parent_inner else root_virtual
        current_path = f"{root_virtual}{inner}"
    else:
        parent = str(archive.parent) if archive.parent != archive else None
        current_path = root_virtual
    return {
        "path": current_path,
        "parent": parent,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": (sort or "name").lower(),
        "order": "desc" if str(order).lower() == "desc" else "asc",
        "archive": True,
    }


# ---------------------------------------------------------------------------
# Raw preview of archive entries (Quick Look)
# ---------------------------------------------------------------------------

def read_archive_entry_bytes(raw_path: str, max_bytes: int = MAX_ARCHIVE_PREVIEW_BYTES) -> tuple[bytes, str]:
    """Read one archive entry (bounded) for raw/text previews."""
    archive, inner = parse_archive_virtual(raw_path)
    if not inner:
        raise HTTPException(status_code=400, detail="Path is inside an archive")
    members = list_members(archive)
    target = next((m for m in members if m.name == inner), None)
    if target is None:
        raise HTTPException(status_code=404, detail="Archive entry not found")
    if target.is_dir:
        raise HTTPException(status_code=400, detail="Archive entry is a directory")
    if target.size > max_bytes:
        raise HTTPException(status_code=413, detail="Archive entry is too large to preview")
    kind = archive_kind(archive)
    try:
        if kind == "zip":
            with zipfile.ZipFile(archive) as zf:
                info = next((i for i in zf.infolist() if _normalize_member_name(i.filename) and _normalize_member_name(i.filename)[0] == inner), None)
                if info is None:
                    raise HTTPException(status_code=404, detail="Archive entry not found")
                with zf.open(info) as fh:
                    data = fh.read(max_bytes + 1)
        elif kind == "tar":
            with tarfile.open(archive, _tarfile_mode(archive)) as tf:
                member = next((m for m in tf.getmembers() if _normalize_member_name(m.name) and _normalize_member_name(m.name)[0] == inner), None)
                if member is None or not member.isfile():
                    raise HTTPException(status_code=404, detail="Archive entry not found")
                fh = tf.extractfile(member)
                if fh is None:
                    raise HTTPException(status_code=404, detail="Archive entry not found")
                with fh:
                    data = fh.read(max_bytes + 1)
        else:
            tool = _external_tool()
            if not tool:
                raise HTTPException(status_code=415, detail="Archive preview requires bsdtar or 7z")
            proc = subprocess.run(
                [tool, "-xOf", str(archive), inner],
                capture_output=True,
                timeout=EXTERNAL_TIMEOUT_SEC,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            if proc.returncode != 0:
                raise HTTPException(status_code=400, detail="Cannot read archive entry")
            data = (proc.stdout or b"")[: max_bytes + 1]
    except HTTPException:
        raise
    except (OSError, zipfile.BadZipFile, tarfile.TarError, RuntimeError, EOFError) as exc:
        raise HTTPException(status_code=400, detail=f"Cannot read archive entry: {exc}") from exc
    if len(data) > max_bytes:
        data = data[:max_bytes]
    mime = mimetypes.guess_type(inner)[0] or "application/octet-stream"
    return bytes(data), mime


def _unique_target(path: Path) -> Path:
    if not path.exists():
        return path
    stem = path.stem
    suffix = path.suffix
    parent = path.parent
    for n in range(1, 10_000):
        candidate = parent / f"{stem} ({n}){suffix}"
        if not candidate.exists():
            return candidate
    raise HTTPException(status_code=409, detail=f"Cannot find a free filename for {path.name}")


def _selection_includes(name: str, selected: list[str]) -> bool:
    if not selected:
        return True
    for sel in selected:
        if name == sel or name.startswith(sel + "/"):
            return True
    return False


def extract_archive(
    raw_path: str,
    dest_raw: str,
    entries: list[str] | None = None,
) -> dict[str, Any]:
    """Safely extract all or selected archive entries into a destination folder."""
    from backend.services.fs_manager import validate_fs_path

    archive, base_inner = parse_archive_virtual(raw_path)
    dest = validate_fs_path(dest_raw)
    if not dest.exists() or not dest.is_dir():
        raise HTTPException(status_code=404, detail="Destination folder not found")
    selected: list[str] = []
    for raw in entries or []:
        text = str(raw or "").strip()
        if not text:
            continue
        if "::" in text:
            _, inner_part = text.split("::", 1)
        else:
            inner_part = text
        norm = _normalize_inner(inner_part)
        if norm and norm not in selected:
            selected.append(norm)
    if not selected and base_inner:
        selected = [base_inner]
    count = 0
    skipped = 0
    total_bytes = 0
    kind = archive_kind(archive)
    try:
        if kind == "zip":
            with zipfile.ZipFile(archive) as zf:
                for info in zf.infolist():
                    parsed = _normalize_member_name(info.filename)
                    if not parsed:
                        skipped += 1
                        continue
                    name, hint = parsed
                    is_dir = bool(hint or info.is_dir())
                    if not _selection_includes(name, selected):
                        continue
                    # Skip symlinks stored in zip external attributes.
                    if (info.external_attr >> 16) & 0o170000 == 0o120000:
                        skipped += 1
                        continue
                    target = dest / Path(*name.split("/"))
                    if is_dir:
                        target.mkdir(parents=True, exist_ok=True)
                        continue
                    if count >= MAX_EXTRACT_ENTRIES or total_bytes + info.file_size > MAX_EXTRACT_BYTES:
                        raise HTTPException(status_code=413, detail="Archive extraction limit exceeded")
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target = _unique_target(target)
                    with zf.open(info) as src, open(target, "wb") as out:
                        shutil.copyfileobj(src, out, length=1024 * 1024)
                    count += 1
                    total_bytes += int(info.file_size)
                    _restore_mtime(target, info.date_time if isinstance(info.date_time, tuple) else None)
        elif kind == "tar":
            with tarfile.open(archive, _tarfile_mode(archive)) as tf:
                for member in tf.getmembers():
                    parsed = _normalize_member_name(member.name)
                    if not parsed:
                        skipped += 1
                        continue
                    name, _hint = parsed
                    if not _selection_includes(name, selected):
                        continue
                    target = dest / Path(*name.split("/"))
                    if member.isdir():
                        target.mkdir(parents=True, exist_ok=True)
                        continue
                    if not member.isfile():
                        skipped += 1
                        continue
                    if count >= MAX_EXTRACT_ENTRIES or total_bytes + member.size > MAX_EXTRACT_BYTES:
                        raise HTTPException(status_code=413, detail="Archive extraction limit exceeded")
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target = _unique_target(target)
                    fh = tf.extractfile(member)
                    if fh is None:
                        skipped += 1
                        continue
                    with fh, open(target, "wb") as out:
                        shutil.copyfileobj(fh, out, length=1024 * 1024)
                    count += 1
                    total_bytes += int(member.size)
                    _restore_mtime(target, None, int(member.mtime or 0))
        else:
            tool = _external_tool()
            if not tool:
                raise HTTPException(status_code=415, detail="7Z and RAR extraction requires bsdtar or 7z")
            with tempfile.TemporaryDirectory(prefix="fma_archive_extract_") as tmp:
                tmp_dir = Path(tmp)
                proc = subprocess.run(
                    [tool, "-xf", str(archive), "-C", str(tmp_dir)],
                    capture_output=True,
                    timeout=EXTERNAL_TIMEOUT_SEC,
                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                )
                if proc.returncode != 0:
                    err = (proc.stderr or b"").decode("utf-8", "replace").strip()
                    raise HTTPException(status_code=400, detail=f"Cannot extract archive: {err or 'invalid archive'}")
                for dirpath, _dirnames, filenames in os.walk(tmp_dir):
                    for filename in filenames:
                        src = Path(dirpath) / filename
                        rel = src.relative_to(tmp_dir).as_posix()
                        if not _selection_includes(rel, selected):
                            continue
                        if src.is_symlink():
                            skipped += 1
                            continue
                        if count >= MAX_EXTRACT_ENTRIES:
                            raise HTTPException(status_code=413, detail="Archive extraction limit exceeded")
                        size = src.stat().st_size
                        if total_bytes + size > MAX_EXTRACT_BYTES:
                            raise HTTPException(status_code=413, detail="Archive extraction limit exceeded")
                        target = dest / Path(*rel.split("/"))
                        target.parent.mkdir(parents=True, exist_ok=True)
                        target = _unique_target(target)
                        shutil.copy2(src, target)
                        count += 1
                        total_bytes += int(size)
    except HTTPException:
        raise
    except (zipfile.BadZipFile, tarfile.TarError, RuntimeError, EOFError, OSError) as exc:
        raise HTTPException(status_code=400, detail=f"Extraction failed: {exc}") from exc
    return {
        "success": True,
        "count": count,
        "skipped": skipped,
        "dest": str(dest),
        "archive": str(archive),
    }


def stat_archive_entry(raw_path: str, recursive: bool = False) -> dict[str, Any]:
    """Return entry metadata for an archive root or member path."""
    archive, inner = parse_archive_virtual(raw_path)
    if not inner:
        from backend.services.fs_manager import stat_path

        entry = stat_path(str(archive), recursive=False)
        entry.update({
            "id": f"{archive}::",
            "path": f"{archive}::",
            "is_dir": True,
            "is_virtual": True,
            "archive": True,
            "kind": "folder",
        })
        return entry
    members = list_members(archive)
    parent_inner = inner.rsplit("/", 1)[0] if "/" in inner else ""
    name = inner.rsplit("/", 1)[-1]
    children = _children(members, parent_inner)
    item = children.get(name)
    if item is None:
        raise HTTPException(status_code=404, detail="Archive entry not found")
    child_inner = f"{parent_inner}/{name}" if parent_inner else name
    entry = _entry_dict(
        f"{archive}::{child_inner}",
        name,
        bool(item["is_dir"]),
        int(item["size"]),
        int(item["modified_ms"]),
    )
    entry["is_virtual"] = True
    entry["archive"] = True
    entry["created_ms"] = entry["modified_ms"]
    entry["accessed_ms"] = entry["modified_ms"]
    entry["child_count"] = 0
    entry["recursive_size"] = False
    if entry["is_dir"] and recursive:
        descendants = [
            m for m in members
            if m.name == child_inner or m.name.startswith(child_inner + "/")
        ]
        entry["child_count"] = len(children)
        entry["size"] = sum(max(0, int(m.size)) for m in descendants if not m.is_dir)
        entry["recursive_size"] = True
    return entry


def _restore_mtime(target: Path, date_time: tuple[int, ...] | None, epoch_sec: int | None = None) -> None:
    try:
        if date_time and len(date_time) >= 6:
            ts = time.mktime((*date_time, 0, 0, -1))
        elif epoch_sec:
            ts = float(epoch_sec)
        else:
            return
        os.utime(target, (ts, ts))
    except (OSError, OverflowError, ValueError):
        pass
