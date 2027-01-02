"""System health, storage configuration, and folder-picker diagnostics endpoints."""

import json
import re
import shutil
import subprocess
import sys
import urllib.error
import urllib.request
from typing import Any, Optional

from fastapi import APIRouter, Body, Depends, Request
from fastapi.responses import Response, StreamingResponse
from pydantic import BaseModel

from backend.config import BASE_DIR
import backend.config as cfg
from backend.routers.fs_manager import _require_local
from backend.services.security import MAX_UPDATE_DOWNLOAD_BYTES
from backend.services.converter import get_converter_capabilities
from backend.services.media import has_ffprobe, has_pillow
from backend.services.party import detect_lan_ip, get_projector_status, set_manual_projector_mode
from backend.services.pdf_studio import WIN_OCR_SCRIPT
from backend.services.storage_db import (
    build_full_backup_zip,
    get_settings,
    subscribe_events,
    update_settings,
)

router = APIRouter()


class StorageUpdateRequest(BaseModel):
    workspace_root: Optional[str] = None
    uploads: Optional[str] = None
    converted: Optional[str] = None
    vault: Optional[str] = None
    create_missing: bool = True
    setup_completed: Optional[bool] = None
    permissions: Optional[dict[str, bool]] = None


class ProjectorToggleRequest(BaseModel):
    enabled: bool = True


def _has_pdf_editor() -> bool:
    try:
        import pypdf  # noqa: F401
        import reportlab  # noqa: F401

        return True
    except ImportError:
        return False


def _has_local_ocr() -> bool:
    return bool(shutil.which("tesseract") or (sys.platform == "win32" and WIN_OCR_SCRIPT.exists()))


APP_VERSION = "0.9.100"
GITHUB_LATEST_RELEASE_API = "https://api.github.com/repos/Jayanth0721/FastMojoApp-FMA/releases/latest"
GITHUB_LATEST_RELEASE_PAGE = "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest"


def parse_version_tuple(raw: str) -> tuple[int, ...]:
    cleaned = (raw or "").strip().lstrip("vV")
    cleaned = cleaned.split("-", 1)[0].split("+", 1)[0]
    parts = [int(p) for p in re.findall(r"\d+", cleaned)]
    while len(parts) > 1 and parts[-1] == 0:
        parts.pop()
    return tuple(parts) if parts else (0,)


def is_newer_version(latest: str, current: str) -> bool:
    lat = list(parse_version_tuple(latest))
    cur = list(parse_version_tuple(current))
    width = max(len(lat), len(cur))
    lat.extend([0] * (width - len(lat)))
    cur.extend([0] * (width - len(cur)))
    return tuple(lat) > tuple(cur)


def _safe_https_url(url: str, fallback: str) -> str:
    candidate = (url or "").strip()
    return candidate if candidate.startswith("https://") else fallback


def build_update_payload(
    release: dict[str, Any],
    current_version: str = APP_VERSION,
    platform_name: str = "windows",
) -> dict[str, Any]:
    tag = str(release.get("tag_name") or "").strip()
    latest_version = tag.lstrip("vV") or current_version
    release_url = _safe_https_url(str(release.get("html_url") or ""), GITHUB_LATEST_RELEASE_PAGE)
    assets = release.get("assets") if isinstance(release.get("assets"), list) else []

    preferred = (
        ("fastmojoapp-android-arm64.apk", ".apk")
        if platform_name == "android"
        else ("fastmojoapp-setup.exe", "fastmojoapp-windows-x64.zip", ".exe")
    )
    chosen_name = ""
    chosen_url = ""
    for want in preferred:
        for asset in assets:
            if not isinstance(asset, dict):
                continue
            name = str(asset.get("name") or "")
            dl = str(asset.get("browser_download_url") or "")
            low = name.lower()
            matched = low.endswith(want) if want.startswith(".") else low == want
            if matched and dl.startswith("https://"):
                chosen_name = name
                chosen_url = dl
                break
        if chosen_url:
            break

    notes = str(release.get("body") or "").strip()
    if len(notes) > 800:
        notes = notes[:797].rstrip() + "..."

    return {
        "current_version": current_version,
        "latest_version": latest_version,
        "update_available": is_newer_version(latest_version, current_version),
        "platform": platform_name,
        "release_name": str(release.get("name") or tag or f"FastMojoApp v{latest_version}"),
        "release_url": release_url,
        "download_url": chosen_url or release_url,
        "asset_name": chosen_name,
        "release_notes": notes,
        "checked_ok": True,
    }


def _build_health_payload() -> dict:
    # Fast, non-blocking probe using binary existence (no cold subprocess spawn on startup).
    # Include cfg.UPLOAD_DIR etc. while exposing setup_completed & permissions
    storage = cfg.get_storage_state()
    storage["uploads"] = str(cfg.UPLOAD_DIR)
    storage["converted"] = str(cfg.CONVERT_DIR)
    storage["vault"] = str(cfg.VAULT_DIR)
    return {
        "status": "ok",
        "version": APP_VERSION,
        "lan_ip": detect_lan_ip(),
        "features": ["media", "convert", "vault"],
        "capabilities": {
            **get_converter_capabilities(),
            "ffprobe": has_ffprobe(),
            "pillow": has_pillow(),
            "pdf_editor": _has_pdf_editor(),
            "ocr": _has_local_ocr(),
        },
        "storage": storage,
    }


@router.get("/health")
def health() -> dict:
    return _build_health_payload()


@router.get("/api/health")
def api_health() -> dict:
    return _build_health_payload()


@router.get("/api/system/storage")
def get_system_storage(request: Request) -> dict:
    _require_local(request)
    return cfg.get_storage_state()


@router.post("/api/system/storage")
def update_system_storage(request: Request, req: StorageUpdateRequest) -> dict:
    _require_local(request)
    state = cfg.update_storage_directories(
        workspace_root=req.workspace_root,
        uploads=req.uploads,
        converted=req.converted,
        vault=req.vault,
        setup_completed=req.setup_completed,
        permissions=req.permissions,
        create_missing=req.create_missing,
    )
    return {"success": True, "storage": state}


@router.post("/api/system/pick-folder")
def pick_system_folder(request: Request) -> dict:
    """Open native OS folder picker dialog and return selected path."""
    _require_local(request)
    if sys.platform == "win32":
        ps_script = (
            "Add-Type -AssemblyName System.Windows.Forms; "
            "$d = New-Object System.Windows.Forms.FolderBrowserDialog; "
            "$d.Description = 'Select FastMojo Storage Folder'; "
            "$d.UseDescriptionForTitle = $true; "
            "if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.SelectedPath }"
        )
        cmd = ["powershell", "-NoProfile", "-STA", "-Command", ps_script]
    else:
        script = (
            "import tkinter as tk; from tkinter import filedialog; "
            "r = tk.Tk(); r.withdraw(); r.attributes('-topmost', True); "
            "p = filedialog.askdirectory(title='Select FastMojo Storage Folder'); "
            "print(p or '', end='')"
        )
        cmd = [sys.executable, "-c", script]
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
            **cfg.hidden_subprocess_kwargs(),
        )
        chosen = proc.stdout.strip()
        return {"success": True, "path": chosen, "cancelled": not bool(chosen)}
    except Exception as exc:
        return {"success": False, "path": "", "cancelled": True, "error": str(exc)}


@router.post("/api/system/pick-file")
def pick_system_file(request: Request) -> dict:
    """Open native OS media file picker dialog and register the file for local streaming."""
    _require_local(request)
    from backend.services.media import register_direct_local_file

    if sys.platform == "win32":
        ps_script = (
            "Add-Type -AssemblyName System.Windows.Forms; "
            "$d = New-Object System.Windows.Forms.OpenFileDialog; "
            "$d.Title = 'Open Media File in FastMojoApp'; "
            "$d.Filter = 'Media Files|*.mp4;*.mkv;*.avi;*.mov;*.webm;*.flv;*.wmv;*.m4v;*.mp3;*.wav;*.flac;*.ogg;*.m4a;*.mp4a;*.aac;*.wma;*.ac3;*.eac3;*.jpg;*.jpeg;*.png;*.webp|All Files|*.*'; "
            "if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.FileName }"
        )
        cmd = ["powershell", "-NoProfile", "-STA", "-Command", ps_script]
    else:
        return {"success": False, "cancelled": True, "item": None, "error": "Unsupported on this OS"}
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
            **cfg.hidden_subprocess_kwargs(),
        )
        chosen = proc.stdout.strip()
        if not chosen:
            return {"success": True, "cancelled": True, "item": None}
        item = register_direct_local_file(chosen)
        if not item:
            return {"success": False, "cancelled": False, "item": None, "error": "Unsupported media file"}
        return {"success": True, "cancelled": False, "item": item}
    except Exception as exc:
        return {"success": False, "cancelled": True, "item": None, "error": str(exc)}


@router.post("/api/system/pick-files")
def pick_system_files(request: Request) -> dict:
    """Open native OS multi-select media file picker and register every file cleanly."""
    _require_local(request)
    from backend.services.media import register_direct_local_file

    if sys.platform == "win32":
        ps_script = (
            "Add-Type -AssemblyName System.Windows.Forms; "
            "$d = New-Object System.Windows.Forms.OpenFileDialog; "
            "$d.Title = 'Add Media Files to Local Library (0 Upload)'; "
            "$d.Multiselect = $true; "
            "$d.Filter = 'Media Files|*.mp4;*.mkv;*.avi;*.mov;*.webm;*.flv;*.wmv;*.m4v;*.mp3;*.wav;*.flac;*.ogg;*.m4a;*.mp4a;*.aac;*.wma;*.ac3;*.eac3;*.jpg;*.jpeg;*.png;*.webp|All Files|*.*'; "
            "if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { $d.FileNames | ForEach-Object { Write-Output $_ } }"
        )
        cmd = ["powershell", "-NoProfile", "-STA", "-Command", ps_script]
    else:
        return {"success": False, "cancelled": True, "items": [], "error": "Unsupported on this OS"}
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
            **cfg.hidden_subprocess_kwargs(),
        )
        paths = [line.strip() for line in proc.stdout.splitlines() if line.strip()]
        if not paths:
            return {"success": True, "cancelled": True, "items": []}
        items = [it for p in paths if (it := register_direct_local_file(p)) is not None]
        return {"success": True, "cancelled": False, "items": items}
    except Exception as exc:
        return {"success": False, "cancelled": True, "items": [], "error": str(exc)}


@router.get("/api/settings")
def get_app_settings(request: Request) -> dict[str, Any]:
    _require_local(request)
    return get_settings()


@router.patch("/api/settings")
def patch_app_settings(request: Request, patch: dict[str, Any] = Body(...)) -> dict[str, Any]:
    _require_local(request)
    return {"success": True, "settings": update_settings(patch)}


@router.get("/api/backup/export")
def export_full_backup(request: Request) -> Response:
    _require_local(request)
    payload = build_full_backup_zip()
    return Response(
        content=payload,
        media_type="application/zip",
        headers={"Content-Disposition": 'attachment; filename="FastMojo_Full_Backup.zip"'},
    )


@router.get("/api/events")
async def sse_events(request: Request) -> StreamingResponse:
    _require_local(request)
    return StreamingResponse(
        subscribe_events(),
        media_type="text/event-stream",
        headers={"Cache-Control": "no-cache", "X-Accel-Buffering": "no"},
    )


@router.get("/api/system/projector")
def get_projector_state(request: Request) -> dict[str, Any]:
    _require_local(request)
    return get_projector_status()


@router.post("/api/system/projector")
def toggle_projector_state(request: Request, req: ProjectorToggleRequest) -> dict[str, Any]:
    _require_local(request)
    return set_manual_projector_mode(req.enabled)


def _require_local_dep(request: Request) -> None:
    _require_local(request)


@router.get("/api/system/check-update", dependencies=[Depends(_require_local_dep)])
def check_update() -> dict[str, Any]:
    """Query GitHub latest release for the current desktop platform (fails quietly when offline)."""
    platform_name = "windows" if sys.platform == "win32" else sys.platform
    req = urllib.request.Request(
        GITHUB_LATEST_RELEASE_API,
        headers={
            "Accept": "application/vnd.github+json",
            "User-Agent": f"FastMojoApp/{APP_VERSION}",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=4.0) as resp:
            raw = resp.read(512 * 1024)
        payload = json.loads(raw.decode("utf-8", errors="replace"))
        if not isinstance(payload, dict):
            raise ValueError("Unexpected release payload")
        return build_update_payload(payload, current_version=APP_VERSION, platform_name=platform_name)
    except (urllib.error.URLError, TimeoutError, OSError, ValueError, json.JSONDecodeError):
        return {
            "current_version": APP_VERSION,
            "latest_version": APP_VERSION,
            "update_available": False,
            "platform": platform_name,
            "release_name": "",
            "release_url": GITHUB_LATEST_RELEASE_PAGE,
            "download_url": GITHUB_LATEST_RELEASE_PAGE,
            "asset_name": "",
            "release_notes": "",
            "checked_ok": False,
        }


import os as _os
import threading as _threading
from pathlib import Path as _Path

_UPDATE_DL_LOCK = _threading.Lock()
_UPDATE_DL_STATE: dict[str, Any] = {
    "status": "idle",
    "downloaded_bytes": 0,
    "total_bytes": 0,
    "percent": 0.0,
    "file_path": "",
    "asset_name": "",
    "error": "",
}


class UpdateDownloadRequest(BaseModel):
    download_url: str
    asset_name: str = ""


def _is_allowed_update_url(url: str) -> bool:
    u = (url or "").strip()
    return u.startswith("https://github.com/Jayanth0721/FastMojoApp-FMA/") or u.startswith(
        "https://objects.githubusercontent.com/"
    )


def _safe_update_filename(raw_name: str, url: str) -> str:
    candidate = _Path((raw_name or "").strip()).name
    if not candidate:
        candidate = _Path(url.split("?", 1)[0]).name or "FastMojoApp-Setup.exe"
    cleaned = re.sub(r"[^A-Za-z0-9._-]", "_", candidate)
    return cleaned or "FastMojoApp-Setup.exe"


def _run_update_download_worker(url: str, asset_name: str) -> None:
    target_dir = _Path.home() / "Downloads" / "FastMojoApp-Updates"
    try:
        target_dir.mkdir(parents=True, exist_ok=True)
    except OSError:
        import tempfile

        target_dir = _Path(tempfile.gettempdir()) / "FastMojoApp-Updates"
        target_dir.mkdir(parents=True, exist_ok=True)

    dest = target_dir / asset_name
    tmp = target_dir / f".{asset_name}.part"
    try:
        req = urllib.request.Request(
            url,
            headers={"User-Agent": f"FastMojoApp/{APP_VERSION}"},
        )
        with urllib.request.urlopen(req, timeout=30.0) as resp:
            ctype = (resp.headers.get("Content-Type") or "").lower()
            if "text/html" in ctype:
                raise RuntimeError("Download server returned an HTML page instead of the installer.")
            total = int(resp.headers.get("Content-Length") or 0)
            downloaded = 0
            with _UPDATE_DL_LOCK:
                _UPDATE_DL_STATE.update(
                    {
                        "status": "downloading",
                        "downloaded_bytes": 0,
                        "total_bytes": total,
                        "percent": 0.0,
                        "file_path": "",
                        "asset_name": asset_name,
                        "error": "",
                    }
                )
            first_bytes = b""
            with tmp.open("wb") as out:
                while True:
                    chunk = resp.read(65536)
                    if not chunk:
                        break
                    downloaded += len(chunk)
                    if downloaded > MAX_UPDATE_DOWNLOAD_BYTES:
                        raise RuntimeError("Update download exceeds size limit.")
                    if len(first_bytes) < 2:
                        first_bytes += chunk[: 2 - len(first_bytes)]
                    out.write(chunk)
                    pct = round((downloaded / total) * 100.0, 1) if total > 0 else 0.0
                    with _UPDATE_DL_LOCK:
                        _UPDATE_DL_STATE["downloaded_bytes"] = downloaded
                        _UPDATE_DL_STATE["percent"] = pct
                out.flush()
                _os.fsync(out.fileno())
        if total > 0 and downloaded != total:
            raise RuntimeError(f"Incomplete download ({downloaded}/{total} bytes) — please retry.")
        if downloaded < 4096:
            raise RuntimeError(f"Downloaded file is too small ({downloaded} bytes) — please retry.")
        lower_name = asset_name.lower()
        if lower_name.endswith(".exe") and first_bytes != b"MZ":
            raise RuntimeError("Downloaded .exe is corrupted (invalid PE header) — please retry.")
        if lower_name.endswith(".apk") and first_bytes != b"PK":
            raise RuntimeError("Downloaded .apk is corrupted (invalid APK header) — please retry.")
        tmp.replace(dest)
        with _UPDATE_DL_LOCK:
            _UPDATE_DL_STATE.update(
                {
                    "status": "done",
                    "downloaded_bytes": dest.stat().st_size,
                    "total_bytes": max(total, dest.stat().st_size),
                    "percent": 100.0,
                    "file_path": str(dest),
                    "asset_name": asset_name,
                    "error": "",
                }
            )
    except Exception as exc:
        try:
            tmp.unlink(missing_ok=True)
        except OSError:
            pass
        with _UPDATE_DL_LOCK:
            _UPDATE_DL_STATE.update(
                {
                    "status": "error",
                    "error": str(exc)[:240],
                }
            )


@router.post("/api/system/download-update")
def start_update_download(request: Request, req: UpdateDownloadRequest) -> dict[str, Any]:
    _require_local(request)
    url = (req.download_url or "").strip()
    if not _is_allowed_update_url(url):
        return {
            "status": "error",
            "downloaded_bytes": 0,
            "total_bytes": 0,
            "percent": 0.0,
            "file_path": "",
            "asset_name": "",
            "error": "Only official FastMojoApp GitHub release URLs are permitted.",
        }
    asset_name = _safe_update_filename(req.asset_name, url)
    with _UPDATE_DL_LOCK:
        if _UPDATE_DL_STATE.get("status") == "downloading":
            return dict(_UPDATE_DL_STATE)
        _UPDATE_DL_STATE.update(
            {
                "status": "downloading",
                "downloaded_bytes": 0,
                "total_bytes": 0,
                "percent": 0.0,
                "file_path": "",
                "asset_name": asset_name,
                "error": "",
            }
        )
    t = _threading.Thread(
        target=_run_update_download_worker,
        args=(url, asset_name),
        daemon=True,
    )
    t.start()
    with _UPDATE_DL_LOCK:
        return dict(_UPDATE_DL_STATE)


@router.get("/api/system/download-update/status")
def get_update_download_status(request: Request) -> dict[str, Any]:
    _require_local(request)
    with _UPDATE_DL_LOCK:
        return dict(_UPDATE_DL_STATE)


@router.post("/api/system/install-update")
def install_downloaded_update(request: Request) -> dict[str, Any]:
    _require_local(request)
    with _UPDATE_DL_LOCK:
        state = dict(_UPDATE_DL_STATE)
    path_str = state.get("file_path") or ""
    p = _Path(path_str)
    if state.get("status") != "done" or not path_str or not p.is_file():
        return {"success": False, "file_path": path_str, "message": "No downloaded update ready yet."}
    try:
        if sys.platform == "win32":
            if p.suffix.lower() == ".exe":
                with p.open("rb") as chk:
                    magic = chk.read(2)
                if magic != b"MZ":
                    return {
                        "success": False,
                        "file_path": str(p),
                        "message": "Downloaded installer is corrupted — please download the update again.",
                    }
                subprocess.Popen(
                    [str(p), "/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"],
                    close_fds=True,
                )
                return {
                    "success": True,
                    "file_path": str(p),
                    "message": f"Installing {p.name} — FastMojoApp will close and restart automatically.",
                }
            _os.startfile(str(p))
            return {"success": True, "file_path": str(p), "message": f"Launched {p.name}"}
        if sys.platform == "darwin":
            subprocess.Popen(["open", str(p)])
        else:
            subprocess.Popen(["xdg-open", str(p)])
        return {"success": True, "file_path": str(p), "message": f"Opened {p.name}"}
    except Exception as exc:
        return {"success": False, "file_path": str(p), "message": str(exc)[:200]}
