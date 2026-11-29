"""Knowledge Vault filesystem storage service."""

import json
import shutil
from pathlib import Path
from typing import Any

from fastapi import HTTPException

from backend.config import VAULT_DIR, safe_resolve

ALLOWED_NOTE_EXTS = (".md", ".txt")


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


def write_vault_note(path: str, content: str) -> str:
    """Save content to an existing or new note inside ``VAULT_DIR``."""
    clean_path = _normalize_note_path(path)
    target = safe_resolve(VAULT_DIR, clean_path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8")
    return clean_path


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
