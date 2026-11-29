"""Comprehensive local PDF Studio & Acrobat-style editing engine.

Provides 100% on-device Multi-Image/Scan -> PDF, Merge/Split/Rotate, Page Numbers,
Watermarks, Image & Signature Stamping, In-place Text Annotations, and Offline OCR.
"""

import base64
import io
import json
import shutil
import subprocess
import uuid
import zipfile
from pathlib import Path
from typing import Any, Optional

from PIL import Image, ImageEnhance, ImageOps
from pypdf import PdfReader, PdfWriter
from reportlab.lib import colors
from reportlab.lib.pagesizes import A4, letter as LETTER
from reportlab.lib.utils import ImageReader
from reportlab.pdfgen import canvas as rl_canvas

from backend.config import CONVERT_DIR, safe_filename, safe_resolve

try:
    from docx import Document

    DOCX_AVAILABLE = True
except ImportError:
    DOCX_AVAILABLE = False

WIN_OCR_SCRIPT = Path(__file__).resolve().parent / "_win_ocr.ps1"


def _save_pdf_writer(writer: PdfWriter, output_name: str, default_stem: str) -> str:
    """Persist a ``PdfWriter`` safely into ``CONVERT_DIR`` and return the saved filename."""
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    with open(dest, "wb") as fh:
        writer.write(fh)
    return filename


def _parse_page_spec(spec: str, total_pages: int, ordered: bool = True) -> list[int]:
    """Parse 1-based page expressions like '1-3, 5' or 'all'/'last' into 0-based indices."""
    if total_pages <= 0:
        return []
    cleaned = (spec or "").strip().lower()
    if not cleaned or cleaned == "all":
        return list(range(total_pages))
    if cleaned == "last":
        return [total_pages - 1]
    if cleaned == "first":
        return [0]

    indices: list[int] = []
    for part in cleaned.split(","):
        token = part.strip()
        if not token:
            continue
        if "-" in token:
            bounds = token.split("-", 1)
            try:
                start = max(1, int(bounds[0].strip()))
                end = min(total_pages, int(bounds[1].strip()))
                step = 1 if start <= end else -1
                for p in range(start, end + step, step):
                    if 1 <= p <= total_pages:
                        indices.append(p - 1)
            except ValueError:
                continue
        else:
            try:
                p = int(token)
                if 1 <= p <= total_pages:
                    indices.append(p - 1)
            except ValueError:
                continue

    if not ordered:
        return sorted(set(indices))
    return indices or list(range(total_pages))


def _page_size_tuple(page_size: str, img_w: int, img_h: int) -> tuple[float, float]:
    norm = (page_size or "a4").strip().lower()
    if norm == "letter":
        return LETTER
    if norm == "auto":
        # Preserve image aspect at 72 DPI equivalent points capped nicely
        scale = min(1.0, 1200.0 / max(img_w, img_h, 1))
        return (max(100.0, img_w * scale), max(100.0, img_h * scale))
    # A4 default: auto-orient portrait vs landscape cleanly
    w, h = A4
    return (h, w) if img_w > img_h else (w, h)


def _enhance_scan_image(img: Image.Image) -> Image.Image:
    """Clean photographed document/whiteboard image like a document scanner."""
    gray = ImageOps.grayscale(img)
    gray = ImageOps.autocontrast(gray, cutoff=2)
    gray = ImageEnhance.Contrast(gray).enhance(1.65)
    gray = ImageEnhance.Sharpness(gray).enhance(1.45)
    gray = ImageEnhance.Brightness(gray).enhance(1.06)
    return gray.convert("RGB")


def _strip_white_background(img: Image.Image, threshold: int = 228) -> Image.Image:
    """Convert bright white paper backdrop in signature/stamp images to transparency."""
    rgba = img.convert("RGBA")
    pixels = list(rgba.getdata())
    updated = []
    for r, g, b, a in pixels:
        if r >= threshold and g >= threshold and b >= threshold:
            updated.append((255, 255, 255, 0))
        else:
            updated.append((r, g, b, a))
    rgba.putdata(updated)
    return rgba


def _decode_image_input(image_bytes: Optional[bytes], data_url: Optional[str]) -> bytes:
    """Resolve raw uploaded image bytes or a base64 canvas data URL."""
    if image_bytes:
        return image_bytes
    if data_url:
        payload = data_url.strip()
        if "," in payload and payload.lower().startswith("data:"):
            payload = payload.split(",", 1)[1]
        return base64.b64decode(payload)
    raise ValueError("No image or signature drawing provided.")


def _open_pdf_reader(pdf_bytes: bytes, password: str = "") -> PdfReader:
    """Open a PDF and decrypt if encrypted using the supplied password."""
    reader = PdfReader(io.BytesIO(pdf_bytes))
    if reader.is_encrypted:
        pwd = password or ""
        res = reader.decrypt(pwd)
        if res == 0:
            raise ValueError("PDF is password-protected. Provide the current password to open or edit it.")
    return reader


def inspect_pdf(pdf_bytes: bytes, password: str = "") -> dict[str, Any]:
    """Inspect a PDF and return page count, dimensions, metadata, encryption state, and text previews."""
    reader = PdfReader(io.BytesIO(pdf_bytes))
    is_enc = bool(reader.is_encrypted)
    if is_enc:
        res = reader.decrypt(password or "")
        if res == 0:
            return {
                "success": True,
                "page_count": 0,
                "pages": [],
                "encrypted": True,
                "title": "",
                "author": "",
                "subject": "",
                "error": "Password required to inspect encrypted pages.",
            }

    meta = reader.metadata or {}
    pages = []
    for i, page in enumerate(reader.pages, start=1):
        box = page.mediabox
        text = (page.extract_text() or "").strip()
        preview = " ".join(text.split())[:140]
        pages.append(
            {
                "page": i,
                "width": round(float(box.width), 1),
                "height": round(float(box.height), 1),
                "rotation": int(page.get("/Rotate", 0) or 0),
                "preview": preview,
            }
        )
    return {
        "success": True,
        "page_count": len(pages),
        "pages": pages,
        "encrypted": is_enc,
        "title": str(meta.get("/Title", "") or ""),
        "author": str(meta.get("/Author", "") or ""),
        "subject": str(meta.get("/Subject", "") or ""),
    }


def images_to_pdf(
    image_entries: list[tuple[str, bytes]],
    scan_enhance: bool = False,
    page_size: str = "a4",
    output_name: str = "Combined_Images",
) -> dict[str, Any]:
    """Combine one or more images into a crisp multi-page PDF (optional scan cleanup)."""
    if not image_entries:
        raise ValueError("Please provide at least one image file.")

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    stem = Path(safe_filename(output_name or Path(image_entries[0][0]).stem)).stem or "Combined_Images"
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)

    buf = io.BytesIO()
    c = rl_canvas.Canvas(buf)
    pages_written = 0

    for _, raw in image_entries:
        with Image.open(io.BytesIO(raw)) as img:
            img = ImageOps.exif_transpose(img)
            if scan_enhance:
                img = _enhance_scan_image(img)
            elif img.mode in ("RGBA", "P", "LA"):
                bg = Image.new("RGB", img.size, (255, 255, 255))
                if img.mode == "P":
                    img = img.convert("RGBA")
                mask = img.split()[-1] if img.mode in ("RGBA", "LA") else None
                bg.paste(img, mask=mask)
                img = bg
            elif img.mode != "RGB":
                img = img.convert("RGB")

            pw, ph = _page_size_tuple(page_size, img.width, img.height)
            c.setPageSize((pw, ph))

            margin = 0.0 if page_size.lower() == "auto" else 20.0
            avail_w = max(10.0, pw - 2 * margin)
            avail_h = max(10.0, ph - 2 * margin)
            ratio = min(avail_w / img.width, avail_h / img.height)
            draw_w = img.width * ratio
            draw_h = img.height * ratio
            x = (pw - draw_w) / 2.0
            y = (ph - draw_h) / 2.0

            img_buf = io.BytesIO()
            img.save(img_buf, format="JPEG", quality=92)
            img_buf.seek(0)
            c.drawImage(ImageReader(img_buf), x, y, width=draw_w, height=draw_h)
            c.showPage()
            pages_written += 1

    c.save()
    Path(dest).write_bytes(buf.getvalue())
    return {
        "success": True,
        "filename": filename,
        "pages": pages_written,
        "scan_enhanced": scan_enhance,
    }


def merge_pdfs(pdf_entries: list[tuple[str, bytes]], output_name: str = "Merged_Document") -> dict[str, Any]:
    """Merge multiple uploaded PDF documents in order into one PDF."""
    if len(pdf_entries) < 2:
        raise ValueError("Select at least 2 PDF files to merge.")
    writer = PdfWriter()
    total_pages = 0
    for _, raw in pdf_entries:
        reader = PdfReader(io.BytesIO(raw))
        for page in reader.pages:
            writer.add_page(page)
            total_pages += 1

    filename = _save_pdf_writer(writer, output_name, "Merged_Document")
    return {"success": True, "filename": filename, "pages": total_pages}


def _merge_overlay_page(writer: PdfWriter, source_page: Any, overlay_bytes: bytes) -> None:
    """Attach source_page to writer first (required by pypdf >= 7.0) and merge vector overlay."""
    attached = writer.add_page(source_page)
    overlay_reader = PdfReader(io.BytesIO(overlay_bytes))
    attached.merge_page(overlay_reader.pages[0])


def organize_pdf(
    pdf_bytes: bytes,
    source_name: str,
    pages_spec: str = "",
    rotate_deg: int = 0,
    output_name: str = "",
) -> dict[str, Any]:
    """Split/extract, reorder, or rotate pages of a PDF."""
    reader = PdfReader(io.BytesIO(pdf_bytes))
    selected = _parse_page_spec(pages_spec, len(reader.pages), ordered=True)
    writer = PdfWriter()
    rot = int(rotate_deg) % 360

    for idx in selected:
        attached = writer.add_page(reader.pages[idx])
        if rot in (90, 180, 270):
            attached.rotate(rot)

    default_stem = f"{Path(safe_filename(source_name)).stem}_edited"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages": len(selected)}


def add_page_numbers_and_watermark(
    pdf_bytes: bytes,
    source_name: str,
    position: str = "bottom-center",
    template: str = "Page {n} of {total}",
    start_num: int = 1,
    font_size: int = 10,
    watermark: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Stamp vector page numbers and/or a diagonal watermark onto all PDF pages."""
    reader = PdfReader(io.BytesIO(pdf_bytes))
    writer = PdfWriter()
    total = len(reader.pages)
    pos = (position or "bottom-center").strip().lower()
    tpl = template or "Page {n} of {total}"
    wm = (watermark or "").strip()

    for idx, page in enumerate(reader.pages):
        pw = float(page.mediabox.width)
        ph = float(page.mediabox.height)
        page_num = start_num + idx
        label = tpl.replace("{n}", str(page_num)).replace("{total}", str(total + start_num - 1))

        overlay_buf = io.BytesIO()
        c = rl_canvas.Canvas(overlay_buf, pagesize=(pw, ph))

        # 1. Optional diagonal watermark
        if wm:
            c.saveState()
            c.translate(pw / 2.0, ph / 2.0)
            c.rotate(42)
            c.setFillColor(colors.Color(0.45, 0.48, 0.55, alpha=0.22))
            wm_size = max(28, min(64, int(pw / max(8, len(wm)) * 1.35)))
            c.setFont("Helvetica-Bold", wm_size)
            c.drawCentredString(0, 0, wm)
            c.restoreState()

        # 2. Page number footer/header
        c.setFont("Helvetica", max(7, min(28, int(font_size))))
        c.setFillColor(colors.Color(0.18, 0.22, 0.28, alpha=0.9))
        margin_x = 28.0
        y = ph - 26.0 if pos.startswith("top") else 20.0
        if pos.endswith("left"):
            c.drawString(margin_x, y, label)
        elif pos.endswith("right"):
            c.drawRightString(pw - margin_x, y, label)
        else:
            c.drawCentredString(pw / 2.0, y, label)

        c.save()
        _merge_overlay_page(writer, page, overlay_buf.getvalue())

    default_stem = f"{Path(safe_filename(source_name)).stem}_numbered"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages": total}


def stamp_image_or_signature(
    pdf_bytes: bytes,
    source_name: str,
    image_bytes: Optional[bytes] = None,
    signature_data_url: Optional[str] = None,
    page_spec: str = "last",
    x_pct: float = 65.0,
    y_pct: float = 78.0,
    width_pct: float = 24.0,
    caption: str = "",
    remove_white_bg: bool = True,
    output_name: str = "",
) -> dict[str, Any]:
    """Overlay an uploaded image or canvas signature onto selected PDF pages."""
    raw_img = _decode_image_input(image_bytes, signature_data_url)
    with Image.open(io.BytesIO(raw_img)) as img:
        img = ImageOps.exif_transpose(img)
        if remove_white_bg:
            img = _strip_white_background(img)
        elif img.mode != "RGBA":
            img = img.convert("RGBA")
        aspect = img.height / max(1, img.width)
        png_buf = io.BytesIO()
        img.save(png_buf, format="PNG")
        png_data = png_buf.getvalue()

    reader = PdfReader(io.BytesIO(pdf_bytes))
    writer = PdfWriter()
    target_indices = set(_parse_page_spec(page_spec or "last", len(reader.pages), ordered=False))

    for idx, page in enumerate(reader.pages):
        if idx in target_indices:
            pw = float(page.mediabox.width)
            ph = float(page.mediabox.height)
            draw_w = pw * max(0.04, min(0.85, float(width_pct) / 100.0))
            draw_h = draw_w * aspect
            x = pw * max(0.0, min(0.95, float(x_pct) / 100.0))
            top_y = ph * max(0.0, min(0.95, float(y_pct) / 100.0))
            y = max(8.0, ph - top_y - draw_h)

            overlay_buf = io.BytesIO()
            c = rl_canvas.Canvas(overlay_buf, pagesize=(pw, ph))
            c.drawImage(ImageReader(io.BytesIO(png_data)), x, y, width=draw_w, height=draw_h, mask="auto")

            clean_cap = (caption or "").strip()
            if clean_cap:
                c.setFont("Helvetica", 8)
                c.setFillColor(colors.Color(0.2, 0.24, 0.3))
                c.drawString(x, max(4.0, y - 10.0), clean_cap)

            c.save()
            _merge_overlay_page(writer, page, overlay_buf.getvalue())
        else:
            writer.add_page(page)

    default_stem = f"{Path(safe_filename(source_name)).stem}_signed"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages_stamped": len(target_indices)}


def annotate_pdf_text(
    pdf_bytes: bytes,
    source_name: str,
    page_num: int = 1,
    text: str = "",
    x_pct: float = 12.0,
    y_pct: float = 15.0,
    font_size: int = 12,
    color_hex: str = "#111827",
    whiteout_bg: bool = False,
    output_name: str = "",
) -> dict[str, Any]:
    """Add or update text directly on a chosen PDF page (optional whiteout cover)."""
    if not text.strip():
        raise ValueError("Enter text content to place on the PDF.")

    reader = PdfReader(io.BytesIO(pdf_bytes))
    writer = PdfWriter()
    target_idx = max(0, min(len(reader.pages) - 1, int(page_num) - 1))

    try:
        text_color = colors.HexColor(color_hex.strip() or "#111827")
    except Exception:
        text_color = colors.HexColor("#111827")

    for idx, page in enumerate(reader.pages):
        if idx == target_idx:
            pw = float(page.mediabox.width)
            ph = float(page.mediabox.height)
            fs = max(7, min(48, int(font_size)))
            lines = text.splitlines() or [text]
            x = pw * max(0.0, min(0.95, float(x_pct) / 100.0))
            y_top = ph - (ph * max(0.0, min(0.95, float(y_pct) / 100.0)))

            overlay_buf = io.BytesIO()
            c = rl_canvas.Canvas(overlay_buf, pagesize=(pw, ph))
            c.setFont("Helvetica", fs)

            if whiteout_bg:
                max_len = max(len(line) for line in lines)
                box_w = max(40.0, max_len * fs * 0.56 + 12.0)
                box_h = len(lines) * (fs * 1.3) + 8.0
                c.setFillColor(colors.white)
                c.rect(x - 4.0, y_top - box_h + fs, box_w, box_h, stroke=0, fill=1)

            c.setFillColor(text_color)
            curr_y = y_top - fs
            for line in lines:
                c.drawString(x, curr_y, line)
                curr_y -= fs * 1.3

            c.save()
            _merge_overlay_page(writer, page, overlay_buf.getvalue())
        else:
            writer.add_page(page)

    default_stem = f"{Path(safe_filename(source_name)).stem}_updated"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "annotated_page": target_idx + 1}


def _ocr_image_bytes(raw_img: bytes) -> str:
    """Run local OCR on image bytes using Tesseract if available or Windows WinRT OCR."""
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    tmp_path = CONVERT_DIR / f"_tmp_ocr_{uuid.uuid4().hex[:8]}.png"
    try:
        with Image.open(io.BytesIO(raw_img)) as img:
            img = ImageOps.exif_transpose(img)
            # Upscale tiny images cleanly for far stronger OCR accuracy
            if max(img.width, img.height) < 1000:
                scale = 2
                img = img.resize((img.width * scale, img.height * scale), Image.Resampling.LANCZOS)
            img.convert("RGB").save(tmp_path, format="PNG")

        if shutil.which("tesseract"):
            res = subprocess.run(
                ["tesseract", str(tmp_path), "stdout", "--psm", "6"],
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )
            if res.returncode == 0 and res.stdout.strip():
                return res.stdout.strip()

        if WIN_OCR_SCRIPT.exists():
            res = subprocess.run(
                [
                    "powershell",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    str(WIN_OCR_SCRIPT),
                    str(tmp_path),
                ],
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )
            if res.returncode == 0:
                return res.stdout.strip()

        raise RuntimeError("No local OCR backend available (Tesseract or Windows OCR).")
    finally:
        tmp_path.unlink(missing_ok=True)


def run_ocr_on_file(
    filename: str,
    content: bytes,
    output_format: str = "txt",
    output_name: str = "",
) -> dict[str, Any]:
    """Perform offline OCR on an image or PDF and export TXT, DOCX, or searchable PDF."""
    clean = safe_filename(filename)
    ext = Path(clean).suffix.lower().lstrip(".")
    fmt = (output_format or "txt").strip().lower().lstrip(".")
    stem = Path(safe_filename(output_name or f"{Path(clean).stem}_ocr")).stem or "ocr_output"

    page_texts: list[tuple[str, Optional[bytes]]] = []

    if ext == "pdf":
        reader = PdfReader(io.BytesIO(content))
        for page in reader.pages:
            native = (page.extract_text() or "").strip()
            ocr_parts: list[str] = [native] if len(native) > 25 else []
            first_img: Optional[bytes] = None
            if len(native) <= 25:
                for img_obj in getattr(page, "images", []):
                    if first_img is None:
                        first_img = img_obj.data
                    txt = _ocr_image_bytes(img_obj.data)
                    if txt:
                        ocr_parts.append(txt)
            page_texts.append(("\n".join(ocr_parts).strip(), first_img))
    elif ext in ("png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif"):
        txt = _ocr_image_bytes(content)
        page_texts.append((txt, content))
    else:
        raise ValueError(f"Unsupported OCR file '.{ext}'. Use PDF, PNG, JPG, WEBP, BMP, or TIFF.")

    full_text = "\n\n".join(
        f"--- Page {i + 1} ---\n{txt}" if len(page_texts) > 1 else txt
        for i, (txt, _) in enumerate(page_texts)
        if txt
    ).strip() or "(No text detected)"

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    out_filename = f"{stem}.{fmt}"
    dest = safe_resolve(CONVERT_DIR, out_filename)

    if fmt == "docx":
        if not DOCX_AVAILABLE:
            raise RuntimeError("python-docx is required for OCR to DOCX export.")
        doc = Document()
        for idx, (txt, _) in enumerate(page_texts):
            if idx > 0:
                doc.add_page_break()
            for para in (txt or "(No text detected)").splitlines():
                if para.strip():
                    doc.add_paragraph(para.strip())
        doc.save(dest)
    elif fmt == "pdf":
        # Searchable PDF: renders invisible OCR text layer behind original scan (or plain text page)
        buf = io.BytesIO()
        c = rl_canvas.Canvas(buf, pagesize=A4)
        for txt, raw_img in page_texts:
            pw, ph = A4
            if raw_img:
                with Image.open(io.BytesIO(raw_img)) as im:
                    im = ImageOps.exif_transpose(im).convert("RGB")
                    if im.width > im.height:
                        pw, ph = (A4[1], A4[0])
                    c.setPageSize((pw, ph))
                    # 1. Invisible selectable text layer
                    c.saveState()
                    t_obj = c.beginText(28, ph - 44)
                    t_obj.setTextRenderMode(3)  # Invisible searchable text
                    t_obj.setFont("Helvetica", 10)
                    for line in (txt or "").splitlines()[:65]:
                        safe_l = line.encode("latin-1", "replace").decode("latin-1")
                        t_obj.textLine(safe_l)
                    c.drawText(t_obj)
                    c.restoreState()

                    # 2. Visible page image on top
                    ratio = min((pw - 24) / im.width, (ph - 24) / im.height)
                    dw, dh = im.width * ratio, im.height * ratio
                    im_buf = io.BytesIO()
                    im.save(im_buf, format="JPEG", quality=92)
                    im_buf.seek(0)
                    c.drawImage(ImageReader(im_buf), (pw - dw) / 2, (ph - dh) / 2, width=dw, height=dh)
            else:
                c.setPageSize((pw, ph))
                c.setFont("Helvetica", 11)
                y = ph - 48
                for line in (txt or "(No text detected)").splitlines():
                    c.drawString(36, y, line.encode("latin-1", "replace").decode("latin-1")[:95])
                    y -= 15
                    if y < 40:
                        c.showPage()
                        y = ph - 48
            c.showPage()
        c.save()
        Path(dest).write_bytes(buf.getvalue())
    else:
        out_filename = f"{stem}.txt"
        dest = safe_resolve(CONVERT_DIR, out_filename)
        Path(dest).write_text(full_text, encoding="utf-8")

    return {
        "success": True,
        "filename": out_filename,
        "text": full_text,
        "pages_processed": len(page_texts),
    }


def apply_page_cards(
    pdf_bytes: bytes,
    source_name: str,
    cards_json: str,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Apply visual card-workbench edits (reorder, duplicate, delete, per-page rotation)."""
    reader = _open_pdf_reader(pdf_bytes, password=password)
    cards = json.loads(cards_json or "[]")
    if not isinstance(cards, list) or not cards:
        raise ValueError("Keep at least 1 page card before saving.")

    writer = PdfWriter()
    total_src = len(reader.pages)
    written = 0
    for card in cards:
        src_page = int(card.get("source_page", 0))
        if src_page < 1 or src_page > total_src:
            continue
        attached = writer.add_page(reader.pages[src_page - 1])
        rot = int(card.get("rotate", 0)) % 360
        if rot in (90, 180, 270):
            attached.rotate(rot)
        written += 1

    if written == 0:
        raise ValueError("No valid pages remained to save.")

    default_stem = f"{Path(safe_filename(source_name)).stem}_workbench"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages": written}


def apply_pdf_markup(
    pdf_bytes: bytes,
    source_name: str,
    items_json: str,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Render highlights, redactions, sticky comments, and stamp boxes onto target PDF pages."""
    reader = _open_pdf_reader(pdf_bytes, password=password)
    items = json.loads(items_json or "[]")
    if not isinstance(items, list) or not items:
        raise ValueError("Add at least one highlight, redaction, comment, or stamp first.")

    by_page: dict[int, list[dict[str, Any]]] = {}
    for item in items:
        pg = max(1, min(len(reader.pages), int(item.get("page", 1))))
        by_page.setdefault(pg, []).append(item)

    writer = PdfWriter()
    pages_marked = 0
    for idx, page in enumerate(reader.pages, start=1):
        page_items = by_page.get(idx)
        if not page_items:
            writer.add_page(page)
            continue

        pw = float(page.mediabox.width)
        ph = float(page.mediabox.height)
        overlay_buf = io.BytesIO()
        c = rl_canvas.Canvas(overlay_buf, pagesize=(pw, ph))

        for item in page_items:
            kind = str(item.get("kind", "highlight")).strip().lower()
            x_pct = max(0.0, min(95.0, float(item.get("x_pct", 10.0))))
            y_pct = max(0.0, min(95.0, float(item.get("y_pct", 15.0))))
            w_pct = max(4.0, min(95.0, float(item.get("w_pct", 35.0))))
            h_pct = max(2.5, min(60.0, float(item.get("h_pct", 6.0))))
            text = str(item.get("text", "") or "").strip()
            color_hex = str(item.get("color", "#facc15") or "#facc15").strip()

            rx = (x_pct / 100.0) * pw
            rw = (w_pct / 100.0) * pw
            rh = (h_pct / 100.0) * ph
            ry = ph - ((y_pct / 100.0) * ph) - rh

            try:
                base_col = colors.HexColor(color_hex)
            except Exception:
                base_col = colors.HexColor("#facc15")

            c.saveState()
            if kind == "redact":
                c.setFillColor(colors.black)
                c.setStrokeColor(colors.black)
                c.rect(rx, ry, rw, rh, stroke=1, fill=1)
            elif kind == "comment":
                note_col = colors.HexColor("#fef3c7")
                border_col = colors.HexColor("#d97706")
                c.setFillColor(note_col)
                c.setStrokeColor(border_col)
                c.setLineWidth(1.2)
                c.roundRect(rx, ry, max(rw, 110.0), max(rh, 36.0), 4, stroke=1, fill=1)
                c.setFillColor(colors.HexColor("#78350f"))
                c.setFont("Helvetica-Bold", 8.5)
                c.drawString(rx + 6, ry + max(rh, 36.0) - 12, "NOTE")
                c.setFont("Helvetica", 9.0)
                c.drawString(
                    rx + 6,
                    ry + max(rh, 36.0) - 24,
                    (text or "Comment")[:54].encode("latin-1", "replace").decode("latin-1"),
                )
            elif kind == "stamp":
                c.setFillColor(colors.Color(base_col.red, base_col.green, base_col.blue, alpha=0.14))
                c.setStrokeColor(base_col)
                c.setLineWidth(2.0)
                c.roundRect(rx, ry, max(rw, 96.0), max(rh, 28.0), 4, stroke=1, fill=1)
                c.setFillColor(base_col)
                c.setFont("Helvetica-Bold", 11)
                c.drawCentredString(
                    rx + max(rw, 96.0) / 2.0,
                    ry + max(rh, 28.0) / 2.0 - 4.0,
                    (text or "APPROVED").upper()[:24].encode("latin-1", "replace").decode("latin-1"),
                )
            else:
                # Highlight strip
                c.setFillColor(colors.Color(base_col.red, base_col.green, base_col.blue, alpha=0.38))
                c.setStrokeColor(colors.Color(base_col.red, base_col.green, base_col.blue, alpha=0.65))
                c.rect(rx, ry, rw, rh, stroke=0, fill=1)
            c.restoreState()

        c.showPage()
        c.save()
        _merge_overlay_page(writer, page, overlay_buf.getvalue())
        pages_marked += 1

    default_stem = f"{Path(safe_filename(source_name)).stem}_markup"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages_stamped": pages_marked}


def update_pdf_security_and_meta(
    pdf_bytes: bytes,
    source_name: str,
    title: str = "",
    author: str = "",
    subject: str = "",
    current_password: str = "",
    new_password: str = "",
    remove_password: bool = False,
    clean_rewrite: bool = False,
    output_name: str = "",
) -> dict[str, Any]:
    """Update PDF metadata, unlock or AES-256 encrypt with password, or clean-rewrite."""
    reader = _open_pdf_reader(pdf_bytes, password=current_password)
    writer = PdfWriter()
    for page in reader.pages:
        writer.add_page(page)

    existing_meta = reader.metadata or {}
    updated_meta = {
        "/Title": title if title.strip() else str(existing_meta.get("/Title", "") or ""),
        "/Author": author if author.strip() else str(existing_meta.get("/Author", "") or ""),
        "/Subject": subject if subject.strip() else str(existing_meta.get("/Subject", "") or ""),
        "/Producer": "FastMojo File & PDF Studio",
    }
    writer.add_metadata(updated_meta)

    if clean_rewrite:
        writer.compress_identical_objects(remove_duplicates=True, remove_unreferenced=True)

    pwd = (new_password or "").strip()
    if pwd and not remove_password:
        writer.encrypt(pwd, algorithm="AES-256")

    default_stem = f"{Path(safe_filename(source_name)).stem}_secured"
    filename = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": filename, "pages": len(reader.pages)}


def split_pdf_to_zip(
    pdf_bytes: bytes,
    source_name: str,
    chunk_size: int = 1,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Split a PDF into chunk PDFs and bundle all parts as a ZIP archive."""
    reader = _open_pdf_reader(pdf_bytes, password=password)
    total = len(reader.pages)
    if total == 0:
        raise ValueError("PDF contains zero pages.")
    step = max(1, min(total, int(chunk_size)))

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    base_stem = Path(safe_filename(source_name)).stem or "split"
    zip_stem = Path(safe_filename(output_name or f"{base_stem}_split")).stem or f"{base_stem}_split"
    zip_name = f"{zip_stem}.zip"
    zip_dest = safe_resolve(CONVERT_DIR, zip_name)

    parts_created = 0
    with zipfile.ZipFile(zip_dest, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for start in range(0, total, step):
            end = min(total, start + step)
            pw = PdfWriter()
            for idx in range(start, end):
                pw.add_page(reader.pages[idx])
            part_buf = io.BytesIO()
            pw.write(part_buf)
            part_label = f"p{start + 1:02d}" if step == 1 else f"p{start + 1:02d}-{end:02d}"
            zf.writestr(f"{base_stem}_{part_label}.pdf", part_buf.getvalue())
            parts_created += 1

    return {"success": True, "filename": zip_name, "pages": parts_created}
