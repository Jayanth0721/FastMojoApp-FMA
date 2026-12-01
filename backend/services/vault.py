"""Knowledge Vault filesystem storage service."""

import json
import shutil
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from fastapi import HTTPException

from backend.config import VAULT_DIR, safe_resolve

ALLOWED_NOTE_EXTS = (".md", ".txt")
SNAPSHOT_DIR_NAME = ".snapshots"
MAX_SNAPSHOTS_PER_NOTE = 10


def _normalize_note_path(path: str) -> str:
    normalized = path.replace("\\", "/").strip().lstrip("/")
    if not normalized.lower().endswith(ALLOWED_NOTE_EXTS):
        normalized = f"{normalized}.md"
    return normalized


def _normalize_folder_path(path: str) -> str:
    return path.replace("\\", "/").strip().strip("/")


def list_vault_tree() -> list[dict[str, Any]]:
    """Recursively scan ``VAULT_DIR`` and return sorted folders and Markdown/Text notes."""

    def scan_dir(directory: Path, rel_prefix: str = "") -> list[dict[str, Any]]:
        items: list[dict[str, Any]] = []
        entries = sorted(
            directory.iterdir(),
            key=lambda p: (not p.is_dir(), p.name.lower()),
        )
        for entry in entries:
            if entry.name.startswith("."):
                continue
            item_rel = f"{rel_prefix}/{entry.name}" if rel_prefix else entry.name
            if entry.is_dir():
                items.append(
                    {
                        "type": "folder",
                        "name": entry.name,
                        "path": item_rel,
                        "children": scan_dir(entry, item_rel),
                    }
                )
            elif entry.is_file() and entry.suffix.lower() in ALLOWED_NOTE_EXTS:
                items.append(
                    {
                        "type": "file",
                        "name": entry.name,
                        "path": item_rel,
                        "content": entry.read_text(encoding="utf-8"),
                    }
                )
        return items

    if not VAULT_DIR.exists():
        return []
    return scan_dir(VAULT_DIR)


def read_vault_note(path: str) -> dict[str, str]:
    """Read a Markdown or plain-text note from ``VAULT_DIR``."""
    target = safe_resolve(VAULT_DIR, path.replace("\\", "/"))
    if not target.exists() or not target.is_file():
        raise HTTPException(status_code=404, detail="Note not found")
    return {
        "path": path.replace("\\", "/"),
        "content": target.read_text(encoding="utf-8"),
    }


def create_vault_item(path: str, content: str, item_type: str) -> str:
    """Create a new note (``.md`` or ``.txt``) or folder inside ``VAULT_DIR``."""
    if item_type == "folder":
        clean_path = _normalize_folder_path(path)
        target = safe_resolve(VAULT_DIR, clean_path)
        target.mkdir(parents=True, exist_ok=True)
        return clean_path

    clean_path = _normalize_note_path(path)
    target = safe_resolve(VAULT_DIR, clean_path)
    if target.exists():
        raise HTTPException(status_code=409, detail="Note already exists")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8")
    return clean_path


def _snapshot_dir_for(clean_path: str) -> Path:
    return safe_resolve(VAULT_DIR, f"{SNAPSHOT_DIR_NAME}/{clean_path}")


def _save_snapshot_if_changed(target: Path, clean_path: str, new_content: str) -> None:
    if not target.exists() or not target.is_file():
        return
    prev = target.read_text(encoding="utf-8", errors="ignore")
    if not prev or prev == new_content:
        return
    snap_dir = _snapshot_dir_for(clean_path)
    snap_dir.mkdir(parents=True, exist_ok=True)
    ts = datetime.now(timezone.utc).strftime("%Y%m%d_%H%M%S_%f")
    (snap_dir / f"{ts}.bak").write_text(prev, encoding="utf-8")
    snaps = sorted(snap_dir.glob("*.bak"))
    if len(snaps) > MAX_SNAPSHOTS_PER_NOTE:
        for old_snap in snaps[: len(snaps) - MAX_SNAPSHOTS_PER_NOTE]:
            old_snap.unlink(missing_ok=True)


def write_vault_note(path: str, content: str) -> str:
    """Save content to an existing or new note inside ``VAULT_DIR``."""
    clean_path = _normalize_note_path(path)
    target = safe_resolve(VAULT_DIR, clean_path)
    _save_snapshot_if_changed(target, clean_path, content)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8")
    return clean_path


def search_vault_notes(query: str, limit: int = 25) -> list[dict[str, str]]:
    """Search Markdown/Text note names and contents inside ``VAULT_DIR``."""
    q = query.strip().lower()
    if not q or not VAULT_DIR.exists():
        return []

    hits: list[tuple[int, dict[str, str]]] = []
    for entry in VAULT_DIR.rglob("*"):
        if not entry.is_file():
            continue
        rel = entry.relative_to(VAULT_DIR)
        if any(part.startswith(".") for part in rel.parts):
            continue
        rel_posix = rel.as_posix()
        if not rel_posix.lower().endswith(ALLOWED_NOTE_EXTS):
            continue
        try:
            text = entry.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue

        name_match = q in rel_posix.lower()
        idx = text.lower().find(q)
        if not name_match and idx < 0:
            continue

        if idx >= 0:
            start = max(0, idx - 35)
            end = min(len(text), idx + len(q) + 85)
            snippet = " ".join(text[start:end].splitlines()).strip()
            if start > 0:
                snippet = f"…{snippet}"
            if end < len(text):
                snippet = f"{snippet}…"
        else:
            snippet = " ".join(text[:120].splitlines()).strip()

        rank = 0 if name_match else 1
        hits.append((
            rank,
            {
                "path": rel_posix,
                "name": entry.name,
                "snippet": snippet or "(empty note)",
            },
        ))

    hits.sort(key=lambda item: (item[0], item[1]["path"].lower()))
    return [item[1] for item in hits[: max(1, min(limit, 50))]]


def list_note_snapshots(path: str) -> list[dict[str, Any]]:
    """List available pre-overwrite backup snapshots for a vault note."""
    clean_path = _normalize_note_path(path)
    safe_resolve(VAULT_DIR, clean_path)
    snap_dir = _snapshot_dir_for(clean_path)
    if not snap_dir.exists() or not snap_dir.is_dir():
        return []

    items: list[dict[str, Any]] = []
    for snap in sorted(snap_dir.glob("*.bak"), reverse=True):
        stem = snap.stem
        try:
            dt = datetime.strptime(stem, "%Y%m%d_%H%M%S_%f").replace(tzinfo=timezone.utc)
            created_at = dt.strftime("%Y-%m-%d %H:%M:%S UTC")
        except ValueError:
            created_at = stem
        try:
            preview_raw = snap.read_text(encoding="utf-8", errors="ignore")[:120]
            preview = " ".join(preview_raw.splitlines()).strip() or "(empty)"
            size = snap.stat().st_size
        except OSError:
            continue
        items.append({
            "id": snap.name,
            "created_at": created_at,
            "size": size,
            "preview": preview,
        })
    return items


def restore_note_snapshot(path: str, snap_id: str) -> dict[str, str]:
    """Restore a vault note from a saved ``.bak`` snapshot."""
    clean_path = _normalize_note_path(path)
    if not snap_id or "/" in snap_id or "\\" in snap_id or not snap_id.endswith(".bak"):
        raise HTTPException(status_code=400, detail="Invalid snapshot ID")
    snap_dir = _snapshot_dir_for(clean_path)
    snap_file = safe_resolve(snap_dir, snap_id)
    if not snap_file.exists() or not snap_file.is_file():
        raise HTTPException(status_code=404, detail="Snapshot not found")
    restored = snap_file.read_text(encoding="utf-8", errors="ignore")
    write_vault_note(clean_path, restored)
    return {"path": clean_path, "content": restored}


def rename_vault_item(old_path: str, new_path: str) -> str:
    """Rename or move a note or folder inside ``VAULT_DIR``."""
    old_clean = old_path.replace("\\", "/").strip().strip("/")
    old_target = safe_resolve(VAULT_DIR, old_clean)
    if not old_target.exists():
        raise HTTPException(status_code=404, detail="Source item not found")

    if old_target.is_dir():
        new_clean = _normalize_folder_path(new_path)
    else:
        new_clean = _normalize_note_path(new_path)

    new_target = safe_resolve(VAULT_DIR, new_clean)
    if new_target.exists():
        raise HTTPException(status_code=409, detail="Target already exists")
    new_target.parent.mkdir(parents=True, exist_ok=True)
    old_target.rename(new_target)
    return new_clean


def delete_vault_item(path: str) -> None:
    """Delete a note or folder inside ``VAULT_DIR``."""
    clean_path = path.replace("\\", "/").strip().strip("/")
    target = safe_resolve(VAULT_DIR, clean_path)
    if not target.exists():
        raise HTTPException(status_code=404, detail="Item not found")
    if target.is_dir():
        shutil.rmtree(target)
    else:
        target.unlink()


def _keep_file() -> Path:
    return VAULT_DIR / ".keep_notes.json"


def read_keep_notes() -> list[dict[str, Any]]:
    """Read Google Keep-style quick notes stored locally inside ``VAULT_DIR``."""
    kf = _keep_file()
    if not kf.exists():
        return []
    try:
        data = json.loads(kf.read_text(encoding="utf-8"))
        return data if isinstance(data, list) else []
    except Exception:
        return []


def save_keep_notes(notes: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Persist quick notes list locally inside ``VAULT_DIR``."""
    VAULT_DIR.mkdir(parents=True, exist_ok=True)
    _keep_file().write_text(json.dumps(notes, indent=2), encoding="utf-8")
    return notes
