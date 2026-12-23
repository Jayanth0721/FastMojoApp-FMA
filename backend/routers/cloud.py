"""Cloud Drive and Home Server (CasaOS, NAS, Google Drive, Dropbox) API router."""

from typing import Any
from fastapi import APIRouter, Body, Query, Request

from backend.routers.fs_manager import _require_local
from backend.services.cloud import (
    browse_remote_directory,
    get_public_configs,
    import_file_from_remote,
    test_provider_connection,
    transfer_batch,
    update_provider_config,
)

router = APIRouter(prefix="/api/cloud", tags=["cloud"])


@router.get("/configs")
def list_configs(request: Request) -> dict[str, Any]:
    _require_local(request)
    return {"configs": get_public_configs()}


@router.post("/configs/{provider}")
def save_config(request: Request, provider: str, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    _require_local(request)
    updated = update_provider_config(provider, payload)
    return {"success": True, "config": updated}


@router.post("/test/{provider}")
def test_connection(request: Request, provider: str) -> dict[str, Any]:
    _require_local(request)
    return test_provider_connection(provider)


@router.get("/browse/{provider}")
def browse(request: Request, provider: str, path: str = Query("/")) -> dict[str, Any]:
    _require_local(request)
    return browse_remote_directory(provider, path)


@router.post("/import")
def import_remote(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    _require_local(request)
    provider = payload.get("provider", "casaos_nas")
    remote_path = payload.get("remote_path", "")
    return import_file_from_remote(provider, remote_path)


@router.post("/transfer")
def transfer(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    """Bounded concurrent small-file WebDAV upload/download queue (local-only)."""
    _require_local(request)
    provider = payload.get("provider", "")
    direction = payload.get("direction", "")
    items = payload.get("items", [])
    concurrency = payload.get("concurrency", 4)
    return transfer_batch(provider, direction, items, concurrency)
