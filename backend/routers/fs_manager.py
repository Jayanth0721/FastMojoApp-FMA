"""Filesystem explorer API (Phase A): roots, listing, stat, mutations, undo/redo, Quick Look helpers."""

from __future__ import annotations

import asyncio
import os
from pathlib import Path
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


def _shape_kind_from_prst(prst: str) -> str:
    """Classify an OOXML prstGeom preset value into an element kind for rendering."""
    if prst in ("rightArrow", "leftArrow", "upArrow", "downArrow"):
        return "arrow"
    if prst in ("bentUpArrow", "bentDownArrow", "bentRightArrow", "bentLeftArrow"):
        return "arrow"
    if prst in ("curvedDownArrow", "curvedUpArrow", "circularArrow", "uturnArrow"):
        return "arrow"
    if prst in ("line", "lineInv"):
        return "connector"
    if prst in (
        "rectangularCallout", "roundedRectangularCallout", "ovalCallout",
        "cloudCallout", "lineCallout", "lineCalloutWithBorder",
        "lineCalloutWithAccentAndBorder", "lineCallout2",
        "lineCallout2WithAccentAndBorder", "lineCallout4",
        "lineCallout4WithAccentAndBorder", "downArrowCallout",
        "leftArrowCallout", "upArrowCallout", "rightArrowCallout",
    ):
        return "callout"
    return "rect"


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


@router.get("/api/fs/trash")
def fs_trash_list(request: Request) -> dict[str, Any]:
    _require_local(request)
    trash_dir = fs_manager._internal_trash_dir()
    items: list[dict[str, Any]] = []
    total_bytes = 0
    if trash_dir.exists():
        for p in trash_dir.iterdir():
            try:
                st = p.stat()
                is_dir = p.is_dir()
                size = st.st_size if not is_dir else 0
                raw_name = p.name
                display_name = raw_name.split("__", 1)[1] if "__" in raw_name else raw_name
                total_bytes += size
                items.append({
                    "stored": str(p),
                    "name": display_name,
                    "original_path": "",
                    "size": size,
                    "modified_ms": int(st.st_mtime * 1000),
                    "is_dir": is_dir,
                })
            except OSError:
                continue
    items.sort(key=lambda x: x["modified_ms"], reverse=True)
    return {"items": items, "total_bytes": total_bytes}


class TrashRestoreRequest(BaseModel):
    stored: str


def _trash_direct_child(trash_dir: Path, raw: str) -> Path | None:
    """Return the direct child path in ``trash_dir`` without following a final symlink."""
    raw_path = Path(raw)
    if not raw_path.is_absolute():
        return None
    name = raw_path.name
    if not name or name in (".", ".."):
        return None
    try:
        parent = raw_path.parent.resolve()
    except (OSError, RuntimeError):
        return None
    if parent != trash_dir:
        return None
    candidate = trash_dir / name
    if candidate.exists() or candidate.is_symlink():
        return candidate
    return None


@router.post("/api/fs/trash/restore")
def fs_trash_restore(request: Request, payload: TrashRestoreRequest) -> dict[str, Any]:
    _require_local(request)
    stored_raw = payload.stored.strip()
    if not stored_raw:
        raise HTTPException(status_code=400, detail="Missing stored path")
    trash_dir = fs_manager._internal_trash_dir().resolve()
    stored = _trash_direct_child(trash_dir, stored_raw)
    if stored is None:
        raise HTTPException(status_code=404, detail="Trash item not found")
    raw_name = stored.name.split("__", 1)[1] if "__" in stored.name else stored.name
    from backend.config import safe_filename

    try:
        name = safe_filename(raw_name)
    except HTTPException:
        name = "restored_item"
    downloads = Path.home() / "Downloads"
    dest = downloads / name
    if dest.exists() or dest.is_symlink():
        dest = downloads / f"restored_{name}"
        idx = 2
        while dest.exists() or dest.is_symlink():
            dest = downloads / f"restored_{idx}_{name}"
            idx += 1
    dest.parent.mkdir(parents=True, exist_ok=True)
    import shutil
    try:
        shutil.move(str(stored), str(dest))
    except OSError as exc:
        raise HTTPException(status_code=409, detail=f"Restore failed: {exc}") from exc
    return {"ok": True, "restored_to": str(dest)}


@router.post("/api/fs/trash/delete")
def fs_trash_delete(request: Request, payload: dict[str, Any]) -> dict[str, Any]:
    _require_local(request)
    import shutil
    trash_dir = fs_manager._internal_trash_dir().resolve()
    raw_items = payload.get("stored") or []
    removed = 0
    for raw in raw_items:
        if not isinstance(raw, str) or not raw.strip():
            continue
        p = _trash_direct_child(trash_dir, raw.strip())
        if p is None:
            continue
        try:
            if p.is_dir() and not p.is_symlink():
                shutil.rmtree(p)
            else:
                p.unlink()
            removed += 1
        except OSError:
            continue
    return {"ok": True, "removed": removed}


@router.post("/api/fs/trash/empty")
def fs_trash_empty(request: Request) -> dict[str, Any]:
    _require_local(request)
    import shutil
    trash_dir = fs_manager._internal_trash_dir()
    removed = 0
    if trash_dir.exists():
        for p in list(trash_dir.iterdir()):
            try:
                if p.is_dir() and not p.is_symlink():
                    shutil.rmtree(p)
                else:
                    p.unlink()
                removed += 1
            except OSError:
                continue
    return {"ok": True, "removed": removed}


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

    def omml_text(el: ET.Element) -> str:
        """Linearize an OMML equation subtree into readable, searchable text."""
        lt = local(el.tag)
        if lt.endswith("Pr"):
            return ""
        if lt == "t":
            return el.text or ""

        def child(name: str) -> ET.Element | None:
            return next((c for c in el if local(c.tag) == name), None)

        def kids() -> str:
            return "".join(omml_text(c) for c in el)

        if lt == "m":
            # DrawingML wrapper (<a14:m>) around OMML vs. OMML matrix (<m:m>).
            if any(local(c.tag) in ("oMath", "oMathPara") for c in el):
                return kids()
            rows: list[str] = []
            for mr in el:
                if local(mr.tag) != "mr":
                    continue
                cells = [omml_text(e) for e in mr if local(e.tag) == "e"]
                rows.append(", ".join(cells))
            return "[" + "; ".join(rows) + "]" if rows else ""

        if lt == "f":
            num_el = child("num")
            den_el = child("den")
            num = omml_text(num_el) if num_el is not None else ""
            den = omml_text(den_el) if den_el is not None else ""
            if any(op in num for op in ("+", "-", " ")):
                num = f"({num})"
            if any(op in den for op in ("+", "-", " ")):
                den = f"({den})"
            return f"{num}/{den}"

        if lt in ("sSup", "sSub", "sSubSup"):
            base_el = child("e")
            base = omml_text(base_el) if base_el is not None else ""
            out = base
            if lt in ("sSub", "sSubSup"):
                sub_el = child("sub")
                if sub_el is not None:
                    out += "_" + omml_text(sub_el)
            if lt in ("sSup", "sSubSup"):
                sup_el = child("sup")
                if sup_el is not None:
                    out += "^" + omml_text(sup_el)
            return out

        if lt == "rad":
            deg_el = child("deg")
            e_el = child("e")
            deg = omml_text(deg_el) if deg_el is not None else ""
            expr = omml_text(e_el) if e_el is not None else ""
            prefix = deg if deg else ""
            return f"{prefix}√({expr})"

        if lt == "nary":
            chr_val = "∑"
            pr = child("naryPr")
            if pr is not None:
                chr_el = next((c for c in pr if local(c.tag) == "chr"), None)
                if chr_el is not None:
                    chr_val = next((v for k, v in chr_el.attrib.items() if local(k) == "val"), chr_val) or chr_val
            sub_el = child("sub")
            sup_el = child("sup")
            e_el = child("e")
            out = chr_val
            if sub_el is not None:
                s = omml_text(sub_el)
                if s:
                    out += "_" + s
            if sup_el is not None:
                s = omml_text(sup_el)
                if s:
                    out += "^" + s
            expr = omml_text(e_el) if e_el is not None else ""
            return out + ((" " + expr) if expr else "")

        if lt == "d":
            beg, end = "(", ")"
            pr = child("dPr")
            if pr is not None:
                for c in pr:
                    clt = local(c.tag)
                    val = next((v for k, v in c.attrib.items() if local(k) == "val"), "")
                    if clt == "begChr":
                        beg = val
                    elif clt == "endChr":
                        end = val
            inner = ", ".join(omml_text(c) for c in el if local(c.tag) == "e")
            return f"{beg}{inner}{end}"

        if lt == "func":
            fn_el = child("fName")
            e_el = child("e")
            fn = omml_text(fn_el) if fn_el is not None else ""
            expr = omml_text(e_el) if e_el is not None else ""
            return f"{fn} {expr}".strip()

        if lt == "limLow":
            e_el = child("e")
            lim_el = child("lim")
            base = omml_text(e_el) if e_el is not None else ""
            lim = omml_text(lim_el) if lim_el is not None else ""
            return f"{base}_{lim}"

        if lt == "limUpp":
            e_el = child("e")
            lim_el = child("lim")
            base = omml_text(e_el) if e_el is not None else ""
            lim = omml_text(lim_el) if lim_el is not None else ""
            return f"{base}^{lim}"

        if lt == "eqArr":
            return "\n".join(omml_text(c).strip() for c in el if local(c.tag) == "e" and omml_text(c).strip())

        if lt == "acc":
            e_el = child("e")
            base = omml_text(e_el) if e_el is not None else ""
            pr = child("accPr")
            ch = "^"
            if pr is not None:
                ch_el = next((c for c in pr if local(c.tag) == "chr"), None)
                if ch_el is not None:
                    ch = next((v for k, v in ch_el.attrib.items() if local(k) == "val"), ch) or ch
            return f"{base}{ch}"

        return kids()

    def docx_plain_text(el: ET.Element) -> str:
        parts: list[str] = []
        for child in el:
            lt = local(child.tag)
            if lt.endswith("Pr"):
                continue
            if lt == "t":
                parts.append(child.text or "")
            elif lt == "tab":
                parts.append(" ")
            elif lt == "br":
                parts.append("\n")
            elif lt in ("oMath", "oMathPara") or (lt == "m" and any(local(c.tag) in ("oMath", "oMathPara") for c in child)):
                parts.append(omml_text(child))
            else:
                parts.append(docx_plain_text(child))
        return "".join(parts)

    def docx_cell_text(tc: ET.Element, depth: int = 0) -> str:
        parts: list[str] = []

        def walk(node: ET.Element) -> None:
            for child in node:
                lt = local(child.tag)
                if lt == "p":
                    txt = docx_plain_text(child).strip()
                    if txt:
                        parts.append(txt)
                elif lt == "tbl" and depth < 6:
                    nested = docx_table_rows(child, depth + 1)
                    if nested:
                        lines = ["↳ Nested table:"] + ["↳ " + " | ".join(r) for r in nested]
                        parts.append("\n".join(lines))
                elif lt in ("sdt", "sdtContent", "customXml", "ins"):
                    walk(child)

        walk(tc)
        return "\n".join(parts).strip()

    def docx_table_rows(tbl: ET.Element, depth: int = 0) -> list[list[str]]:
        out: list[list[str]] = []
        for tr in tbl:
            if local(tr.tag) != "tr":
                continue
            row: list[str] = []
            for tc in tr:
                if local(tc.tag) != "tc":
                    continue
                row.append(docx_cell_text(tc, depth))
            if any(row):
                out.append(row[:40])
        return out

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
            blocks: list[dict[str, Any]] = []
            pages: list[dict[str, Any]] = []
            rows: list[list[str]] = []
            truncated = False
            body = next((el for el in root.iter() if local(el.tag) == "body"), root)
            for child in body:
                tag = local(child.tag)
                if tag == "p":
                    kind = "paragraph"
                    has_page_break = False
                    for el in child.iter():
                        lt = local(el.tag)
                        if lt == "pStyle":
                            val = next((v for k, v in el.attrib.items() if local(k) == "val"), "")
                            if "heading" in val.lower() or "title" in val.lower():
                                kind = "heading"
                        elif lt == "numPr":
                            kind = "list"
                        elif lt in ("lastRenderedPageBreak", "sectPr"):
                            has_page_break = True
                        elif lt == "br":
                            bt = next((v for k, v in el.attrib.items() if local(k) == "type"), "")
                            if bt == "page":
                                has_page_break = True
                    runs: list[dict[str, Any]] = []
                    txt_parts: list[str] = []

                    def collect_inline(node: ET.Element) -> None:
                        for r_el in node:
                            rlt = local(r_el.tag)
                            if rlt in ("oMath", "oMathPara") or (
                                rlt == "m" and any(local(c.tag) in ("oMath", "oMathPara") for c in r_el)
                            ):
                                mtxt = omml_text(r_el).strip()
                                if mtxt:
                                    txt_parts.append(mtxt)
                                    runs.append({
                                        "text": mtxt,
                                        "font_family": "Cambria Math",
                                        "font_size": 0.0,
                                        "color": "",
                                        "bold": False,
                                        "italic": True,
                                        "underline": False,
                                    })
                                continue
                            if rlt == "r":
                                r_font = ""
                                r_size = 0.0
                                r_color = ""
                                r_bold = False
                                r_italic = False
                                r_under = False
                                r_parts: list[str] = []
                                for rsub in r_el.iter():
                                    sublt = local(rsub.tag)
                                    if sublt == "rFonts":
                                        f = next((v for k, v in rsub.attrib.items() if local(k) in ("ascii", "hAnsi")), "")
                                        if f:
                                            r_font = f
                                    elif sublt == "sz":
                                        val = next((v for k, v in rsub.attrib.items() if local(k) == "val"), "")
                                        try:
                                            if val:
                                                r_size = (float(val) / 2.0) * (96.0 / 72.0)
                                        except Exception:
                                            pass
                                    elif sublt == "color":
                                        val = next((v for k, v in rsub.attrib.items() if local(k) == "val"), "").strip().lstrip("#")
                                        if len(val) == 6:
                                            r_color = f"#{val}"
                                    elif sublt == "b":
                                        val = next((v for k, v in rsub.attrib.items() if local(k) == "val"), "1")
                                        r_bold = val != "0"
                                    elif sublt == "i":
                                        val = next((v for k, v in rsub.attrib.items() if local(k) == "val"), "1")
                                        r_italic = val != "0"
                                    elif sublt == "u":
                                        val = next((v for k, v in rsub.attrib.items() if local(k) == "val"), "single")
                                        r_under = val != "none"
                                    elif sublt == "t" and rsub.text:
                                        r_parts.append(rsub.text)
                                    elif sublt == "tab":
                                        r_parts.append(" ")
                                    elif sublt == "br":
                                        r_parts.append("\n")
                                r_txt = "".join(r_parts)
                                if r_txt:
                                    txt_parts.append(r_txt)
                                    runs.append({
                                        "text": r_txt,
                                        "font_family": r_font,
                                        "font_size": r_size,
                                        "color": r_color,
                                        "bold": r_bold,
                                        "italic": r_italic,
                                        "underline": r_under,
                                    })
                            elif rlt in ("hyperlink", "ins", "smartLink", "smartTag", "sdt", "sdtContent", "fldSimple"):
                                collect_inline(r_el)

                    collect_inline(child)
                    txt = "".join(txt_parts).strip() or docx_plain_text(child).strip()
                    if txt:
                        if len(blocks) < 600:
                            blocks.append({"kind": kind, "text": txt, "runs": runs})
                        else:
                            truncated = True
                    if has_page_break and blocks and len(pages) < 120:
                        pages.append({"title": f"Page {len(pages) + 1}", "blocks": blocks, "rows": [], "images": [], "links": []})
                        blocks = []
                elif tag == "tbl":
                    for row in docx_table_rows(child):
                        if len(rows) < 200:
                            rows.append(row)
                        else:
                            truncated = True
                            break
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
            if blocks or not pages:
                pages.append({
                    "title": "Document" if not pages else f"Page {len(pages) + 1}",
                    "blocks": blocks,
                    "rows": rows,
                    "images": imgs,
                    "links": links,
                })
            else:
                pages[-1]["rows"] = rows
                pages[-1]["images"] = imgs
                pages[-1]["links"] = links
            return {"kind": "docx", "sections": pages, "truncated": truncated}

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
            EMU_PER_PX = 9525.0
            slide_w, slide_h = 960.0, 540.0
            if "ppt/presentation.xml" in zf.namelist():
                try:
                    pr = ET.fromstring(zf.read("ppt/presentation.xml"))
                    for el in pr.iter():
                        if local(el.tag) == "sldSz":
                            cx = float(el.attrib.get("cx") or 0)
                            cy = float(el.attrib.get("cy") or 0)
                            if cx > 0 and cy > 0:
                                slide_w, slide_h = cx / EMU_PER_PX, cy / EMU_PER_PX
                            break
                except Exception:
                    pass

            def parse_slide_rels(rels_name: str) -> tuple[dict[str, str], dict[str, tuple[str, str]]]:
                rmap: dict[str, str] = {}
                targets: dict[str, tuple[str, str]] = {}
                if rels_name not in zf.namelist():
                    return rmap, targets
                try:
                    rr = ET.fromstring(zf.read(rels_name))
                    for el in rr.iter():
                        if local(el.tag) != "Relationship":
                            continue
                        rtype = (el.attrib.get("Type") or "").lower()
                        rid = el.attrib.get("Id") or ""
                        target = (el.attrib.get("Target") or "").strip()
                        tmode = (el.attrib.get("TargetMode") or "").lower()
                        if not rid or not target or tmode == "external":
                            continue
                        resolved = posixpath.normpath(
                            posixpath.join("ppt/slides", target.replace("\\", "/"))
                        ).lstrip("/")
                        targets[rid] = (rtype, resolved)
                        if "/image" in rtype:
                            if resolved.startswith("ppt/media/") and img_mime(resolved) and resolved in zf.namelist():
                                try:
                                    info = zf.getinfo(resolved)
                                    if 0 < info.file_size <= 2 * 1024 * 1024:
                                        rmap[rid] = media_url(resolved)
                                except Exception:
                                    pass
                except Exception:
                    pass
                return rmap, targets

            def extract_diagram_text(xml_path: str) -> str:
                if xml_path not in zf.namelist():
                    return ""
                try:
                    root = ET.fromstring(zf.read(xml_path))
                    lines: list[str] = []
                    seen: set[str] = set()
                    for pt in root.iter():
                        if local(pt.tag) != "pt":
                            continue
                        txt = "".join(
                            sub.text or "" for sub in pt.iter() if local(sub.tag) == "t"
                        ).strip()
                        if txt and txt not in seen:
                            seen.add(txt)
                            lines.append(txt)
                    if not lines:
                        for sub in root.iter():
                            if local(sub.tag) == "t" and sub.text:
                                txt = sub.text.strip()
                                if txt and txt not in seen:
                                    seen.add(txt)
                                    lines.append(txt)
                    return "\n".join(lines[:40])
                except Exception:
                    return ""

            def extract_chart_text(xml_path: str) -> str:
                if xml_path not in zf.namelist():
                    return ""
                try:
                    root = ET.fromstring(zf.read(xml_path))
                except Exception:
                    return ""
                title_parts: list[str] = []
                for el in root.iter():
                    if local(el.tag) == "title":
                        txt = "".join(
                            sub.text or "" for sub in el.iter() if local(sub.tag) == "t"
                        ).strip()
                        if txt:
                            title_parts.append(txt)
                series_lines: list[str] = []
                for ser in root.iter():
                    if local(ser.tag) != "ser":
                        continue
                    name = ""
                    cats: list[str] = []
                    vals: list[str] = []
                    for sub in ser:
                        lt = local(sub.tag)
                        if lt == "tx" and not name:
                            v = next((x.text or "" for x in sub.iter() if local(x.tag) in ("v", "t")), "")
                            name = v.strip()
                        elif lt == "cat":
                            cats = [(x.text or "").strip() for x in sub.iter() if local(x.tag) == "v"]
                        elif lt == "val":
                            vals = [(x.text or "").strip() for x in sub.iter() if local(x.tag) == "v"]
                    if not name and not vals:
                        continue
                    if not name:
                        name = f"Series {len(series_lines) + 1}"
                    pairs: list[str] = []
                    for i, val in enumerate(vals[:12]):
                        cat = cats[i] if i < len(cats) else ""
                        pairs.append(f"{cat} = {val}" if cat else val)
                    series_lines.append(name + (": " + ", ".join(pairs) if pairs else ""))
                out = [f"Chart: {title_parts[0]}" if title_parts else "Chart"]
                out.extend(series_lines[:8])
                return "\n".join(out)

            def srgb_hex(el: ET.Element) -> str:
                val = (el.attrib.get("val") or "").strip().lstrip("#")
                if len(val) == 6 and all(ch in "0123456789abcdefABCDEF" for ch in val):
                    return f"#{val}"
                return ""

            theme_colors: dict[str, str] = {}
            if "ppt/theme/theme1.xml" in zf.namelist():
                try:
                    tr = ET.fromstring(zf.read("ppt/theme/theme1.xml"))
                    cs = next((el for el in tr.iter() if local(el.tag) == "clrScheme"), None)
                    if cs is not None:
                        for child in cs:
                            k = local(child.tag).lower()
                            for sub in child.iter():
                                lt = local(sub.tag)
                                if lt == "srgbClr":
                                    h = srgb_hex(sub)
                                    if h:
                                        theme_colors[k] = h
                                        break
                                elif lt == "sysClr":
                                    lv = (sub.attrib.get("lastClr") or "").strip().lstrip("#")
                                    if len(lv) == 6:
                                        theme_colors[k] = f"#{lv}"
                                        break
                    for alias, target in (("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")):
                        if alias not in theme_colors and target in theme_colors:
                            theme_colors[alias] = theme_colors[target]
                    fs_el = next((el for el in tr.iter() if local(el.tag) == "fontScheme"), None)
                    if fs_el is not None:
                        for scope_tag, key in (("majorFont", "__mj"), ("minorFont", "__mn")):
                            sc_el = next((el for el in fs_el if local(el.tag) == scope_tag), None)
                            if sc_el is not None:
                                lat = next((el for el in sc_el if local(el.tag) == "latin"), None)
                                if lat is not None and lat.attrib.get("typeface"):
                                    theme_colors[key] = lat.attrib["typeface"].strip()
                except Exception:
                    pass

            def resolve_font(raw_tf: str) -> str:
                tf = (raw_tf or "").strip()
                if tf in ("+mj-lt", "+mj-ea", "+mj-cs"):
                    return theme_colors.get("__mj", "")
                if tf in ("+mn-lt", "+mn-ea", "+mn-cs"):
                    return theme_colors.get("__mn", "")
                return tf

            def resolve_clr(el: ET.Element) -> str:
                lt = local(el.tag)
                if lt == "srgbClr":
                    return srgb_hex(el)
                if lt == "schemeClr":
                    return theme_colors.get((el.attrib.get("val") or "").lower(), "")
                return ""

            def new_placeholder() -> dict[str, Any]:
                return {
                    "type": "", "idx": "",
                    "x": 0.0, "y": 0.0, "w": 0.0, "h": 0.0,
                    "font_size": 0.0, "font_family": "", "color": "",
                    "bold": False, "align": "", "no_wrap": False,
                    "line_spacing": 0.0,
                }

            def extract_placeholder_metrics(shape: ET.Element) -> dict[str, Any] | None:
                ph_el = next((el for el in shape.iter() if local(el.tag) == "ph"), None)
                if ph_el is None:
                    return None
                metrics = new_placeholder()
                metrics["type"] = (ph_el.attrib.get("type") or "").strip()
                metrics["idx"] = (ph_el.attrib.get("idx") or "").strip()
                sp_pr = next((el for el in shape if local(el.tag) == "spPr"), None)
                if sp_pr is not None:
                    for sub in sp_pr.iter():
                        lt = local(sub.tag)
                        if lt == "off":
                            metrics["x"] = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                            metrics["y"] = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                        elif lt == "ext":
                            metrics["w"] = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                            metrics["h"] = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                for na in shape.iter():
                    nlt = local(na.tag)
                    if nlt == "bodyPr" and (na.attrib.get("wrap") or "") == "none":
                        metrics["no_wrap"] = True
                    elif nlt in ("pPr", "lvl1pPr"):
                        al = (na.attrib.get("algn") or "").strip()
                        if al and not metrics["align"]:
                            metrics["align"] = (
                                "center" if al == "ctr" else "right" if al == "r" else "left"
                            )
                        if metrics["line_spacing"] == 0.0:
                            for lsub in na.iter():
                                if local(lsub.tag) == "spcPct":
                                    try:
                                        v = float(lsub.attrib.get("val") or 0) / 100000.0
                                    except Exception:
                                        v = 0.0
                                    if 0.5 <= v <= 3.0:
                                        metrics["line_spacing"] = v
                                        break
                    elif nlt in ("defRPr", "rPr"):
                        if metrics["font_size"] == 0.0 and na.attrib.get("sz"):
                            try:
                                metrics["font_size"] = (float(na.attrib["sz"]) / 100.0) * (96.0 / 72.0)
                            except Exception:
                                pass
                        if na.attrib.get("b") == "1":
                            metrics["bold"] = True
                        if not metrics["color"]:
                            for csub in na.iter():
                                c_hex = resolve_clr(csub)
                                if c_hex:
                                    metrics["color"] = c_hex
                                    break
                        if not metrics["font_family"]:
                            lat = next((x for x in na if local(x.tag) == "latin"), None)
                            if lat is not None and lat.attrib.get("typeface"):
                                metrics["font_family"] = resolve_font(lat.attrib["typeface"])
                return metrics

            def extract_master_text_styles(root: ET.Element) -> dict[str, dict[str, Any]]:
                out: dict[str, dict[str, Any]] = {}
                for el in root.iter():
                    key = local(el.tag)
                    if key not in ("titleStyle", "bodyStyle", "otherStyle"):
                        continue
                    metrics = new_placeholder()
                    lvl = next((x for x in el.iter() if local(x.tag) in ("lvl1pPr", "pPr")), None)
                    if lvl is not None:
                        al = (lvl.attrib.get("algn") or "").strip()
                        if al:
                            metrics["align"] = (
                                "center" if al == "ctr" else "right" if al == "r" else "left"
                            )
                        dr = next((x for x in lvl.iter() if local(x.tag) == "defRPr"), None)
                        if dr is not None:
                            if dr.attrib.get("sz"):
                                try:
                                    metrics["font_size"] = (float(dr.attrib["sz"]) / 100.0) * (96.0 / 72.0)
                                except Exception:
                                    pass
                            if dr.attrib.get("b") == "1":
                                metrics["bold"] = True
                            for csub in dr.iter():
                                c_hex = resolve_clr(csub)
                                if c_hex:
                                    metrics["color"] = c_hex
                                    break
                            lat = next((x for x in dr if local(x.tag) == "latin"), None)
                            if lat is not None and lat.attrib.get("typeface"):
                                metrics["font_family"] = resolve_font(lat.attrib["typeface"])
                        for lsub in lvl.iter():
                            if local(lsub.tag) == "spcPct":
                                try:
                                    v = float(lsub.attrib.get("val") or 0) / 100000.0
                                except Exception:
                                    v = 0.0
                                if 0.5 <= v <= 3.0:
                                    metrics["line_spacing"] = v
                                    break
                    out[key] = metrics
                return out

            def merge_placeholder(base: dict[str, Any], over: dict[str, Any]) -> dict[str, Any]:
                out = dict(base)
                if over.get("w", 0.0) > 1.0 and over.get("h", 0.0) > 1.0:
                    out["x"] = over["x"]
                    out["y"] = over["y"]
                    out["w"] = over["w"]
                    out["h"] = over["h"]
                for key in ("font_family", "color", "align"):
                    if over.get(key):
                        out[key] = over[key]
                for key in ("font_size", "line_spacing"):
                    if over.get(key, 0.0) > 0.0:
                        out[key] = over[key]
                if over.get("bold"):
                    out["bold"] = True
                if over.get("no_wrap"):
                    out["no_wrap"] = True
                return out

            def match_placeholder(
                phs: list[dict[str, Any]], ptype: str, pidx: str
            ) -> dict[str, Any] | None:
                if not phs:
                    return None
                if pidx:
                    for ph in phs:
                        if ph["idx"] == pidx and (
                            not ptype or not ph["type"] or ph["type"] == ptype
                        ):
                            return ph
                    for ph in phs:
                        if ph["idx"] == pidx:
                            return ph
                if ptype:
                    for ph in phs:
                        if ph["type"] == ptype:
                            return ph
                    if ptype in ("title", "ctrTitle"):
                        for ph in phs:
                            if ph["type"] in ("title", "ctrTitle"):
                                return ph
                if not ptype and not pidx:
                    for ph in phs:
                        if ph["type"] in ("body", "obj", ""):
                            return ph
                return None

            def tx_style_key(ph_type: str) -> str:
                if ph_type in ("title", "ctrTitle"):
                    return "titleStyle"
                if ph_type in ("body", "obj", ""):
                    return "bodyStyle"
                return "otherStyle"

            def load_placeholder_layer(
                xml_path: str,
                inherited: list[dict[str, Any]],
                tx_styles: dict[str, dict[str, Any]],
            ) -> list[dict[str, Any]]:
                if xml_path not in zf.namelist():
                    return []
                try:
                    root = ET.fromstring(zf.read(xml_path))
                except Exception:
                    return []
                spt = next((el for el in root.iter() if local(el.tag) == "spTree"), None)
                if spt is None:
                    return []
                out: list[dict[str, Any]] = []
                for child in spt:
                    if local(child.tag) != "sp":
                        continue
                    own = extract_placeholder_metrics(child)
                    if own is None:
                        continue
                    base = new_placeholder()
                    ts = tx_styles.get(tx_style_key(own["type"]))
                    if ts is not None:
                        base = merge_placeholder(base, ts)
                    inherited_match = match_placeholder(inherited, own["type"], own["idx"])
                    if inherited_match is not None:
                        base = merge_placeholder(base, inherited_match)
                    merged = merge_placeholder(base, own)
                    merged["type"] = own["type"]
                    merged["idx"] = own["idx"]
                    out.append(merged)
                return out

            placeholder_cache: dict[str, list[dict[str, Any]]] = {}
            master_tx_cache: dict[str, dict[str, dict[str, Any]]] = {}

            def find_rel(rels_name: str, base_dir: str, type_substr: str) -> str:
                if rels_name not in zf.namelist():
                    return ""
                try:
                    rr = ET.fromstring(zf.read(rels_name))
                    needle = type_substr.lower()
                    for el in rr.iter():
                        if local(el.tag) != "Relationship":
                            continue
                        if needle in (el.attrib.get("Type") or "").lower():
                            tgt = (el.attrib.get("Target") or "").strip()
                            if tgt:
                                return posixpath.normpath(posixpath.join(base_dir, tgt.replace("\\", "/"))).lstrip("/")
                except Exception:
                    pass
                return ""

            def rels_for(xml_path: str) -> str:
                d, f = posixpath.split(xml_path)
                return f"{d}/_rels/{f}.rels" if d else f"_rels/{f}.rels"

            layer_cache: dict[str, tuple[str, list[dict[str, Any]]]] = {}

            def load_backdrop(xml_path: str) -> tuple[str, list[dict[str, Any]]]:
                if xml_path in layer_cache:
                    return layer_cache[xml_path]
                bg = ""
                static_els: list[dict[str, Any]] = []
                if xml_path not in zf.namelist():
                    layer_cache[xml_path] = (bg, static_els)
                    return bg, static_els
                try:
                    lroot = ET.fromstring(zf.read(xml_path))
                    ldir = posixpath.dirname(xml_path)
                    lrels = rels_for(xml_path)
                    lrmap: dict[str, str] = {}
                    if lrels in zf.namelist():
                        rr = ET.fromstring(zf.read(lrels))
                        for el in rr.iter():
                            if local(el.tag) == "Relationship" and "/image" in (el.attrib.get("Type") or "").lower():
                                rid = el.attrib.get("Id") or ""
                                tgt = (el.attrib.get("Target") or "").strip()
                                resolved = posixpath.normpath(posixpath.join(ldir, tgt.replace("\\", "/"))).lstrip("/")
                                if rid and resolved.startswith("ppt/media/") and img_mime(resolved) and resolved in zf.namelist():
                                    info = zf.getinfo(resolved)
                                    if 0 < info.file_size <= 2 * 1024 * 1024:
                                        lrmap[rid] = media_url(resolved)
                    for el in lroot.iter():
                        if local(el.tag) == "bg":
                            for sub in el.iter():
                                hh = resolve_clr(sub)
                                if hh:
                                    bg = hh
                                    break
                            for sub in el.iter():
                                if local(sub.tag) == "blip":
                                    brid = next((v for k, v in sub.attrib.items() if local(k) == "embed"), "")
                                    if brid and brid in lrmap:
                                        static_els.insert(0, {
                                            "kind": "bg_image", "x": 0.0, "y": 0.0, "w": 0.0, "h": 0.0,
                                            "text": "", "fill": "", "color": "",
                                            "font_size": 0.0, "bold": False, "align": "left",
                                            "shape": "", "src": lrmap[brid],
                                            "font_family": "", "runs": [],
                                        })
                                    break
                            break
                    spt = next((el for el in lroot.iter() if local(el.tag) == "spTree"), None)
                    if spt is not None:
                        for ch in spt:
                            tg = local(ch.tag)
                            if tg == "sp":
                                x = y = w = h = 0.0
                                fill = ""
                                shape = "rect"
                                sp_pr = next((el for el in ch if local(el.tag) == "spPr"), None)
                                if sp_pr is not None:
                                    for sub in sp_pr.iter():
                                        lt = local(sub.tag)
                                        if lt == "off":
                                            x = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                                            y = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                                        elif lt == "ext":
                                            w = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                                            h = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                                        elif lt == "prstGeom" and sub.attrib.get("prst"):
                                            shape = sub.attrib["prst"]
                                        elif lt in ("srgbClr", "schemeClr") and not fill:
                                            fill = resolve_clr(sub)
                                if w > 1.0 and h > 1.0 and (fill or shape in ("rightArrow", "leftArrow", "upArrow", "downArrow",
                                                                            "bentUpArrow", "bentDownArrow", "bentRightArrow", "bentLeftArrow",
                                                                            "curvedDownArrow", "curvedUpArrow", "circularArrow", "uturnArrow",
                                                                            "line", "lineInv")):
                                    static_els.append({
                                        "kind": _shape_kind_from_prst(shape), "x": x, "y": y, "w": w, "h": h,
                                        "text": "", "fill": fill, "color": color if color else "#000000",
                                        "font_size": 0.0, "bold": False, "align": "left", "src": "", "shape": shape,
                                    })
                            elif tg == "pic":
                                x = y = w = h = 0.0
                                rid = ""
                                for sub in ch.iter():
                                    lt = local(sub.tag)
                                    if lt == "off":
                                        x = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                                        y = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                                    elif lt == "ext":
                                        w = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                                        h = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                                    elif lt == "blip":
                                        rid = next((v for k, v in sub.attrib.items() if local(k) == "embed"), "")
                                if w > 1.0 and h > 1.0 and rid in lrmap:
                                    static_els.append({
                                        "kind": "image", "x": x, "y": y, "w": w, "h": h,
                                        "text": "", "fill": "", "color": "",
                                        "font_size": 0.0, "bold": False, "align": "left", "src": lrmap[rid], "shape": "",
                                    })
                except Exception:
                    pass
                layer_cache[xml_path] = (bg, static_els)
                return bg, static_els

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
                rels_name = f"ppt/slides/_rels/slide{num}.xml.rels"
                simgs, slinks = read_rels(zf, rels_name, "ppt/slides", 16)
                rid_map, rel_targets = parse_slide_rels(rels_name)
                blocks = []
                elements: list[dict[str, Any]] = []
                trows: list[list[str]] = []
                bg_color = ""

                inherited_bg = ""
                inherited_els: list[dict[str, Any]] = []
                layout_phs: list[dict[str, Any]] = []
                layout_path = find_rel(rels_name, "ppt/slides", "slidelayout")
                if layout_path:
                    master_path = find_rel(rels_for(layout_path), posixpath.dirname(layout_path), "slidemaster")
                    master_phs: list[dict[str, Any]] = []
                    master_tx: dict[str, dict[str, Any]] = {}
                    if master_path:
                        mbg, mels = load_backdrop(master_path)
                        if mbg:
                            inherited_bg = mbg
                        inherited_els.extend(mels)
                        if master_path not in placeholder_cache:
                            try:
                                mroot = (
                                    ET.fromstring(zf.read(master_path))
                                    if master_path in zf.namelist()
                                    else None
                                )
                            except Exception:
                                mroot = None
                            if mroot is not None:
                                master_tx = extract_master_text_styles(mroot)
                                master_phs = load_placeholder_layer(master_path, [], master_tx)
                            master_tx_cache[master_path] = master_tx
                            placeholder_cache[master_path] = master_phs
                        master_phs = placeholder_cache.get(master_path, [])
                        master_tx = master_tx_cache.get(master_path, {})
                    if layout_path not in placeholder_cache:
                        placeholder_cache[layout_path] = load_placeholder_layer(
                            layout_path, master_phs, master_tx
                        )
                    layout_phs = placeholder_cache.get(layout_path, [])
                    lbg, lels = load_backdrop(layout_path)
                    if lbg:
                        inherited_bg = lbg
                    inherited_els.extend(lels)

                for el in sl_root.iter():
                    if local(el.tag) == "bg":
                        for sub in el.iter():
                            h = resolve_clr(sub)
                            if h:
                                bg_color = h
                                break
                        for sub in el.iter():
                            if local(sub.tag) == "blip":
                                brid = next((v for k, v in sub.attrib.items() if local(k) == "embed"), "")
                                if brid and brid in rid_map:
                                    elements.insert(0, {
                                        "kind": "bg_image", "x": 0.0, "y": 0.0, "w": 0.0, "h": 0.0,
                                        "text": "", "fill": "", "color": "",
                                        "font_size": 0.0, "bold": False, "align": "left",
                                        "shape": "", "src": rid_map[brid],
                                        "font_family": "", "runs": [],
                                    })
                                break
                        break

                sp_tree = next((el for el in sl_root.iter() if local(el.tag) == "spTree"), None)
                if sp_tree is not None:
                    for child in sp_tree:
                        if len(elements) >= 120:
                            break
                        tag = local(child.tag)
                        if tag == "sp":
                            x = y = w = h = 0.0
                            fill = color = ""
                            font_size = 0.0
                            bold = False
                            align = "left"
                            align_explicit = False
                            shape = "rect"
                            lines: list[str] = []
                            ph_el = next((el for el in child.iter() if local(el.tag) == "ph"), None)
                            ph_type = (ph_el.attrib.get("type") or "").strip() if ph_el is not None else ""
                            ph_idx = (ph_el.attrib.get("idx") or "").strip() if ph_el is not None else ""
                            sp_pr = next((el for el in child if local(el.tag) == "spPr"), None)
                            if sp_pr is not None:
                                for sub in sp_pr.iter():
                                    lt = local(sub.tag)
                                    if lt == "off":
                                        x = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                                        y = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                                    elif lt == "ext":
                                        w = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                                        h = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                                    elif lt == "prstGeom" and sub.attrib.get("prst"):
                                        shape = sub.attrib["prst"]
                                    elif lt in ("srgbClr", "schemeClr") and not fill:
                                        fill = resolve_clr(sub)
                            el_font_family = ""
                            el_font_scale = 1.0
                            el_no_wrap = False
                            el_line_spacing = 0.0
                            for na in child.iter():
                                nlt = local(na.tag)
                                if nlt == "normAutofit" and na.attrib.get("fontScale"):
                                    try:
                                        ratio = float(na.attrib["fontScale"]) / 100000.0
                                        if 0.25 <= ratio <= 1.0:
                                            el_font_scale = ratio
                                    except Exception:
                                        pass
                                elif nlt == "bodyPr" and (na.attrib.get("wrap") or "") == "none":
                                    el_no_wrap = True
                            el_runs: list[dict[str, Any]] = []
                            auto_num = 0
                            for p_el in child.iter():
                                if local(p_el.tag) != "p":
                                    continue
                                p_prefix = ""
                                p_parts: list[str] = []
                                p_runs: list[dict[str, Any]] = []
                                for psub in p_el.iter():
                                    plt = local(psub.tag)
                                    if plt == "pPr":
                                        al = (psub.attrib.get("algn") or "").strip()
                                        if al:
                                            align = (
                                                "center" if al == "ctr" else "right" if al == "r" else "left"
                                            )
                                            align_explicit = True
                                        if el_line_spacing == 0.0:
                                            for lsub in psub.iter():
                                                if local(lsub.tag) == "spcPct":
                                                    try:
                                                        v = float(lsub.attrib.get("val") or 0) / 100000.0
                                                    except Exception:
                                                        v = 0.0
                                                    if 0.5 <= v <= 3.0:
                                                        el_line_spacing = v
                                                        break
                                    elif plt == "buAutoNum":
                                        try:
                                            start = int(psub.attrib.get("startAt") or 1)
                                        except Exception:
                                            start = 1
                                        auto_num = start if auto_num == 0 else auto_num + 1
                                        p_prefix = f"{auto_num}. "
                                    elif plt == "buChar":
                                        ch = (psub.attrib.get("char") or "").strip()
                                        if ch:
                                            p_prefix = f"{ch} "
                                    elif plt == "rPr":
                                        if font_size == 0.0 and psub.attrib.get("sz"):
                                            try:
                                                font_size = (float(psub.attrib["sz"]) / 100.0) * (96.0 / 72.0)
                                            except Exception:
                                                pass
                                        if psub.attrib.get("b") == "1":
                                            bold = True
                                        if not color:
                                            for csub in psub.iter():
                                                c_hex = resolve_clr(csub)
                                                if c_hex:
                                                    color = c_hex
                                                    break
                                        if not el_font_family:
                                            lat = next((x for x in psub if local(x.tag) == "latin"), None)
                                            if lat is not None and lat.attrib.get("typeface"):
                                                el_font_family = resolve_font(lat.attrib["typeface"])
                                for r_el in p_el:
                                    rlt = local(r_el.tag)
                                    if rlt == "br":
                                        p_parts.append("\n")
                                        p_runs.append({"text": "\n", "font_family": "", "font_size": 0.0, "color": "", "bold": False, "italic": False, "underline": False})
                                        continue
                                    if rlt in ("m", "oMath", "oMathPara") or (
                                        rlt == "r" and any(local(x.tag) in ("oMath", "oMathPara") for x in r_el.iter())
                                    ):
                                        mtxt = omml_text(r_el).strip()
                                        if mtxt:
                                            p_parts.append(mtxt)
                                            p_runs.append({
                                                "text": mtxt,
                                                "font_family": "Cambria Math",
                                                "font_size": font_size,
                                                "color": color,
                                                "bold": False,
                                                "italic": True,
                                                "underline": False,
                                            })
                                        continue
                                    if rlt != "r":
                                        continue
                                    r_font = ""
                                    r_size = 0.0
                                    r_color = ""
                                    r_bold = False
                                    r_italic = False
                                    r_under = False
                                    r_txts: list[str] = []
                                    for rs in r_el.iter():
                                        rst = local(rs.tag)
                                        if rst == "rPr":
                                            if rs.attrib.get("sz"):
                                                try:
                                                    r_size = (float(rs.attrib["sz"]) / 100.0) * (96.0 / 72.0)
                                                except Exception:
                                                    pass
                                            r_bold = rs.attrib.get("b") == "1"
                                            r_italic = rs.attrib.get("i") == "1"
                                            u_val = rs.attrib.get("u")
                                            r_under = bool(u_val and u_val != "none")
                                            for csub in rs.iter():
                                                c_hex = resolve_clr(csub)
                                                if c_hex and not r_color:
                                                    r_color = c_hex
                                            lat = next((x for x in rs if local(x.tag) == "latin"), None)
                                            if lat is not None and lat.attrib.get("typeface"):
                                                r_font = resolve_font(lat.attrib["typeface"])
                                        elif rst == "t" and rs.text:
                                            r_txts.append(rs.text)
                                    r_txt = "".join(r_txts)
                                    if r_txt:
                                        p_parts.append(r_txt)
                                        p_runs.append({
                                            "text": r_txt,
                                            "font_family": r_font,
                                            "font_size": r_size,
                                            "color": r_color,
                                            "bold": r_bold,
                                            "italic": r_italic,
                                            "underline": r_under,
                                        })
                                txt = ("".join(p_parts)).strip()
                                if txt:
                                    line_txt = f"{p_prefix}{txt}" if p_prefix else txt
                                    lines.append(line_txt)
                                    blocks.append({"kind": "heading" if not blocks else "paragraph", "text": line_txt})
                                    if el_runs:
                                        el_runs.append({"text": "\n", "font_family": "", "font_size": 0.0, "color": "", "bold": False, "italic": False, "underline": False})
                                    if p_prefix:
                                        fr = p_runs[0] if p_runs else {}
                                        el_runs.append({
                                            "text": p_prefix,
                                            "font_family": fr.get("font_family") or el_font_family,
                                            "font_size": fr.get("font_size") or font_size,
                                            "color": fr.get("color") or color,
                                            "bold": bool(fr.get("bold", False)),
                                            "italic": False,
                                            "underline": False,
                                        })
                                    el_runs.extend(p_runs)
                            joined = "\n".join(lines)
                            base_ph = (
                                match_placeholder(layout_phs, ph_type, ph_idx)
                                if ph_el is not None
                                else None
                            )
                            eff_x, eff_y, eff_w, eff_h = x, y, w, h
                            if (
                                (eff_w <= 1.0 or eff_h <= 1.0)
                                and base_ph is not None
                                and base_ph["w"] > 1.0
                                and base_ph["h"] > 1.0
                            ):
                                eff_x, eff_y, eff_w, eff_h = (
                                    base_ph["x"], base_ph["y"], base_ph["w"], base_ph["h"]
                                )
                            if joined:
                                if eff_w <= 1.0 or eff_h <= 1.0:
                                    sx = slide_w / 960.0
                                    sy = slide_h / 540.0
                                    existing_texts = sum(
                                        1 for e in elements if e.get("kind") == "text"
                                    )
                                    if existing_texts == 0:
                                        eff_x, eff_y, eff_w, eff_h = (
                                            56.0 * sx, 56.0 * sy, 848.0 * sx, 110.0 * sy
                                        )
                                    else:
                                        eff_x = 56.0 * sx
                                        eff_y = min(
                                            182.0 + (existing_texts - 1) * 120.0, 420.0
                                        ) * sy
                                        eff_w = 848.0 * sx
                                        eff_h = 300.0 * sy
                                if base_ph is not None:
                                    if font_size == 0.0:
                                        font_size = base_ph["font_size"]
                                    if not color:
                                        color = base_ph["color"]
                                    if not el_font_family:
                                        el_font_family = base_ph["font_family"]
                                    if not bold:
                                        bold = bool(base_ph["bold"])
                                    if not align_explicit and base_ph["align"]:
                                        align = base_ph["align"]
                                    if not el_no_wrap:
                                        el_no_wrap = bool(base_ph["no_wrap"])
                                    if el_line_spacing == 0.0:
                                        el_line_spacing = base_ph["line_spacing"]
                                final_font = font_size * el_font_scale if el_font_scale < 0.999 else font_size
                                if el_font_scale < 0.999:
                                    for rr in el_runs:
                                        if rr.get("font_size", 0.0) > 1.0:
                                            rr["font_size"] *= el_font_scale
                                elements.append({
                                    "kind": _shape_kind_from_prst(shape), "x": eff_x, "y": eff_y, "w": eff_w, "h": eff_h,
                                    "text": joined, "fill": fill, "color": color,
                                    "font_size": final_font, "font_family": el_font_family,
                                    "bold": bold, "align": align, "src": "", "shape": shape,
                                    "no_wrap": el_no_wrap, "line_spacing": el_line_spacing,
                                    "runs": el_runs,
                                })
                            elif (fill or shape in ("rightArrow", "leftArrow", "upArrow", "downArrow",
                                                    "bentUpArrow", "bentDownArrow", "bentRightArrow", "bentLeftArrow",
                                                    "curvedDownArrow", "curvedUpArrow", "circularArrow", "uturnArrow",
                                                    "line", "lineInv")) and w > 1.0 and h > 1.0:
                                elements.append({
                                    "kind": _shape_kind_from_prst(shape), "x": x, "y": y, "w": w, "h": h,
                                    "text": "", "fill": fill, "color": color if color else "#000000",
                                    "font_size": 0.0, "font_family": "", "bold": False,
                                    "align": "left", "src": "", "shape": shape, "runs": [],
                                })
                        elif tag == "pic":
                            x = y = w = h = 0.0
                            rid = ""
                            for sub in child.iter():
                                lt = local(sub.tag)
                                if lt == "off":
                                    x = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                                    y = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                                elif lt == "ext":
                                    w = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                                    h = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                                elif lt == "blip":
                                    rid = next((v for k, v in sub.attrib.items() if local(k) == "embed"), "")
                            if w > 1.0 and h > 1.0 and rid in rid_map:
                                elements.append({
                                    "kind": "image", "x": x, "y": y, "w": w, "h": h,
                                    "text": "", "fill": "", "color": "",
                                    "font_size": 0.0, "bold": False, "align": "left", "src": rid_map[rid], "shape": "",
                                })
                        elif tag == "graphicFrame":
                            gx = gy = gw = gh = 0.0
                            for sub in child.iter():
                                lt = local(sub.tag)
                                if lt == "off":
                                    gx = float(sub.attrib.get("x") or 0) / EMU_PER_PX
                                    gy = float(sub.attrib.get("y") or 0) / EMU_PER_PX
                                elif lt == "ext":
                                    gw = float(sub.attrib.get("cx") or 0) / EMU_PER_PX
                                    gh = float(sub.attrib.get("cy") or 0) / EMU_PER_PX
                            for tbl in child.iter():
                                if local(tbl.tag) != "tbl":
                                    continue
                                for tr in tbl:
                                    if local(tr.tag) != "tr":
                                        continue
                                    r_cells: list[str] = []
                                    for tc in tr:
                                        if local(tc.tag) != "tc":
                                            continue
                                        ct = "\n".join(
                                            "".join(t.text or "" for t in pp.iter() if local(t.tag) == "t").strip()
                                            for pp in tc.iter()
                                            if local(pp.tag) == "p"
                                        ).strip()
                                        r_cells.append(ct)
                                    if any(r_cells) and len(trows) < 40:
                                        trows.append(r_cells[:40])
                            special_rid = ""
                            for sub in child.iter():
                                lt = local(sub.tag)
                                if lt == "relIds":
                                    special_rid = next(
                                        (v for k, v in sub.attrib.items() if local(k) == "dm"), ""
                                    )
                                    if special_rid:
                                        break
                                if lt == "chart":
                                    special_rid = next(
                                        (v for k, v in sub.attrib.items() if local(k) == "id"), ""
                                    )
                                    if special_rid:
                                        break
                            target = rel_targets.get(special_rid)
                            if target and gw > 1.0 and gh > 1.0 and len(elements) < 120:
                                rtype, tpath = target
                                special_kind = ""
                                special_text = ""
                                if "diagramdata" in rtype or "/diagrams/" in tpath:
                                    special_kind = "diagram"
                                    special_text = extract_diagram_text(tpath)
                                elif "/chart" in rtype or "/charts/" in tpath:
                                    special_kind = "chart"
                                    special_text = extract_chart_text(tpath)
                                if special_kind and special_text:
                                    elements.append({
                                        "kind": special_kind, "x": gx, "y": gy, "w": gw, "h": gh,
                                        "text": special_text, "fill": "", "color": "",
                                        "font_size": 14.0, "font_family": "", "bold": False,
                                        "align": "left", "src": "", "shape": "roundRect",
                                        "no_wrap": False, "line_spacing": 1.25, "runs": [],
                                    })
                                    blocks.append({"kind": "paragraph", "text": special_text})
                if not bg_color and inherited_bg:
                    bg_color = inherited_bg
                if inherited_els:
                    elements = (inherited_els + elements)[:120]
                sections.append({
                    "title": f"Slide {num}", "blocks": blocks, "rows": trows,
                    "images": simgs, "links": slinks, "bg_color": bg_color, "elements": elements,
                })
            return {"kind": "pptx", "sections": sections, "truncated": truncated, "slide_w": slide_w, "slide_h": slide_h}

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


@router.post("/api/fs/quick-share")
def fs_quick_share(request: Request, payload: ShelfPathsRequest) -> dict[str, Any]:
    _require_local(request)
    return fs_jobs.quick_share(payload.paths, request.headers.get("host", ""))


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
