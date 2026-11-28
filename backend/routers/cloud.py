"""Cloud Drive and Home Server (CasaOS, NAS, Google Drive, Dropbox) API router."""

from typing import Any
from fastapi import APIRouter, Body, Query

from backend.services.cloud import (
    browse_remote_directory,
    get_public_configs,
    import_file_from_remote,
    test_provider_connection,
    update_provider_config,
)

router = APIRouter(prefix="/api/cloud", tags=["cloud"])


@router.get("/configs")
def list_configs() -> dict[str, Any]:
    return {"configs": get_public_configs()}


@router.post("/configs/{provider}")
def save_config(provider: str, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    updated = update_provider_config(provider, payload)
    return {"success": True, "config": updated}


@router.post("/test/{provider}")
def test_connection(provider: str) -> dict[str, Any]:
    return test_provider_connection(provider)


@router.get("/browse/{provider}")
def browse(provider: str, path: str = Query("/")) -> dict[str, Any]:
    return browse_remote_directory(provider, path)


@router.post("/import")
def import_remote(payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    provider = payload.get("provider", "casaos_nas")
    remote_path = payload.get("remote_path", "")
    return import_file_from_remote(provider, remote_path)
