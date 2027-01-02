"""Configuration, directory setup, and path safety utilities."""

import json
import logging
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any
from fastapi import HTTPException

BASE_DIR = (
    Path(sys.executable).resolve().parent
    if getattr(sys, "frozen", False)
    else Path(__file__).resolve().parent.parent
)
BUNDLE_DIR = (
    Path(getattr(sys, "_MEIPASS", BASE_DIR))
    if getattr(sys, "frozen", False)
    else BASE_DIR
)
WORKSPACE_CONFIG_PATH = BASE_DIR / "workspace_config.json"
STATIC_DIR = BUNDLE_DIR / "static"
UPLOAD_DIR = BASE_DIR / "uploads"
CONVERT_DIR = BASE_DIR / "converted"
VAULT_DIR = BASE_DIR / "vault"
WORKSPACE_ROOT = str(BASE_DIR)
SETUP_COMPLETED = False
WORKSPACE_PERMISSIONS: dict[str, bool] = {
    "local_storage": True,
    "media_library": True,
    "pdf_studio": True,
    "knowledge_vault": True,
}
TARGET_WEB_DIR = (
    BUNDLE_DIR / "frontend" / "target" / "dx" / "fastmojo-ui" / "release" / "web" / "public"
)
DIST_WEB_DIR = BUNDLE_DIR / "frontend" / "dist" / "public"


def _apply_saved_storage_config() -> None:
    """Load persisted storage directories and setup flags if ``workspace_config.json`` exists."""
    global UPLOAD_DIR, CONVERT_DIR, VAULT_DIR, WORKSPACE_ROOT, SETUP_COMPLETED, WORKSPACE_PERMISSIONS
    if not WORKSPACE_CONFIG_PATH.exists():
        return
    try:
        data = json.loads(WORKSPACE_CONFIG_PATH.read_text(encoding="utf-8"))
        if isinstance(data, dict):
            if data.get("workspace_root"):
                WORKSPACE_ROOT = str(Path(str(data["workspace_root"])).expanduser())
            if data.get("uploads"):
                UPLOAD_DIR = Path(str(data["uploads"])).expanduser()
            if data.get("converted"):
                CONVERT_DIR = Path(str(data["converted"])).expanduser()
            if data.get("vault"):
                VAULT_DIR = Path(str(data["vault"])).expanduser()
            if "setup_completed" in data:
                SETUP_COMPLETED = bool(data["setup_completed"])
            perms = data.get("permissions")
            if isinstance(perms, dict):
                for key in list(WORKSPACE_PERMISSIONS.keys()):
                    if key in perms:
                        WORKSPACE_PERMISSIONS[key] = bool(perms[key])
    except (OSError, json.JSONDecodeError, ValueError, TypeError) as exc:
        logging.getLogger(__name__).warning("Ignoring invalid saved storage config: %s", exc)


_apply_saved_storage_config()


def get_storage_state() -> dict[str, Any]:
    """Return active storage paths, setup status, and granted feature permissions."""
    return {
        "workspace_root": WORKSPACE_ROOT,
        "uploads": str(UPLOAD_DIR),
        "converted": str(CONVERT_DIR),
        "vault": str(VAULT_DIR),
        "setup_completed": SETUP_COMPLETED,
        "permissions": dict(WORKSPACE_PERMISSIONS),
    }


def update_storage_directories(
    workspace_root: str | None = None,
    uploads: str | None = None,
    converted: str | None = None,
    vault: str | None = None,
    setup_completed: bool | None = None,
    permissions: dict[str, bool] | None = None,
    create_missing: bool = True,
) -> dict[str, Any]:
    """Validate, create if requested, persist, and hot-swap runtime storage directories."""
    global UPLOAD_DIR, CONVERT_DIR, VAULT_DIR, WORKSPACE_ROOT, SETUP_COMPLETED, WORKSPACE_PERMISSIONS

    new_root = Path(workspace_root.strip()).expanduser() if workspace_root and workspace_root.strip() else Path(WORKSPACE_ROOT)
    new_uploads = Path(uploads.strip()).expanduser() if uploads and uploads.strip() else (new_root / "uploads")
    new_converted = Path(converted.strip()).expanduser() if converted and converted.strip() else (new_root / "converted")
    new_vault = Path(vault.strip()).expanduser() if vault and vault.strip() else (new_root / "vault")

    if create_missing:
        for path in (new_root, new_uploads, new_converted, new_vault):
            try:
                path.mkdir(parents=True, exist_ok=True)
            except OSError as exc:
                raise HTTPException(status_code=400, detail=f"Cannot create directory {path}: {exc}") from exc
    else:
        for path in (new_uploads, new_converted, new_vault):
            if not path.exists() or not path.is_dir():
                raise HTTPException(status_code=400, detail=f"Directory does not exist: {path}")

    WORKSPACE_ROOT = str(new_root)
    UPLOAD_DIR = new_uploads
    CONVERT_DIR = new_converted
    VAULT_DIR = new_vault
    if setup_completed is not None:
        SETUP_COMPLETED = bool(setup_completed)
    if permissions is not None:
        for key in list(WORKSPACE_PERMISSIONS.keys()):
            if key in permissions:
                WORKSPACE_PERMISSIONS[key] = bool(permissions[key])

    # Propagate updated Path bindings into already-imported service modules
    for mod_name in (
        "backend.services.media",
        "backend.services.converter",
        "backend.services.vault",
        "backend.services.pdf_studio",
        "backend.services.cloud",
        "backend.routers.system",
    ):
        mod = sys.modules.get(mod_name)
        if mod is None:
            continue
        if hasattr(mod, "UPLOAD_DIR"):
            setattr(mod, "UPLOAD_DIR", UPLOAD_DIR)
        if hasattr(mod, "CONVERT_DIR"):
            setattr(mod, "CONVERT_DIR", CONVERT_DIR)
        if hasattr(mod, "VAULT_DIR"):
            setattr(mod, "VAULT_DIR", VAULT_DIR)

    state = get_storage_state()
    WORKSPACE_CONFIG_PATH.write_text(json.dumps(state, indent=2), encoding="utf-8")
    return state


def resolve_web_dir() -> Path:
    """Resolve the web bundle directory, preferring target if present or falling back to dist."""
    if TARGET_WEB_DIR.exists() and (TARGET_WEB_DIR / "index.html").exists():
        if not DIST_WEB_DIR.exists() or not (DIST_WEB_DIR / "index.html").exists():
            return TARGET_WEB_DIR
        try:
            if (TARGET_WEB_DIR / "index.html").stat().st_mtime >= (DIST_WEB_DIR / "index.html").stat().st_mtime:
                return TARGET_WEB_DIR
        except OSError:
            return TARGET_WEB_DIR
    if DIST_WEB_DIR.exists() and (DIST_WEB_DIR / "index.html").exists():
        return DIST_WEB_DIR
    return TARGET_WEB_DIR


DIOXUS_WEB_DIR = resolve_web_dir()

VIDEO_EXTENSIONS = {".mp4", ".avi", ".mkv", ".mov", ".webm", ".flv", ".wmv", ".m4v"}
AUDIO_EXTENSIONS = {".mp3", ".wav", ".flac", ".ogg", ".m4a", ".mp4a", ".aac", ".wma", ".ac3", ".eac3"}
IMAGE_EXTENSIONS = {".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".svg", ".tiff"}

CORS_ORIGINS = [
    "http://127.0.0.1:8000",
    "http://localhost:8000",
    "http://127.0.0.1:8080",
    "http://localhost:8080",
]


def ensure_directories() -> None:
    """Create required runtime directories if they do not exist."""
    for directory in (UPLOAD_DIR, CONVERT_DIR, VAULT_DIR):
        if not directory.exists():
            directory.mkdir(parents=True, exist_ok=True)


def safe_resolve(base_dir: Path, relative_path: str) -> Path:
    """Resolve a user-supplied relative path safely inside ``base_dir``.

    Raises HTTPException(400) on empty paths, null bytes, or path traversal attempts.
    """
    if not relative_path or "\x00" in relative_path:
        raise HTTPException(status_code=400, detail="Invalid path")

    cleaned = relative_path.strip().lstrip("/\\")
    if not cleaned:
        raise HTTPException(status_code=400, detail="Invalid path")

    base_resolved = base_dir.resolve()
    candidate = (base_resolved / cleaned).resolve()

    try:
        candidate.relative_to(base_resolved)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail="Path escapes target directory") from exc

    if candidate == base_resolved:
        raise HTTPException(status_code=400, detail="Invalid target path")

    return candidate


def safe_filename(filename: str) -> str:
    """Validate a plain filename without directory components or unsafe characters."""
    if not filename or "\x00" in filename:
        raise HTTPException(status_code=400, detail="Invalid filename")
    name = filename.strip()
    if not name or name in {".", ".."}:
        raise HTTPException(status_code=400, detail="Invalid filename")
    if any(sep in name for sep in ("/", "\\")):
        raise HTTPException(status_code=400, detail="Invalid filename")
    if any(ord(ch) < 32 or ord(ch) == 127 for ch in name):
        raise HTTPException(status_code=400, detail="Invalid filename")
    if os.name == "nt":
        if name.endswith((".", " ")):
            raise HTTPException(status_code=400, detail="Invalid filename")
        if any(ch in '<>:"|?*' for ch in name):
            raise HTTPException(status_code=400, detail="Invalid filename")
        stem = name.split(".", 1)[0].upper()
        reserved = {"CON", "PRN", "AUX", "NUL"} | {
            f"{prefix}{i}" for prefix in ("COM", "LPT") for i in range(1, 10)
        }
        if stem in reserved:
            raise HTTPException(status_code=400, detail="Invalid filename")
    return name


def hidden_subprocess_kwargs() -> dict[str, Any]:
    """Suppress transient black console windows on Windows GUI (--noconsole) builds."""
    if sys.platform == "win32":
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        if flags:
            return {"creationflags": flags}
    return {}


def find_bundled_binary(name: str) -> str | None:
    """Locate a CLI binary bundled beside the executable before falling back to PATH."""
    candidates = (f"{name}.exe", name) if sys.platform == "win32" else (name,)
    for root in (BASE_DIR, BUNDLE_DIR):
        for fname in candidates:
            candidate = root / fname
            if candidate.is_file():
                return str(candidate)
    return shutil.which(name)
