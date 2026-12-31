"""Performance (Task Manager) API: live read-only system snapshot."""

from __future__ import annotations

import asyncio
from typing import Any

from fastapi import APIRouter, HTTPException, Request

from backend.routers.cleaner import _require_local
from backend.services import performance

router = APIRouter()

PERFORMANCE_SNAPSHOT_TIMEOUT_SEC = 10.0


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
