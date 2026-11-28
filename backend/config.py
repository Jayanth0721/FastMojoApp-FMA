"""Configuration, directory setup, and path safety utilities."""

from pathlib import Path
from fastapi import HTTPException

BASE_DIR = Path(__file__).resolve().parent.parent
STATIC_DIR = BASE_DIR / "static"
UPLOAD_DIR = BASE_DIR / "uploads"
CONVERT_DIR = BASE_DIR / "converted"
VAULT_DIR = BASE_DIR / "vault"
TARGET_WEB_DIR = (
    BASE_DIR / "frontend" / "target" / "dx" / "fastmojo-ui" / "release" / "web" / "public"
)
DIST_WEB_DIR = BASE_DIR / "frontend" / "dist" / "public"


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
AUDIO_EXTENSIONS = {".mp3", ".wav", ".flac", ".ogg", ".m4a", ".aac", ".wma"}
IMAGE_EXTENSIONS = {".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".svg", ".tiff"}

CORS_ORIGINS = [
    "http://127.0.0.1:8000",
    "http://localhost:8000",
    "http://127.0.0.1:8080",
    "http://localhost:8080",
    "null",
    "file://",
    "dioxus://index.html",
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
    """Extract and validate a plain filename without directory components."""
    if not filename or "\x00" in filename:
        raise HTTPException(status_code=400, detail="Invalid filename")
    name = Path(filename).name.strip()
    if not name or name in {".", ".."}:
        raise HTTPException(status_code=400, detail="Invalid filename")
    return name
