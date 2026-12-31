"""Cleaner (Space Analyzer) API: folder sizes, largest files, junk summary and duplicates."""

from __future__ import annotations

import asyncio
import os
from typing import Any

from fastapi import APIRouter, HTTPException, Request
from pydantic import BaseModel

from backend.services import cleaner, cleaner_leftovers
from backend.services.storage_db import get_settings

router = APIRouter()

CLEANER_SCAN_TIMEOUT_SEC = 45.0
CLEANER_DUPLICATES_TIMEOUT_SEC = 90.0
CLEANER_LEFTOVERS_TIMEOUT_SEC = 60.0


class CleanerLeftoverDeleteRequest(BaseModel):
    paths: list[str]


def _is_remote_locked(request: Request) -> bool:
    if os.environ.get("FASTMOJO_DESKTOP_LAN_LOCK") != "1":
        return False
    if get_settings().get("lan_full_access", False):
        return False
    client_host = request.client.host if request.client else ""
    return client_host not in ("127.0.0.1", "::1", "localhost", "testclient", "")


def _require_local(request: Request) -> None:
    if _is_remote_locked(request):
        raise HTTPException(
            status_code=403,
            detail="Cleaner is only accessible on this device.",
        )


async def _run_bounded(func, timeout: float, *args, **kwargs):
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(func, *args, **kwargs),
            timeout=timeout,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(
            status_code=504,
            detail="Cleaner scan timed out (folder may be too large or offline)",
        ) from exc


@router.get("/api/cleaner/scan")
async def cleaner_scan(
    request: Request,
    path: str,
    limit: int = cleaner.DEFAULT_LIMIT,
    include_hidden: bool = False,
) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(
        cleaner.scan_space,
        CLEANER_SCAN_TIMEOUT_SEC,
        path,
        limit=limit,
        include_hidden=include_hidden,
    )


@router.get("/api/cleaner/duplicates")
async def cleaner_duplicates(
    request: Request,
    path: str,
    min_size: int = cleaner.DEFAULT_DUPLICATES_MIN_SIZE,
    include_hidden: bool = False,
) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(
        cleaner.find_duplicates,
        CLEANER_DUPLICATES_TIMEOUT_SEC,
        path,
        min_size=min_size,
        include_hidden=include_hidden,
    )


@router.get("/api/cleaner/leftovers")
async def cleaner_leftovers_scan(request: Request) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(
        cleaner_leftovers.scan_leftovers,
        CLEANER_LEFTOVERS_TIMEOUT_SEC,
    )


@router.post("/api/cleaner/leftovers/delete")
async def cleaner_leftovers_delete(
    request: Request,
    payload: CleanerLeftoverDeleteRequest,
) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(
        cleaner_leftovers.delete_leftovers,
        CLEANER_LEFTOVERS_TIMEOUT_SEC,
        payload.paths,
    )
