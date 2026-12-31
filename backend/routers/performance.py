"""Performance (Task Manager) API: live read-only system snapshot."""

from __future__ import annotations

import asyncio
from typing import Any

from fastapi import APIRouter, HTTPException, Request

from backend.routers.cleaner import _require_local
from backend.services import performance

router = APIRouter()

PERFORMANCE_SNAPSHOT_TIMEOUT_SEC = 10.0
PERFORMANCE_DEEP_TOOLS_TIMEOUT_SEC = 15.0


@router.get("/api/performance/snapshot")
async def performance_snapshot(request: Request) -> dict[str, Any]:
    _require_local(request)
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(performance.snapshot),
            timeout=PERFORMANCE_SNAPSHOT_TIMEOUT_SEC,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(
            status_code=504,
            detail="Performance snapshot timed out",
        ) from exc


@router.get("/api/performance/ports")
async def performance_ports(request: Request) -> dict[str, Any]:
    """Listening TCP/UDP ports with address, PID, process name and exe path."""
    _require_local(request)
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(performance.get_ports),
            timeout=PERFORMANCE_DEEP_TOOLS_TIMEOUT_SEC,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=504, detail="Port enumeration timed out") from exc


@router.get("/api/performance/locks")
async def performance_locks(request: Request, path: str = "") -> dict[str, Any]:
    """Processes holding ``path`` via Windows Restart Manager."""
    _require_local(request)
    if not path:
        raise HTTPException(status_code=400, detail="path parameter is required")
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(performance.get_file_locks, path),
            timeout=PERFORMANCE_DEEP_TOOLS_TIMEOUT_SEC,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=504, detail="File lock lookup timed out") from exc


@router.get("/api/performance/startup")
async def performance_startup(request: Request) -> dict[str, Any]:
    """Registry Run/RunOnce and Startup-folder auto-start entries."""
    _require_local(request)
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(performance.get_startup_apps),
            timeout=PERFORMANCE_DEEP_TOOLS_TIMEOUT_SEC,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=504, detail="Startup enumeration timed out") from exc
