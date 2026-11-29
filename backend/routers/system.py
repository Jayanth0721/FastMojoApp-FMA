"""System health, storage configuration, and folder-picker diagnostics endpoints."""

import subprocess
import sys
from typing import Optional

from fastapi import APIRouter
from pydantic import BaseModel

import backend.config as cfg
from backend.services.converter import get_converter_capabilities
from backend.services.media import has_ffprobe, has_pillow

router = APIRouter()


class StorageUpdateRequest(BaseModel):
    workspace_root: Optional[str] = None
    uploads: Optional[str] = None
    converted: Optional[str] = None
    vault: Optional[str] = None
    create_missing: bool = True
    setup_completed: Optional[bool] = None
    permissions: Optional[dict[str, bool]] = None


def _build_health_payload() -> dict:
    # Include cfg.UPLOAD_DIR etc. while exposing setup_completed & permissions
    storage = cfg.get_storage_state()
    storage["uploads"] = str(cfg.UPLOAD_DIR)
    storage["converted"] = str(cfg.CONVERT_DIR)
    storage["vault"] = str(cfg.VAULT_DIR)
    return {
        "status": "ok",
        "version": "3.2.0",
        "features": ["media", "convert", "vault"],
        "capabilities": {
            **get_converter_capabilities(),
            "ffprobe": has_ffprobe(),
            "pillow": has_pillow(),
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
def get_system_storage() -> dict:
    return cfg.get_storage_state()


@router.post("/api/system/storage")
def update_system_storage(req: StorageUpdateRequest) -> dict:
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
def pick_system_folder() -> dict:
    """Open native OS folder picker dialog and return selected path."""
    script = (
        "import tkinter as tk; from tkinter import filedialog; "
        "r = tk.Tk(); r.withdraw(); r.attributes('-topmost', True); "
        "p = filedialog.askdirectory(title='Select FastMojo Storage Folder'); "
        "print(p or '', end='')"
    )
    try:
        proc = subprocess.run(
            [sys.executable, "-c", script],
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
        )
        chosen = proc.stdout.strip()
        return {"success": True, "path": chosen, "cancelled": not bool(chosen)}
    except Exception as exc:
        return {"success": False, "path": "", "cancelled": True, "error": str(exc)}
