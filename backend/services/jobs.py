"""Thread-backed async job queue for non-blocking file conversions and OCR tasks."""

from __future__ import annotations

import threading
import uuid
from concurrent.futures import ThreadPoolExecutor
from typing import Any, Optional

from backend.config import CONVERT_DIR, safe_resolve
from backend.services.converter import convert_uploaded_document

_EXECUTOR = ThreadPoolExecutor(max_workers=2, thread_name_prefix="fastmojo-job")
_LOCK = threading.Lock()
_JOBS: dict[str, dict[str, Any]] = {}
_MAX_JOBS = 120


def _prune_old_jobs() -> None:
    if len(_JOBS) <= _MAX_JOBS:
        return
    removable = [jid for jid, j in _JOBS.items() if j["status"] in ("completed", "failed", "cancelled")]
    for jid in removable[: len(_JOBS) - _MAX_JOBS]:
        _JOBS.pop(jid, None)


def _run_convert_worker(
    job_id: str,
    filename: str,
    content: bytes,
    target_format: Optional[str],
    quality: Optional[int],
    scale: Optional[int],
    bitrate: Optional[str],
) -> None:
    with _LOCK:
        job = _JOBS.get(job_id)
        if not job or job["status"] == "cancelled":
            return
        job["status"] = "running"
        job["progress"] = 35
        job["stage"] = f"Converting {filename}…"

    try:
        result = convert_uploaded_document(
            filename,
            content,
            target_format=target_format,
            quality=quality,
            scale=scale,
            bitrate=bitrate,
        )
    except Exception as exc:
        with _LOCK:
            job = _JOBS.get(job_id)
            if job and job["status"] != "cancelled":
                job["status"] = "failed"
                job["progress"] = 100
                job["stage"] = "Failed"
                job["error"] = str(exc)
        return

    with _LOCK:
        job = _JOBS.get(job_id)
        was_cancelled = not job or job["status"] == "cancelled"
    if was_cancelled:
        out_name = result.get("filename") if result.get("success") else None
        if out_name:
            try:
                safe_resolve(CONVERT_DIR, str(out_name)).unlink(missing_ok=True)
            except Exception:
                pass
        return

    with _LOCK:
        job = _JOBS.get(job_id)
        if not job or job["status"] == "cancelled":
            return
        if result.get("success"):
            job["status"] = "completed"
            job["progress"] = 100
            job["stage"] = "Completed"
            job["filename"] = result.get("filename")
            job["direction"] = result.get("direction")
        else:
            job["status"] = "failed"
            job["progress"] = 100
            job["stage"] = "Failed"
            job["error"] = result.get("error") or "Conversion failed"


def submit_convert_job(
    filename: str,
    content: bytes,
    target_format: Optional[str] = None,
    quality: Optional[int] = None,
    scale: Optional[int] = None,
    bitrate: Optional[str] = None,
) -> dict[str, Any]:
    """Enqueue a conversion job and return its ``job_id`` immediately."""
    job_id = uuid.uuid4().hex[:12]
    with _LOCK:
        _prune_old_jobs()
        _JOBS[job_id] = {
            "job_id": job_id,
            "source_name": filename,
            "status": "queued",
            "progress": 10,
            "stage": "Queued",
            "filename": None,
            "direction": None,
            "error": None,
        }
    _EXECUTOR.submit(
        _run_convert_worker,
        job_id,
        filename,
        content,
        target_format,
        quality,
        scale,
        bitrate,
    )
    return {"success": True, "job_id": job_id}


def get_job_status(job_id: str) -> dict[str, Any]:
    """Return a snapshot of a queued, running, or completed job."""
    with _LOCK:
        job = _JOBS.get(job_id)
        if not job:
            return {"success": False, "error": "Job not found"}
        return {"success": True, **dict(job)}


def cancel_job(job_id: str) -> dict[str, Any]:
    """Mark a queued or running job as cancelled."""
    with _LOCK:
        job = _JOBS.get(job_id)
        if not job:
            return {"success": False, "error": "Job not found"}
        if job["status"] in ("queued", "running"):
            job["status"] = "cancelled"
            job["progress"] = 100
            job["stage"] = "Cancelled"
            job["error"] = "Cancelled by user"
        return {"success": True, **dict(job)}
