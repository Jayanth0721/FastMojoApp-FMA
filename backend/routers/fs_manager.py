"""Filesystem explorer API (Phase A): roots, listing, stat, mutations, undo/redo, Quick Look helpers."""

from __future__ import annotations

import asyncio
import os
from typing import Any

from fastapi import APIRouter, HTTPException, Request
from fastapi.responses import Response
from pydantic import BaseModel

from backend.services import fs_jobs, fs_manager
from backend.services.storage_db import get_settings

router = APIRouter()


class MkdirRequest(BaseModel):
    parent: str
    name: str


class RenameRequest(BaseModel):
    path: str
    new_name: str


class CopyMoveRequest(BaseModel):
    sources: list[str]
    dest: str


class DeleteRequest(BaseModel):
    paths: list[str]
    trash: bool = True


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
            detail="Local file manager is only accessible on this device.",
        )


async def _run_bounded(func, *args, **kwargs):
    """Run blocking filesystem work off the event loop with a short timeout."""
    try:
        return await asyncio.wait_for(
            asyncio.to_thread(func, *args, **kwargs),
            timeout=fs_manager.FS_OP_TIMEOUT_SEC,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(
            status_code=504,
            detail="Filesystem operation timed out (path may be offline or unreachable)",
        ) from exc


@router.get("/api/fs/roots")
def fs_roots(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_manager.list_roots()


@router.get("/api/fs/category-counts")
async def fs_category_counts(request: Request) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(fs_manager.device_category_counts)


@router.get("/api/fs/list")
async def fs_list(
    request: Request,
    path: str,
    sort: str = "name",
    order: str = "asc",
    show_hidden: bool = False,
    cursor: str | None = None,
    limit: int = fs_manager.DEFAULT_LIST_LIMIT,
) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(
        fs_manager.list_directory,
        path,
        sort=sort,
        order=order,
        show_hidden=show_hidden,
        cursor=cursor,
        limit=limit,
    )


@router.get("/api/fs/stat")
async def fs_stat(request: Request, path: str, recursive: bool = False) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(fs_manager.stat_path, path, recursive=recursive)


@router.post("/api/fs/mkdir")
async def fs_mkdir(request: Request, payload: MkdirRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.make_directory, payload.parent, payload.name)


@router.post("/api/fs/rename")
async def fs_rename(request: Request, payload: RenameRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.rename_path, payload.path, payload.new_name)


@router.post("/api/fs/copy")
async def fs_copy(request: Request, payload: CopyMoveRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.copy_paths, payload.sources, payload.dest)


@router.post("/api/fs/move")
async def fs_move(request: Request, payload: CopyMoveRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.move_paths, payload.sources, payload.dest)


@router.post("/api/fs/delete")
async def fs_delete(request: Request, payload: DeleteRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.delete_paths, payload.paths, payload.trash)


@router.get("/api/fs/journal")
def fs_journal(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_manager.journal_state()


@router.post("/api/fs/undo")
async def fs_undo(request: Request) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.undo_last)


@router.post("/api/fs/redo")
async def fs_redo(request: Request) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_manager.redo_last)


@router.get("/api/fs/raw")
def fs_raw(request: Request, path: str) -> Response:
    _require_local(request)
    return fs_manager.build_raw_file_response(path, request)


@router.get("/api/fs/thumbnail")
async def fs_thumbnail(
    request: Request,
    path: str,
    size: int = fs_manager.THUMB_DEFAULT_SIZE,
) -> Response:
    _require_local(request)
    return await _run_bounded(fs_manager.build_thumbnail_response, path, size=size)


@router.get("/api/fs/text")
async def fs_text(request: Request, path: str, max_bytes: int = fs_manager.MAX_TEXT_PREVIEW_BYTES) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(fs_manager.read_text_preview, path, max_bytes=max_bytes)


def _extract_office_preview_sync(raw_path: str) -> dict[str, Any]:
    import posixpath
    import re
    import urllib.parse
    import zipfile
    import xml.etree.ElementTree as ET
    from pathlib import Path

    p = Path(raw_path).expanduser()
    if not p.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    ext = p.suffix.lower().lstrip(".")

    def media_url(entry_name: str) -> str:
        return (
            "/api/fs/office-media?path="
            + urllib.parse.quote(raw_path, safe="")
            + "&entry="
            + urllib.parse.quote(entry_name, safe="")
        )

    def local(tag: str) -> str:
        return tag.rsplit("}", 1)[-1] if "}" in tag else tag

    def img_mime(name: str) -> str | None:
        e = name.rsplit(".", 1)[-1].lower() if "." in name else ""
        return {
            "png": "image/png",
            "jpg": "image/jpeg",
            "jpeg": "image/jpeg",
            "gif": "image/gif",
            "webp": "image/webp",
            "bmp": "image/bmp",
            "svg": "image/svg+xml",
        }.get(e)

    def read_rels(zf: zipfile.ZipFile, rels_name: str, base_dir: str, max_imgs: int) -> tuple[list[str], list[str]]:
        imgs: list[str] = []
        links: list[str] = []
        if rels_name not in zf.namelist():
            return imgs, links
        try:
            rr = ET.fromstring(zf.read(rels_name))
        except Exception:
            return imgs, links
        for el in rr.iter():
            if local(el.tag) != "Relationship":
                continue
            rtype = (el.attrib.get("Type") or "").lower()
            target = (el.attrib.get("Target") or "").strip()
            tmode = (el.attrib.get("TargetMode") or "").lower()
            if tmode == "external" and ("hyperlink" in rtype or target.startswith(("http://", "https://"))):
                if target.startswith(("http://", "https://", "mailto:")) and target not in links and len(links) < 24:
                    links.append(target)
            elif "/image" in rtype and len(imgs) < max_imgs:
                resolved = posixpath.normpath(posixpath.join(base_dir, target.replace("\\", "/"))).lstrip("/")
                mime = img_mime(resolved)
                if mime and resolved in zf.namelist():
                    try:
                        info = zf.getinfo(resolved)
                        if 0 < info.file_size <= 2 * 1024 * 1024 and (resolved.startswith("word/media/") or resolved.startswith("ppt/media/")):
                            url = media_url(resolved)
                            if url not in imgs:
                                imgs.append(url)
                    except Exception:
                        pass
        return imgs, links

    def col_idx(cell_ref: str) -> int:
        col = 0
        for ch in cell_ref:
            if ch.isalpha():
                col = col * 26 + (ord(ch.upper()) - ord("A") + 1)
            else:
                break
        return max(0, col - 1)

    with zipfile.ZipFile(p, "r") as zf:
        if ext == "docx":
            data = zf.read("word/document.xml")
            root = ET.fromstring(data)
            blocks: list[dict[str, str]] = []
            rows: list[list[str]] = []
            truncated = False
            body = next((el for el in root.iter() if local(el.tag) == "body"), root)
            for child in body:
                tag = local(child.tag)
                if tag == "p":
                    kind = "paragraph"
                    for el in child.iter():
                        lt = local(el.tag)
                        if lt == "pStyle":
                            val = next((v for k, v in el.attrib.items() if local(k) == "val"), "")
                            if "heading" in val.lower() or "title" in val.lower():
                                kind = "heading"
                        elif lt == "numPr":
                            kind = "list"
                    txt = "".join(el.text or "" for el in child.iter() if local(el.tag) == "t").strip()
                    if txt:
                        if len(blocks) < 600:
                            blocks.append({"kind": kind, "text": txt})
                        else:
                            truncated = True
                elif tag == "tbl":
                    for tr in child:
                        if local(tr.tag) != "tr":
                            continue
                        row: list[str] = []
                        for tc in tr:
                            if local(tc.tag) != "tc":
                                continue
                            ct = "\n".join(
                                "".join(t.text or "" for t in pp.iter() if local(t.tag) == "t").strip()
                                for pp in tc.iter()
                                if local(pp.tag) == "p"
                            ).strip()
                            row.append(ct)
                        if row and len(rows) < 200:
                            rows.append(row[:40])
                        elif len(rows) >= 200:
                            truncated = True
            imgs, links = read_rels(zf, "word/_rels/document.xml.rels", "word", 20)
            if not imgs:
                for n in zf.namelist():
                    if len(imgs) >= 20:
                        break
                    if n.startswith("word/media/") and (mime := img_mime(n)):
                        try:
                            info = zf.getinfo(n)
                            if 0 < info.file_size <= 2 * 1024 * 1024:
                                imgs.append(media_url(n))
                        except Exception:
                            pass
            return {"kind": "docx", "sections": [{"title": "Document", "blocks": blocks, "rows": rows, "images": imgs, "links": links}], "truncated": truncated}

        if ext == "xlsx":
            shared: list[str] = []
            if "xl/sharedStrings.xml" in zf.namelist():
                sr = ET.fromstring(zf.read("xl/sharedStrings.xml"))
                for si in sr.iter():
                    if local(si.tag) == "si":
                        shared.append("".join(t.text or "" for t in si.iter() if local(t.tag) == "t"))
            names: list[str] = []
            if "xl/workbook.xml" in zf.namelist():
                wb = ET.fromstring(zf.read("xl/workbook.xml"))
                for sh in wb.iter():
                    if local(sh.tag) == "sheet":
                        nm = next((v for k, v in sh.attrib.items() if local(k) == "name"), "")
                        if nm:
                            names.append(nm)
            sheets = sorted(
                (
                    (int(m.group(1)), n)
                    for n in zf.namelist()
                    if (m := re.fullmatch(r"xl/worksheets/sheet(\d+)\.xml", n))
                ),
                key=lambda x: x[0],
            )
            truncated = len(sheets) > 10
            sections: list[dict[str, Any]] = []
            for idx, (num, sname) in enumerate(sheets[:10]):
                sh_root = ET.fromstring(zf.read(sname))
                srows: list[list[str]] = []
                for row_el in sh_root.iter():
                    if local(row_el.tag) != "row":
                        continue
                    cur: list[str] = []
                    for c_el in row_el:
                        if local(c_el.tag) != "c":
                            continue
                        ctype = next((v for k, v in c_el.attrib.items() if local(k) == "t"), "")
                        cref = next((v for k, v in c_el.attrib.items() if local(k) == "r"), "")
                        pos = col_idx(cref) if cref else len(cur)
                        val_txt = "".join(t.text or "" for t in c_el.iter() if local(t.tag) in ("v", "t")).strip()
                        if ctype == "s":
                            try:
                                val_txt = shared[int(val_txt)]
                            except Exception:
                                val_txt = ""
                        elif ctype == "b":
                            val_txt = "TRUE" if val_txt == "1" else "FALSE"
                        if pos < 40:
                            while len(cur) <= pos:
                                cur.append("")
                            cur[pos] = val_txt
                        else:
                            truncated = True
                    if any(cur):
                        if len(srows) < 200:
                            srows.append(cur)
                        else:
                            truncated = True
                sections.append({"title": names[idx] if idx < len(names) else f"Sheet {num}", "blocks": [], "rows": srows, "images": [], "links": []})
            return {"kind": "xlsx", "sections": sections, "truncated": truncated}

        if ext == "pptx":
            slides = sorted(
                (
                    (int(m.group(1)), n)
                    for n in zf.namelist()
                    if (m := re.fullmatch(r"ppt/slides/slide(\d+)\.xml", n))
                ),
                key=lambda x: x[0],
            )
            truncated = len(slides) > 120
            sections = []
            for num, sname in slides[:120]:
                sl_root = ET.fromstring(zf.read(sname))
                blocks = []
                for p_el in sl_root.iter():
                    if local(p_el.tag) != "p":
                        continue
                    txt = "".join(t.text or "" for t in p_el.iter() if local(t.tag) == "t").strip()
                    if txt:
                        blocks.append({"kind": "heading" if not blocks else "paragraph", "text": txt})
                simgs, slinks = read_rels(zf, f"ppt/slides/_rels/slide{num}.xml.rels", "ppt/slides", 8)
                sections.append({"title": f"Slide {num}", "blocks": blocks, "rows": [], "images": simgs, "links": slinks})
            return {"kind": "pptx", "sections": sections, "truncated": truncated}

    raise HTTPException(status_code=400, detail="Only .docx, .xlsx, and .pptx are supported for inline preview")


@router.get("/api/fs/office-preview")
async def fs_office_preview(request: Request, path: str) -> dict[str, Any]:
    _require_local(request)
    return await _run_bounded(_extract_office_preview_sync, path)


@router.get("/api/fs/office-media")
async def fs_office_media(request: Request, path: str, entry: str) -> Response:
    import zipfile
    from pathlib import Path
    from fastapi.responses import Response as FastResponse

    _require_local(request)
    if ".." in entry or not (entry.startswith("word/media/") or entry.startswith("ppt/media/")):
        raise HTTPException(status_code=400, detail="Invalid media entry")
    ext = entry.rsplit(".", 1)[-1].lower() if "." in entry else ""
    mime = {
        "png": "image/png",
        "jpg": "image/jpeg",
        "jpeg": "image/jpeg",
        "gif": "image/gif",
        "webp": "image/webp",
        "bmp": "image/bmp",
        "svg": "image/svg+xml",
    }.get(ext)
    if not mime:
        raise HTTPException(status_code=400, detail="Unsupported image type")
    p = Path(path).expanduser()
    if not p.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    with zipfile.ZipFile(p, "r") as zf:
        if entry not in zf.namelist():
            raise HTTPException(status_code=404, detail="Embedded image not found")
        info = zf.getinfo(entry)
        if info.file_size <= 0 or info.file_size > 2 * 1024 * 1024:
            raise HTTPException(status_code=413, detail="Embedded image exceeds size cap")
        data = zf.read(entry)
    return FastResponse(content=data, media_type=mime, headers={"Cache-Control": "private, max-age=300"})


@router.get("/api/fs/pdf-info")
async def fs_pdf_info(request: Request, path: str) -> dict[str, Any]:
    from pathlib import Path

    _require_local(request)
    p = Path(path).expanduser()
    if not p.is_file():
        raise HTTPException(status_code=404, detail="PDF not found")
    try:
        import fitz

        with fitz.open(str(p)) as doc:
            return {"page_count": len(doc)}
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Cannot read PDF: {exc}")


@router.get("/api/fs/pdf-page")
async def fs_pdf_page(request: Request, path: str, page: int = 1, scale: float = 1.5) -> Response:
    from pathlib import Path
    from fastapi.responses import Response as FastResponse

    _require_local(request)
    p = Path(path).expanduser()
    if not p.is_file():
        raise HTTPException(status_code=404, detail="PDF not found")
    clamped_scale = max(0.4, min(3.0, float(scale)))
    try:
        import fitz

        with fitz.open(str(p)) as doc:
            if len(doc) == 0:
                raise HTTPException(status_code=400, detail="PDF contains zero pages")
            idx = max(0, min(len(doc) - 1, int(page) - 1))
            mat = fitz.Matrix(clamped_scale, clamped_scale)
            pix = doc[idx].get_pixmap(matrix=mat, alpha=False)
            png_bytes = pix.tobytes("png")
    except HTTPException:
        raise
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Failed rendering PDF page: {exc}")
    return FastResponse(
        content=png_bytes,
        media_type="image/png",
        headers={"Cache-Control": "private, max-age=300"},
    )


# ---------------------------------------------------------------------------
# Phase B: background jobs, batch rename and File Shelf
# ---------------------------------------------------------------------------


class JobRequest(BaseModel):
    sources: list[str]
    dest: str | None = None
    trash: bool = True
    conflict_policy: str = "ask"


class ConflictResolveRequest(BaseModel):
    action: str
    apply_to_all: bool = False


class BatchRenameRequest(BaseModel):
    paths: list[str]
    pattern: str = "{name}"
    find: str = ""
    replace: str = ""
    use_regex: bool = False
    case: str = "none"
    start: int = 1
    step: int = 1
    dry_run: bool = True
    date: str | None = None


class ShelfPathsRequest(BaseModel):
    paths: list[str]


class ShelfDestRequest(BaseModel):
    dest: str
    conflict_policy: str = "ask"


class ShelfZipRequest(BaseModel):
    dest: str
    name: str = ""


class ShelfConvertRequest(BaseModel):
    target_format: str | None = None


@router.post("/api/fs/jobs/copy")
async def fs_jobs_copy(request: Request, payload: JobRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_jobs.submit_job, "copy", payload.sources, payload.dest, True, payload.conflict_policy
    )


@router.post("/api/fs/jobs/move")
async def fs_jobs_move(request: Request, payload: JobRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_jobs.submit_job, "move", payload.sources, payload.dest, True, payload.conflict_policy
    )


@router.post("/api/fs/jobs/delete")
async def fs_jobs_delete(request: Request, payload: JobRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_jobs.submit_job, "delete", payload.sources, None, payload.trash, "ask"
    )


@router.get("/api/fs/jobs")
def fs_jobs_list(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.list_jobs()


@router.get("/api/fs/jobs/{job_id}")
def fs_jobs_get(request: Request, job_id: str) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.get_job(job_id)


@router.post("/api/fs/jobs/{job_id}/pause")
def fs_jobs_pause(request: Request, job_id: str) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.pause_job(job_id)


@router.post("/api/fs/jobs/{job_id}/resume")
def fs_jobs_resume(request: Request, job_id: str) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.resume_job(job_id)


@router.post("/api/fs/jobs/{job_id}/cancel")
def fs_jobs_cancel(request: Request, job_id: str) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.cancel_job(job_id)


@router.post("/api/fs/jobs/{job_id}/resolve")
def fs_jobs_resolve(request: Request, job_id: str, payload: ConflictResolveRequest) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.resolve_job_conflict(job_id, payload.action, payload.apply_to_all)


@router.post("/api/fs/batch-rename")
async def fs_batch_rename(request: Request, payload: BatchRenameRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_manager.batch_rename,
        payload.paths,
        payload.pattern,
        payload.find,
        payload.replace,
        payload.use_regex,
        payload.case,
        payload.start,
        payload.step,
        payload.dry_run,
        payload.date,
    )


@router.get("/api/fs/shelf")
def fs_shelf_list(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.shelf_list()


@router.post("/api/fs/shelf/add")
def fs_shelf_add(request: Request, payload: ShelfPathsRequest) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.shelf_add(payload.paths)


@router.post("/api/fs/shelf/remove")
def fs_shelf_remove(request: Request, payload: ShelfPathsRequest) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.shelf_remove(payload.paths)


@router.post("/api/fs/shelf/clear")
def fs_shelf_clear(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.shelf_clear()


@router.post("/api/fs/shelf/copy")
async def fs_shelf_copy(request: Request, payload: ShelfDestRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_jobs.submit_job, "copy", fs_jobs.shelf_paths(), payload.dest, True, payload.conflict_policy
    )


@router.post("/api/fs/shelf/move")
async def fs_shelf_move(request: Request, payload: ShelfDestRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(
        fs_jobs.submit_job, "move", fs_jobs.shelf_paths(), payload.dest, True, payload.conflict_policy
    )


@router.post("/api/fs/shelf/zip")
async def fs_shelf_zip(request: Request, payload: ShelfZipRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_jobs.shelf_zip, payload.dest, payload.name)


@router.post("/api/fs/shelf/convert")
async def fs_shelf_convert(request: Request, payload: ShelfConvertRequest) -> dict[str, Any]:
    _require_local(request)
    return await asyncio.to_thread(fs_jobs.shelf_convert, payload.target_format)


@router.post("/api/fs/shelf/transfer")
def fs_shelf_transfer(request: Request) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.shelf_transfer(request.headers.get("host", ""))


# ---------------------------------------------------------------------------
# Phase C: index-backed structured search + archive browsing/extraction
# ---------------------------------------------------------------------------


class IndexConfigRequest(BaseModel):
    enabled: bool | None = None
    roots: list[str] | None = None
    content_search: bool | None = None


class IndexRebuildRequest(BaseModel):
    roots: list[str] | None = None


class ArchiveExtractRequest(BaseModel):
    path: str
    dest: str
    entries: list[str] | None = None


@router.get("/api/fs/search")
async def fs_search(
    request: Request,
    q: str = "",
    root: str | None = None,
    limit: int = 200,
    show_hidden: bool = False,
) -> dict[str, Any]:
    _require_local(request)
    from backend.services import fs_index

    return await _run_bounded(fs_index.search, q, root=root, limit=limit, show_hidden=show_hidden)


@router.get("/api/fs/index/status")
def fs_index_status(request: Request) -> dict[str, Any]:
    _require_local(request)
    from backend.services import fs_index

    return fs_index.index_status()


@router.post("/api/fs/index/rebuild")
async def fs_index_rebuild(
    request: Request, payload: IndexRebuildRequest | None = None
) -> dict[str, Any]:
    _require_local(request)
    from backend.services import fs_index

    data = payload.model_dump(exclude_unset=True) if payload is not None else {}
    return await asyncio.to_thread(fs_index.rebuild_index, data)


@router.post("/api/fs/index/config")
async def fs_index_config(request: Request, payload: IndexConfigRequest) -> dict[str, Any]:
    _require_local(request)
    from backend.services import fs_index

    return await asyncio.to_thread(fs_index.configure_index, payload.model_dump(exclude_unset=True))


@router.post("/api/fs/archive/extract")
async def fs_archive_extract(request: Request, payload: ArchiveExtractRequest) -> dict[str, Any]:
    _require_local(request)
    from backend.services import fs_archives

    try:
        return await asyncio.wait_for(
            asyncio.to_thread(
                fs_archives.extract_archive, payload.path, payload.dest, payload.entries
            ),
            timeout=60.0,
        )
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=504, detail="Archive extraction timed out") from exc
