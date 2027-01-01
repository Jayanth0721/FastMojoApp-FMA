"""Background filesystem job queue (Phase B) and File Shelf staging tray.

Copy / move / delete jobs run on a bounded worker pool so the UI stays responsive. Each job
supports pause/resume/cancel, per-file parallel copying with live progress, and interactive
conflict resolution (``replace`` / ``skip`` / ``keep_both`` / apply-to-all). Completed work is
pushed onto the shared :mod:`backend.services.fs_manager` undo journal so ``Ctrl+Z`` / ``Ctrl+Y``
work for background jobs too.
"""

from __future__ import annotations

import os
import shutil
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from typing import Any

from fastapi import HTTPException

from backend.services import fs_manager

MAX_CONCURRENT_JOBS = 3
FILE_COPY_WORKERS = 4
CHUNK_SIZE = 1024 * 1024
JOB_HISTORY_LIMIT = 50
CONFLICT_ACTIONS = ("replace", "skip", "keep_both", "cancel")


class _JobCancelled(Exception):
    """Raised inside workers when a job is cancelled."""


class _Job:
    def __init__(
        self,
        kind: str,
        sources: list[str],
        dest: str | None,
        trash: bool = True,
        conflict_policy: str = "ask",
    ) -> None:
        self.id = uuid.uuid4().hex[:12]
        self.kind = kind
        self.sources = sources
        self.dest = dest
        self.trash = trash
        self.conflict_policy = conflict_policy
        self.status = "queued"
        self.error: str | None = None
        self.created_at = time.time()
        self.started_at: float | None = None
        self.finished_at: float | None = None
        self.total_bytes = 0
        self.done_bytes = 0
        self.total_items = len(sources)
        self.done_items = 0
        self.skipped = 0
        self.current_items: list[str] = []
        self.pending_conflict: dict[str, Any] | None = None
        self.decisions: dict[str, str] = {}
        self.result_pairs: list[list[str]] = []
        self.trash_items: list[dict[str, Any]] = []
        self.cancel_event = threading.Event()
        self.resume_event = threading.Event()
        self.resume_event.set()
        self.conflict_event = threading.Event()
        self.lock = threading.Lock()


_JOBS_LOCK = threading.Lock()
_JOBS: dict[str, _Job] = {}
_EXECUTOR: ThreadPoolExecutor | None = None


def _executor() -> ThreadPoolExecutor:
    global _EXECUTOR
    with _JOBS_LOCK:
        if _EXECUTOR is None:
            _EXECUTOR = ThreadPoolExecutor(
                max_workers=MAX_CONCURRENT_JOBS, thread_name_prefix="fma-fsjob"
            )
        return _EXECUTOR


def _measure(path: Path) -> int:
    """Best-effort total byte size of a file or directory tree."""
    try:
        if path.is_dir() and not path.is_symlink():
            total = 0
            for root, _dirs, files in os.walk(path):
                for fname in files:
                    try:
                        total += os.lstat(os.path.join(root, fname)).st_size
                    except OSError:
                        pass
            return total
        return path.lstat().st_size
    except OSError:
        return 0


def _remove_partial(target: Path) -> None:
    try:
        if target.is_dir() and not target.is_symlink():
            shutil.rmtree(target, ignore_errors=True)
        elif target.exists() or target.is_symlink():
            target.unlink(missing_ok=True)
    except OSError:
        pass


def _checkpoint(job: _Job) -> None:
    """Block while paused and raise :class:`_JobCancelled` once cancellation is requested."""
    if job.cancel_event.is_set():
        raise _JobCancelled()
    if not job.resume_event.is_set():
        with job.lock:
            if job.status != "awaiting_conflict":
                job.status = "paused"
        while not job.resume_event.wait(0.1):
            if job.cancel_event.is_set():
                raise _JobCancelled()
        if job.cancel_event.is_set():
            raise _JobCancelled()
        with job.lock:
            if job.status == "paused":
                job.status = "running"


def _keep_both_target(dest: Path, name: str, is_dir: bool) -> Path:
    if is_dir:
        stem, suffix = name, ""
    else:
        stem, suffix = os.path.splitext(name)
        if not stem:
            stem, suffix = name, ""
    idx = 1
    while True:
        cand = dest / f"{stem} ({idx}){suffix}"
        if not cand.exists() and not cand.is_symlink():
            return cand
        idx += 1


def _resolve_target(job: _Job, src: Path, dest: Path) -> Path | None:
    """Return the final destination path for ``src`` or ``None`` when the conflict is skipped."""
    target = dest / src.name
    key = os.path.normcase(str(src))
    while True:
        _checkpoint(job)
        if not (target.exists() or target.is_symlink()):
            return target
        with job.lock:
            action = job.decisions.get(key) or job.conflict_policy
            if action == "ask":
                job.pending_conflict = {
                    "source": str(src),
                    "dest": str(target),
                    "name": src.name,
                    "is_dir": bool(src.is_dir()),
                    "size": _measure(src),
                }
                job.status = "awaiting_conflict"
                job.conflict_event.clear()
        if action == "ask":
            job.conflict_event.wait()
            _checkpoint(job)
            with job.lock:
                job.pending_conflict = None
            continue
        if action == "skip":
            return None
        if action == "keep_both":
            return _keep_both_target(dest, src.name, src.is_dir())
        if action == "replace":
            try:
                if target.is_dir() and not target.is_symlink():
                    shutil.rmtree(target)
                else:
                    target.unlink()
            except OSError as exc:
                raise RuntimeError(f"Cannot replace {target.name}: {exc}") from exc
            return target
        # Unknown policy: fall back to skipping so the job can never spin forever.
        return None


def _copy_file_progress(job: _Job, src: Path, target: Path) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    with open(src, "rb") as fin, open(target, "wb") as fout:
        while True:
            _checkpoint(job)
            chunk = fin.read(CHUNK_SIZE)
            if not chunk:
                break
            fout.write(chunk)
            with job.lock:
                job.done_bytes += len(chunk)
    try:
        shutil.copystat(src, target, follow_symlinks=False)
    except OSError:
        pass


def _copy_tree_progress(job: _Job, src: Path, target: Path) -> None:
    target.mkdir(parents=True, exist_ok=True)
    try:
        shutil.copystat(src, target)
    except OSError:
        pass
    for root, dirs, files in os.walk(src):
        _checkpoint(job)
        rel = os.path.relpath(root, src)
        out_root = target if rel == "." else target / rel
        out_root.mkdir(parents=True, exist_ok=True)
        for dname in list(dirs):
            d_src = Path(root) / dname
            d_out = out_root / dname
            if d_src.is_symlink():
                dirs.remove(dname)
                try:
                    os.symlink(os.readlink(d_src), d_out)
                except OSError:
                    pass
            else:
                d_out.mkdir(parents=True, exist_ok=True)
        for fname in files:
            _checkpoint(job)
            f_src = Path(root) / fname
            f_out = out_root / fname
            if f_src.is_symlink():
                try:
                    os.symlink(os.readlink(f_src), f_out)
                except OSError:
                    pass
            else:
                _copy_file_progress(job, f_src, f_out)


def _copy_with_progress(job: _Job, src: Path, target: Path) -> None:
    if src.is_dir() and not src.is_symlink():
        _copy_tree_progress(job, src, target)
    elif src.is_symlink():
        target.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(os.readlink(src), target)
    else:
        _copy_file_progress(job, src, target)


def _run_copy(job: _Job) -> None:
    sources = [Path(s) for s in job.sources]
    dest = Path(job.dest or "")
    work: list[tuple[Path, Path]] = []
    for src in sources:
        _checkpoint(job)
        target = _resolve_target(job, src, dest)
        if target is None:
            with job.lock:
                job.skipped += 1
                job.done_items += 1
            continue
        work.append((src, target))
    if not work:
        return
    with job.lock:
        job.current_items = [src.name for src, _ in work]

    def _copy_one(pair: tuple[Path, Path]) -> None:
        src, target = pair
        _checkpoint(job)
        try:
            _copy_with_progress(job, src, target)
        except _JobCancelled:
            _remove_partial(target)
            raise
        except Exception as exc:
            _remove_partial(target)
            raise RuntimeError(f"{src.name}: {exc}") from exc
        with job.lock:
            job.result_pairs.append([str(src), str(target)])
            job.done_items += 1

    workers = min(FILE_COPY_WORKERS, len(work))
    if workers <= 1:
        for pair in work:
            _copy_one(pair)
        return

    first_exc: BaseException | None = None
    with ThreadPoolExecutor(max_workers=workers, thread_name_prefix="fma-fscopy") as ex:
        futures = [ex.submit(_copy_one, pair) for pair in work]
        for fut in as_completed(futures):
            try:
                fut.result()
            except BaseException as exc:  # noqa: BLE001 - re-raised below
                if first_exc is None or (
                    isinstance(first_exc, _JobCancelled) and not isinstance(exc, _JobCancelled)
                ):
                    first_exc = exc
                job.cancel_event.set()
    if first_exc is not None:
        raise first_exc


def _run_move(job: _Job) -> None:
    sources = [Path(s) for s in job.sources]
    dest = Path(job.dest or "")
    for src in sources:
        _checkpoint(job)
        with job.lock:
            job.current_items = [src.name]
        target = _resolve_target(job, src, dest)
        if target is None:
            with job.lock:
                job.skipped += 1
                job.done_items += 1
            continue
        try:
            size = _measure(src)
            same_device = False
            try:
                same_device = os.stat(src, follow_symlinks=False).st_dev == os.stat(dest).st_dev
            except OSError:
                same_device = False
            if same_device or src.is_symlink():
                shutil.move(str(src), str(target))
                with job.lock:
                    job.done_bytes += size
            else:
                # Cross-volume move: stream with progress, then remove the source.
                _copy_with_progress(job, src, target)
                if src.is_dir() and not src.is_symlink():
                    shutil.rmtree(src)
                else:
                    src.unlink()
        except _JobCancelled:
            if target.exists() and src.exists():
                _remove_partial(target)
            raise
        except Exception as exc:
            if target.exists() and src.exists():
                _remove_partial(target)
            raise RuntimeError(f"{src.name}: {exc}") from exc
        with job.lock:
            job.result_pairs.append([str(src), str(target)])
            job.done_items += 1


def _run_delete(job: _Job) -> None:
    sources = [Path(s) for s in job.sources]
    for src in sources:
        _checkpoint(job)
        with job.lock:
            job.current_items = [src.name]
        size = _measure(src)
        try:
            if job.trash:
                items = fs_manager._trash_paths([src])
                with job.lock:
                    job.trash_items.extend(items)
            else:
                if src.is_dir() and not src.is_symlink():
                    shutil.rmtree(src)
                else:
                    src.unlink()
        except Exception as exc:
            raise RuntimeError(f"{src.name}: {exc}") from exc
        with job.lock:
            job.done_bytes += size
            job.done_items += 1


def _journal_completed(
    job: _Job, pairs: list[list[str]], trash_items: list[dict[str, Any]]
) -> None:
    try:
        if job.kind == "copy" and pairs:
            label = f"Copy {len(pairs)} item{'s' if len(pairs) != 1 else ''}"
            fs_manager._push_journal(fs_manager._new_op("copy", label, pairs=pairs))
        elif job.kind == "move" and pairs:
            label = f"Move {len(pairs)} item{'s' if len(pairs) != 1 else ''}"
            fs_manager._push_journal(fs_manager._new_op("move", label, pairs=pairs))
        elif job.kind == "delete" and trash_items:
            label = f"Delete {len(trash_items)} item{'s' if len(trash_items) != 1 else ''}"
            fs_manager._push_journal(fs_manager._new_op("trash", label, items=trash_items))
    except Exception:
        # Journaling is best-effort; the filesystem work already succeeded.
        pass


def _run_job(job: _Job) -> None:
    try:
        with job.lock:
            if job.status == "cancelled":
                return
            job.started_at = time.time()
            job.status = "running"
        _checkpoint(job)
        total = 0
        for raw in job.sources:
            _checkpoint(job)
            total += _measure(Path(raw))
            with job.lock:
                job.total_bytes = total
        if job.kind == "copy":
            _run_copy(job)
        elif job.kind == "move":
            _run_move(job)
        elif job.kind == "delete":
            _run_delete(job)
        else:
            raise RuntimeError(f"Unknown job kind: {job.kind}")
        with job.lock:
            job.status = "completed"
    except _JobCancelled:
        with job.lock:
            job.status = "cancelled"
    except Exception as exc:  # noqa: BLE001 - surfaced through job state
        with job.lock:
            job.status = "failed"
            job.error = str(exc)
    finally:
        with job.lock:
            job.finished_at = job.finished_at or time.time()
            job.current_items = []
            job.pending_conflict = None
            pairs = list(job.result_pairs)
            trash_items = list(job.trash_items)
        if pairs or trash_items:
            _journal_completed(job, pairs, trash_items)
        try:
            changed: list[str] = []
            for _src, dst in pairs:
                changed.append(dst)
            if job.kind == "move":
                changed.extend(job.sources)
            if job.kind == "delete":
                changed.extend(job.sources)
            if changed:
                fs_manager._notify_index_changed(changed)
        except Exception:
            pass
        job.resume_event.set()
        job.conflict_event.set()


def _job_public(job: _Job) -> dict[str, Any]:
    with job.lock:
        now = time.time()
        started = job.started_at or job.created_at
        end = job.finished_at or now
        elapsed = max(0.001, end - started)
        if job.status == "completed":
            percent = 100.0
        elif job.total_bytes > 0:
            percent = min(100.0, job.done_bytes * 100.0 / job.total_bytes)
        elif job.total_items > 0:
            percent = min(100.0, job.done_items * 100.0 / job.total_items)
        else:
            percent = 0.0
        active = job.status in ("queued", "running", "paused", "awaiting_conflict")
        speed = (
            job.done_bytes / elapsed
            if job.started_at and job.status in ("running", "paused", "awaiting_conflict")
            else 0.0
        )
        remaining = max(0, job.total_bytes - job.done_bytes)
        eta = int(remaining / speed) if speed > 0 and remaining > 0 and job.status in ("running", "paused") else 0
        return {
            "id": job.id,
            "kind": job.kind,
            "status": job.status,
            "sources": list(job.sources),
            "dest": job.dest,
            "trash": job.trash,
            "conflict_policy": job.conflict_policy,
            "total_bytes": job.total_bytes,
            "done_bytes": job.done_bytes,
            "total_items": job.total_items,
            "done_items": job.done_items,
            "skipped": job.skipped,
            "percent": round(percent, 1),
            "speed_bps": round(speed, 1),
            "eta_sec": eta,
            "current_items": list(job.current_items),
            "pending_conflict": dict(job.pending_conflict) if job.pending_conflict else None,
            "error": job.error,
            "created_at": job.created_at,
            "started_at": job.started_at,
            "finished_at": job.finished_at,
            "active": active,
        }


def _get_job(job_id: str) -> _Job:
    with _JOBS_LOCK:
        job = _JOBS.get(job_id)
    if job is None:
        raise HTTPException(status_code=404, detail="Job not found")
    return job


def _prune_jobs_locked() -> None:
    finished = [j for j in _JOBS.values() if j.status in ("completed", "cancelled", "failed")]
    if len(finished) <= JOB_HISTORY_LIMIT:
        return
    finished.sort(key=lambda j: j.finished_at or j.created_at)
    for old in finished[: len(finished) - JOB_HISTORY_LIMIT]:
        _JOBS.pop(old.id, None)


def _validate_sources(sources: list[str], kind: str, dest_raw: str | None) -> tuple[list[str], str | None]:
    if not sources:
        raise HTTPException(status_code=400, detail="No source paths provided")
    resolved: list[str] = []
    seen: set[str] = set()
    for raw in sources:
        src = fs_manager.validate_fs_path(raw)
        if not src.exists() and not src.is_symlink():
            raise HTTPException(status_code=404, detail=f"Source not found: {src.name or src}")
        if src.parent == src:
            if kind == "delete":
                raise HTTPException(status_code=400, detail="Cannot delete a drive root")
            raise HTTPException(status_code=400, detail="Cannot copy or move a drive root")
        key = os.path.normcase(str(src))
        if key in seen:
            continue
        seen.add(key)
        resolved.append(str(src))
    dest: str | None = None
    if kind in ("copy", "move"):
        if not dest_raw:
            raise HTTPException(status_code=400, detail="Destination folder is required")
        dest_path = fs_manager.validate_fs_path(dest_raw)
        if not dest_path.is_dir():
            raise HTTPException(status_code=404, detail="Destination folder not found")
        for s in resolved:
            sp = Path(s)
            if sp.is_dir():
                try:
                    dest_path.relative_to(sp)
                except ValueError:
                    pass
                else:
                    raise HTTPException(status_code=400, detail="Cannot copy or move a folder into itself")
        dest = str(dest_path)
    return resolved, dest


def submit_job(
    kind: str,
    sources: list[str],
    dest: str | None = None,
    trash: bool = True,
    conflict_policy: str = "ask",
) -> dict[str, Any]:
    """Queue a copy/move/delete job and return its public snapshot."""
    if kind not in ("copy", "move", "delete"):
        raise HTTPException(status_code=400, detail="Invalid job kind")
    policy = (conflict_policy or "ask").lower()
    if policy not in ("ask", "replace", "skip", "keep_both"):
        raise HTTPException(status_code=400, detail="Invalid conflict policy")
    resolved, clean_dest = _validate_sources(sources, kind, dest)
    job = _Job(kind, resolved, clean_dest, trash=bool(trash), conflict_policy=policy)
    with _JOBS_LOCK:
        _JOBS[job.id] = job
        _prune_jobs_locked()
    _executor().submit(_run_job, job)
    return _job_public(job)


def list_jobs() -> dict[str, Any]:
    with _JOBS_LOCK:
        jobs = list(_JOBS.values())
    public = [_job_public(j) for j in jobs]
    public.sort(key=lambda j: j["created_at"], reverse=True)
    return {
        "jobs": public,
        "active_count": sum(1 for j in public if j["active"]),
    }


def get_job(job_id: str) -> dict[str, Any]:
    return _job_public(_get_job(job_id))


def pause_job(job_id: str) -> dict[str, Any]:
    job = _get_job(job_id)
    with job.lock:
        if job.status in ("completed", "cancelled", "failed"):
            raise HTTPException(status_code=409, detail="Job has already finished")
        if job.status == "awaiting_conflict":
            raise HTTPException(status_code=409, detail="Resolve the conflict before pausing")
        if job.status != "paused":
            job.resume_event.clear()
            job.status = "paused"
    return _job_public(job)


def resume_job(job_id: str) -> dict[str, Any]:
    job = _get_job(job_id)
    with job.lock:
        if job.status in ("completed", "cancelled", "failed"):
            raise HTTPException(status_code=409, detail="Job has already finished")
        if job.status != "paused":
            raise HTTPException(status_code=409, detail="Job is not paused")
        job.status = "running" if job.started_at else "queued"
        job.resume_event.set()
    return _job_public(job)


def cancel_job(job_id: str) -> dict[str, Any]:
    job = _get_job(job_id)
    with job.lock:
        if job.status in ("completed", "cancelled", "failed"):
            return _job_public(job)
        job.cancel_event.set()
        job.resume_event.set()
        job.conflict_event.set()
        if job.status in ("queued", "paused", "awaiting_conflict"):
            job.status = "cancelled"
            job.finished_at = job.finished_at or time.time()
    return _job_public(job)


def resolve_job_conflict(job_id: str, action: str, apply_to_all: bool = False) -> dict[str, Any]:
    job = _get_job(job_id)
    act = (action or "").lower()
    if act not in CONFLICT_ACTIONS:
        raise HTTPException(status_code=400, detail="Invalid conflict action")
    with job.lock:
        if job.status != "awaiting_conflict" or not job.pending_conflict:
            raise HTTPException(status_code=409, detail="Job has no pending conflict")
        conflict = job.pending_conflict
        key = os.path.normcase(conflict["source"])
        if act == "cancel":
            job.cancel_event.set()
        elif apply_to_all:
            job.conflict_policy = act
        else:
            job.decisions[key] = act
        job.conflict_event.set()
    return _job_public(job)


def reset_jobs() -> None:
    """Test helper: cancel every active job and clear job history."""
    with _JOBS_LOCK:
        jobs = list(_JOBS.values())
    for job in jobs:
        job.cancel_event.set()
        job.resume_event.set()
        job.conflict_event.set()
    deadline = time.time() + 3.0
    while time.time() < deadline:
        if all(j.status in ("completed", "cancelled", "failed") for j in jobs):
            break
        time.sleep(0.02)
    with _JOBS_LOCK:
        _JOBS.clear()


# ---------------------------------------------------------------------------
# File Shelf staging tray (in-memory, local-only)
# ---------------------------------------------------------------------------

_SHELF_LOCK = threading.Lock()
_SHELF: list[str] = []


def shelf_list() -> dict[str, Any]:
    with _SHELF_LOCK:
        raw_items = list(_SHELF)
    items: list[dict[str, Any]] = []
    for raw in raw_items:
        p = Path(raw)
        exists = p.exists() or p.is_symlink()
        is_dir = False
        size = 0
        if exists:
            try:
                is_dir = p.is_dir()
                if not is_dir:
                    size = p.stat().st_size
            except OSError:
                exists = False
        items.append({
            "path": raw,
            "name": p.name,
            "exists": exists,
            "is_dir": is_dir,
            "size": size,
        })
    return {"items": items, "count": len(items)}


def shelf_add(paths: list[str]) -> dict[str, Any]:
    if not paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    validated: list[str] = []
    for raw in paths:
        p = fs_manager.validate_fs_path(raw)
        if not p.exists() and not p.is_symlink():
            raise HTTPException(status_code=404, detail=f"Item not found: {p.name or p}")
        validated.append(str(p))
    with _SHELF_LOCK:
        existing = {os.path.normcase(x) for x in _SHELF}
        for path in validated:
            key = os.path.normcase(path)
            if key not in existing:
                existing.add(key)
                _SHELF.append(path)
    return shelf_list()


def shelf_remove(paths: list[str]) -> dict[str, Any]:
    keys = {os.path.normcase(str(fs_manager.validate_fs_path(raw))) for raw in paths}
    with _SHELF_LOCK:
        _SHELF[:] = [x for x in _SHELF if os.path.normcase(x) not in keys]
    return shelf_list()


def shelf_clear() -> dict[str, Any]:
    with _SHELF_LOCK:
        _SHELF.clear()
    return shelf_list()


def shelf_paths() -> list[str]:
    with _SHELF_LOCK:
        return list(_SHELF)


def shelf_zip(dest_raw: str, name: str = "") -> dict[str, Any]:
    return fs_manager.create_zip_archive(shelf_paths(), dest_raw, name)


def shelf_convert(target_format: str | None = None) -> dict[str, Any]:
    return fs_manager.convert_shelf_paths(shelf_paths(), target_format)


def quick_share(paths: list[str], host_header: str = "") -> dict[str, Any]:
    """Stage explicit files into uploads and open an instant LAN QR transfer session."""
    from backend.services import transfer as transfer_svc

    staged = fs_manager.stage_paths_to_uploads(paths)
    session = transfer_svc.create_transfer_session(host_header=host_header, attach_files=staged)
    return {**session, "staged": staged}


def shelf_transfer(host_header: str = "") -> dict[str, Any]:
    """Stage shelf files into uploads and open a Wi-Fi transfer session for them."""
    return quick_share(shelf_paths(), host_header)


def reset_shelf() -> None:
    with _SHELF_LOCK:
        _SHELF.clear()
